//! G2, the modes of a phone, and of the Haru conversation what runs while no Haru is set (`voice_gateway.py`):
//! `goes_silent`, `may_speak`, `lyrics_now`, `set_state`, `set_mode`, `mute`, `fall_silent`, `open_haru`, `close_haru`,
//! `hold_haru`, `rest`, `release_haru`, `addressed`, `distill`, `withhold_haru`, `flush_assistant_turn`,
//! `end_late_answer`, `steer`, `unsteer`. The state queries of the Python are in `phone`.
//!
//! Without `VELODY_HARU_WS` nothing opens a conversation: the mind answers and her words are synthesized. With it,
//! [`open_haru`] ends the process where the Python opens a session. What only a session reaches is not here:
//! `pump`, `play_waiting`, `heard_from_haru`, `next_answer`, `haru_speaks`, `play_haru`, `resume_session`,
//! `drain_frames`, `transcript_text`, `boss_context`, `steered`, and `build_card`'s call.

use std::rc::Rc;

use serde_json::{Value, json};
use tokio::sync::oneshot;
use velody_logic::phrases::Patterns;
use velody_logic::protocol::msg;
use velody_logic::py::{text, value};
use velody_logic::side_talk as rules;
use velody_logic::sys;
use velody_logic::voice_gateway::turns::TurnClock;
use velody_serve::{Stop, Turnstile, not_yet};

use crate::passed::Opening;
use crate::phone::{Line, Mode, Phone, PhoneRef, Role, State as PhoneState, Words};
use crate::{hearing, line, log, question, side_talk, spawn, speak, support};

/// While music plays, small talk is answered this long after he calls her by name.
const CALL_WINDOW_S: f64 = 15.0;
const GREETINGS: [&str; 2] = ["네, 말씀하세요.", "네, 듣고 있어요."];
/// So many turns of his are distilled at once (`Memory.distill`'s default).
const DISTILLED_TURNS: i64 = 60;

/// Of `Phone`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct State {
    /// An action asked to hold the conversation (#87).
    pub holding: bool,
    /// Whether the conversation was open when she fell silent for conversation support.
    pub open_before: bool,
    /// `haru_lock`: whoever opens the conversation holds it while the phone is told, and whoever closes it waits.
    pub lock: Turnstile,
}

/// Conversation support begins: she breaks off, and the microphone opens for her to listen.
///
/// # Errors
/// What breaking off raises.
pub async fn goes_silent(phone: &PhoneRef) -> Result<(), Stop> {
    let speech = {
        let mut phone = phone.borrow_mut();
        phone.modes.open_before = phone.mode == Mode::Continuous;
        phone.speech.clone()
    };
    if let Some(speech) = speech {
        speech.stop("support");
    }
    fall_silent(phone);
    flush_assistant_turn(phone);
    {
        let mut phone = phone.borrow_mut();
        phone.sentence = None;
        phone.vad = Default::default();
    }
    question::end_question(phone, None, None).await?;
    close_haru(phone).await?;
    {
        let mut phone = phone.borrow_mut();
        phone.mode = Mode::Continuous;
        restart_turn(&mut phone, None);
    }
    line::send_json(phone, msg("mode", [("mode", json!("continuous")), ("reason", json!("support"))])).await?;
    set_state(phone, PhoneState::Listening).await
}

/// Conversation support is over. The microphone goes back to what it was: whoever still talks in that room is not to be
/// answered aloud.
///
/// # Errors
/// What changing the mode raises.
pub async fn may_speak(phone: &PhoneRef) -> Result<(), Stop> {
    let (mode, open_before) = {
        let mut phone = phone.borrow_mut();
        phone.vad = Default::default();
        (phone.mode, phone.modes.open_before)
    };
    match mode {
        Mode::Idle => Ok(()),
        _ if open_before => open_haru(phone, Opening::default()).await,
        Mode::Tap | Mode::Continuous => set_mode(phone, Mode::Idle, "support", None).await,
    }
}

/// The words of the song that plays on the phone, "" when none plays or nobody knows them.
#[must_use]
pub fn lyrics_now(phone: &PhoneRef) -> String {
    let phone = phone.borrow();
    if !phone.sounds.music {
        return String::new();
    }
    let context = phone.context.borrow();
    let Some(playlist) = &context.playlist else { return String::new() };
    let playing = context.now_playing.as_deref();
    let (mut words, mut first) = (String::new(), true);
    for track in &playlist.borrow().tracks {
        let track = track.borrow();
        if track.get("id").and_then(Value::as_str) != playing {
            continue;
        }
        let lines = track.get("lyrics").and_then(Value::as_array).into_iter().flatten();
        for line in lines.filter_map(|line| line.get("text").and_then(Value::as_str)) {
            if !std::mem::take(&mut first) {
                words.push(' ');
            }
            words.push_str(line);
        }
    }
    words
}

