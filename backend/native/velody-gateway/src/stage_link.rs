//! G19, the line to the stage server, which writes the phone's screen (`stage_link.py`). What is said on it and what
//! becomes of a message that waits for it is `velody_logic::stage_link`; here are the line itself and who waits on it.
//!
//! Everything sent is fire and forget: a stage that is down or slow never delays speech. The line reopens by itself, for
//! ever. Needs nothing but the frame.

use std::cell::RefCell;
use std::collections::HashMap;
use std::pin::pin;
use std::rc::Rc;

use futures_util::future::{Either, select};
use serde_json::{Map, Value, json};
use velody_logic::stage_link::{self, Lookups, Message, Outbox, RETRY_S, Received, Showing, Sound, Speech, received};
use velody_out::net::{OutError, WsClient, WsMessage, WsReq, ws_connect};
use velody_serve::{Cancel, Clock, Ids, Queue, Stop, WhenFull};

use crate::device::Track;
use crate::passed::{ShowWhat, StageHands};
use crate::promise::Promise;
use crate::spawn::{self, Tasks};

/// The logger of `stage_link.py`.
const LOG: &str = "velody.stage";
/// `websockets.connect(url, max_size=2**24, open_timeout=5)`, with the library's own pings and close.
const OPEN_S: f64 = 5.0;
const PING_S: f64 = 20.0;
const CLOSE_S: f64 = 10.0;
const MOST_BYTES: usize = 1 << 24;

/// What has been found for one who waits, `None`: there will be nothing.
type Found = Rc<Promise<Option<Value>>>;

/// The one line to the stage server.
#[derive(Debug)]
pub struct StageLink {
    line: Rc<Line>,
    tasks: Tasks,
}

struct Line {
    url: String,
    hands: StageHands,
    clock: Clock,
    ids: Ids,
    state: RefCell<State>,
    /// Something waits to be written.
    wake: Queue<()>,
}

impl std::fmt::Debug for Line {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Line")
    }
}

#[derive(Default)]
struct State {
    started: bool,
    connected: bool,
    outbox: Outbox,
    /// How many messages have left the outbox otherwise than by being written: whoever writes the first one knows by it
    /// whether that one is still the first.
    left: u64,
    lookups: Lookups,
    /// One for each of `lookups`; who waits holds it also when it has been forgotten here.
    found: HashMap<String, Found>,
}

impl State {
    /// Those who wait hear what has become of what they wait for.
    fn tell(&mut self) {
        let lookups = &self.lookups.0;
        self.found.retain(|moment, found| match lookups.iter().find(|(one, _)| one == moment) {
            Some((_, data)) => {
                if let (Some(data), None) = (data, found.get()) {
                    found.set(Some(data.clone()));
                }
                true
            }
            None => {
                found.set(None);
                false
            }
        });
    }

    /// Changes the outbox, counting what leaves it.
    fn outbox<T>(&mut self, coming: usize, change: impl FnOnce(&mut Outbox, &mut Lookups) -> T) -> T {
        let before = self.outbox.0.len().saturating_add(coming);
        let out = change(&mut self.outbox, &mut self.lookups);
        let gone = before.saturating_sub(self.outbox.0.len());
        self.left = self.left.wrapping_add(gone as u64);
        self.tell();
        out
    }

    fn settle(&mut self, moment: &str, data: Option<Value>) {
        self.lookups.settle(moment, data);
        self.tell();
    }

    fn wait_for(&mut self, moment: &str) {
        self.found.insert(moment.to_owned(), Found::default());
    }

    fn forget(&mut self, moment: &str) {
        self.lookups.0.retain(|(one, _)| one != moment);
        self.tell();
    }
}

/// Why the talk on one line ended, when the stage did not simply close it.
enum Broke {
    Stop(Stop),
    Line(String),
}

impl From<velody_serve::Cancelled> for Broke {
    fn from(cancelled: velody_serve::Cancelled) -> Self {
        Self::Stop(cancelled.into())
    }
}

impl From<OutError> for Broke {
    fn from(why: OutError) -> Self {
        Self::Line(why.to_string())
    }
}

