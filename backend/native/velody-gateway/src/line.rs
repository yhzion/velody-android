//! The phone's line (`voice_gateway.py`: `PhoneSession.run`, `on_control`, `send_json`, `send_audio`). The workers that
//! `run` keeps alive (`guarded`) are `hearing::workers`.

use std::rc::Rc;

use serde::Deserializer as _;
use serde_json::{Map, Value, json};
use velody_logic::py::{text, value};
use velody_serve::socket::{Bytes, Data, Incoming, Sender};
use velody_serve::{Cancel, Stop};

use crate::phone::{Mode, PhoneRef};
use crate::spawn::{self, Tasks};
use crate::{android_tasks, hearing, log, modes, question, speak, support};
use velody_logic::protocol::{CONNECTING, FEATURES, msg, server_version};

const ANDROID_TOOLS: &str = "android_tools";

/// Of `Phone`, what only this file reads and writes.
#[derive(Debug)]
pub struct State {
    /// `ws`, with `_send_lock`: frames leave in the order of the calls.
    pub socket: Sender,
    /// The phone said what a conversation would have, in `hello`; a report of its real state replaces it.
    pub aecho_declared: bool,
}

/// `send_json`: false when the line was dead already: what must not be lost has to be sent again (`Actions.hand`).
///
/// # Errors
/// When the task is cancelled while the line takes nothing.
pub async fn send_json(phone: &PhoneRef, payload: String) -> Result<bool, Stop> {
    let socket = {
        let phone = phone.borrow();
        if phone.silent()
            && let Ok(order) = serde_json::from_str::<Value>(&payload)
            && order.get("type").is_some_and(|kind| kind == "music")
            && let action = order.get("action").and_then(Value::as_str).unwrap_or_default()
            && (action == "play" || action != "stop" && !phone.music_playing())
        {
            tracing::info!(target: log::GATEWAY, "session {} keeps quiet: no music in conversation support", phone.id);
            return Ok(true);
        }
        phone.line.socket.clone()
    };
    Ok(spawn::wait(socket.send(Data::from(payload))).await?.is_ok())
}

/// `send_audio`: the one way by which a sound of hers reaches the phone. In conversation support none does, whoever
/// asks for it.
///
/// # Errors
/// When the task is cancelled while the line takes nothing.
pub async fn send_audio(phone: &PhoneRef, pcm16: Bytes) -> Result<(), Stop> {
    let socket = {
        let phone = phone.borrow();
        if phone.silent() {
            return Ok(());
        }
        phone.line.socket.clone()
    };
    // a dead line is found where the line is read
    spawn::wait(socket.send(Data::Binary(pcm16))).await?.unwrap_or_default();
    Ok(())
}

/// `run`: from the greeting to the end of the line.
///
/// # Errors
///
/// What ended it otherwise than the line: the connection is then closed as one that failed.
pub async fn run(phone: &PhoneRef, mut incoming: Incoming) -> Result<(), Stop> {
    let outcome = converse(phone, &mut incoming).await;
    let ended = hang_up(phone).await;
    ended.and(outcome)
}

/// What the Python does when the line is over, each where there is something to end.
async fn hang_up(phone: &PhoneRef) -> Result<(), Stop> {
    {
        let mut phone = phone.borrow_mut();
        phone.closed = true;
        android_tasks::disconnect(&mut phone);
        phone.last_active = phone.core.clock.mono();
    }
    hearing::sentence_ends(phone, true).await?;
    question::end_question(phone, None, None).await?; // nobody is left to answer
    // what runs for the line ends with it; what is spawned after that runs, as the Python's does
    let ends = std::mem::replace(&mut phone.borrow_mut().tasks, Rc::new(Tasks::new(&Cancel::new())));
    ends.cancel();
    modes::await_opening(phone).await?;
    let supported = phone.borrow().support.is_some();
    if supported {
        support::close(phone);
    }
    Ok(())
}

