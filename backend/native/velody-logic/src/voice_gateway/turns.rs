//! When an exchange that is not a continuous conversation is over.

/// `protocol.TAP_IDLE_SECONDS`
pub const TAP_IDLE_SECONDS: f64 = 2.5;
const TAP_NO_SPEECH_SECONDS: f64 = 10.0;
/// An exchange he opened by holding the screen is over so soon when he lets go without a word.
const LET_GO_S: f64 = 1.0;

#[derive(Clone, Debug, PartialEq)]
pub struct TurnClock {
    pub started: f64,
    pub last_user_voice: f64,
    pub last_assistant_voice: f64,
    pub user_spoke: bool,
    pub assistant_spoke: bool,
    pub busy: bool,
    /// He holds the screen to talk, or has let go of it or muted: nobody is heard any more. `None`: the phone hears him
    /// without that.
    pub held: Option<bool>,
    pub let_go_at: f64,
    /// When words of his to her were last recognised; looked at only when nobody is heard any more.
    pub last_words: f64,
}

impl TurnClock {
    pub fn new(started: f64) -> TurnClock {
        TurnClock {
            started,
            last_user_voice: 0.0,
            last_assistant_voice: 0.0,
            user_spoke: false,
            assistant_spoke: false,
            busy: false,
            held: None,
            let_go_at: f64::NEG_INFINITY,
            last_words: f64::NEG_INFINITY,
        }
    }

    pub fn user_voice(&mut self, now: f64) {
        self.user_spoke = true;
        self.last_user_voice = now;
    }

    pub fn assistant_voice(&mut self, now: f64) {
        self.assistant_spoke = true;
        self.last_assistant_voice = now;
    }

    pub fn finished(&self, now: f64, idle_seconds: f64) -> bool {
        match self.held {
            _ if self.busy => false,
            Some(true) => false,
            // only what he has said counts, and no sound beside it
            Some(false) if self.last_words > self.started.max(self.last_assistant_voice) => now - self.last_words > TAP_NO_SPEECH_SECONDS,
            Some(false) => now - self.let_go_at > LET_GO_S && !(self.assistant_spoke && now - self.last_assistant_voice <= idle_seconds),
            None if !self.user_spoke && !self.assistant_spoke => now - self.started > TAP_NO_SPEECH_SECONDS,
            None if !self.assistant_spoke => now - self.last_user_voice > TAP_NO_SPEECH_SECONDS,
            None => now - self.last_user_voice.max(self.last_assistant_voice) > idle_seconds,
        }
    }
}
