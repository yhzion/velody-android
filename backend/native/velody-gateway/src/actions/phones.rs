//! G8, one gateway for all phones (`actions.py`): `load_state`, `save_state`, `_sync_state_file`, `install`,
//! `Actions.__init__`, `spawn`, `think`, `think_json`, `location`, `outside`, `show`, `phone_arrived`, `_catch_up`,
//! `_drain`, `_queue_command`, `_invalidate`, `deliver`, `phone`, `hand`, `send`, `on_control`, `answer_models`,
//! `answer_connectors`, `polish`, `floor`, `tell`, `missed`, `present`. `install` fills `Deps` (`on_user_text`,
//! `on_control`, `polish`, `on_start`, `to_stage`, `support`, `recall`) and builds `Actions`. Needs B1; calls almost
//! every other part.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::{self, Future};
use std::io;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use velody_logic::actions::turns;
use velody_logic::answer::{Line, talk};
use velody_logic::company_read::Of;
use velody_logic::private_read::Search;
use velody_logic::protocol::{CONNECTING, msg};
use velody_logic::py::date::DateTime;
use velody_logic::py::{num, text, value};
use velody_logic::{model_choice, sys};
use velody_out::calendar::{Connector, Error as CalendarError};
use velody_out::microsoft::{Mail, Mails};
use velody_out::voice::Senses;
use velody_serve::{Cancel, Clock, Stop, Task, Turnstile, not_yet};
use velody_store::growth::Repairs;
use velody_store::means::Settings;
use velody_store::recall::{Found, NoMeaning, Recall};

use crate::actions::{Actions, ActionsRef, Command, Diary, Tell, dev, find, jobs, play, queue, songs, turn};
use crate::answer::TurnRef;
use crate::answer::voice::Voice;
use crate::config::Config;
use crate::deps::Deps;
use crate::dev::DevLoop;
use crate::device::PlaylistRef;
use crate::gateway::Core;
use crate::job_queue::JobQueue;
use crate::navigation::{self, Navigator};
use crate::observer::RexObserver;
use crate::passed::{ShowWhat, StageHands, VoiceHow};
use crate::phone::{PhoneRef, Role};
use crate::shared::{HANDED_S, LATE_S};
use crate::spawn::{self, Tasks};
use crate::stage_link::StageLink;
use crate::support::Support;
use crate::{agent_jobs, line, log, question, speech};

const LOG: &str = "velody.actions";
const MAX_COMMANDS: usize = 64;
const MAX_RESULTS: usize = 256;
/// So many of the lines of the line before go on into the new one.
const LINES_KEPT: usize = 12;
/// Between two looks of the observer at his tabs.
const OBSERVE_S: f64 = 30.0;
/// What the screen is not told of an answer that has drawn nothing by itself.
const NOT_DRAWN: [&str; 11] = ["music", "song", "clear", "approve", "reject", "agent", "job", "allow", "dev", "archive", "navigate"];

/// A command that waits, until when it is worth doing. It is known again by the `Rc`, as Python knows its tuple by `is`.
pub type Entry = Rc<(f64, Command)>;

/// Of `Actions`, what only this slice reads and writes.
#[derive(Default)]
pub struct State {
    /// Late results by device, until when each is worth telling.
    pub late: HashMap<String, VecDeque<(f64, Tell)>>,
    /// Commands that wait for a phone, by device and then by their key, in the order given.
    pub commands: HashMap<String, IndexMap<String, Entry>>,
    /// One `_drain` for each device at a time.
    pub drains: HashMap<String, Turnstile>,
}

impl State {
    /// `_queue_command`: `act` waits under `key` for a phone of `device`, in place of what waited under it.
    fn keep_command(&mut self, device: &str, key: &str, until: f64, act: Command, now: f64) {
        if until <= now {
            return;
        }
        let pending = self.commands.entry(device.to_owned()).or_default();
        pending.retain(|_, entry| entry.0 > now);
        pending.shift_remove(key);
        if pending.len() >= MAX_COMMANDS {
            // songs that are only queued give way first
            let oldest = pending.keys().position(|key| key.starts_with("queue:")).unwrap_or(0);
            pending.shift_remove_index(oldest);
        }
        pending.insert(key.to_owned(), Rc::new((until, act)));
    }

    fn forget_command(&mut self, device: &str, key: &str) {
        if let Some(pending) = self.commands.get_mut(device) {
            pending.shift_remove(key);
        }
    }

    /// The command that is done next; what is stale goes.
    fn first_command(&mut self, device: &str, now: f64) -> Option<(String, Entry)> {
        let pending = self.commands.get_mut(device)?;
        while pending.first().is_some_and(|(_, entry)| now >= entry.0) {
            pending.shift_remove_index(0);
        }
        pending.first().map(|(key, entry)| (key.clone(), Rc::clone(entry)))
    }

    /// Whether `entry` still waits under `key`.
    fn waits(&self, device: &str, key: &str, entry: &Entry) -> bool {
        self.commands.get(device).and_then(|pending| pending.get(key)).is_some_and(|held| Rc::ptr_eq(held, entry))
    }

    /// What was asked of a device is out of date: its commands go, but for the update of the app, and, unless he ends
    /// the `conversation`, what she was to say.
    fn drop_asked(&mut self, device: &str, conversation: bool) {
        if let Some(pending) = self.commands.get_mut(device) {
            pending.retain(|key, _| key == "app_update" || !conversation && key == "speech");
        }
    }

    /// A result for a phone that is not there.
    fn keep_late(&mut self, device: &str, tell: Tell, keep: f64, now: f64) {
        let results = self.late.entry(device.to_owned()).or_default();
        results.retain(|(until, old)| *until > now && !Rc::ptr_eq(old, &tell));
        if results.len() >= MAX_RESULTS {
            results.pop_front();
        }
        results.push_back((now + keep, tell));
    }

    fn next_late(&mut self, device: &str) -> Option<(f64, Tell)> {
        let results = self.late.get_mut(device)?;
        let next = results.pop_front();
        if results.is_empty() {
            self.late.remove(device);
        }
        next
    }
}

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct Context {
    /// The location last written to the state.
    pub location: Option<serde_json::Map<String, serde_json::Value>>,
    /// The phone has said that there is none.
    pub location_off: bool,
    /// One answer speaks at a time.
    pub floor: Turnstile,
}

