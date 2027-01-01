//! Android work stays on the phone. An approved answer may be read once on its own line, outside the conversation.
//! In particular, never use `actions::phones::hand` here: it can redirect and replay onto a later socket.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use serde::{Deserialize, Deserializer};
use serde_json::Value;
use velody_logic::protocol::msg;
use velody_serve::{Cancel, Stop};

use crate::line;
use crate::phone::{Mode, Phone, PhoneRef};

mod intent;

const UNAVAILABLE: &str = "지금은 이 연결에서 휴대폰 작업을 요청할 수 없어요. 다른 방법으로 실행하지 않았어요.";
const REVIEW: &str = "먼저 휴대폰에서 대기 중인 요청을 확인하거나 닫아 주세요.";
const BUSY: &str = "진행 중인 대화가 끝나면 휴대폰 작업을 다시 요청해 주세요.";
const CLARIFY: &str = "어느 휴대폰이나 앱에서 무엇을 할지 다시 말씀해 주세요. 아직 실행하지 않았어요.";

/// Opaque voice-line identifier, distinct from any identifier used between the two Android apps.
#[derive(Clone, Eq, Hash, PartialEq)]
struct Id(Rc<str>);

impl Id {
    fn parse(text: &str) -> Option<Self> {
        let valid = (1..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_graphic());
        valid.then(|| Self(text.into()))
    }
}

/// Only the microphone deadline survives the line. A replacement must not inherit the task or its audio.
struct Device {
    line: Weak<RefCell<Phone>>,
    echo_until: Rc<Cell<f64>>,
}

/// A new hello can arrive before the old line is known to be dead. Never hand a binding to its successor.
#[derive(Default)]
pub(crate) struct Registry {
    newest: RefCell<HashMap<String, Device>>,
    used: RefCell<HashSet<Id>>,
}

impl Registry {
    fn reserve(&self, id: &Id) -> bool {
        // Bound even an abusive sequence of manual starts. Fail closed rather than evicting replay protection.
        let mut used = self.used.borrow_mut();
        used.len() < 65_536 && used.insert(id.clone())
    }

    fn fresh(&self) -> Option<Id> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).ok()?;
        let id = Id(format!("{:032x}", u128::from_be_bytes(bytes)).into());
        self.reserve(&id).then_some(id)
    }
}

#[derive(Clone, Default, Eq, PartialEq)]
enum Binding {
    #[default]
    BeforeHello,
    Unavailable,
    Free,
    Review(Id),
    Active(Id),
}

/// The line owns only a deadline or a way to stop the work, never the answer or its audio.
#[derive(Default)]
enum Readback {
    #[default]
    None,
    Permit {
        id: Id,
        until: f64,
    },
    Spent(Cancel),
}

/// Part of `Phone`, not the device context which is shared with later connections.
#[derive(Default)]
pub(crate) struct Session {
    binding: Binding,
    readback: Readback,
}

pub(crate) fn hello(phone: &PhoneRef, device: &str, capable: bool) {
    let mut here = phone.borrow_mut();
    let enabled = capable && !device.trim().is_empty() && !here.closed;
    if here.android_tasks.binding != Binding::BeforeHello {
        // A second greeting cannot revive a superseded line or move its task to a different device.
        if !enabled || here.device != device {
            disconnect(&mut here);
        }
        return;
    }
    here.android_tasks.binding = if enabled { Binding::Free } else { Binding::Unavailable };
    if !device.trim().is_empty() {
        let core = Rc::clone(&here.core);
        let now = core.clock.mono();
        let mut newest = core.android_tasks.newest.borrow_mut();
        newest.retain(|_, old| now <= old.echo_until.get() || old.line.upgrade().is_some_and(|old| !old.borrow().closed));
        let line = Rc::downgrade(phone);
        if let Some(previous) = newest.get_mut(device) {
            here.speaking.private_echo_until = Rc::clone(&previous.echo_until);
            if let Some(old) = previous.line.upgrade() {
                disconnect(&mut old.borrow_mut());
            }
            previous.line = line;
        } else {
            let echo_until = Rc::clone(&here.speaking.private_echo_until);
            newest.insert(device.to_owned(), Device { line, echo_until });
        }
    }
}

pub(crate) fn private_echo(phone: &Phone, now: f64) -> bool {
    // Before hello the line cannot yet be distinguished from a reconnect. Never buffer that PCM for later.
    if phone.android_tasks.binding == Binding::BeforeHello {
        return phone.core.android_tasks.newest.borrow().values().any(|device| now <= device.echo_until.get());
    }
    now <= phone.speaking.private_echo_until.get()
}