/// # Errors
/// What telling the phone raises.
pub async fn set_state(phone: &PhoneRef, state: PhoneState) -> Result<(), Stop> {
    {
        let mut phone = phone.borrow_mut();
        if phone.state == state {
            return Ok(());
        }
        phone.state = state;
    }
    line::send_json(phone, msg("state", [("state", json!(state.as_str()))])).await?;
    Ok(())
}

/// An exchange that begins now; `held`: he holds the screen.
fn restart_turn(phone: &mut Phone, held: Option<bool>) {
    let mut turn = TurnClock::new(phone.core.clock.mono());
    turn.held = held;
    phone.turn = turn;
}

/// `report`: what Haru is to say first.
///
/// # Errors
/// What changing the mode raises.
pub async fn set_mode(phone: &PhoneRef, mode: Mode, reason: &str, report: Option<String>) -> Result<(), Stop> {
    let silent = phone.borrow().silent();
    if reason == "mute" && !silent {
        mute(phone).await?;
        return Ok(());
    }
    // nothing of hers is under way that he would hear: the microphone closes at once, and the record rests
    let mode = if reason == "mute" {
        Mode::Idle
    } else if mode == Mode::Tap && silent && reason != "orb_hold" {
        Mode::Continuous // whoever opens the microphone now opens it for the record
    } else {
        mode
    };
    let held = (reason == "orb_hold").then_some(true);
    let (previous, muted, speech) = {
        let mut phone = phone.borrow_mut();
        let previous = phone.mode;
        let muted = phone.turn.held == Some(false);
        phone.mode = mode;
        phone.turn.held = held;
        (previous, muted, phone.speech.clone())
    };
    if let Some(speech) = speech
        && (mode == Mode::Idle || reason.starts_with("orb") && reason != "orb_unmute")
    {
        speech.stop(reason);
    }
    side_talk::begins(phone, reason);
    if held.is_some() && previous != Mode::Idle && phone.borrow().only_listens() {
        fall_silent(phone);
    }
    if mode == Mode::Idle {
        phone.borrow_mut().vad = Default::default();
        hearing::sentence_ends(phone, false).await?;
        question::end_question(phone, None, None).await?;
        close_haru(phone).await?;
        set_state(phone, PhoneState::Idle).await?;
    } else if previous == Mode::Idle || {
        let phone = phone.borrow();
        // her speech goes on, and the conversation opens after it
        !phone.haru_open && !(phone.speech.is_some() && reason == "orb_unmute")
    } {
        let busy = {
            let mut phone = phone.borrow_mut();
            restart_turn(&mut phone, held);
            phone.busy_actions > 0
        };
        if busy {
            hold_haru(phone).await?; // an answer is on its way; the conversation opens after it
        } else {
            open_haru(phone, Opening { report, greeting: reason == "wake", farewell: false }).await?;
        }
    }
    if mode == Mode::Tap && previous != Mode::Tap && !(muted && previous == Mode::Continuous) {
        restart_turn(&mut phone.borrow_mut(), held);
    }
    line::send_json(phone, msg("mode", [("mode", json!(mode.as_str())), ("reason", json!(reason))])).await?;
    let supported = {
        let phone = phone.borrow();
        tracing::info!(target: log::GATEWAY, "session {} mode {} -> {} ({reason})", phone.id, previous.as_str(), mode.as_str());
        phone.support.is_some()
    };
    if supported {
        if mode == Mode::Idle {
            support::flush(phone, false);
        }
        support::tell_stage(phone);
    }
    Ok(())
}

/// He has muted an open conversation. What is under way goes on to its end without his voice, and then `ticker` ends it.
/// The mode stays what it was here, whatever the phone calls it: his last words are judged and answered as in the
/// conversation he said them in.
async fn mute(phone: &PhoneRef) -> Result<(), Stop> {
    {
        let mut phone = phone.borrow_mut();
        // it has just ended by itself
        if phone.mode == Mode::Idle {
            phone.mode = Mode::Continuous;
            restart_turn(&mut phone, None);
        }
        phone.turn.held = Some(false);
    }
    line::send_json(phone, msg("mode", [("mode", json!("tap")), ("reason", json!("mute"))])).await?;
    let phone = phone.borrow();
    tracing::info!(target: log::GATEWAY, "session {} muted in mode {}", phone.id, phone.mode.as_str());
    Ok(())
}