impl StageLink {
    #[must_use]
    pub fn new(url: &str, hands: StageHands) -> Rc<Self> {
        let line = Line {
            url: url.to_owned(),
            hands,
            clock: Clock::system(),
            ids: Ids::Random,
            state: RefCell::default(),
            wake: Queue::bounded(1),
        };
        Rc::new(Self { line: Rc::new(line), tasks: Tasks::new(&Cancel::new()) })
    }

    /// Begins to hold the line.
    pub fn start(&self) {
        if std::mem::replace(&mut self.line.state.borrow_mut().started, true) {
            return;
        }
        let line = Rc::clone(&self.line);
        self.tasks.spawn("stage line", |cancel| Box::pin(line.run(cancel)));
    }

    /// Whether the line is open.
    #[must_use]
    pub fn connected(&self) -> bool {
        self.line.state.borrow().connected
    }

    /// Puts an answer on the phone's screen and returns its id. With `look_up` the stage finds the facts itself;
    /// `looked_up` hands them to the voice. A place without `lat` or `lon` shows nothing, as Python raises on it.
    pub fn show(&self, device: &str, ask: &str, what: ShowWhat, location: Option<Map<String, Value>>) -> String {
        let moment = self.line.moment();
        if what.look_up {
            let mut state = self.line.state.borrow_mut();
            // only so many are kept: the ones that waited longest hear that there is nothing
            state.lookups.open(moment.clone());
            state.wait_for(&moment);
            state.tell();
        }
        let Some(location) = place_of(location.as_ref()) else { return moment };
        let choices = what.choices.iter().map(|button| json!({"label": button.label, "answer": button.answer})).collect();
        let what = Showing::Answer {
            data: what.data.map(Value::Object),
            look_up: what.look_up,
            choices,
            optional: what.optional,
            private: what.private,
            guests: what.guests,
        };
        self.line.send(Message::Show { id: moment.clone(), device: device.to_owned(), ask: ask.to_owned(), location, what });
        moment
    }

    /// Has a lesson prepared and returns its id; `wait` is what she has just said about it. `kept`: the key of one that
    /// has been given before and is to be given again; `before`: of one that he wants in another way.
    pub fn teach(&self, device: &str, ask: &str, wait: &str, location: Option<Map<String, Value>>, kept: &str, before: &str) -> String {
        let moment = self.line.moment();
        let Some(location) = place_of(location.as_ref()) else { return moment };
        let what = Showing::Lesson { lesson: true, wait: wait.to_owned(), kept: kept.to_owned(), before: before.to_owned() };
        self.line.send(Message::Show { id: moment.clone(), device: device.to_owned(), ask: ask.to_owned(), location, what });
        moment
    }

    /// She speaks to people who are there; returns the id of the screen.
    pub fn speech(&self, device: &str, to: &str, occasion: &str) -> String {
        let moment = self.line.moment();
        let speech = Speech::To { device: device.to_owned(), to: to.to_owned(), occasion: occasion.to_owned() };
        self.line.send(Message::Speech { id: moment.clone(), speech });
        moment
    }

    /// Says a message the gateway has written itself, such as a question that waits for him (`_send`).
    pub fn forward(&self, message: Value) {
        match serde_json::from_value(message) {
            Ok(message) => self.line.send(message),
            Err(_) => tracing::error!(target: LOG, "a message for the stage that is none"),
        }
    }

    /// The one thought of a speech that they are to remember.
    pub fn thought(&self, moment: &str, text: &str) {
        self.line.send(Message::Speech { id: moment.to_owned(), speech: Speech::Thought { thought: text.to_owned() } });
    }

    /// The lesson takes the screen now.
    pub fn begin(&self, moment: &str) {
        self.line.send(Message::Begin { id: moment.to_owned() });
    }

    /// The characters `first` to `last` of sentence `n` of a lesson sound in `wait` s, for `lasts` s.
    pub fn saying(&self, moment: &str, n: i64, first: usize, last: usize, wait: f64, lasts: f64) {
        let at = |index| i64::try_from(index).unwrap_or(i64::MAX);
        self.line.send(Message::saying(moment.to_owned(), n, at(first), at(last), wait, lasts));
    }

    /// She does not go on: everything she has told of stands there whole.
    pub fn said(&self, moment: &str) {
        self.line.send(Message::Saying { id: moment.to_owned(), sound: Sound::Over { done: true } });
    }

