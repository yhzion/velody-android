//! G22, speaking to people (`speech.py`). Needs `speak` (G3), O1, O8 and O3, and is called by G2, G3, G4 and G9.
//! What the guests themselves know is here already: others ask it.

use std::rc::Rc;

use crate::phone::Line;

/// So long after her last word to them somebody there may talk to her,
pub const GUESTS_S: f64 = 180.0;
/// and no longer than this after she began.
pub const GUESTS_MOST_S: f64 = 900.0;

/// One speech, from his words to its end. Its fields and course come with G22.
#[derive(Debug)]
pub struct Speech {}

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
