//! G3, a question with buttons that waits for the boss (`voice_gateway.py`): `ask`, `_to_stage`, `_question_expires`,
//! `end_question`, `on_answer`. The question itself is `phone::Question`. Needs `haru` (G2), which calls into it.

use std::rc::Rc;

use serde_json::{Map, Value, json};
use velody_logic::consent::APPROVAL;
use velody_logic::protocol::msg;
use velody_logic::py::{text, value};
use velody_serve::{Cancel, Stop};

use crate::phone::{Answer, Button, Line, Mode, PhoneRef, Question, Role, Words};
use crate::promise::Promise;
use crate::{haru, line, log, spawn};

/// Puts a question with buttons to him and waits for his answer (#86), `None` when it is over without one: it expires, is
/// stopped, the conversation goes idle, the phone drops or a newer question replaces it.
///
/// The question is shown on the phone and on the stage; Haru stays open on this session and is muted meanwhile, so
/// nothing is asked again by voice. The answer is that of the button he touched, as pressed, or what he said in reply.
/// `by_word`: saying `consent.APPROVAL` is a touch of the first button, and the screens say so.
///
/// # Errors
/// What showing it raises.
pub async fn ask(phone: &PhoneRef, text: &str, buttons: Vec<Button>, ttl_s: f64, by_word: bool) -> Result<Option<Answer>, Stop> {
    let core = {
        let phone = phone.borrow();
        if phone.closed || phone.mode == Mode::Idle {
            return Ok(None);
        }
        Rc::clone(&phone.core)
    };
    let buttons: Vec<Button> = buttons
        .into_iter()
        .filter_map(|button| {
            let answer = text::strip(&button.answer);
            let label = text::strip(if button.label.is_empty() { &button.answer } else { &button.label });
            (!answer.is_empty()).then(|| Button { label: label.to_owned(), answer: answer.to_owned() })
        })
        .collect();
    let question = Rc::new(Question {
        id: core.ids.hex(12)?,
        text: text.to_owned(),
        by_word: by_word && !buttons.is_empty(),
        buttons,
        answered: Promise::default(),
        posted_at: core.clock.mono(),
    });
    // The new question takes the place of the old one before anything is awaited: nothing may end up waiting that nobody
    // holds (an older `end_question` still sending its `done` would otherwise overwrite it).
    let older = phone.borrow_mut().question.replace(Rc::clone(&question));
    let id = question.id.clone();
    drop(crate::phone::spawn(phone, "a question expires", |phone| async move { expire(&phone, &id, ttl_s).await }));
    tracing::info!(
        target: log::GATEWAY,
        "session {} asks something of {} characters with {} buttons",
        phone.borrow().id,
        question.text.chars().count(),
        question.buttons.len()
    );
    let answer = put(phone, &question, older, ttl_s).await;
    if matches!(answer, Err(Stop::Cancelled)) {
        end_question(phone, None, Some(question)).await?; // whoever asked is gone: its own question must not stay up
    }
    answer
}

/// Puts `question` on the screens in the place of `older` and waits.
async fn put(phone: &PhoneRef, question: &Rc<Question>, older: Option<Rc<Question>>, ttl_s: f64) -> Result<Option<Answer>, Stop> {
    if let Some(older) = older {
        end_question(phone, None, Some(older)).await?;
    }
    let (shown, device) = {
        let phone = phone.borrow();
        if phone.question.as_ref().is_none_or(|now| !Rc::ptr_eq(now, question)) {
            // ended while an older one was put down: nothing of it is shown
            return Ok(question.answered.get().cloned().flatten());
        }
        let mut shown = question.text.clone();
        // else the word does not count
        if let Some(first) = question.buttons.first()
            && question.by_word
            && !(phone.music_playing() || phone.has_guests())
        {
            shown = format!("{shown}\n“{APPROVAL}”이라고 말해도 ‘{}’ 버튼이 눌려요.", first.label);
        }
        (shown, phone.device.clone())
    };
    let buttons: Value = question.buttons.iter().map(|button| json!({"label": button.label, "answer": button.answer})).collect();
    let fields = [("id", Value::from(question.id.as_str())), ("text", Value::from(shown.as_str())), ("buttons", buttons.clone())];
    line::send_json(phone, msg("question", fields)).await?;
    to_stage(phone, json!({"type": "question", "device": device, "id": question.id, "text": shown, "buttons": buttons, "ttl_s": ttl_s}));
    let gone = {
        let phone = phone.borrow();
        phone.closed || phone.mode == Mode::Idle // the phone or the conversation went meanwhile
    };
    if gone {
        end_question(phone, None, None).await?;
        return Ok(None);
    }
    haru::hold_haru(phone).await?;
    let never = Cancel::new();
    let answer = spawn::wait(question.answered.wait(&never)).await??;
    Ok(answer.clone())
}

