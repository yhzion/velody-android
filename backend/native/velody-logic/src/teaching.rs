//! Her voice in a lesson, from `backend/teaching.py`: where the voice of a clip begins and ends, and what his buttons below the board do.

/// Samples of a clip in one second.
const RATE: f64 = 24_000.0;
const VOICED: f32 = 0.012;

/// When the voice in a clip begins and ends, in seconds.
pub fn onset(audio: &[f32]) -> (f64, f64) {
    let loud = |sample: &f32| sample.abs() > VOICED;
    let seconds = |samples: usize| u32::try_from(samples).map_or(f64::from(u32::MAX), f64::from) / RATE;
    match (audio.iter().position(loud), audio.iter().rposition(loud)) {
        (Some(first), Some(last)) => (seconds(first), seconds(last)),
        _ => (0.0, seconds(audio.len())),
    }
}

/// Where a lesson stands.
pub struct Place {
    /// The step that comes next.
    pub at: i64,
    pub steps: i64,
    pub playing: bool,
    /// He has touched a button while she was speaking.
    pub steered: bool,
}

/// What the phone has to do after a button.
#[derive(Default)]
pub struct Then {
    /// The clip that sounds is cut off, and a question of hers ends.
    pub cut: bool,
    /// Once she has stopped, the lesson goes on from this step when he wants it to.
    pub stopped_at: Option<i64>,
    /// The lesson is given again.
    pub begin: bool,
}

impl Place {
    fn go(&mut self, to: i64) -> Then {
        let here = std::mem::replace(&mut self.at, to);
        self.steered = true;
        let stopped_at = (to == self.steps && here < to).then(|| here.saturating_sub(1).max(0));
        Then { cut: true, stopped_at, begin: false }
    }

    /// He has touched one of the buttons below the board.
    pub fn steer(&mut self, button: &str) -> Then {
        if button == "pause" && self.playing {
            return self.go(self.steps);
        }
        let mut then = match button {
            "back" => self.go(self.at.saturating_sub(if self.playing { 2 } else { 1 }).max(0)),
            "next" => self.go(self.at),
            _ => Then::default(),
        };
        then.begin = !self.playing;
        then
    }
}