    /// What he has answered to the question in sentence `n`.
    pub fn answered(&self, moment: &str, n: i64, words: &str) {
        self.line.send(Message::Answered { id: moment.to_owned(), n, said: words.to_owned() });
    }

    /// More true data for an answer already on screen.
    pub fn facts(&self, moment: &str, data: &Map<String, Value>, private: bool) {
        self.line.send(Message::Facts { id: moment.to_owned(), data: Value::Object(data.clone()), private });
    }

    /// Only the neighbourhood is needed for the resting sky. The exact fix is never forwarded to the page.
    pub fn outside(&self, device: &str, location: Option<Map<String, Value>>) {
        let location = stage_link::neighbourhood(location.as_ref());
        self.line.send(Message::Outside { device: device.to_owned(), location });
    }

    pub fn perform(&self, device: &str, track: &Track) {
        self.line.send(Message::Perform { device: device.to_owned(), track: Value::Object(track.clone()) });
    }

    pub fn prepare(&self, device: &str, track: &Track) {
        self.line.send(Message::Prepare { device: device.to_owned(), track: Value::Object(track.clone()) });
    }

    /// Songs that are proposed: their dances are looked for, cheaply, before he has chosen one.
    pub fn scout(&self, tracks: &[Track]) {
        self.line.send(Message::Scout { tracks: tracks.iter().map(stage_link::short).collect() });
    }

    /// He wants to see the dance of this song. What the stage has of it: "known", "new", "failed", or "" when it is away.
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn dance(&self, track: &Track, limit: f64) -> Result<String, Stop> {
        if !self.connected() {
            return Ok(String::new());
        }
        let moment = self.line.awaited();
        self.line.send(Message::Dance { id: moment.clone(), track: stage_link::short(track) });
        let found = self.line.answer(&moment, limit).await?;
        self.line.state.borrow_mut().forget(&moment);
        Ok(stage_link::dance(found.as_ref()))
    }

    /// The words of a song that was sent without them; whoever performs it, or is about to, takes them up.
    pub fn lyrics(&self, track: &Track) {
        self.line.send(Message::Lyrics { track: Value::Object(track.clone()) });
    }

    /// What he asks of the songs while they play: what cannot be done, `None` when the stage does not answer.
    ///
    /// # Errors
    /// When the wait cannot go on, or what the stage says cannot be done is no list of words.
    pub async fn wish(&self, device: &str, wish: &Map<String, Value>, limit: f64) -> Result<Option<Vec<String>>, Stop> {
        if !self.connected() {
            return Ok(None);
        }
        let moment = self.line.awaited();
        self.line.send(Message::Wish { id: moment.clone(), device: device.to_owned(), wish: Value::Object(wish.clone()) });
        let found = self.line.answer(&moment, limit).await?;
        self.line.state.borrow_mut().forget(&moment);
        stage_link::cannot(found.as_ref()).map(words_of).transpose()
    }

    /// How conversation support stands on this phone: the screen shows it as long as it is on.
    pub fn support(&self, device: &str, state: &Map<String, Value>) {
        self.line.send(Message::Support { device: device.to_owned(), state: Value::Object(state.clone()) });
    }

    /// The sub-tasks of his agent that wait or run on this phone, the whole list each time.
    pub fn queue(&self, device: &str, jobs: &[Value]) {
        self.line.send(Message::Queue { device: device.to_owned(), jobs: jobs.to_vec() });
    }

    /// One card of conversation support, above whatever is on the screen.
    pub fn card(&self, device: &str, card: &Value) {
        self.line.send(Message::Card { device: device.to_owned(), card: card.clone() });
    }

    /// Takes the card `id` away, or all of them for "".
    pub fn card_away(&self, device: &str, id: &str) {
        self.line.send(Message::CardAway { device: device.to_owned(), id: id.to_owned() });
    }

    /// The way he is on. Nothing of it waits for a stage that is away: the whole way is told again when it is back.
    pub fn navigation(&self, device: &str, message: &Map<String, Value>) {
        if self.connected() {
            self.line.send(Message::Navigation { device: device.to_owned(), way: message.clone() });
        }
    }