pub(crate) async fn welcome(phone: &PhoneRef) -> Result<(), Stop> {
    let welcome = {
        let phone = phone.borrow();
        let fields = [
            ("session", json!(phone.id)),
            ("server_version", json!(server_version())),
            ("features", json!(FEATURES)),
            (ANDROID_TOOLS, Value::Bool(true)),
        ];
        let speech = phone.core.deps.synthesize_private.is_some().then(|| (velody_logic::protocol::ANDROID_TASK_SPEECH, Value::Bool(true)));
        msg("welcome", fields.into_iter().chain(speech))
    };
    send_json(phone, welcome).await?;
    Ok(())
}

async fn converse(phone: &PhoneRef, incoming: &mut Incoming) -> Result<(), Stop> {
    welcome(phone).await?;
    let mode = msg("mode", [("mode", json!(phone.borrow().mode.as_str())), ("reason", json!("connect"))]);
    send_json(phone, mode).await?;
    hearing::workers(phone);
    loop {
        match incoming.recv().await {
            Some(Data::Binary(sound)) => {
                // `np.frombuffer` refuses half a sample, after the sound has counted as heard
                if sound.len() % 2 != 0 {
                    let mut phone = phone.borrow_mut();
                    let now = phone.core.clock.mono();
                    (phone.last_active, phone.last_uplink) = (now, now);
                    return Err(Stop::Failed("buffer size must be a multiple of element size".into()));
                }
                hearing::on_audio(phone, sound).await?;
            }
            Some(Data::Text(message)) => on_control(phone, &message).await?,
            None => {
                let phone = phone.borrow();
                // Which side closed first, with which code: the first thing to look at when a phone "drops" (a close
                // sent by us means the conversation crashed it).
                let ended = phone.line.socket.ended();
                tracing::info!(target: log::GATEWAY, "session {} phone link closed: received={} sent={}",
                    phone.id, said_close(ended.received.as_ref()), said_close(ended.sent.as_ref()));
                return Ok(());
            }
        }
    }
}

/// A frame has only one meaning. Do not let duplicate keys turn a task report into a connector command,
/// or a negative capability into a positive one, before dispatch even sees it.
struct Control;

impl<'de> serde::de::Visitor<'de> for Control {
    type Value = Map<String, Value>;

    fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("a phone control object")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut input: A) -> Result<Self::Value, A::Error> {
        let mut fields = Map::new();
        while let Some((name, value)) = input.next_entry::<String, Value>()? {
            if fields.insert(name, value).is_some() {
                return Err(serde::de::Error::custom("duplicate control field"));
            }
        }
        Ok(fields)
    }
}