/// The connectors of his Claude account (`company_read.py`, slice W3): nothing can make one yet.
#[derive(Debug)]
pub enum Connectors {}

impl Connector for Connectors {
    fn there(&self, _of: Of) -> bool {
        match *self {}
    }

    async fn look(&self, _of: Of) {
        match *self {}
    }

    async fn events(&self, _first: DateTime, _last: DateTime) -> Result<Vec<Map<String, Value>>, CalendarError> {
        match *self {}
    }

    async fn mails(&self, _asked: &Search) -> Result<Mails, CalendarError> {
        match *self {}
    }

    async fn mail(&self, _id: &str) -> Result<Mail, CalendarError> {
        match *self {}
    }

    async fn ask(&self, _tool: &str, _inputs: Vec<Value>) -> Result<Vec<Vec<Map<String, Value>>>, CalendarError> {
        match *self {}
    }
}

/// `means.reads_company`, for the calendar.
pub(super) fn reads_company(core: &Core) -> bool {
    Settings { path: &core.config.means_file }.reads_company("calendar")
}

/// `company_calendar.Diary()`: of his account, through Velody's own sign-in or the connectors of Claude.
fn company_diary(_core: &Rc<Core>) -> Rc<Diary> {
    not_yet("W3", "company_read's connectors")
}

/// `load_state`: what was kept from the last time.
fn load_state(path: &Path) -> Map<String, Value> {
    let kept: Result<Map<String, Value>, io::Error> = match std::fs::read(path) {
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Map::new(),
        Err(why) => Err(why),
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::from),
    };
    log::spared("what was kept from the last time", false, kept).unwrap_or_default()
}

/// Writes `state`, the state or what it is to become, as a whole, so that a reader finds the old one or the new one. It
/// is his alone. It does not wait for the disk, for it is called on the loop thread: [`sync_state_file`] does.
///
/// # Errors
/// When the file cannot be written.
pub fn save_state(actions: &Actions, state: &Map<String, Value>) -> io::Result<()> {
    write_state(&actions.core.config.state_file, state)
}

fn write_state(path: &Path, state: &Map<String, Value>) -> io::Result<()> {
    sys::replace_file_unsynced(path, 0o600, num::json_dumps_object(state).as_bytes())
}

fn save(actions: &ActionsRef) {
    let held = actions.borrow();
    log::spared("what is to be kept", false, save_state(&held, &held.state));
}

/// Whether what is at `path` is what is on the disk, once it has been made to be (`_sync_state_file`).
///
/// # Errors
/// When it cannot be asked.
pub async fn sync_state_file(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let path = path.to_owned();
    sys::blocking(move || {
        let file = std::fs::File::open(&path)?;
        file.sync_all()?;
        let inode = file.metadata()?.ino();
        drop(file);
        if let Some(folder) = path.parent() {
            std::fs::File::open(folder)?.sync_all()?;
        }
        Ok(inode == std::fs::metadata(&path)?.ino())
    })
    .await
    .map_err(io::Error::other)?
}

impl Actions {
    /// `__init__`: what was kept from the last time is read. What is optional of the Python is set by who has it.
    #[must_use]
    pub fn new(core: Rc<Core>, stage: Rc<StageLink>) -> Self {
        let state = load_state(&core.config.state_file);
        let repairs = Arc::new(Repairs::new(&core.config.repairs_file));
        Self {
            core,
            repairs,
            stage,
            observer: None,
            devloop: None,
            navigator: Navigator::new(),
            queue: None,
            diary: None,
            state,
            phones: IndexMap::new(),
            prepared: HashMap::new(),
            generation: HashMap::new(),
            changes: Vec::new(),
            work_open: Default::default(),
            prs: HashMap::new(),
            songs_due: HashMap::new(),
            ready: HashMap::new(),
            lessons: Vec::new(),
            playlist: 0,
            background: Rc::new(Tasks::new(&Cancel::new())),
            acted: Default::default(),
            replaced: Default::default(),
            handed: HashMap::new(),
            shown: HashMap::new(),
            making: Default::default(),
            phones_own: State::default(),
            turn: turn::State::default(),
            find: find::State::default(),
            asking: Default::default(),
            queue_own: queue::State::default(),
            songs: songs::State::default(),
            dev: dev::State::default(),
        }
    }
}

/// `Actions.spawn`: work that outlives the request which started it. `work` is called at once.
pub(super) fn spawn<F>(actions: &ActionsRef, name: &'static str, work: impl FnOnce(ActionsRef) -> F) -> Task
where
    F: Future<Output = Result<(), Stop>> + 'static,
{
    let background = Rc::clone(&actions.borrow().background);
    let at_work = Rc::clone(actions);
    background.spawn(name, move |_| work(at_work))
}

/// `asyncio.to_thread`: a cancel of whoever waits leaves `work` running to its end.
async fn apart<T: 'static>(actions: &ActionsRef, name: &'static str, work: impl Future<Output = T> + 'static) -> Result<T, Stop> {
    let done = Rc::new(RefCell::new(None));
    let into = Rc::clone(&done);
    let task = spawn(actions, name, move |_| async move {
        *into.borrow_mut() = Some(work.await);
        Ok(())
    });
    spawn::wait(task.done()).await?;
    done.borrow_mut().take().ok_or_else(|| Stop::Failed(format!("{name} came to nothing").into()))
}

fn core_of(actions: &ActionsRef) -> Rc<Core> {
    Rc::clone(&actions.borrow().core)
}

fn stage_of(actions: &ActionsRef) -> Rc<StageLink> {
    Rc::clone(&actions.borrow().stage)
}

fn device_of(phone: &PhoneRef) -> String {
    phone.borrow().device.clone()
}

/// The newest line of the device of `phone`, `None` when none is known.
fn newest(actions: &ActionsRef, device: &str) -> Option<PhoneRef> {
    actions.borrow().phones.get(device).map(Rc::clone)
}

