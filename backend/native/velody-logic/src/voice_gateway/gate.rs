//! What the conversation is allowed to hear.

use super::sound::{FRAME_SECONDS, rms};
use crate::py::{num, value};
use serde_json::Value;
use std::collections::VecDeque;

/// What goes on to Haru for one frame.
#[derive(Debug, PartialEq)]
pub enum Passed<F> {
    /// True silence of so many samples.
    Silence(usize),
    /// The gate opens: the frames from just before.
    Preroll(Vec<F>),
    Frame(F),
}

/// Haru starts talking by itself when its input carries steady noise (measured: white noise at -25 dBFS). The noise floor is
/// the quiet fifth of the last two seconds of input: for steady noise that is the noise itself, so the gate shuts and Haru
/// receives true silence; while the boss speaks, the pauses between words keep the floor low and the speech passes. Speech
/// opens the gate with a short pre-roll so onsets are not clipped, and a hang time keeps it open through the pauses inside a
/// sentence.
#[derive(Clone, Debug)]
pub struct HearingGate<F> {
    pub ratio: f64,
    pub absolute: f64,
    pub floor: f64,
    /// All these are counts of frames.
    pub window: usize,
    pub open_frames: usize,
    pub hang_frames: usize,
    pub preroll: usize,
    pub levels: VecDeque<f64>,
    pub recent: Vec<F>,
    pub voiced_run: usize,
    pub quiet_run: usize,
    pub is_open: bool,
    /// Room in which the levels are sorted, kept from frame to frame.
    sorted: Vec<f64>,
}

/// `max(least, round(seconds / FRAME_SECONDS))`
fn frames(seconds: f64, least: usize) -> usize {
    let frames = num::round(seconds / FRAME_SECONDS).ok().and_then(|frames| usize::try_from(frames).ok());
    frames.unwrap_or(0).max(least)
}

impl<F: AsRef<[f32]>> Default for HearingGate<F> {
    fn default() -> Self {
        HearingGate::new(2.2, 0.012, 0.004, [2.0, 0.12, 0.8, 0.4])
    }
}

impl<F: AsRef<[f32]>> HearingGate<F> {
    /// `seconds`: of the window, of voice that opens, of quiet that shuts, and of the pre-roll.
    pub fn new(ratio: f64, absolute: f64, floor: f64, seconds: [f64; 4]) -> Self {
        let [window, open, hang, preroll] = seconds;
        HearingGate {
            ratio,
            absolute,
            floor,
            window: frames(window, 3),
            open_frames: frames(open, 1),
            hang_frames: frames(hang, 1),
            preroll: frames(preroll, 1),
            levels: VecDeque::new(),
            recent: Vec::new(),
            voiced_run: 0,
            quiet_run: 0,
            is_open: false,
            sorted: Vec::new(),
        }
    }

    pub fn noise_floor(&mut self) -> f64 {
        // History shorter than the window counts as quiet: speech that starts the moment a session opens must not become
        // its own noise floor.
        let fifth = self.levels.len().max(self.window).saturating_sub(1).checked_div(5).unwrap_or(0);
        self.sorted.clear();
        self.sorted.extend(&self.levels);
        let quiet = if fifth < self.sorted.len() { *self.sorted.select_nth_unstable_by(fifth, f64::total_cmp).1 } else { self.floor };
        quiet.max(self.floor)
    }

    pub fn threshold(&mut self) -> f64 {
        (self.noise_floor() * self.ratio).max(self.absolute)
    }

    /// Start from the floor the phone measured while it was listening for the wake call. What is no number is ignored.
    pub fn set_floor(&mut self, floor: &Value) {
        if let Some(floor) = value::number(floor).filter(|floor| floor.is_finite()) {
            self.floor = floor.max(0.004);
            self.levels.clear();
        }
    }

    pub fn feed(&mut self, frame: F) -> Passed<F> {
        let samples = frame.as_ref().len();
        let level = rms(frame.as_ref());
        if self.levels.len() >= self.window {
            self.levels.pop_front();
        }
        self.levels.push_back(level);
        let voiced = level > self.threshold();
        if !self.is_open {
            self.recent.push(frame);
            let over = self.recent.len().saturating_sub(self.preroll);
            self.recent.drain(..over);
            self.voiced_run = if voiced { self.voiced_run.saturating_add(1) } else { 0 };
            if self.voiced_run >= self.open_frames {
                self.is_open = true;
                self.quiet_run = 0;
                return Passed::Preroll(std::mem::take(&mut self.recent));
            }
            return Passed::Silence(samples);
        }
        self.quiet_run = if voiced { 0 } else { self.quiet_run.saturating_add(1) };
        if self.quiet_run >= self.hang_frames {
            self.is_open = false;
            (self.voiced_run, self.quiet_run) = (0, 0);
            self.recent.clear();
            return Passed::Silence(samples);
        }
        Passed::Frame(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::{HearingGate, Passed};

    // What the recorded cases cannot say: Python answers a shut gate with a numpy array of zeros.
    #[test]
    fn the_gate_opens_with_its_preroll_and_shuts_after_the_hang_time() {
        let mut gate: HearingGate<[f32; 2]> = HearingGate::default();
        let (quiet, voice) = ([0.0; 2], [0.5; 2]);
        assert_eq!(gate.feed(quiet), Passed::Silence(2));
        assert_eq!(gate.feed(voice), Passed::Preroll(vec![quiet, voice]));
        for _ in 0..5 {
            assert_eq!(gate.feed(quiet), Passed::Frame(quiet));
        }
        assert_eq!(gate.feed(quiet), Passed::Silence(2));
        assert!(!gate.is_open && gate.recent.is_empty());
        assert_eq!((gate.voiced_run, gate.quiet_run), (0, 0));
        assert_eq!(gate.feed(quiet), Passed::Silence(2));
        assert_eq!(gate.voiced_run, 0);
    }
}