pub(crate) fn disconnect(phone: &mut Phone) {
    phone.android_tasks.bind(Binding::Unavailable);
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Active,
    Verified,
    Reply,
    Blocked,
    Uncertain,
    Cancelled,
    Declined,
    /// Blocked before a button that only the owner presses. On the wire this is `blocked` with a reason.
    #[serde(skip)]
    Press,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    Press,
}

/// A reason that is there has to be one: `null` is no word of the contract.
fn named<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Reason>, D::Error> {
    Reason::deserialize(from).map(Some)
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Report {
    AndroidTaskState {
        id: String,
        state: Status,
        #[serde(default, deserialize_with = "named")]
        reason: Option<Reason>,
    },
}

impl Session {
    pub(crate) fn interrupt(&self) {
        if let Readback::Spent(stop) = &self.readback {
            stop.cancel();
        }
    }

    fn bind(&mut self, binding: Binding) {
        self.interrupt();
        self.readback = Readback::None;
        self.binding = binding;
    }

    fn accept(&mut self, core: &crate::gateway::Core, id: Id, state: Status) -> Option<&'static str> {
        let registry = &core.android_tasks;
        match &self.binding {
            Binding::Free if matches!(state, Status::Active) && registry.reserve(&id) => {
                self.bind(Binding::Active(id));
                return None;
            }
            Binding::Review(expected) if expected == &id && matches!(state, Status::Active) => {
                self.bind(Binding::Active(id));
                return None;
            }
            // A confirmed manual start can cross a draft still in transit. Only a fresh manual ID can win;
            // a previous draft (including one on another connection) has already been reserved.
            Binding::Review(_)
                if matches!(state, Status::Active)
                    && id.0.len() == 32
                    && id.0.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    && registry.reserve(&id) =>
            {
                self.bind(Binding::Active(id));
                return None;
            }
            Binding::Review(expected) if expected == &id && matches!(state, Status::Declined) => {}
            Binding::Active(expected) if expected == &id => {}
            Binding::BeforeHello | Binding::Unavailable | Binding::Free | Binding::Review(_) | Binding::Active(_) => return None,
        }
        let words = match state {
            Status::Active => return None,
            Status::Verified => "휴대폰에서 작업 완료를 확인했어요.",
            Status::Reply => {
                if core.deps.synthesize_private.is_some() {
                    self.readback = Readback::Permit { id, until: core.clock.mono() + 10.0 };
                }
                "휴대폰에 답이 도착했어요. 화면에서 확인해 주세요."
            }
            Status::Blocked => "휴대폰에서 작업을 진행할 수 없었어요.",
            Status::Press => "휴대폰에 직접 누르실 버튼만 남았어요. 화면을 확인하고, 맞으면 눌러 주세요.",
            Status::Uncertain => "휴대폰 작업이 끝났는지 확인하지 못했어요.",
            Status::Cancelled => "휴대폰 작업이 취소됐어요.",
            Status::Declined => "휴대폰 작업이 승인되지 않았어요.",
        };
        self.binding = Binding::Free;
        Some(words)
    }
}