/// Whether no newer line has taken the place of this one.
fn current(actions: &ActionsRef, phone: &PhoneRef) -> bool {
    newest(actions, &phone.borrow().device).is_none_or(|newest| Rc::ptr_eq(&newest, phone))
}

fn generation(actions: &ActionsRef, device: &str) -> u64 {
    actions.borrow().generation.get(device).copied().unwrap_or(0)
}

pub(super) fn why(stop: Stop) -> Box<dyn std::error::Error + Send + Sync> {
    match stop {
        Stop::Cancelled => "it was stopped".into(),
        Stop::Failed(why) => why,
    }
}

async fn quick(actions: &ActionsRef, prompt: &str, max_tokens: u32, json_mode: bool) -> Result<String, Stop> {
    let core = core_of(actions);
    let messages = [json!({"role": "user", "content": prompt})];
    let call = async move { core.roles.call("quick", &messages, i64::from(max_tokens), json_mode).await };
    let reply = apart(actions, "a short answer", call).await?;
    Ok(reply.map_err(|why| Stop::Failed(why.message.into()))?.text)
}

/// A short answer of a model to `prompt`.
///
/// # Errors
/// When no model gives one.
pub async fn think(actions: &ActionsRef, prompt: &str, max_tokens: u32) -> Result<String, Stop> {
    let reply = quick(actions, prompt, max_tokens, false).await?;
    Ok(text::strip(&reply).to_owned())
}

/// # Errors
/// When no model gives an object.
pub async fn think_json(actions: &ActionsRef, prompt: &str, max_tokens: u32) -> Result<Map<String, Value>, Stop> {
    let reply = quick(actions, prompt, max_tokens, true).await?;
    Ok(serde_json::from_str(&reply)?)
}

/// Where he is, `None` when the phone has said that nobody may know.
#[must_use]
pub fn location(actions: &ActionsRef, phone: &PhoneRef) -> Option<Map<String, Value>> {
    let (fix, context) = {
        let phone = phone.borrow();
        let fix = phone.location.as_ref().filter(|fix| fix.get("lat").is_some_and(|lat| !lat.is_null()));
        (fix.cloned(), Rc::clone(&phone.context))
    };
    let Some(fix) = fix else {
        if context.borrow().phones.location_off {
            return None;
        }
        return actions.borrow().state.get("location").and_then(Value::as_object).cloned();
    };
    if context.borrow().phones.location.as_ref() != Some(&fix) {
        context.borrow_mut().phones.location = Some(fix.clone());
        // one without `lon` is not written down: the Python raises on it
        if let (Some(lat), Some(lon)) = (fix.get("lat"), fix.get("lon")) {
            let now = core_of(actions).clock.wall();
            actions.borrow_mut().state.insert("location".to_owned(), json!({"lat": lat, "lon": lon, "ts": now}));
            save(actions);
        }
    }
    Some(fix)
}

/// The phone says where he is, or, with `off`, that nobody may know.
fn outside(actions: &ActionsRef, phone: &PhoneRef, off: bool) {
    if !current(actions, phone) {
        return;
    }
    let (device, context) = {
        let phone = phone.borrow();
        (phone.device.clone(), Rc::clone(&phone.context))
    };
    let location = if off {
        phone.borrow_mut().location = None;
        {
            let mut context = context.borrow_mut();
            context.phones.location = None;
            context.phones.location_off = true;
        }
        if actions.borrow_mut().state.shift_remove("location").is_some_and(|kept| !kept.is_null()) {
            save(actions);
        }
        None
    } else {
        let location = phone.borrow().location.clone();
        if location.as_ref().is_some_and(|fix| !fix.is_empty()) {
            context.borrow_mut().phones.location_off = false;
        }
        location
    };
    stage_of(actions).outside(&device, location);
}

/// Puts the answer to `ask` on the phone's screen; returns its id.
pub fn show(actions: &ActionsRef, phone: &PhoneRef, ask: &str, mut what: ShowWhat) -> String {
    let device = {
        let phone = phone.borrow();
        what.guests |= phone.has_guests();
        phone.device.clone()
    };
    let optional = what.optional;
    let location = location(actions, phone);
    let moment = stage_of(actions).show(&device, ask, what, location);
    if !optional {
        actions.borrow_mut().shown.insert(device, moment.clone());
    }
    moment
}

/// A phone reconnects often; the conversation goes on in its new session.
fn phone_arrived(actions: &ActionsRef, phone: &PhoneRef) {
    let (core, diary) = {
        let held = actions.borrow();
        (Rc::clone(&held.core), held.diary.clone())
    };
    core.songs.warm(); // he may ask for a song
    if let Some(diary) = diary
        && reads_company(&core)
    {
        // or for his day, and that takes seconds
        spawn(actions, "diary warmed", move |_| async move {
            diary.warm().await;
            Ok(())
        });
    }
    let device = device_of(phone);
    let before = actions.borrow_mut().phones.insert(device.clone(), Rc::clone(phone));
    if let Some(before) = before.filter(|before| !Rc::ptr_eq(before, phone)) {
        let now = core.clock.mono();
        let (context, lines, asking) = {
            let before = before.borrow();
            let kept = now - before.last_active < LATE_S;
            let lines = before.transcript.get(before.transcript.len().saturating_sub(LINES_KEPT)..).unwrap_or_default();
            (kept.then(|| Rc::clone(&before.context)), kept.then(|| lines.to_vec()), before.question.is_some())
        };
        if let (Some(context), Some(lines)) = (context, lines) {
            let mut phone = phone.borrow_mut();
            phone.context = context;
            phone.transcript.splice(0..0, lines);
        }
        if asking {
            // the old line may not be known to be dead yet: the question goes on on this one
            spawn(actions, "question of the old line", move |_| async move { question::end_question(&before, None, None).await });
        }
    }
    let (waiting, devloop, kept, owed) = {
        let held = actions.borrow();
        let truthy = |key: &str| held.state.get(key).is_some_and(value::truthy);
        let waiting = held.phones_own.commands.contains_key(&device) || held.phones_own.late.contains_key(&device);
        (waiting, held.devloop.is_some(), truthy("dev_kept"), truthy("dev_owed"))
    };
    if waiting {
        let phone = Rc::clone(phone);
        spawn(actions, "catching up", move |actions| async move { catch_up(&actions, &phone).await });
    }
    if devloop {
        dev::watch_dev(actions);
        if kept {
            spawn(actions, "kept news laid", move |actions| async move { dev::lay_kept(&actions, &device).await });
        }
        if owed {
            spawn(actions, "news owed", |actions| async move { dev::tell_owed(&actions).await });
        }
    }
}