    /// Nothing is left on the screen. `anew`: he has asked for it, and what he has wished for the looks of songs is taken
    /// back with it. `song`: one goes on, and its stage, too.
    pub fn clear(&self, device: &str, anew: bool, song: bool) {
        self.line.send(Message::Clear { device: device.to_owned(), anew, song });
    }

    /// The facts found for `moment`, empty when there are none to find; `None` when the stage has not answered within
    /// `limit` seconds (ask again to keep waiting) or cannot.
    ///
    /// # Errors
    /// When the wait cannot go on, or what the stage has sent is no set of facts.
    pub async fn looked_up(&self, moment: &str, limit: f64) -> Result<Option<Map<String, Value>>, Stop> {
        match self.line.answer(moment, limit).await? {
            None => Ok(None),
            Some(Value::Object(data)) => Ok(Some(data)),
            Some(_) => Err(Stop::Failed("the facts of the stage are no object".into())),
        }
    }
}

/// The place as it goes with a request; `None`: it lacks `lat` or `lon`, and nothing is to be sent.
fn place_of(location: Option<&Map<String, Value>>) -> Option<Value> {
    match stage_link::place(location) {
        Ok(place) => Some(place),
        Err(missing) => {
            tracing::error!(target: LOG, "nothing is shown: the place lacks {missing}");
            None
        }
    }
}

/// `list(cannot)`, whose entries are joined with words.
fn words_of(cannot: Value) -> Result<Vec<String>, Stop> {
    let odd = || Stop::Failed("what the stage cannot do is no list of words".into());
    match cannot {
        Value::Array(items) => items
            .into_iter()
            .map(|item| match item {
                Value::String(word) => Ok(word),
                Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => Err(odd()),
            })
            .collect(),
        Value::String(text) => Ok(text.chars().map(String::from).collect()),
        Value::Object(fields) => Ok(fields.into_iter().map(|(name, _)| name).collect()),
        Value::Null | Value::Bool(_) | Value::Number(_) => Err(odd()),
    }
}

impl Line {
    /// `uuid.uuid4().hex[:12]`
    fn moment(&self) -> String {
        self.ids.hex(12).unwrap_or_else(|why| {
            tracing::error!(target: LOG, "no random id: {why}");
            String::new()
        })
    }

    /// A new moment whose answer somebody is going to wait for. No limit holds for these, as in Python.
    fn awaited(&self) -> String {
        let moment = self.moment();
        let mut state = self.state.borrow_mut();
        state.wait_for(&moment);
        state.lookups.0.push((moment.clone(), None));
        moment
    }

    fn send(&self, message: Message) {
        let now = self.clock.mono();
        let mut state = self.state.borrow_mut();
        let connected = state.connected;
        state.outbox(1, |outbox, lookups| outbox.send(now, connected, message, lookups));
        self.wake.put((), WhenFull::DropOldest);
    }

    async fn answer(&self, moment: &str, limit: f64) -> Result<Option<Value>, Stop> {
        let Some(found) = self.state.borrow().found.get(moment).cloned() else { return Ok(None) };
        let never = Cancel::new();
        let Ok(data) = spawn::wait(self.clock.timeout(limit, found.wait(&never))).await? else { return Ok(None) };
        let data = data?.clone();
        self.state.borrow_mut().forget(moment);
        Ok(data)
    }

    /// Holds the line for as long as the task lives.
    async fn run(self: Rc<Self>, cancel: Cancel) -> Result<(), Stop> {
        // what she does with a song of hers goes on while the line is opened anew
        let songs = Tasks::new(&cancel);
        let mut away = false;
        while !cancel.is_cancelled() {
            match spawn::wait(Box::pin(ws_connect(self.request()))).await? {
                Ok(mut socket) => {
                    tracing::info!(target: LOG, "stage connected");
                    self.state.borrow_mut().connected = true;
                    away = false;
                    // the first line too: what was asked for before it opened may have grown stale (`FRESH_S`)
                    (self.hands.on_back)();
                    let ended = self.talk(&mut socket, &songs).await;
                    if let Err(why) = socket.close().await {
                        tracing::debug!(target: LOG, "the line was not closed in order: {why}");
                    }
                    match ended {
                        Ok(()) => {}
                        Err(Broke::Stop(stop)) => return Err(stop),
                        Err(Broke::Line(why)) => {
                            tracing::warn!(target: LOG, "stage is away: {why}");
                            away = true;
                        }
                    }
                }
                Err(why) => {
                    if !away {
                        tracing::warn!(target: LOG, "stage is away: {why}");
                    }
                    away = true;
                }
            }
            self.lost();
            spawn::wait(self.clock.sleep(RETRY_S)).await?;
        }
        Ok(())
    }