/// She stops at once: while she sounds, a phone without the playback reference sends nothing of him. What waits of
/// Haru's voice is a session's and there is none.
pub fn fall_silent(phone: &PhoneRef) {
    let mut phone = phone.borrow_mut();
    phone.stop_clip();
    phone.invited_at = f64::NEG_INFINITY;
}

/// Haru is told a fact while it talks. The Python reads such facts into the card of a session alone, so without one
/// nobody would read what is kept here.
pub fn steer(_phone: &PhoneRef, _text: &str) {}

/// The facts about something that did not happen are taken back (`unsteer`); as for [`steer`], nothing keeps them.
pub fn unsteer(_phone: &PhoneRef, _needle: &str) {}

/// The conversation opens for what `opening` asks. Without Haru that is: she listens, what she must report is shown,
/// a goodbye ends the exchange and a greeting is spoken.
///
/// # Errors
/// What opening the conversation raises.
pub async fn open_haru(phone: &PhoneRef, opening: Opening) -> Result<(), Stop> {
    let report = opening.report.filter(|report| !report.is_empty());
    // what she must say is heard whatever an action or a question asked for
    let answers = report.is_some() || opening.farewell;
    let muted = {
        let phone = phone.borrow();
        // what one of them says is answered by the mind, which knows what stays between her and the boss
        phone.silent() || phone.has_guests() && !(answers || opening.greeting)
    };
    if muted {
        phone.borrow_mut().held = true;
        return set_state(phone, PhoneState::Listening).await;
    }
    let lock = phone.borrow().modes.lock.clone();
    let _lock = spawn::wait(lock.enter()).await?;
    {
        let mut phone = phone.borrow_mut();
        if phone.closed {
            return Ok(()); // the phone has gone: nobody would ever close this conversation
        }
        if phone.core.config.haru && !phone.music_playing() {
            not_yet("Haru", "open_haru: a session");
        }
        phone.held = phone.music_playing() || (phone.modes.holding || phone.question_waits()) && !answers;
    }
    if let Some(report) = report {
        // Speech synthesis failed: show the words rather than open the conversation.
        line::send_json(phone, msg("assistant_text", [("delta", json!(format!("{report} ")))])).await?;
        phone.borrow_mut().transcript.push(Line::new(Role::Assistant, Words::Plain(report)));
    }
    let (ends, greeting, tasks) = {
        let mut phone = phone.borrow_mut();
        // the goodbye could not be spoken: end the conversation now
        let ends = opening.farewell || phone.close_after_speech;
        if ends {
            phone.close_after_speech = false;
        }
        let greets = !ends && opening.greeting && phone.wake_request.is_empty() && phone.core.deps.synthesize.is_some();
        let greeting = greets.then(|| Patterns::another(&GREETINGS, &phone.said)).flatten();
        (ends, greeting, Rc::clone(&phone.tasks))
    };
    if ends {
        let phone = Rc::clone(phone);
        tasks.spawn("set mode", |_| async move { set_mode(&phone, Mode::Idle, "stop_phrase", None).await });
    } else if let Some(greeting) = greeting {
        let phone = Rc::clone(phone);
        tasks.spawn("greeting", move |_| async move { speak::speak(&phone, greeting, false, true).await.map(drop) });
    }
    set_state(phone, PhoneState::Listening).await
}

/// Without a session there is nothing to close: whoever opens one is waited for.
///
/// # Errors
/// When the wait cannot go on.
pub async fn close_haru(phone: &PhoneRef) -> Result<(), Stop> {
    let lock = phone.borrow().modes.lock.clone();
    let _lock = spawn::wait(lock.enter()).await?;
    Ok(())
}

/// Stops the conversation while an action checks facts, so it cannot guess them.
///
/// # Errors
/// What muting raises.
pub async fn hold_haru(phone: &PhoneRef) -> Result<(), Stop> {
    {
        let mut phone = phone.borrow_mut();
        phone.held = true;
        phone.modes.holding = true;
    }
    flush_assistant_turn(phone);
    rest(phone).await
}

/// What she is doing while neither she nor Haru speaks.
///
/// # Errors
/// What telling the phone raises.
pub async fn rest(phone: &PhoneRef) -> Result<(), Stop> {
    let state = {
        let phone = phone.borrow();
        if phone.mode == Mode::Idle {
            return Ok(());
        }
        if phone.busy_actions > 0 || phone.early_held { PhoneState::Thinking } else { PhoneState::Listening }
    };
    set_state(phone, state).await
}

