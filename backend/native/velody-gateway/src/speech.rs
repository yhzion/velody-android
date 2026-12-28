//! G22, speaking to people (`speech.py`). Needs `speak` (G3), O1, O8 and O3, and is called by G2, G3, G4 and G9.
//! What the guests themselves know is here already: others ask it.

use std::rc::Rc;

use serde_json::Value;
use velody_serve::{Cancel, Stop, not_yet};

use crate::actions::ActionsRef;
use crate::gateway::Core;
use crate::phone::{Line, PhoneRef};

/// So long after her last word to them somebody there may talk to her,
pub const GUESTS_S: f64 = 180.0;
/// and no longer than this after she began.
pub const GUESTS_MOST_S: f64 = 900.0;

/// One speech, from his words to its end. Its other fields and course come with G22.
#[derive(Debug)]
pub struct Speech {
    /// Set when she has begun to speak.
    pub began: Cancel,
}

#[derive(Debug, Default)]
pub struct Audience {
    /// Who is there.
    pub to: String,
    pub occasion: String,
    /// What she is to say or do.
    pub wish: String,
    /// What may be looked up.
    pub names: Vec<String>,
    /// His own.
    pub words: String,
}

/// The people she has spoken to, as long as one of them may talk to her.
#[derive(Debug)]
pub struct Guests {
    pub audience: Audience,
    pub began: f64,
    pub until: f64,
    /// The speech, as it stands in the conversation.
    pub line: Option<Rc<Line>>,
}

impl Guests {
    /// `now`: `time.monotonic()`.
    #[must_use]
    pub fn here(&self, now: f64) -> bool {
        now < self.until
    }

    /// Somebody has just talked with her.
    pub fn stay(&mut self, now: f64) {
        self.until = (now + GUESTS_S).min(self.began + GUESTS_MOST_S);
    }

    /// What these people have heard: the speech and all after it, and nothing the boss has said to her before.
    #[must_use]
    pub fn heard<'a>(&self, transcript: &'a [Rc<Line>]) -> &'a [Rc<Line>] {
        let at = transcript.iter().position(|line| self.line.as_ref().is_some_and(|speech| Rc::ptr_eq(line, speech)));
        at.and_then(|at| transcript.get(at..)).unwrap_or_default()
    }
}

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct Context {
    /// The jokes told to this device's company, not to be told again.
    pub jokes: Vec<String>,
}

/// Has her first words to people ready before they are asked for (`speech.voice`).
///
/// # Errors
/// When the voice does not answer.
pub async fn voice(_core: &Rc<Core>) -> Result<(), Stop> {
    not_yet("G22", "voice")
}

impl Audience {
    /// Who is there, as the mind wrote it, for his words `words` after `before`.
    #[must_use]
    pub fn of(_raw: &Value, _words: &str, _before: &str) -> Self {
        not_yet("G22", "Audience.of")
    }
}

impl Speech {
    #[must_use]
    pub fn new(_actions: &ActionsRef, _phone: &PhoneRef, _words: &str) -> Rc<Self> {
        not_yet("G22", "Speech.__init__")
    }

    /// More is known of who is there.
    pub fn to(&self, _audience: Audience) {
        not_yet("G22", "to")
    }

    /// Returns when she can begin.
    ///
    /// # Errors
    /// When he goes on with his sentence.
    pub async fn ready(&self) -> Result<(), Stop> {
        not_yet("G22", "ready")
    }

    /// It is not wanted after all (`Speech.drop`).
    ///
    /// # Errors
    /// What closing it raises.
    pub async fn abandon(&self) -> Result<(), Stop> {
        not_yet("G22", "drop")
    }

    /// # Errors
    /// What speaking raises.
    pub async fn run(&self) -> Result<(), Stop> {
        not_yet("G22", "run")
    }

    /// The speech itself, while it has her voice.
    ///
    /// # Errors
    /// What speaking raises.
    pub async fn perform(&self, _phone: &PhoneRef) -> Result<(), Stop> {
        not_yet("G22", "perform")
    }

    pub fn stop(&self, _why: &str) {
        not_yet("G22", "stop")
    }

    /// Words heard while she speaks; whether they are his to her. `whole`: they are all of it.
    pub fn hears(&self, _text: &str, _whole: bool) -> bool {
        not_yet("G22", "hears")
    }
}
