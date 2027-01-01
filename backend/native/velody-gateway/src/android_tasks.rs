//! Android work stays on the phone. An approved answer may be read once on its own line, outside the conversation.
//! In particular, never use `actions::phones::hand` here: it can redirect and replay onto a later socket.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use serde::{Deserialize, Deserializer};
use serde_json::Value;
use velody_logic::protocol::msg;
use velody_logic::voice_gateway::sound::FRAME_SAMPLES;
use velody_serve::socket::Bytes;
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
    newest: RefCell<HashMap<Rc<str>, Device>>,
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

/// A lookup occupies the line, but is never a task to approve, steer or finish with a task report.
#[derive(Clone, Default, PartialEq)]
enum Binding {
    #[default]
    BeforeHello,
    Unavailable,
    Free,
    Review(Id),
    Active(Id),
    Lookup {
        id: Id,
        until: f64,
    },
}

impl Binding {
    fn expired(&self, now: f64) -> bool {
        matches!(self, Self::Lookup { until, .. } if now >= *until)
    }
}

const LOOKUP_S: f64 = 10.0;
const ANSWER_S: f64 = 10.0;

pub(crate) enum Capability {
    None,
    Tasks,
    Lookups,
}

/// Loss is final. Do not let a second greeting turn a reserved question back into a task or a planner request.
#[derive(Default, PartialEq)]
enum Lookups {
    #[default]
    Legacy,
    Enabled,
    Revoked,
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Task,
    Lookup,
}

/// The line owns only a deadline or a way to stop the work, never the answer or its audio.
#[derive(Default)]
enum Readback {
    #[default]
    None,
    Permit {
        id: Id,
        until: f64,
        source: Source,
    },
    Spent {
        stop: Cancel,
        source: Source,
    },
}

// About a second of PCM16, on this line only. A stalled handshake must not retain it indefinitely.
const OPENING_BYTES: usize = 8 * FRAME_SAMPLES * 2;
const OPENING_S: f64 = 4.0;
const MAX_SOURCES: usize = 8;

#[derive(Default)]
enum Microphone {
    #[default]
    Waiting,
    Held {
        until: f64,
        sources: Vec<Rc<str>>,
        pcm: Vec<u8>,
    },
    // No second chance to identify a discarded opening.
    Anonymous,
    Known,
}

pub(crate) enum Uplink {
    Hear(Bytes),
    Wait,
    Discard,
}

/// Part of `Phone`, not the device context which is shared with later connections.
#[derive(Default)]
pub(crate) struct Session {
    binding: Binding,
    // Free -> incumbent -> free is not the same opportunity to send a waiting utterance.
    generation: u64,
    lookups: Lookups,
    readback: Readback,
    microphone: Microphone,
}

pub(crate) fn hello(phone: &PhoneRef, device: &str, capability: Capability) {
    let mut here = phone.borrow_mut();
    let identified = !device.trim().is_empty() && !here.closed;
    let enabled = identified && !matches!(capability, Capability::None);
    let lookups = identified && matches!(capability, Capability::Lookups);
    if here.android_tasks.binding != Binding::BeforeHello {
        // A second greeting cannot revive a superseded line or move its task to a different device.
        if here.device != device || !matches!(here.android_tasks.microphone, Microphone::Known) {
            here.android_tasks.microphone = Microphone::Anonymous;
        }
        if !enabled || here.device != device {
            disconnect(&mut here);
        } else if !lookups {
            here.android_tasks.revoke_lookups();
        }
        return;
    }
    here.android_tasks.binding = if enabled { Binding::Free } else { Binding::Unavailable };
    if lookups {
        here.android_tasks.lookups = Lookups::Enabled;
    }
    if !identified {
        here.android_tasks.microphone = Microphone::Anonymous;
        return;
    }
    if !matches!(here.android_tasks.microphone, Microphone::Held { .. }) {
        here.android_tasks.microphone = Microphone::Known;
    }
    {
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
            newest.insert(device.into(), Device { line, echo_until });
        }
    }
}

/// Keep the possible sources at receipt, not their deadlines or sockets: both may be gone by hello.
pub(crate) fn private_echo(phone: &mut Phone, sound: Bytes) -> Uplink {
    let now = phone.last_uplink;
    if phone.closed || now <= phone.speaking.private_echo_until.get() {
        return Uplink::Discard;
    }
    let mic = &mut phone.android_tasks.microphone;
    if matches!(mic, Microphone::Known) || sound.is_empty() {
        return Uplink::Hear(sound);
    }
    let newest = phone.core.android_tasks.newest.borrow();
    let mut active = newest.iter().filter(|(_, device)| now <= device.echo_until.get()).map(|(name, _)| name).peekable();
    // Once held, even a later clear block must not overtake the opening.
    if !matches!(mic, Microphone::Held { .. }) && active.peek().is_none() {
        return Uplink::Hear(sound);
    }
    if matches!(mic, Microphone::Waiting) {
        *mic = Microphone::Held { until: now + OPENING_S, sources: Vec::new(), pcm: Vec::new() };
    }
    let Microphone::Held { until, sources, pcm } = mic else { return Uplink::Discard };
    if now > *until || pcm.len().saturating_add(sound.len()) > OPENING_BYTES {
        *mic = Microphone::Anonymous;
        return Uplink::Discard;
    }
    for name in active {
        if !sources.contains(name) {
            if sources.len() == MAX_SOURCES {
                *mic = Microphone::Anonymous;
                return Uplink::Discard;
            }
            sources.push(Rc::clone(name));
        }
    }
    pcm.extend_from_slice(&sound);
    Uplink::Wait
}