/// The conversation goes on once nothing is being worked on any more. While she speaks, whoever lets her speak does
/// this afterwards, or Haru would talk into her words. `action_done`: false after a word of acknowledgement, while the
/// action that asked for the hold may still be registered.
///
/// # Errors
/// What opening it raises.
pub async fn release_haru(phone: &PhoneRef, action_done: bool) -> Result<(), Stop> {
    let waits = {
        let mut phone = phone.borrow_mut();
        if !action_done && !phone.context.borrow().working.is_empty() || phone.busy_actions > 0 {
            return Ok(()); // an action is still running: it releases the hold when it is done
        }
        phone.modes.holding = false;
        if !phone.held || phone.mode == Mode::Idle || phone.speak_lock.locked() {
            return Ok(());
        }
        phone.question_waits()
    };
    if waits {
        rest(phone).await // the phone must not stay on "thinking" while the question waits for his answer
    } else {
        open_haru(phone, Opening::default()).await
    }
}

/// Whether he is talking to Velody: pushed to talk, or called her by name lately.
#[must_use]
pub fn addressed(phone: &PhoneRef) -> bool {
    let phone = phone.borrow();
    // and not what he said before he muted and held the screen
    if phone.mode == Mode::Tap
        && (phone.side.one_request(rules::Mode::Tap) || spawn::current().is_none_or(|handed| phone.side.held(handed.rule.borrow().began)))
    {
        return true;
    }
    phone.core.clock.mono() - phone.called_at < CALL_WINDOW_S
}

/// What he has said since the last time is turned into what she remembers of him. Runs beside the lines: it goes on
/// when the phone hangs up, and nothing cancels it.
///
/// # Errors
/// Never: what goes wrong is logged.
pub async fn distill(phone: &PhoneRef) -> Result<(), Stop> {
    let (core, id) = {
        let phone = phone.borrow();
        (Rc::clone(&phone.core), phone.id.clone())
    };
    // nothing of his is kept without a memory, so there is nothing to distil
    let Some(memory) = core.deps.memory.clone() else { return Ok(()) };
    // The store is read and written off the loop; the model is asked here, where the roles are.
    let (question, asked) = oneshot::channel::<Vec<Value>>();
    let (answer, answered) = oneshot::channel::<Result<Value, String>>();
    let clock = core.clock.clone();
    let distilled = sys::blocking(move || {
        let mut once = Some((question, answered));
        let mut ask = |messages: &[Value]| {
            let lost = || "the model was not asked".to_owned();
            let (question, answered) = once.take().ok_or_else(lost)?;
            question.send(messages.to_vec()).map_err(|_gone| lost())?;
            answered.blocking_recv().map_err(|_gone| lost())?
        };
        memory.distill(DISTILLED_TURNS, move || clock.wall(), Some(&mut ask))
    });
    // an error: there was nothing to ask about
    if let Ok(messages) = asked.await {
        let said = Box::pin(core.roles.call("quick", &messages, 900, true)).await;
        // whoever does not listen any more has ended with a fault that is told below
        drop(answer.send(said.map(|said| Value::String(said.text)).map_err(|why| why.message)));
    }
    let failed = match distilled.await {
        Ok(Ok(outcome)) => {
            let outcome = serde_json::to_value(&outcome)?;
            tracing::info!(target: log::GATEWAY, "session {id} distilled memory: {}", value::repr(&outcome));
            return Ok(());
        }
        Ok(Err(why)) => why.to_string(),
        Err(why) => why.to_string(),
    };
    tracing::warn!(target: log::GATEWAY, "distill failed: {failed}");
    Ok(())
}

/// What she is saying may be no answer to him after all: she is not invited to speak by what he said before. What
/// waits of Haru's voice is a session's and there is none.
pub fn withhold_haru(phone: &PhoneRef) {
    phone.borrow_mut().invited_at = f64::NEG_INFINITY;
}

/// What Haru has said goes into the transcript. Only a session writes [`Phone::assistant_text`].
pub fn flush_assistant_turn(phone: &PhoneRef) {
    let mut phone = phone.borrow_mut();
    let said = std::mem::take(&mut phone.assistant_text);
    if !phone.said_aside && !text::strip(&said).is_empty() {
        not_yet("Haru", "flush_assistant_turn: what Haru said");
    }
}

/// He has spoken into an answer of Haru's that is late already: the rest of it is stale. Only a session has such an
/// answer (`_paused_at`), so there is nothing to do.
pub fn end_late_answer(_phone: &PhoneRef) {}