pub(crate) async fn on_control(phone: &PhoneRef, message: &str) -> Result<(), Stop> {
    let mut decoder = serde_json::Deserializer::from_str(message);
    let Ok(data) = decoder.deserialize_map(Control) else { return Ok(()) };
    if decoder.end().is_err() {
        return Ok(());
    }
    let kind = data.get("type").and_then(Value::as_str).unwrap_or_default();
    {
        let mut phone = phone.borrow_mut();
        phone.last_active = phone.core.clock.mono();
    }
    match kind {
        "hello" => return hello(phone, data).await,
        "phone_request" => {
            let mut fields = data;
            fields.remove("type");
            return android_tasks::requested_tool(phone, Value::Object(fields)).await;
        }
        "phone_ready" | "phone_approval" | "phone_completion" => android_tasks::tool_frame(phone, Value::Object(data)),
        "android_task_state" => return android_tasks::reported(phone, Value::Object(data)).await,
        "android_lookup_done" => android_tasks::completed(phone, Value::Object(data)),
        "android_task_answer" => return android_tasks::answer(phone, Value::Object(data)).await,
        "set_mode" => return set_mode(phone, data).await,
        "release" => return release(phone).await,
        "location" => {
            let location = if data.get("off").is_some_and(value::truthy) {
                None
            } else {
                let fix = ["lat", "lon", "accuracy"].map(|name| (name.to_owned(), data.get(name).cloned().unwrap_or(Value::Null)));
                Some(Map::from_iter(fix))
            };
            let known = {
                let mut phone = phone.borrow_mut();
                phone.location = location;
                !phone.device.is_empty()
            };
            if known {
                return tell_actions(phone, data).await;
            }
        }
        "ping" => {
            let pong = msg("pong", [("t", data.get("t").cloned().unwrap_or(Value::Null))]);
            send_json(phone, pong).await?;
        }
        "answer" => return question::on_answer(phone, &data).await,
        "aecho" => aecho(phone, &data),
        "say" => {
            let said = value::str_or(data.get("text"), "");
            let said = text::strip(&said);
            if !said.is_empty() {
                return hearing::unheard(phone, said, true).await;
            }
        }
        "video" => return speak::video_reported(phone, data.get("playing").is_some_and(value::truthy)).await,
        "playback" => {
            {
                let mut phone = phone.borrow_mut();
                let at = phone.core.clock.mono();
                phone.side.plays(at, &data).map_err(|why| Stop::Failed(why.into()))?;
            }
            speak::music_reported(phone, data.get("playing").is_some_and(value::truthy)).await?;
            return tell_actions(phone, data).await;
        }
        "music" | "models" | "set_model" | "navigation" => return tell_actions(phone, data).await,
        _ if CONNECTING.contains(&kind) => return tell_actions(phone, data).await,
        _ => {}
    }
    Ok(())
}

/// The mode a phone names, `None` for a word that is none.
fn mode_of(word: &str) -> Option<Mode> {
    [Mode::Idle, Mode::Tap, Mode::Continuous].into_iter().find(|mode| mode.as_str() == word)
}

async fn hello(phone: &PhoneRef, data: Map<String, Value>) -> Result<(), Stop> {
    let device = data.get("device").and_then(Value::as_str).unwrap_or_default();
    let enabled = |flag: &str| data.get(flag).and_then(Value::as_bool) == Some(true);
    let capability = match (enabled("android_tasks"), enabled("android_lookups")) {
        (false, _) => android_tasks::Capability::None,
        (true, false) => android_tasks::Capability::Tasks,
        (true, true) => android_tasks::Capability::Lookups,
    };
    let tools = enabled(ANDROID_TOOLS);
    android_tasks::hello(phone, device, capability, tools);
    let support = {
        let mut phone = phone.borrow_mut();
        phone.device = value::str_or(data.get("device"), "");
        phone.wake = data.get("wake").is_none_or(value::truthy);
        let aecho = data.get("aecho").is_some_and(value::truthy);
        phone.aecho = aecho;
        phone.line.aecho_declared = aecho; // what the phone says a conversation would have
        if let Some(Value::Object(location)) = data.get("location") {
            phone.location = Some(location.clone());
        }
        match &phone.core.deps.support {
            Some(make) if phone.support.is_none() => Some(Rc::clone(make)),
            _ => None,
        }
    };
    if let Some(make) = support {
        let support = make(phone)?; // before anything that waited for this phone is told
        phone.borrow_mut().support = Some(support);
    }
    let mode = mode_of(&value::str_or(data.get("mode"), "idle"));
    tell_actions(phone, data).await?;
    match mode {
        Some(mode @ (Mode::Tap | Mode::Continuous)) if mode != phone.borrow().mode => modes::set_mode(phone, mode, "hello").await?,
        _ => {}
    }
    hearing::after_hello(phone)
}