async fn catch_up(actions: &ActionsRef, phone: &PhoneRef) -> Result<(), Stop> {
    let device = device_of(phone);
    let lock = actions.borrow_mut().phones_own.drains.entry(device.clone()).or_default().clone();
    let _turn = spawn::wait(lock.enter()).await?;
    drain(actions, phone, &device).await
}

/// Does what waited for this phone, as long as it is the newest line of the device: commands first, then results.
async fn drain(actions: &ActionsRef, phone: &PhoneRef, device: &str) -> Result<(), Stop> {
    let clock = core_of(actions).clock.clone();
    loop {
        if !newest(actions, device).is_some_and(|newest| Rc::ptr_eq(&newest, phone)) || phone.borrow().closed {
            return Ok(());
        }
        let first = actions.borrow_mut().phones_own.first_command(device, clock.mono());
        if let Some((key, entry)) = first {
            match (entry.1)(Rc::clone(phone)).await {
                Ok(false) => {
                    if actions.borrow().phones_own.waits(device, &key, &entry) {
                        return Ok(()); // the line takes it no more: it waits for the next
                    }
                    continue;
                }
                Ok(true) => {}
                Err(Stop::Cancelled) => return Err(Stop::Cancelled),
                Err(Stop::Failed(why)) => tracing::error!(target: LOG, "late command failed: {why}"),
            }
            let mut held = actions.borrow_mut();
            if held.phones_own.waits(device, &key, &entry) {
                held.phones_own.forget_command(device, &key);
            }
            continue;
        }
        let next = {
            let mut held = actions.borrow_mut();
            held.phones_own.commands.remove(device);
            held.phones_own.next_late(device)
        };
        let Some((until, tell)) = next else { return Ok(()) };
        if clock.mono() < until {
            match tell(Rc::clone(phone)).await {
                Ok(()) => {}
                Err(Stop::Cancelled) => return Err(Stop::Cancelled),
                Err(Stop::Failed(why)) => tracing::error!(target: LOG, "late result failed: {why}"),
            }
        }
    }
}

/// What was asked of a device is out of date (`_invalidate`).
pub fn invalidate(actions: &ActionsRef, device: &str, conversation: bool) {
    let asked = {
        let mut held = actions.borrow_mut();
        let generation = held.generation.entry(device.to_owned()).or_default();
        *generation = generation.wrapping_add(1);
        held.state.get("podcasts_asked").and_then(|asked| asked.get(device)).is_some_and(value::truthy)
    };
    if asked {
        find::set_asked(actions, device, false);
    }
    actions.borrow_mut().phones_own.drop_asked(device, conversation);
}

/// Tells the device now, or keeps it for `keep` seconds until it is there.
///
/// # Errors
/// What telling it raises.
pub async fn deliver(actions: &ActionsRef, device: &str, tell: Tell, keep: f64) -> Result<(), Stop> {
    match newest(actions, device).filter(|session| !session.borrow().closed) {
        Some(session) => tell(session).await,
        None => {
            let now = core_of(actions).clock.mono();
            actions.borrow_mut().phones_own.keep_late(device, tell, keep, now);
            Ok(())
        }
    }
}

/// The session to answer: a phone that lost its line comes back in a new one, often before the old one is known to be
/// dead (`Actions.phone`).
#[must_use]
pub fn phone(actions: &ActionsRef, phone: &PhoneRef) -> PhoneRef {
    let newest = newest(actions, &phone.borrow().device).unwrap_or_else(|| Rc::clone(phone));
    let old = {
        let phone = phone.borrow();
        phone.closed || phone.last_active < newest.borrow().connected_at
    };
    if old { newest } else { Rc::clone(phone) }
}

/// Does `act` on the phone, or keeps it under `key` until it can.
///
/// # Errors
/// What doing it raises.
pub async fn hand(actions: &ActionsRef, phone: &PhoneRef, act: Command, keep: f64, key: &str) -> Result<(), Stop> {
    let device = device_of(phone);
    let at_first = generation(actions, &device);
    let clock = core_of(actions).clock.clone();
    let until = clock.mono() + keep;
    actions.borrow_mut().phones_own.forget_command(&device, key);
    let mut session = self::phone(actions, phone);
    while !session.borrow().closed {
        if act(Rc::clone(&session)).await? || at_first != generation(actions, &device) {
            return Ok(());
        }
        match newest(actions, &device) {
            Some(newest) if !Rc::ptr_eq(&newest, &session) => {
                if clock.mono() >= until {
                    return Ok(());
                }
                session = newest;
            }
            _ => break,
        }
    }
    actions.borrow_mut().phones_own.keep_command(&device, key, until, act, clock.mono());
    Ok(())
}

/// `hand` of one message.
///
/// # Errors
/// What sending it raises.
pub async fn send(actions: &ActionsRef, phone: &PhoneRef, payload: String, keep: f64) -> Result<(), Stop> {
    let data: Map<String, Value> = serde_json::from_str(&payload)?;
    let field = |name: &str| data.get(name).ok_or_else(|| Stop::Failed(format!("a message without {name}").into()));
    let key = if data.get("type").is_some_and(|kind| kind == "music") {
        let action = value::str(field("action")?);
        if action == "play" || action == "stop" {
            invalidate(actions, &device_of(phone), false);
        }
        match action.as_str() {
            "pause" | "resume" => "transport".to_owned(),
            "queue" => {
                let id = field("track")?.get("id").ok_or_else(|| Stop::Failed("a track without id".into()))?;
                format!("queue:{}", value::str(id))
            }
            _ => action,
        }
    } else {
        value::str(field("type")?)
    };
    let act: Command = Rc::new(move |session| {
        let payload = payload.clone();
        Box::pin(async move { line::send_json(&session, payload).await })
    });
    hand(actions, phone, act, keep, &key).await
}