/// A waiting question goes to the stage server too.
fn to_stage(phone: &PhoneRef, message: Value) {
    let core = Rc::clone(&phone.borrow().core);
    if let Some(to_stage) = &core.deps.to_stage {
        to_stage(message);
    }
}

async fn expire(phone: &PhoneRef, id: &str, ttl_s: f64) -> Result<(), Stop> {
    let clock = phone.borrow().core.clock.clone();
    spawn::wait(clock.sleep(ttl_s)).await?;
    {
        let phone = phone.borrow();
        if phone.question.as_ref().is_none_or(|question| question.id != id) {
            return Ok(());
        }
        tracing::info!(target: log::GATEWAY, "session {} question {id} expired", phone.id);
    }
    end_question(phone, None, None).await
}

/// Ends the waiting question with `answer` and clears the screens. `question`: the one to end when it is not, or no
/// longer, the waiting one.
///
/// # Errors
/// What sending raises.
pub async fn end_question(phone: &PhoneRef, answer: Option<Answer>, question: Option<Rc<Question>>) -> Result<(), Stop> {
    let question = {
        let mut phone = phone.borrow_mut();
        match question {
            Some(question) if phone.question.as_ref().is_none_or(|now| !Rc::ptr_eq(now, &question)) => Some(question),
            _ => phone.question.take(),
        }
    };
    let Some(question) = question else { return Ok(()) };
    question.answered.set(answer);
    let fields = [("id", Value::from(question.id.as_str())), ("done", Value::from(true))];
    line::send_json(phone, msg("question", fields)).await?;
    let device = phone.borrow().device.clone();
    to_stage(phone, json!({"type": "question", "device": device, "id": question.id, "done": true}));
    let closed = phone.borrow().closed;
    if closed { Ok(()) } else { haru::release_haru(phone, true).await }
}

/// A button of the waiting question was touched. The answer is bound to that question: one that names a question already
/// ended is dropped, and so is anything that is not one of its buttons.
///
/// # Errors
/// What ending it raises.
pub async fn on_answer(phone: &PhoneRef, data: &Map<String, Value>) -> Result<(), Stop> {
    let answer = value::str_or(data.get("answer"), "");
    let answer = text::strip(&answer);
    let pressed = {
        let mut phone = phone.borrow_mut();
        let named = data.get("id").and_then(Value::as_str);
        let Some(question) = phone.question.clone().filter(|question| named == Some(question.id.as_str())) else {
            tracing::info!(target: log::GATEWAY, "session {} dropped an answer to an ended question", phone.id);
            return Ok(());
        };
        if !question.buttons.iter().any(|button| button.answer == answer) {
            tracing::info!(target: log::GATEWAY, "session {} dropped an answer that is not a button of the question", phone.id);
            return Ok(());
        }
        tracing::info!(target: log::GATEWAY, "session {} question {} answered by touch", phone.id, question.id);
        // the conversation knows what he chose; it is not speech
        phone.transcript.push(Line::new(Role::User, Words::Plain(answer.to_owned())));
        Answer { words: answer.to_owned(), pressed: Some(question.id.clone()) }
    };
    end_question(phone, Some(pressed), None).await
}