/// Only after the greeting has installed this line's context and mode, before the next socket message.
pub(crate) fn opening(phone: &mut Phone) -> Uplink {
    let mic = &mut phone.android_tasks.microphone;
    match mic {
        // Nothing held: even a nameless greeting must leave ordinary partial frames alone.
        Microphone::Known | Microphone::Waiting | Microphone::Anonymous => Uplink::Wait,
        Microphone::Held { until, sources, pcm } => {
            let now = phone.core.clock.mono();
            let safe = !phone.closed
                && now <= *until
                && now > phone.speaking.private_echo_until.get()
                && !sources.iter().any(|name| name.as_ref() == phone.device);
            let result = if safe { Uplink::Hear(std::mem::take(pcm).into()) } else { Uplink::Discard };
            *mic = Microphone::Known;
            result
        }
    }
}

pub(crate) fn disconnect(phone: &mut Phone) {
    if !matches!(phone.android_tasks.microphone, Microphone::Known) {
        phone.android_tasks.microphone = Microphone::Anonymous;
    }
    phone.android_tasks.revoke_lookups();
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

/// Absence means silent; a present `speak` must be the literal `true`, never null, false or a truthy string.
fn requested<'de, D: Deserializer<'de>>(from: D) -> Result<bool, D::Error> {
    if bool::deserialize(from)? { Ok(true) } else { Err(serde::de::Error::custom("expected true")) }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Completion {
    AndroidLookupDone {
        id: String,
        #[serde(default, deserialize_with = "requested")]
        speak: bool,
    },
}

impl Session {
    pub(crate) fn expire_opening(&mut self, now: f64) -> bool {
        if matches!(self.microphone, Microphone::Held { until, .. } if now > until) {
            // A valid hello may already be waiting for its mode change. Only its opening expires.
            self.microphone = if self.binding == Binding::BeforeHello { Microphone::Anonymous } else { Microphone::Known };
            return true;
        }
        false
    }

    pub(crate) fn interrupt(&self) {
        if let Readback::Spent { stop, .. } = &self.readback {
            stop.cancel();
        }
    }

    fn bind(&mut self, binding: Binding) {
        self.interrupt();
        self.readback = Readback::None;
        self.binding = binding;
        self.generation = self.generation.wrapping_add(1);
    }

    fn revoke_lookups(&mut self) {
        if self.lookups != Lookups::Enabled {
            return;
        }
        self.lookups = Lookups::Revoked;
        if matches!(self.binding, Binding::Lookup { .. })
            || matches!(self.readback, Readback::Permit { source: Source::Lookup, .. } | Readback::Spent { source: Source::Lookup, .. })
        {
            self.bind(Binding::Free);
        }
    }

    pub(crate) fn expire_lookup(&mut self, now: f64) {
        if self.binding.expired(now) {
            // Admission already changed the generation and revoked any preceding readback. Merely let
            // the same expired slot appear free to both a borrowed snapshot and its subsequent send.
            self.binding = Binding::Free;
        }
    }

    fn permit(&mut self, core: &crate::gateway::Core, id: Id, source: Source) {
        if core.deps.synthesize_private.is_some() {
            self.readback = Readback::Permit { id, source, until: core.clock.mono() + ANSWER_S };
        }
    }

    fn accept(&mut self, core: &crate::gateway::Core, id: Id, state: Status) -> Option<&'static str> {
        self.expire_lookup(core.clock.mono());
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
            // A confirmed manual start can cross a draft or lookup in transit. All gateway IDs, even those
            // on another connection, are already reserved and cannot count as manual starts.
            Binding::Review(_) | Binding::Lookup { .. }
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
            Binding::BeforeHello
            | Binding::Unavailable
            | Binding::Free
            | Binding::Review(_)
            | Binding::Active(_)
            | Binding::Lookup { .. } => return None,
        }
        let words = match state {
            Status::Active => return None,
            Status::Verified => "휴대폰에서 작업 완료를 확인했어요.",
            Status::Reply => {
                self.permit(core, id, Source::Task);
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
    // Serde also accepts unit variants written as objects. A manual approval must be the literal wire word.
    if !message.get("state").is_some_and(Value::is_string) || message.get("reason").is_some_and(|reason| !reason.is_string()) {
        return Ok(());
    }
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

/// No acknowledgment, including on refusal. A permit, if requested, starts at completion, not at dispatch.
pub(crate) fn completed(phone: &PhoneRef, message: Value) {
    let Ok(Completion::AndroidLookupDone { id, speak }) = serde_json::from_value(message) else { return };
    let mut here = phone.borrow_mut();
    let core = Rc::clone(&here.core);
    here.android_tasks.expire_lookup(core.clock.mono());
    let Binding::Lookup { id: expected, .. } = &here.android_tasks.binding else { return };
    if here.closed || expected.0.as_ref() != id {
        return;
    }
    let id = expected.clone();
    here.android_tasks.bind(Binding::Free);
    if speak && core.deps.synthesize_private.is_some() {
        // Even a skipped reading must consume the matching answer and acknowledge the drain.
        let lifetime = if crate::speak::may_read_private(&here) && !busy(&here) { ANSWER_S } else { 0.0 };
        here.android_tasks.readback = Readback::Permit { id, source: Source::Lookup, until: core.clock.mono() + lifetime };
    }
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
        let Readback::Permit { id: expected, until, source } = &here.android_tasks.readback else { return Ok(()) };
        if *expected != id || here.closed {
            return Ok(());
        }
        let source = *source;
        let eligible = here.core.clock.mono() < *until
            && !text.trim().is_empty()
            && text.encode_utf16().nth(300).is_none()
            && (source == Source::Task || !busy(&here) && intent::safe(&text))
            && crate::speak::may_read_private(&here);
        let stop = eligible.then(Cancel::new);
        here.android_tasks.readback = stop.clone().map_or(Readback::None, |stop| Readback::Spent { stop, source });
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
        send_private(phone, msg("android_task_speech_end", [("id", Value::from(id.0.as_ref()))])).await?;
    }
    Ok(())
}

async fn send_private(phone: &PhoneRef, message: String) -> Result<(), Stop> {
    let sent = line::send_json(phone, message).await;
    if !matches!(sent, Ok(true)) {
        let mut here = phone.borrow_mut();
        disconnect(&mut here);
        here.line.socket.abort();
    }
    sent.map(drop)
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
    generation: u64,
    busy: bool,
}

fn busy(phone: &Phone) -> bool {
    phone.question_waits() || !phone.context.borrow().working.is_empty() || phone.clip_playing
}

pub(crate) fn request(phone: &Phone, text: &str) -> Option<Request> {
    let session = &phone.android_tasks;
    let bound = matches!(session.binding, Binding::Review(_) | Binding::Active(_));
    let intent = intent::classify(&phone.core.phrases, text, bound, session.lookups != Lookups::Legacy)?;
    // Callers such as the planner only borrow the phone. The ticker need not have run on the exact deadline.
    let binding = if session.binding.expired(phone.core.clock.mono()) { Binding::Free } else { session.binding.clone() };
    let generation = session.generation;
    Some(Request { intent, binding, generation, busy: busy(phone) })
}

/// Whether what he may still add to `text` can make a task of the phone out of it: “… on my other phone”. Then nothing is
/// begun for it before he has said it all. Everything else is not kept waiting.
pub(crate) fn may_become(phone: &Phone, text: &str) -> bool {
    match phone.android_tasks.binding {
        Binding::Free | Binding::Lookup { .. } if phone.android_tasks.lookups != Lookups::Legacy && intent::prefix(text) => true,
        Binding::Lookup { .. } => intent::private(text),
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
    pub(crate) fn inquiry(&self) -> bool {
        matches!(self.intent, intent::Intent::Lookup | intent::Intent::Refuse)
    }

    pub(crate) fn refused(&self) -> bool {
        self.intent == intent::Intent::Refuse
    }

    pub(crate) fn unclear(self) -> Self {
        Self { intent: intent::Intent::Unclear, ..self }
    }

    pub(crate) fn follows(&self) -> bool {
        !self.inquiry() && matches!(self.binding, Binding::Review(_) | Binding::Active(_))
    }

    fn prepare(&self, phone: &mut Phone, text: &str) -> Result<String, &'static str> {
        use intent::Intent;

        phone.android_tasks.expire_lookup(phone.core.clock.mono());
        if self.binding != phone.android_tasks.binding || self.generation != phone.android_tasks.generation {
            return Err(UNAVAILABLE);
        }
        if self.busy || busy(phone) {
            return Err(BUSY);
        }
        if matches!(self.intent, Intent::Unclear | Intent::Refuse) || self.intent != Intent::Lookup && !intent::safe(text) {
            return Err(CLARIFY);
        }
        if self.intent == Intent::Lookup {
            if self.binding != Binding::Free || phone.android_tasks.lookups != Lookups::Enabled {
                return Err(BUSY);
            }
            let id = phone.core.android_tasks.fresh().ok_or(UNAVAILABLE)?;
            let message = msg("android_lookup", [("id", Value::from(id.0.as_ref())), ("text", Value::from(text))]);
            let until = phone.core.clock.mono() + LOOKUP_S;
            phone.android_tasks.bind(Binding::Lookup { id, until });
            return Ok(message);
        }
        match &self.binding {
            Binding::BeforeHello | Binding::Unavailable => Err(UNAVAILABLE),
            Binding::Review(_) => Err(REVIEW),
            Binding::Lookup { .. } => Err(BUSY),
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
            Ok(message) => send_private(phone, message).await,
            Err(_) if self.inquiry() => Ok(()),
            Err(words) => notice(phone, words).await,
        }
    }
}