async fn set_mode(phone: &PhoneRef, data: Map<String, Value>) -> Result<(), Stop> {
    let Some(mode) = mode_of(&value::str_or(data.get("mode"), "idle")) else { return Ok(()) };
    let reason = value::str_or(data.get("reason"), "phone");
    // the noise of the microphone (`mic_noise`), which the phone sends too, is read by nobody
    let changed = {
        let mut phone = phone.borrow_mut();
        phone.android_tasks.interrupt();
        // A fresh hold can be the private answer to a write proposal, not a cancellation.
        if mode == Mode::Idle || matches!(reason.as_str(), "mute" | "orb_unmute" | "orb_tap") {
            phone.android_tasks.cancel_tool();
        }
        if let Some(aecho) = data.get("aecho")
            && phone.line.aecho_declared
        {
            phone.aecho = value::truthy(aecho); // only until the phone has reported what it really has
        }
        mode != phone.mode
    };
    if mode == Mode::Idle {
        let cancel = Map::from_iter([("type".to_owned(), Value::from("cancel"))]);
        tell_actions(phone, cancel).await?;
    } else if changed && data.get("reason").and_then(Value::as_str) != Some("mute") {
        tell_actions(phone, data).await?;
    }
    modes::set_mode(phone, mode, &reason).await
}

async fn release(phone: &PhoneRef) -> Result<(), Stop> {
    let (held, silent) = {
        let phone = phone.borrow();
        (phone.turn.held == Some(true), phone.silent())
    };
    if held && silent {
        support::flush(phone, true);
        return modes::set_mode(phone, Mode::Idle, "turn_end").await;
    }
    if held {
        {
            let mut phone = phone.borrow_mut();
            phone.turn.held = Some(false);
            phone.turn.let_go_at = phone.core.clock.mono();
        }
        hearing::close_speech(phone); // he has let go: nothing more of him comes, so no pause has to be waited for
    }
    Ok(())
}

/// What the phone's conversation audio really has now: it replaces whatever was declared for a conversation.
fn aecho(phone: &PhoneRef, data: &Map<String, Value>) {
    let fall_silent = {
        let mut phone = phone.borrow_mut();
        phone.line.aecho_declared = false;
        let listened = phone.only_listens();
        phone.aecho = data.get("aecho").is_some_and(value::truthy);
        phone.in_car = data.get("car").is_some_and(value::truthy);
        phone.only_listens() && !listened
    };
    if fall_silent {
        modes::fall_silent(phone); // he holds the screen, and only now is it known that it is his car
    }
    if let Some(mic) = data.get("mic") {
        let phone = phone.borrow();
        let short = |value: &Value| text::slice_chars(&value::str(value), None, Some(20));
        let sound = short(data.get("output").unwrap_or(&Value::Null));
        tracing::info!(target: log::GATEWAY, "session {} audio: microphone {}, sound {sound}, echo cancelled {}{}",
            phone.id, short(mic),
            if phone.aecho { "True" } else { "False" }, if phone.in_car { ", in a car" } else { "" });
    }
}

/// What the actions take of the phone's messages, where they are installed.
async fn tell_actions(phone: &PhoneRef, data: Map<String, Value>) -> Result<(), Stop> {
    let told = phone.borrow().core.deps.on_control.as_ref().map(Rc::clone);
    match told {
        Some(on_control) => on_control(Rc::clone(phone), data).await,
        None => Ok(()),
    }
}

/// A close frame as `websockets` writes it: `1000 (OK)`, `1011 (internal error) why`, or `None`.
fn said_close(close: Option<&(u16, String)>) -> String {
    let Some((code, reason)) = close else { return "None".to_owned() };
    let meaning = match code {
        1000 => "OK",
        1001 => "going away",
        1002 => "protocol error",
        1003 => "unsupported data",
        1005 => "no status received [internal]",
        1006 => "abnormal closure [internal]",
        1007 => "invalid frame payload data",
        1008 => "policy violation",
        1009 => "message too big",
        1010 => "mandatory extension",
        1011 => "internal error",
        1012 => "service restart",
        1013 => "try again later",
        1014 => "bad gateway",
        1015 => "TLS handshake failure [internal]",
        3000..4000 => "registered",
        4000..5000 => "private use",
        _ => "unknown",
    };
    let space = if reason.is_empty() { "" } else { " " };
    format!("{code} ({meaning}){space}{reason}")
}