/// One answer speaks to this device at a time.
#[must_use]
pub fn floor(phone: &PhoneRef) -> Turnstile {
    phone.borrow().context.borrow().phones.floor.clone()
}

/// Says `text`; false when the phone went away before all of it was said.
///
/// # Errors
/// What speaking raises.
pub async fn tell(actions: &ActionsRef, phone: &PhoneRef, text: &str, passing: bool) -> Result<bool, Stop> {
    let voice = Voice::new(actions, phone, VoiceHow { passing, keep: true, waits: false, quiet: None });
    for sentence in core_of(actions).phrases.sentences(text) {
        voice.add(&sentence);
    }
    voice.done().await
}

/// What the phone did not hear is kept for when it is back. Small talk, the time or the weather of a while ago
/// (`passing`) is no news to a boss who comes back later.
///
/// # Errors
/// What telling it raises.
pub async fn missed(actions: &ActionsRef, phone: &PhoneRef, words: &str, passing: bool) -> Result<(), Stop> {
    let (at_work, words): (ActionsRef, Rc<str>) = (Rc::clone(actions), words.into());
    if passing {
        let act: Command = Rc::new(move |back| {
            let (actions, words) = (Rc::clone(&at_work), Rc::clone(&words));
            Box::pin(async move { tell(&actions, &back, &words, passing).await })
        });
        hand(actions, phone, act, HANDED_S, "speech").await
    } else {
        let later: Tell = Rc::new(move |back| {
            let (actions, words) = (Rc::clone(&at_work), Rc::clone(&words));
            Box::pin(async move { tell(&actions, &back, &words, passing).await.map(drop) })
        });
        deliver(actions, &device_of(phone), later, LATE_S).await
    }
}

/// The answer of `turn` on the screen, beside the words. What was looked up has drawn it already; the answer adds to
/// that.
pub fn present(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, screen: &Value, said: &str) {
    let private_until = phone.borrow().context.borrow().private_until.unwrap_or(0.0);
    if turns::confides_mail(core_of(actions).clock.wall(), private_until) {
        return;
    }
    let screen = screen.as_object().filter(|screen| !screen.is_empty());
    let data = screen.and_then(|screen| screen.get("data")).and_then(Value::as_object).filter(|data| !data.is_empty());
    let (moment, template) = {
        let turn = turn.borrow();
        (turn.moment.clone(), turn.rule.template.clone())
    };
    if !moment.is_empty() {
        if let Some(data) = data {
            stage_of(actions).facts(&moment, data, dev::confides(actions, phone));
        }
    } else if screen.is_some() || !NOT_DRAWN.contains(&template.as_str()) {
        let private = dev::confides(actions, phone);
        let asked = screen.and_then(|screen| screen.get("ask")).filter(|ask| !private && value::truthy(ask)).map(value::str);
        let ask: String = asked.unwrap_or_else(|| turn.borrow().rule.ask.clone()).chars().take(300).collect();
        let data = data.cloned().or_else(|| (template != "chat").then(|| Map::from_iter([("answer".to_owned(), Value::from(said))])));
        show(actions, phone, &ask, ShowWhat { data, optional: screen.is_none(), private, ..ShowWhat::default() });
    }
}

/// The boss's words as he meant them, for the caption: spacing, spelling and misheard names fixed.
async fn polish(actions: &ActionsRef, said: &str, turns: Vec<(Role, String)>) -> Result<String, Stop> {
    let lines: Vec<(String, Line)> =
        turns.into_iter().map(|(role, text)| (role.as_str().to_owned(), Line { text, heard: None, told: None, given: true })).collect();
    let history = talk::history(&core_of(actions).phrases, &lines, 0);
    let prompt = format!(
        "최근 대화:\n{history}\n\n음성 인식이 받아 적은 보스의 말: {said}\n\
         보스가 실제로 한 말로 다듬어라. 띄어쓰기, 맞춤법, 문장부호를 고치고 앞뒤 대화와 가수·곡·앱·탭 이름, 비서의 이름 벨로디('멜로디', '벨로지'처럼 잘못 들린다)에 비추어 \
         잘못 들린 단어만 바로잡는다. 뜻을 바꾸거나 말을 보태거나 빼지 않는다. 다듬은 문장 하나만 쓴다."
    );
    let mended = think(actions, &prompt, 120).await?;
    Ok(mended.trim_matches('"').to_owned())
}

/// What the phone reports of the song it plays.
fn playback(actions: &ActionsRef, phone: &PhoneRef, data: &Map<String, Value>) -> Result<(), Stop> {
    if !current(actions, phone) {
        return Ok(());
    }
    let context = Rc::clone(&phone.borrow().context);
    let listed = data.get("playlist").filter(|listed| value::truthy(listed));
    let playing = data.get("playing").is_some_and(value::truthy);
    let forget_report = !playing || !data.contains_key("remaining");
    let playlist: Option<PlaylistRef> = context.borrow().playlist.clone();
    match playlist {
        Some(playlist) => {
            let mut playlist = playlist.borrow_mut();
            let token = playlist.token.as_deref();
            if listed.is_some_and(|listed| token.is_none_or(|token| listed.as_str() != Some(token))) {
                return Ok(());
            }
            if forget_report {
                playlist.report = None;
            }
        }
        None => {
            let mut held = actions.borrow_mut();
            let kept = held.state.get_mut("playlist").and_then(Value::as_object_mut);
            let token = kept.as_ref().and_then(|kept| kept.get("token"));
            if listed.is_some_and(|listed| Some(listed) != token) {
                return Ok(());
            }
            if forget_report && let Some(kept) = kept {
                kept.shift_remove("report");
            }
        }
    }
    if !playing {
        return Ok(());
    }
    context.borrow_mut().played_at = core_of(actions).clock.wall();
    let track_id = data.get("track_id");
    let next_id = data.get("next_id");
    play::on_playback(actions, phone, track_id.and_then(Value::as_str), next_id.and_then(Value::as_str))?;
    let Some(playlist) = context.borrow().playlist.clone() else { return Ok(()) };
    if data.contains_key("remaining") {
        let reported = (track_id.cloned().unwrap_or(Value::Null), next_id.cloned().unwrap_or(Value::Null));
        playlist.borrow_mut().report = Some(reported);
        play::continue_local(actions, phone, data);
    }
    let Some(next) = next_id.filter(|next| value::truthy(next)) else { return Ok(()) };
    let ahead = {
        let playlist = playlist.borrow();
        if next.as_str().is_some_and(|next| playlist.up_next.as_deref() == Some(next)) {
            return Ok(());
        }
        playlist.tracks.iter().find(|track| track.borrow().get("id") == Some(next)).map(Rc::clone)
    };
    if let Some(ahead) = ahead {
        playlist.borrow_mut().up_next = next.as_str().map(str::to_owned);
        play::stage_local(actions, phone, ahead, false);
    }
    Ok(())
}