/// No transcript, speech synthesis, tools, turn handling or inferred answer for a status report.
pub(crate) async fn reported(phone: &PhoneRef, message: Value) -> Result<(), Stop> {
    let Ok(Report::AndroidTaskState { id, state, reason }) = serde_json::from_value(message) else { return Ok(()) };
    let state = match (state, reason) {
        (state, None) => state,
        (Status::Blocked, Some(Reason::Press)) => Status::Press,
        (_, Some(Reason::Press)) => return Ok(()),
    };
    let Some(id) = Id::parse(&id) else { return Ok(()) };
    let words = {
        let mut here = phone.borrow_mut();
        if here.closed {
            return Ok(());
        }
        let core = Rc::clone(&here.core);
        here.android_tasks.accept(&core, id, state)
    };
    if let Some(words) = words {
        notice(phone, words).await?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Answer {
    AndroidTaskAnswer { id: String, text: String },
}

/// Consume the permit before yielding. Neither a duplicate nor a different socket may end a reading in progress.
pub(crate) async fn answer(phone: &PhoneRef, message: Value) -> Result<(), Stop> {
    let Ok(Answer::AndroidTaskAnswer { id, text }) = serde_json::from_value(message) else { return Ok(()) };
    let Some(id) = Id::parse(&id) else { return Ok(()) };
    let stop = {
        let mut here = phone.borrow_mut();
        let Readback::Permit { id: expected, until } = &here.android_tasks.readback else { return Ok(()) };
        if *expected != id || here.closed {
            return Ok(());
        }
        let eligible = here.core.clock.mono() < *until
            && !text.trim().is_empty()
            && text.encode_utf16().nth(300).is_none()
            && crate::speak::may_read_private(&here);
        let stop = eligible.then(Cancel::new);
        here.android_tasks.readback = stop.clone().map_or(Readback::None, Readback::Spent);
        stop
    };
    let Some(stop) = stop else {
        drop(text);
        return speech_end(phone, &id).await;
    };
    drop(crate::phone::spawn(phone, "private task answer", move |phone| async move {
        let played = crate::speak::read_private(&phone, text, &stop).await;
        speech_end(&phone, &id).await?;
        played
    }));
    Ok(())
}

async fn speech_end(phone: &PhoneRef, id: &Id) -> Result<(), Stop> {
    if !phone.borrow().closed {
        line::send_json(phone, msg("android_task_speech_end", [("id", Value::from(id.0.as_ref()))])).await?;
    }
    Ok(())
}

async fn notice(phone: &PhoneRef, words: &'static str) -> Result<(), Stop> {
    line::send_json(phone, msg("assistant_text", [("delta", Value::from(words))])).await?;
    Ok(())
}

/// A reservation consumes the request even if the phone cannot accept it. Capture the binding *before* waiting
/// for the complete sentence: a correction cannot become a start or be addressed to another task meanwhile.
pub(crate) struct Request {
    intent: intent::Intent,
    binding: Binding,
    busy: bool,
}

fn busy(phone: &Phone) -> bool {
    phone.question_waits() || !phone.context.borrow().working.is_empty() || phone.clip_playing
}

pub(crate) fn request(phone: &Phone, text: &str) -> Option<Request> {
    let binding = phone.android_tasks.binding.clone();
    let bound = matches!(binding, Binding::Review(_) | Binding::Active(_));
    let intent = intent::classify(&phone.core.phrases, text, bound)?;
    Some(Request { intent, binding, busy: busy(phone) })
}

/// Whether what he may still add to `text` can make a task of the phone out of it: “… on my other phone”. Then nothing is
/// begun for it before he has said it all. Everything else is not kept waiting.
pub(crate) fn may_become(phone: &Phone, text: &str) -> bool {
    match phone.android_tasks.binding {
        Binding::BeforeHello | Binding::Unavailable => false,
        Binding::Free => intent::private(text),
        Binding::Review(_) | Binding::Active(_) => true,
    }
}

pub(crate) fn private_voice(phone: &Phone) -> bool {
    !(phone.closed || phone.has_guests() || phone.sounds.any() || phone.silent() || phone.speech.is_some())
}

fn draft(id: &Id, action: &'static str, text: &str) -> String {
    msg("android_task", [("id", Value::from(id.0.as_ref())), ("text", Value::from(text)), ("action", Value::from(action))])
}

impl Request {
    pub(crate) fn unclear(self) -> Self {
        Self { intent: intent::Intent::Unclear, ..self }
    }

    pub(crate) fn follows(&self) -> bool {
        matches!(self.binding, Binding::Review(_) | Binding::Active(_))
    }

    fn prepare(&self, phone: &mut Phone, text: &str) -> Result<String, &'static str> {
        use intent::Intent;

        if self.binding != phone.android_tasks.binding {
            return Err(UNAVAILABLE);
        }
        if self.busy || busy(phone) {
            return Err(BUSY);
        }
        if self.intent == Intent::Unclear || !intent::safe(text) {
            return Err(CLARIFY);
        }
        match &self.binding {
            Binding::BeforeHello | Binding::Unavailable => Err(UNAVAILABLE),
            Binding::Review(_) => Err(REVIEW),
            Binding::Free => {
                if self.intent != Intent::Goal {
                    return Err("진행 중인 휴대폰 작업이 없어요.");
                }
                let id = phone.core.android_tasks.fresh().ok_or(UNAVAILABLE)?;
                let message = draft(&id, "start", text);
                phone.android_tasks.bind(Binding::Review(id));
                Ok(message)
            }
            Binding::Active(id) => Ok(draft(id, if self.intent == Intent::Cancel { "cancel" } else { "guide" }, text)),
        }
    }

    pub(crate) async fn send(self, phone: &PhoneRef, text: &str) -> Result<(), Stop> {
        let message = {
            let mut here = phone.borrow_mut();
            if !private_voice(&here) || here.mode == Mode::Idle {
                return Ok(());
            }
            self.prepare(&mut here, text)
        };
        match message {
            Ok(message) => {
                if !line::send_json(phone, message).await? {
                    disconnect(&mut phone.borrow_mut());
                }
                Ok(())
            }
            Err(words) => notice(phone, words).await,
        }
    }
}
