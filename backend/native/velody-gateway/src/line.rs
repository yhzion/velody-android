//! The phone's line (`voice_gateway.py`: `PhoneSession.run`, `on_control`, `on_audio`, `send_json`, `send_audio`),
//! as much of it as needs no other slice; `gateway-state.md` of the port lists the rest and whom it waits for: of
//! `on_control` the kinds `set_mode`, `release`, `answer`, `aecho`, `say`, `video`, `playback` and the mode of a
//! `hello`; of `on_audio` all but the refusal of half a sample; the workers; and what `run` does when the line ends
//! beyond ending its tasks.

use std::rc::Rc;

use serde_json::{Map, Value, json};
use velody_logic::py::value;
use velody_serve::socket::{Bytes, Data, Incoming, Sender};
use velody_serve::{Cancel, Stop};

use crate::log;
use crate::phone::PhoneRef;
use crate::protocol::{CONNECTING, FEATURES, SERVER_VERSION, msg};
use crate::spawn::Tasks;

/// Of `Phone`, what only this file reads and writes.
#[derive(Debug)]
pub struct State {
    /// `ws`, with `_send_lock`: frames leave in the order of the calls.
    pub socket: Sender,
    /// The phone said what a conversation would have, in `hello`; a report of its real state replaces it.
    pub aecho_declared: bool,
}

/// `send_json`: false when the line was dead already: what must not be lost has to be sent again (`Actions.hand`).
pub async fn send_json(phone: &PhoneRef, payload: String) -> bool {
    let socket = {
        let phone = phone.borrow();
        if phone.silent()
            && let Ok(order) = serde_json::from_str::<Value>(&payload)
            && order.get("type").is_some_and(|kind| kind == "music")
            && let action = order.get("action").and_then(Value::as_str).unwrap_or_default()
            && (action == "play" || action != "stop" && !phone.music_playing())
        {
            tracing::info!(target: log::GATEWAY, "session {} keeps quiet: no music in conversation support", phone.id);
            return true;
        }
        phone.line.socket.clone()
    };
    socket.send(Data::from(payload)).await.is_ok()
}

/// `send_audio`: the one way by which a sound of hers reaches the phone. In conversation support none does, whoever
/// asks for it.
pub async fn send_audio(phone: &PhoneRef, pcm16: Bytes) {
    let socket = {
        let phone = phone.borrow();
        if phone.silent() {
            return;
        }
        phone.line.socket.clone()
    };
    // a dead line is found where the line is read
    socket.send(Data::Binary(pcm16)).await.unwrap_or_default();
}

/// `run`: from the greeting to the end of the line.
///
/// # Errors
///
/// What ended it otherwise than the line: the connection is then closed as one that failed.
pub async fn run(phone: &PhoneRef, mut incoming: Incoming) -> Result<(), Stop> {
    let outcome = converse(phone, &mut incoming).await;
    let mut phone = phone.borrow_mut();
    phone.closed = true;
    phone.last_active = phone.core.clock.mono();
    // what runs for the line ends with it; what is spawned after that runs, as the Python's does
    let ends = std::mem::replace(&mut phone.tasks, Rc::new(Tasks::new(&Cancel::new())));
    ends.cancel();
    outcome
}

async fn converse(phone: &PhoneRef, incoming: &mut Incoming) -> Result<(), Stop> {
    let (welcome, mode) = {
        let phone = phone.borrow();
        let fields = [("session", json!(phone.id)), ("server_version", json!(SERVER_VERSION)), ("features", json!(FEATURES))];
        (msg("welcome", fields), msg("mode", [("mode", json!(phone.mode.as_str())), ("reason", json!("connect"))]))
    };
    send_json(phone, welcome).await;
    send_json(phone, mode).await;
    loop {
        match incoming.recv().await {
            Some(Data::Binary(sound)) => on_audio(phone, &sound)?,
            Some(Data::Text(message)) => {
                // what is no JSON, or no object, is dropped in silence
                if let Ok(Value::Object(data)) = serde_json::from_str(&message) {
                    on_control(phone, data).await?;
                }
            }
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

fn on_audio(phone: &PhoneRef, sound: &[u8]) -> Result<(), Stop> {
    let mut phone = phone.borrow_mut();
    let now = phone.core.clock.mono();
    phone.last_active = now;
    phone.last_uplink = now;
    // `pcm16_to_f32` raises on half a sample, which ends the session
    if sound.len().is_multiple_of(2) { Ok(()) } else { Err(Stop::Failed("buffer size must be a multiple of element size".into())) }
}

async fn on_control(phone: &PhoneRef, data: Map<String, Value>) -> Result<(), Stop> {
    let kind = data.get("type").and_then(Value::as_str).unwrap_or_default();
    {
        let mut phone = phone.borrow_mut();
        phone.last_active = phone.core.clock.mono();
    }
    match kind {
        "hello" => return hello(phone, data).await,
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
            send_json(phone, pong).await;
        }
        "music" | "models" | "set_model" | "navigation" => return tell_actions(phone, data).await,
        _ if CONNECTING.contains(&kind) => return tell_actions(phone, data).await,
        _ => {}
    }
    Ok(())
}

async fn hello(phone: &PhoneRef, data: Map<String, Value>) -> Result<(), Stop> {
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
        let support = make(phone); // before anything that waited for this phone is told
        phone.borrow_mut().support = Some(support);
    }
    tell_actions(phone, data).await
}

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