/// A message of the phone that the actions take.
async fn on_control(actions: &ActionsRef, phone: &PhoneRef, data: Map<String, Value>) -> Result<(), Stop> {
    let kind = data.get("type").and_then(Value::as_str).unwrap_or_default();
    let flag = |name: &str| data.get(name).is_some_and(value::truthy);
    match kind {
        "hello" => {
            phone_arrived(actions, phone);
            let off = data.contains_key("location") && phone.borrow().location.as_ref().is_none_or(Map::is_empty);
            outside(actions, phone, off);
            navigation::phone_arrived(actions, phone, &data);
        }
        "location" => {
            // on the way the map covers the sky
            if flag("off") || !navigation::on_the_way(actions, &device_of(phone)) {
                outside(actions, phone, flag("off"));
            }
            navigation::position(actions, phone, &data);
        }
        "navigation" => {
            if !flag("on") && current(actions, phone) {
                navigation::stop(actions, &device_of(phone));
            }
        }
        "playback" => playback(actions, phone, &data)?,
        "goodbye" | "cancel" | "set_mode" => {
            if current(actions, phone) {
                invalidate(actions, &device_of(phone), true);
                {
                    let context = Rc::clone(&phone.borrow().context);
                    let mut context = context.borrow_mut();
                    context.music_request = context.music_request.saturating_add(1);
                }
                match kind {
                    "goodbye" => play::clear_stage(actions, phone, false, false),
                    "cancel" => dev::drop_unfinished(actions, phone),
                    _ => {}
                }
            }
        }
        "music" => {
            if data.get("action").is_some_and(|action| action == "stop") && current(actions, phone) {
                songs::silence(actions, phone, true)?;
            }
        }
        // takes seconds; the phone link must go on
        "models" | "set_model" => {
            let phone = Rc::clone(phone);
            spawn(actions, "models answered", move |actions| async move { answer_models(&actions, &phone, &data).await });
        }
        _ if CONNECTING.contains(&kind) => {
            let phone = Rc::clone(phone);
            spawn(actions, "connectors answered", move |_| async move { answer_connectors(&phone, &data).await });
        }
        _ => {}
    }
    Ok(())
}

async fn answer_models(actions: &ActionsRef, phone: &PhoneRef, data: &Map<String, Value>) -> Result<(), Stop> {
    let models = Arc::clone(&core_of(actions).models);
    let named = |name: &str| data.get(name).and_then(Value::as_str).unwrap_or_default();
    let error =
        if data.get("type").is_some_and(|kind| kind == "set_model") { models.choose(named("slot"), named("id")).await? } else { None };
    let items = serde_json::to_value(&*models.catalog().await?)?;
    let roles = serde_json::to_value(model_choice::offered().collect::<Vec<_>>())?;
    let fields = [("items", items), ("roles", roles), ("current", Value::Object(models.current()?)), ("error", json!(error))];
    line::send_json(phone, msg("models", fields)).await?;
    Ok(())
}

async fn answer_connectors(phone: &PhoneRef, data: &Map<String, Value>) -> Result<(), Stop> {
    let (kind, what) = connectors_answer(&device_of(phone), data);
    line::send_json(phone, msg(&kind, what)).await?;
    Ok(())
}

/// `connectors.answer`: what the phone is told when he has opened the list or touched something there (slice O7).
fn connectors_answer(_device: &str, _data: &Map<String, Value>) -> (String, Map<String, Value>) {
    not_yet("O7", "connectors.answer")
}

fn stage_hands(me: &Weak<RefCell<Actions>>) -> StageHands {
    let (song, next, lesson, back, sing, support) = (me.clone(), me.clone(), me.clone(), me.clone(), me.clone(), me.clone());
    StageHands {
        on_song: Rc::new(move |device, track| {
            let actions = song.upgrade();
            Box::pin(async move {
                match actions {
                    Some(actions) => play::on_song(&actions, &device, track).await,
                    None => Ok(()),
                }
            })
        }),
        on_next: Rc::new(move |device, asks| {
            if let Some(actions) = next.upgrade() {
                play::on_next(&actions, &device, asks);
            }
        }),
        on_lesson: Rc::new(move |message| {
            if let Some(actions) = lesson.upgrade() {
                find::on_lesson(&actions, &message);
            }
        }),
        on_back: Rc::new(move || {
            if let Some(actions) = back.upgrade() {
                play::stage_is_back(&actions);
            }
        }),
        on_sing: Rc::new(move |device, moment| {
            if let Some(actions) = sing.upgrade() {
                play::on_sing(&actions, &device, &moment);
            }
        }),
        on_support: Rc::new(move |device, message| {
            if let Some(actions) = support.upgrade() {
                play::on_support(&actions, &device, &message);
            }
        }),
    }
}