    fn request(&self) -> WsReq {
        WsReq {
            url: self.url.as_str().into(),
            open_timeout_s: OPEN_S,
            ping_interval_s: Some(PING_S),
            close_timeout_s: CLOSE_S,
            max_size: Some(MOST_BYTES),
            use_proxy: true,
        }
    }

    /// The stage forgets its work when the line drops: whoever waits for facts must look elsewhere.
    fn lost(&self) {
        let now = self.clock.mono();
        let mut state = self.state.borrow_mut();
        state.connected = false;
        state.outbox(0, |outbox, lookups| outbox.lost(now, lookups));
    }

    /// Writes what waits and hears what the stage says, until the line ends.
    async fn talk(&self, socket: &mut WsClient, songs: &Tasks) -> Result<(), Broke> {
        loop {
            self.write(socket).await?;
            let said = {
                let heard = pin!(socket.recv());
                let woken = pin!(self.wake.get());
                match spawn::wait(select(heard, woken)).await? {
                    Either::Left((heard, _)) => Some(heard),
                    Either::Right(_) => None,
                }
            };
            let Some(heard) = said else { continue };
            let text = match heard? {
                None => return socket.failed_with().map_or(Ok(()), |code| Err(Broke::Line(format!("received {code}")))),
                Some(WsMessage::Text(text)) => Some(text),
                Some(WsMessage::Binary(bytes)) => String::from_utf8(bytes).ok(),
            };
            if let Some(text) = text {
                self.hear(&text, songs)?;
            }
        }
    }

    async fn write(&self, socket: &mut WsClient) -> Result<(), Broke> {
        loop {
            let now = self.clock.mono();
            let (text, left) = {
                let mut state = self.state.borrow_mut();
                let Some((message, fresh)) = state.outbox.next(now) else { return Ok(()) };
                if fresh {
                    let text = serde_json::to_string(message).map_err(|why| Broke::Line(why.to_string()))?;
                    (text, state.left)
                } else {
                    let moment = message.id().map(str::to_owned);
                    state.outbox.written();
                    if let Some(moment) = moment {
                        state.settle(&moment, None);
                    }
                    continue;
                }
            };
            // one that could not be written stays, for the next line
            spawn::wait(socket.send(WsMessage::Text(text))).await??;
            let mut state = self.state.borrow_mut();
            // what was asked for meanwhile may have pushed it out already
            if state.left == left {
                state.outbox.written();
            }
        }
    }

    fn hear(&self, raw: &str, songs: &Tasks) -> Result<(), Broke> {
        let said = received(raw).map_err(|_broken| Broke::Line("a message that is none".to_owned()))?;
        let Some(said) = said else { return Ok(()) };
        match said {
            Received::Facts { id, data } => self.state.borrow_mut().settle(&id, Some(data)),
            Received::Song { device, track } => {
                let track = match track {
                    Value::Null => None,
                    Value::Object(track) => Some(track),
                    Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
                        tracing::error!(target: LOG, "a song that is none");
                        return Ok(());
                    }
                };
                let on_song = Rc::clone(&self.hands.on_song);
                songs.spawn("song of hers", |_| async move { on_song(device, track).await });
            }
            Received::Lesson(Value::Object(message)) => (self.hands.on_lesson)(message),
            Received::Sing { device, message: Value::Object(message) } => (self.hands.on_sing)(device, message),
            Received::Support { device, message: Value::Object(message) } => (self.hands.on_support)(device, message),
            Received::Next { device, asks } => (self.hands.on_next)(device, asks),
            // `received` takes objects alone
            Received::Lesson(_) | Received::Sing { .. } | Received::Support { .. } => {}
        }
        Ok(())
    }
}
