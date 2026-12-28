//! G3, a question with buttons that waits for the boss (`voice_gateway.py`): `ask`, `_to_stage`, `_question_expires`,
//! `end_question`, `on_answer`. The question itself is `phone::Question`. Needs `haru` (G2), which calls into it.

use std::rc::Rc;

use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::phone::{Answer, Button, PhoneRef, Question};

/// Puts a question with buttons to him and waits for his answer, `None` when it is over without one.
///
/// # Errors
/// What showing it raises.
pub async fn ask(_phone: &PhoneRef, _text: &str, _buttons: Vec<Button>, _ttl_s: f64, _by_word: bool) -> Result<Option<Answer>, Stop> {
    not_yet("G3", "ask")
}

/// Ends the waiting question with `answer` and clears the screens. `question`: the one to end when it is not, or no
/// longer, the waiting one.
///
/// # Errors
/// What sending raises.
pub async fn end_question(_phone: &PhoneRef, _answer: Option<Answer>, _question: Option<Rc<Question>>) -> Result<(), Stop> {
    not_yet("G3", "end_question")
}

/// A button of the waiting question was touched.
///
/// # Errors
/// What ending it raises.
pub async fn on_answer(_phone: &PhoneRef, _data: &Map<String, Value>) -> Result<(), Stop> {
    not_yet("G3", "on_answer")
}