fn build(core: &Rc<Core>) -> ActionsRef {
    let observer = log::spared("the observer of his tabs", false, RexObserver::start(core, OBSERVE_S).map_err(why));
    let devloop = log::spared("the development loop", false, DevLoop::new(core));
    let diary = company_diary(core);
    let queue = JobQueue::new(core.config.state_file.with_file_name("job-queue.json"), core.config.queue_port);
    Rc::new_cyclic(|me| {
        let stage = StageLink::new(&core.config.stage_url, stage_hands(me));
        let mut actions = Actions::new(Rc::clone(core), stage);
        actions.observer = observer;
        actions.devloop = devloop;
        actions.queue = Some(queue);
        actions.diary = Some(diary);
        RefCell::new(actions)
    })
}

/// What `deps.on_start` of the Python does.
fn start(actions: &ActionsRef) {
    let core = core_of(actions);
    stage_of(actions).start();
    spawn(actions, "queue followed", |actions| async move { queue::follow_queue(&actions).await });
    let at_work = Rc::clone(&core);
    // her first words to people do not wait for it
    spawn(actions, "her voice to people", move |_| async move { speech::voice(&at_work).await });
    for job in agent_jobs::load(&core) {
        // they went on while the gateway was away
        spawn(actions, "job followed", move |actions| async move { jobs::follow(&actions, job, "").await });
    }
    let models = Arc::clone(&core.models);
    // the first look at the list is slow
    spawn(actions, "list of models", move |_| async move {
        models.catalog().await?;
        Ok(())
    });
    spawn(actions, "repairs offered", |actions| async move { play::offer_repairs(&actions).await });
    spawn(actions, "changes coordinated", |actions| async move { dev::coordinate(&actions).await });
    spawn(actions, "time kept", |actions| async move { jobs::keep_time(&actions).await });
}

/// Fills `deps` with what the actions do (`install`). `Actions` needs the gateway, so it is built when `on_start` is
/// called, before any line is taken, or by whatever of these a phone calls first.
///
/// # Errors
/// When what was said before cannot be opened to be searched.
pub fn install(deps: &mut Deps, config: &Config, clock: &Clock) -> velody_store::Result<()> {
    fn built(slot: &OnceCell<ActionsRef>, core: &Rc<Core>) -> ActionsRef {
        Rc::clone(slot.get_or_init(|| build(core)))
    }
    fn of_phone(slot: &OnceCell<ActionsRef>, phone: &PhoneRef) -> ActionsRef {
        let core = Rc::clone(&phone.borrow().core);
        built(slot, &core)
    }
    let slot: Rc<OnceCell<ActionsRef>> = Rc::default();
    let at = Rc::clone(&slot);
    deps.on_start = Some(Box::new(move |core| start(&built(&at, core))));
    let at = Rc::clone(&slot);
    deps.on_user_text = Some(Rc::new(move |phone, said| {
        let actions = of_phone(&at, &phone);
        Box::pin(async move { turn::on_user_text(&actions, &phone, &said).await })
    }));
    let at = Rc::clone(&slot);
    deps.on_control = Some(Rc::new(move |phone, data| {
        let actions = of_phone(&at, &phone);
        Box::pin(async move { on_control(&actions, &phone, data).await })
    }));
    let at = Rc::clone(&slot);
    deps.polish = Some(Rc::new(move |said, turns| match at.get().map(Rc::clone) {
        Some(actions) => Box::pin(async move { polish(&actions, &said, turns).await }),
        None => Box::pin(future::ready(Err(Stop::Failed("the actions are not built yet".into())))),
    }));
    let at = Rc::clone(&slot);
    // the stage's own line: fire and forget
    deps.to_stage = Some(Rc::new(move |message| {
        if let Some(actions) = at.get() {
            stage_of(actions).forward(message);
        }
    }));
    let at = Rc::clone(&slot);
    deps.support = Some(Rc::new(move |phone| {
        let actions = of_phone(&at, phone);
        Support::new(&core_of(&actions), &stage_of(&actions), phone)
    }));
    if deps.memory.is_some() {
        // what was said before; the present talk, which everybody has at hand, is no memory yet
        let earlier = Arc::new(Recall::new(&config.memory_db, &config.support_db, &config.recall_db)?);
        let (senses, clock) = (Arc::new(Senses::from_env()), clock.clone());
        deps.recall = Some(Rc::new(move |question, most| {
            let (earlier, senses, before) = (Arc::clone(&earlier), Arc::clone(&senses), clock.wall() - 120.0);
            Box::pin(async move { recalled(earlier, senses, question, most, before).await })
        }));
    }
    Ok(())
}

