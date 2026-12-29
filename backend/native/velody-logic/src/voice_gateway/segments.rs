//! The voice detector: cuts what the phone sends into utterances.

use super::sound::rms;

/// So many frames without a voice end an utterance: 0.67 s, or 0.40 s where it is surely the boss's.
pub const END_FRAMES: usize = 5;
pub const QUICK_FRAMES: usize = 3;

/// Energy VAD over model frames. The noise floor adapts on quiet frames. An utterance starts after `start_frames` voiced
/// frames and ends after `end_frames` quiet frames; it keeps `preroll` frames before the start, because a soft first sound
/// ("ㅎ", "ㅅ") fills too little of its frame to count as voiced. With them the longest one is 30 s, which is what
/// recognition hears at once.
#[derive(Clone, Debug)]
pub struct VadSegmenter<F> {
    pub start_frames: usize,
    pub end_frames: usize,
    pub preroll: usize,
    pub min_frames: usize,
    pub max_frames: usize,
    pub ratio: f64,
    pub noise: f64,
    pub floor: f64,
    /// The frames before an utterance.
    pub recent: Vec<F>,
    /// How many quiet frames `speech` begins with.
    pub lead: usize,
    pub speech: Vec<F>,
    pub voiced_run: usize,
    pub quiet_run: usize,
    pub active: bool,
    /// How many quiet frames were at the end of the last one.
    pub tail: usize,
}

impl<F: AsRef<[f32]>> Default for VadSegmenter<F> {
    fn default() -> Self {
        VadSegmenter::new(2, END_FRAMES, 3, 3, 222, 3.0, 0.004)
    }
}

impl<F: AsRef<[f32]>> VadSegmenter<F> {
    pub fn new(
        start_frames: usize,
        end_frames: usize,
        preroll: usize,
        min_frames: usize,
        max_frames: usize,
        ratio: f64,
        floor: f64,
    ) -> Self {
        VadSegmenter {
            start_frames,
            end_frames,
            preroll,
            min_frames,
            max_frames,
            ratio,
            noise: floor,
            floor,
            recent: Vec::new(),
            lead: 0,
            speech: Vec::new(),
            voiced_run: 0,
            quiet_run: 0,
            active: false,
            tail: 0,
        }
    }

    pub fn threshold(&self) -> f64 {
        (self.noise * self.ratio).max(self.floor * 2.5)
    }

    /// How many frames without a voice the utterance ends with so far.
    pub fn quiet(&self) -> usize {
        self.quiet_run
    }

    /// Whether the last frame was voiced or an utterance is open: one more voiced frame opens it.
    pub fn begins(&self) -> bool {
        self.voiced_run > 0
    }

    /// The sound of an utterance that ends with this frame.
    pub fn feed(&mut self, frame: F) -> Option<Vec<f32>> {
        let level = rms(frame.as_ref());
        let voiced = level > self.threshold();
        if !voiced {
            self.noise = 0.95 * self.noise + 0.05 * level.max(self.floor);
        }
        if !self.active {
            self.voiced_run = if voiced { self.voiced_run.saturating_add(1) } else { 0 };
            self.recent.push(frame);
            let keep = self.preroll.saturating_add(self.voiced_run);
            if keep > 0 {
                // with nothing to keep, Python keeps all of them
                let over = self.recent.len().saturating_sub(keep);
                self.recent.drain(..over);
            }
            if self.voiced_run >= self.start_frames {
                self.active = true;
                self.speech.clear();
                std::mem::swap(&mut self.speech, &mut self.recent);
                self.lead = self.speech.len().saturating_sub(self.voiced_run);
                self.quiet_run = 0;
            }
            return None;
        }
        self.speech.push(frame);
        self.quiet_run = if voiced { 0 } else { self.quiet_run.saturating_add(1) };
        if self.quiet_run >= self.end_frames || self.speech.len() >= self.lead.saturating_add(self.max_frames) {
            return self.flush();
        }
        None
    }

    /// Ends the utterance when the phone stops sending. Nothing when it was too short to be one.
    pub fn flush(&mut self) -> Option<Vec<f32>> {
        if !self.active {
            return None;
        }
        let quiet = self.quiet_run;
        self.tail = quiet;
        self.active = false;
        (self.voiced_run, self.quiet_run) = (0, 0);
        let core = self.speech.get(..self.speech.len().saturating_sub(quiet)).unwrap_or_default();
        let long = core.len() >= self.lead.saturating_add(self.start_frames).saturating_add(self.min_frames);
        let sound = long.then(|| {
            let mut sound = Vec::with_capacity(core.iter().map(|frame| frame.as_ref().len()).sum());
            for frame in core {
                sound.extend_from_slice(frame.as_ref());
            }
            sound
        });
        self.speech.clear();
        sound
    }
}

#[cfg(test)]
mod tests {
    use super::VadSegmenter;

    // What the recorded cases cannot say: Python gives the utterance back as a numpy array.
    #[test]
    fn an_utterance_is_its_preroll_and_its_voice_without_the_quiet_at_its_end() {
        let mut vad: VadSegmenter<[f32; 2]> = VadSegmenter::default();
        let quiet = [0.0; 2];
        let voice = [0.5, -0.5];
        for frame in [quiet, quiet, quiet, quiet, voice, voice, voice, voice, voice, quiet, quiet, quiet, quiet] {
            assert_eq!(vad.feed(frame), None);
        }
        let sound = vad.feed(quiet);
        assert_eq!(sound, Some([[quiet; 3].concat(), [voice; 5].concat()].concat()));
        assert_eq!((vad.active, vad.tail, vad.speech.len()), (false, 5, 0));
    }

    #[test]
    fn a_knock_is_no_utterance_and_a_long_one_is_cut() {
        let mut vad: VadSegmenter<[f32; 1]> = VadSegmenter::new(2, 5, 0, 3, 8, 3.0, 0.004);
        for frame in [[0.5], [0.5], [0.0], [0.0], [0.0], [0.0], [0.0]] {
            assert_eq!(vad.feed(frame), None);
        }
        let cut: Vec<usize> = (0..8).filter_map(|_| vad.feed([0.5])).map(|sound| sound.len()).collect();
        assert_eq!(cut, [8]);
    }

    #[test]
    fn exactly_the_shortest_length_is_an_utterance() {
        for (voices, long) in [(4, None), (5, Some(5))] {
            let mut vad: VadSegmenter<[f32; 1]> = VadSegmenter::new(2, 5, 0, 3, 222, 3.0, 0.004);
            for _ in 0..voices {
                assert_eq!(vad.feed([0.5]), None);
            }
            assert_eq!(vad.flush().map(|sound| sound.len()), long);
        }
    }
}