/// What was said before `before` that may answer `question`; nothing when it cannot be searched. The search goes on in its
/// thread when the asker has left, as Python's does.
async fn recalled(
    earlier: Arc<Recall>,
    senses: Arc<Senses>,
    question: String,
    most: usize,
    before: f64,
) -> Result<Vec<Map<String, Value>>, Stop> {
    let on_loop = tokio::runtime::Handle::current();
    let search = sys::blocking(move || {
        earlier.find(&question, most, Some(before), |texts, question, within| {
            on_loop.block_on(senses.mean(texts, question, within)).map_err(|why| {
                let words = why.to_string();
                if why.letters_must_do() { NoMeaning::Letters(words) } else { NoMeaning::Failed(words) }
            })
        })
    });
    let found = match spawn::wait(search).await? {
        Ok(Ok(found)) => found,
        Ok(Err(why)) => {
            tracing::error!(target: LOG, "nothing recalled: {}", why.as_python().0);
            Vec::new()
        }
        Err(why) => {
            tracing::error!(target: LOG, "nothing recalled: {why}");
            Vec::new()
        }
    };
    let object = |Found { when, what, words }| {
        Map::from_iter([("when", when), ("what", what.to_owned()), ("words", words)].map(|(key, said)| (key.to_owned(), said.into())))
    };
    Ok(found.into_iter().map(object).collect())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use velody_store::memory::Memory;

    use super::*;

    fn command(ran: &Rc<Cell<u32>>) -> Command {
        let ran = Rc::clone(ran);
        Rc::new(move |_| {
            ran.set(ran.get().wrapping_add(1));
            Box::pin(future::ready(Ok(true)))
        })
    }

    fn keys(state: &State) -> Vec<&str> {
        state.commands.get("phone").into_iter().flat_map(IndexMap::keys).map(String::as_str).collect()
    }

    /// The search runs in a thread and asks the senses on the loop. When they hang up, the letters find what was said, and
    /// what stands in the present talk is not told again.
    #[tokio::test(flavor = "current_thread")]
    async fn what_was_said_before_is_found_by_its_letters_when_the_senses_hang_up() {
        let folder = std::env::temp_dir().join(format!("velody-recall-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        let memory = Memory::new(folder.join("memory.db")).expect("a memory");
        for (said, at) in [("부산 출장은 다음 주 화요일로 옮겼어", 1000.0), ("부산 출장 가방을 챙겨야 해", 5000.0)]
        {
            memory.record(velody_logic::memory::Role::User, said, "s", "", at).expect("written");
        }
        let earlier = Recall::new(folder.join("memory.db"), folder.join("support.db"), folder.join("recall.db")).expect("opened");
        let away = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let url = format!("http://{}", away.local_addr().expect("an address"));
        let asked = Cell::new(0);
        let hang_up = async {
            while let Ok((line, _)) = away.accept().await {
                asked.set(asked.get() + 1);
                drop(line);
            }
        };
        let search = recalled(Arc::new(earlier), Arc::new(Senses::at(url)), "부산 출장 언제야".to_owned(), 8, 3000.0);
        let found = tokio::select! { found = search => found, () = hang_up => Err(Stop::Cancelled) }.expect("not cancelled");
        std::fs::remove_dir_all(&folder).expect("removed");
        assert!(asked.get() > 0, "the senses were asked");
        let words: Vec<_> = found.iter().map(|one| one["words"].as_str().unwrap_or_default()).collect();
        assert!(words.len() == 1 && words[0].contains("화요일로 옮겼어"), "{words:?}");
    }

    #[test]
    fn a_command_replaces_the_one_of_its_kind_and_a_full_list_drops_queued_songs_first() {
        let (mut state, ran) = (State::default(), Rc::new(Cell::new(0)));
        state.keep_command("phone", "play", 10.0, command(&ran), 0.0);
        state.keep_command("phone", "speech", 10.0, command(&ran), 0.0);
        state.keep_command("phone", "play", 10.0, command(&ran), 0.0);
        assert_eq!(keys(&state), ["speech", "play"], "the newer one goes to the end");
        for n in 0..MAX_COMMANDS - 2 {
            state.keep_command("phone", &format!("queue:{n}"), 10.0, command(&ran), 0.0);
        }
        state.keep_command("phone", "stop", 10.0, command(&ran), 0.0);
        assert_eq!(state.commands["phone"].len(), MAX_COMMANDS);
        assert_eq!(keys(&state)[..3], ["speech", "play", "queue:1"]);
        state.keep_command("phone", "late", 1.0, command(&ran), 2.0);
        assert!(!keys(&state).contains(&"late"), "what is stale when it is given is not kept");
    }

    #[test]
    fn stale_commands_are_not_done_and_a_goodbye_keeps_only_the_update() {
        let (mut state, ran) = (State::default(), Rc::new(Cell::new(0)));
        state.keep_command("phone", "play", 5.0, command(&ran), 0.0);
        state.keep_command("phone", "speech", 20.0, command(&ran), 0.0);
        state.keep_command("phone", "app_update", 20.0, command(&ran), 0.0);
        let (first, entry) = state.first_command("phone", 6.0).expect("one that is not stale");
        assert_eq!(first, "speech");
        state.keep_command("phone", "speech", 20.0, command(&ran), 6.0);
        assert!(!state.waits("phone", "speech", &entry), "another one stands in its place now");
        state.keep_command("phone", "volume", 20.0, command(&ran), 6.0);
        state.drop_asked("phone", false);
        assert_eq!(keys(&state), ["app_update", "speech"], "what she was to say stays while he goes on");
        state.drop_asked("phone", true);
        assert_eq!(keys(&state), ["app_update"]);
    }

    #[test]
    fn a_late_result_is_kept_once_and_the_oldest_gives_way() {
        let mut state = State::default();
        let tell = || -> Tell { Rc::new(|_| Box::pin(future::ready(Ok(())))) };
        let (first, second) = (tell(), tell());
        state.keep_late("phone", Rc::clone(&first), 100.0, 0.0);
        state.keep_late("phone", Rc::clone(&second), 100.0, 0.0);
        state.keep_late("phone", Rc::clone(&first), 100.0, 1.0);
        assert_eq!(state.late["phone"].len(), 2, "the same news twice is one");
        assert!(Rc::ptr_eq(&state.late["phone"][0].1, &second));
        for _ in 0..MAX_RESULTS {
            state.keep_late("phone", tell(), 100.0, 2.0);
        }
        assert_eq!(state.late["phone"].len(), MAX_RESULTS);
        assert!(state.late["phone"].iter().all(|(_, kept)| !Rc::ptr_eq(kept, &first) && !Rc::ptr_eq(kept, &second)));
        while state.next_late("phone").is_some() {}
        assert!(!state.late.contains_key("phone"), "nothing is left to catch up on");
    }

    #[test]
    fn the_state_is_read_back_as_it_was_written_and_is_his_alone() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("velody-state-{}", std::process::id()));
        let path = folder.join("state.json");
        assert!(load_state(&path).is_empty(), "nothing was kept yet");
        let state: Map<String, Value> =
            serde_json::from_str(r#"{"location": {"lat": 37.5, "lon": 127.0, "ts": 1.5}, "lessons": [{"title": "별"}]}"#).expect("json");
        write_state(&path, &state).expect("written");
        let written = std::fs::read_to_string(&path).expect("the file");
        assert_eq!(written, r#"{"location": {"lat": 37.5, "lon": 127.0, "ts": 1.5}, "lessons": [{"title": "별"}]}"#);
        assert_eq!(std::fs::metadata(&path).expect("the file").permissions().mode() & 0o777, 0o600);
        assert_eq!(load_state(&path), state);
        sys::replace_file(&path, 0o600, b"{\"cut").expect("written");
        assert!(load_state(&path).is_empty(), "a file that cannot be read is left out, not fatal");
        std::fs::remove_dir_all(folder).expect("removed");
    }
}
