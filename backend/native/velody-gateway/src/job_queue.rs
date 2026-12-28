//! G20, the queue client's course (`job_queue.py`): what he orders reaches the queue at least once, each job's end is
//! told exactly once, and nothing he says ever waits for the queue. The wire and the outbox file are `velody_out::queue`,
//! what is decided without reaching out is `velody_logic::job_queue`. Needs O12.
//!
//! One connection talks to the queue at a time (`line`), the news stream apart. What he takes back is written beside
//! that, so that it is kept although the queue hangs.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::pin::pin;
use std::rc::Rc;
use std::time::Duration;

use futures_util::future::{Either, select};
use indexmap::{IndexMap, IndexSet};
use serde_json::{Map, Value, json};
use velody_logic::job_queue::{self as rules, Changes, Summary, Table};
use velody_logic::memory;
use velody_logic::py::date::DateTime;
use velody_logic::py::{text, value};
use velody_out::queue::{self, Desk, DiskError, Line, Lost, Why};
use velody_serve::{Cancel, Cancelled, Clock, Stop, Turnstile};

use crate::passed::{Dropped, Ended, Looked, QueueAnswer, QueueHands};
use crate::promise::Promise;
use crate::spawn::{self, Tasks};

const LOG: &str = "velody.job_queue";
/// So long an order is tried before it is given up.
const ORDER_S: f64 = 3600.0;
/// So many bytes an order may have.
const ORDER_BYTES: usize = 16 * 1024;
/// So long whoever orders waits for the queue's word.
const WAITS_S: f64 = 6.0;
/// So much of the news stream may stand without the end of a frame.
const FRAME_BYTES: usize = 1024 * 1024;
/// So long one frame of news may take to be dealt with.
const NEWS_S: f64 = 10.0;
/// Between two looks of the tick, and between two times the waiting orders are sent again.
const TICK_S: f64 = 1.0;
const RESEND_S: f64 = 10.0;
/// The waits between two tries of the line, from the first to the longest.
const FIRST_S: f64 = 0.25;
const LONGEST_S: f64 = 5.0;

/// The client of the job queue.
#[derive(Debug)]
pub struct JobQueue {
    course: Rc<Course>,
    /// What is begun for him and goes on when he does not wait.
    tasks: Tasks,
}

struct Course {
    port: u16,
    token: PathBuf,
    desk: Desk,
    line: Turnstile,
    clock: Clock,
    patterns: OnceCell<memory::Patterns>,
    state: RefCell<State>,
}

impl std::fmt::Debug for Course {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Course")
    }
}

/// What this run of the gateway knows beside the book.
#[derive(Default)]
struct State {
    /// The queue has answered a handshake and nothing has failed since.
    ready: bool,
    /// The ends handed to the gateway and not yet acknowledged, with their states.
    handed: HashMap<String, String>,
    /// Jobs to look at again, in this order, with the effects that news said were applied.
    again: IndexMap<String, Vec<i64>>,
    /// Orders whose giving up has been told.
    dropped: HashSet<String>,
    /// What the gateway has told of and is not yet written, each with its number.
    marks: IndexMap<String, (u64, Value)>,
    marked: u64,
    /// Orders to leave out of the file.
    forgotten: HashSet<String>,
    /// Jobs taken back whose cancel the queue has answered.
    answered: HashSet<String>,
    job_of_order: HashMap<String, String>,
    /// Jobs whose end the gateway could not deal with.
    look_again: IndexSet<String>,
    hands: Option<QueueHands>,
}

/// Why something of the course came to nothing.
enum Fail {
    /// The outbox did not reach the disk.
    Disk(io::Error),
    /// The queue, or what it says, or the file.
    Line(String),
    Stop(Stop),
}

impl From<Cancelled> for Fail {
    fn from(cancelled: Cancelled) -> Self {
        Self::Stop(cancelled.into())
    }
}

impl From<Why> for Fail {
    fn from(why: Why) -> Self {
        Self::Line(why.to_string())
    }
}

impl From<Lost> for Fail {
    fn from(lost: Lost) -> Self {
        lost.why.into()
    }
}

impl From<DiskError> for Fail {
    fn from(why: DiskError) -> Self {
        match why {
            DiskError::Disk(why) => Self::Disk(why),
            DiskError::Unread => Self::Line(why.to_string()),
        }
    }
}

impl From<Fail> for Stop {
    fn from(fail: Fail) -> Self {
        match fail {
            Fail::Disk(why) => DiskError::Disk(why).into(),
            Fail::Line(why) => Self::Failed(why.into()),
            Fail::Stop(stop) => stop,
        }
    }
}

/// What the answer of the queue, or a row of the outbox, lacks.
fn field<'v>(row: &'v Value, name: &str) -> Result<&'v Value, Fail> {
    row.get(name).ok_or_else(|| Fail::Line(format!("no {name}")))
}

fn word(row: &Value, name: &str) -> Result<String, Fail> {
    field(row, name)?.as_str().map(str::to_owned).ok_or_else(|| Fail::Line(format!("{name} is no text")))
}

fn whole(row: &Value, name: &str) -> Result<i64, Fail> {
    field(row, name)?.as_i64().ok_or_else(|| Fail::Line(format!("{name} is no number")))
}

fn truthy(row: &Value, name: &str) -> bool {
    row.get(name).is_some_and(value::truthy)
}

fn said(row: &Value, name: &str) -> String {
    row.get(name).filter(|said| value::truthy(said)).map(value::str).unwrap_or_default()
}

/// The body of an order, as the row holds it.
fn body_of(row: &Value) -> Result<Value, Fail> {
    serde_json::from_str(&word(row, "body")?).map_err(|_why| Fail::Line("a body that is no JSON".to_owned()))
}

fn answer(code: &str) -> QueueAnswer {
    QueueAnswer { code: code.to_owned(), ..QueueAnswer::default() }
}

/// `Answer("unavailable", key)`: he may still name what he has ordered.
fn unavailable(key: &str) -> QueueAnswer {
    QueueAnswer { code: "unavailable".to_owned(), id: key.to_owned(), ..QueueAnswer::default() }
}

/// How the pill of a job in this state stands; `None`: it is not shown.
fn active(state: &str) -> Option<&'static str> {
    match state {
        "queued" | "retry_wait" => Some("wait"),
        "starting" | "running" | "cancelling" => Some("run"),
        "awaiting_user" | "uncertain" => Some("ask"),
        _ => None,
    }
}

/// A row of the book as the gateway reads it.
fn row_of(row: impl Into<Value>) -> Map<String, Value> {
    match row.into() {
        Value::Object(row) => row,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => Map::new(),
    }
}

fn summary_row(job: &Summary) -> Map<String, Value> {
    row_of(
        json!({"id": job.id, "title": job.title, "device": job.device, "state": job.state, "strict": job.strict, "s": job.s, "kind": job.kind}),
    )
}

fn named_row(row: rules::Named) -> Map<String, Value> {
    row_of(
        json!({"id": row.id, "title": row.title, "device": row.device, "state": row.state, "s": row.s, "strict": row.strict, "kind": row.kind}),
    )
}

/// Marks who waited for an order as done when he goes, as asyncio cancels the future he waits for.
struct Waiting(Rc<Promise<Option<QueueAnswer>>>);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.set(None);
    }
}

impl JobQueue {
    #[must_use]
    pub fn new(state: PathBuf, port: u16) -> Rc<Self> {
        // without a home there is no token file, and the line says so when it is opened
        let token = queue::token_file().unwrap_or_else(|why| {
            tracing::error!(target: LOG, "no token file: {why}");
            PathBuf::new()
        });
        let course = Course {
            port,
            token,
            desk: Desk::new(state),
            line: Turnstile::default(),
            clock: Clock::system(),
            patterns: OnceCell::new(),
            state: RefCell::default(),
        };
        Rc::new(Self { course: Rc::new(course), tasks: Tasks::new(&Cancel::new()) })
    }

    /// The jobs on their way, as the queue last showed them; none once it has been silent for ten seconds.
    #[must_use]
    pub fn jobs(&self) -> Vec<Map<String, Value>> {
        let now = self.course.clock.mono();
        self.course.desk.book().jobs(now).map(summary_row).collect()
    }

    /// Whether he has taken back this order or job: then it is in no view and does not count as being made.
    #[must_use]
    pub fn taken_back(&self, id: &str) -> bool {
        self.course.desk.book().taken_back(id)
    }

    /// His orders for this phone that the queue has not admitted, as rows.
    #[must_use]
    pub fn pending(&self, device: &str) -> Vec<Map<String, Value>> {
        self.course.desk.book().pending(device).into_iter().map(named_row).collect()
    }

    /// Whether this order is still to be handed in: not admitted, not refused and not taken back.
    #[must_use]
    pub fn waits(&self, key: &str) -> bool {
        self.course.desk.book().waits(key)
    }

    /// Whether one of this kind is on its way to this phone.
    #[must_use]
    pub fn making(&self, device: &str, kind: &str) -> bool {
        self.course.desk.book().making(device, kind)
    }

    /// His jobs on their way that the queue cannot show now, so that he can still name one and take it back.
    #[must_use]
    pub fn unseen(&self, device: &str) -> Vec<Map<String, Value>> {
        let now = self.course.clock.mono();
        self.course.desk.book().unseen(device, now).into_iter().map(named_row).collect()
    }

    /// He has taken back this order or job: true at once, and written when this returns.
    ///
    /// # Errors
    /// When it cannot be written down; the next write that succeeds takes it along.
    pub async fn stop(&self, id: &str) -> Result<(), Stop> {
        let course = &self.course;
        let job = course.state.borrow().job_of_order.get(id).cloned().unwrap_or_else(|| id.to_owned());
        let device = {
            let mut book = course.desk.book();
            let device = book.seen.iter().find(|row| row.id == job).map(|row| row.device.clone());
            book.back.insert(id.to_owned());
            book.back.insert(job);
            device
        };
        if let Some(device) = device {
            course.changed(HashSet::from([device]));
        }
        course.desk.keep(Changes::default()).await?;
        Ok(())
    }

    /// The gateway could not deal with the end of this job: it is handed to it once more.
    pub fn look_again(&self, id: &str) {
        self.course.state.borrow_mut().look_again.insert(id.to_owned());
    }

    /// The stops that wait are sent: the answer for each job.
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn send_stops(&self) -> Result<Vec<(String, QueueAnswer)>, Stop> {
        let course = &self.course;
        let _turn = spawn::wait(course.line.enter()).await?;
        if !course.ready() {
            return Ok(Vec::new());
        }
        match course.send_stops().await {
            Err(Fail::Disk(why)) => {
                course.broke(&Fail::Disk(why));
                Ok(Vec::new())
            }
            other => Ok(other?),
        }
    }

    /// The pills of the background work of this phone.
    #[must_use]
    pub fn pills(&self, device: &str) -> Vec<Map<String, Value>> {
        let now = self.course.clock.mono();
        let pills = self.course.desk.book().pills(device, now);
        pills
            .into_iter()
            .map(|pill| {
                let mut row = row_of(json!({"id": pill.id, "t": pill.t, "s": pill.s, "p": pill.p}));
                if let Some(act) = pill.act {
                    row.insert("do".to_owned(), act.into());
                }
                row
            })
            .collect()
    }

    /// What the queue knows of a job now, looked at as news of it would be.
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn inspect(&self, id: &str) -> Result<Looked, Stop> {
        let course = &self.course;
        let _turn = spawn::wait(course.line.enter()).await?;
        if course.ready() {
            if !rules::is_job_id(id) {
                return Ok(Looked::None);
            }
            match course.inspect(id, Vec::new()).await {
                Ok(Some(job)) if job.get("id").is_some() => return Ok(Looked::Job(row_of(job))),
                Ok(Some(_)) => return Ok(Looked::None),
                Ok(None) => {}
                Err(Fail::Stop(stop)) => return Err(stop),
                Err(fail) => course.broke(&fail),
            }
        }
        Ok(Looked::Away)
    }

    /// Takes the queue's news, for as long as the gateway lives.
    ///
    /// # Errors
    /// What ends it.
    pub async fn run(&self, hands: QueueHands) -> Result<(), Stop> {
        let course = &self.course;
        course.state.borrow_mut().hands = Some(hands);
        let (mut delay, mut outage) = (FIRST_S, false);
        loop {
            let went = Box::pin(course.round(&mut delay, &mut outage)).await;
            // Python's `finally`
            course.state.borrow_mut().ready = false;
            if course.silent() {
                course.install(Vec::new());
            }
            if let Err(Fail::Stop(stop)) = went {
                return Err(stop);
            }
            if !outage {
                tracing::info!(target: LOG, "queue line unavailable");
                outage = true;
            }
            let wait = {
                let now = course.clock.mono();
                let book = course.desk.book();
                if book.seen.is_empty() { delay } else { delay.min((book.heard.unwrap_or(0.0) + rules::SEEN_S - now).max(0.0)) }
            };
            spawn::wait(course.clock.sleep(wait)).await?;
            delay = (delay * 2.0).min(LONGEST_S);
        }
    }

    /// Hands an order in: the queue's answer, or "unavailable" after six seconds while it goes on trying.
    ///
    /// # Errors
    /// When the wait cannot go on, or the order names no device or title.
    pub async fn submit(&self, order: Map<String, Value>) -> Result<QueueAnswer, Stop> {
        let course = &self.course;
        let order = Value::Object(order);
        let patterns = match course.patterns.get() {
            Some(patterns) => patterns,
            None => {
                let loaded = memory::Patterns::load().map_err(|why| Stop::Failed(why.into()))?;
                course.patterns.get_or_init(|| loaded)
            }
        };
        if rules::secret(&order, patterns) {
            return Ok(answer("secret"));
        }
        let body = rules::encode(&order);
        if body.len() > ORDER_BYTES {
            return Ok(answer("too_large"));
        }
        let key = format!("g-{}", queue::uuid4_hex()?);
        let (device, title) = (word(&order, "device")?, word(&order, "title")?);
        course.desk.book().unwritten.insert(key.clone());
        let found = Rc::new(Promise::default());
        let waiting = Waiting(Rc::clone(&found));
        {
            let (course, key, found) = (Rc::clone(course), key.clone(), Rc::clone(&found));
            // the place on the line is taken now, so that orders go in the order he gave them
            let turn = course.line.enter();
            self.tasks.spawn("order", |_| async move {
                let _turn = spawn::wait(turn).await?;
                let order = Order { key, device, title, body };
                Box::pin(course.hand_in(order, &found)).await
            });
        }
        let never = Cancel::new();
        if let Ok(said) = spawn::wait(course.clock.timeout(WAITS_S, waiting.0.wait(&never))).await? {
            said?;
        } else {
            waiting.0.set(Some(unavailable(&key)));
        }
        Ok(waiting.0.get().cloned().flatten().unwrap_or_else(|| unavailable(&key)))
    }

    /// The gateway has told of the end of this job, with what it had saved then.
    pub fn told(&self, id: &str, episode: &str, order_no: i64) {
        {
            let mut state = self.course.state.borrow_mut();
            let Some(ended) = state.handed.get(id) else {
                tracing::warn!(target: LOG, "told of a job whose end was not handed out");
                return;
            };
            let mark = json!({"state": ended, "episode": episode, "order_no": order_no});
            state.marked = state.marked.wrapping_add(1);
            let number = state.marked;
            state.marks.insert(id.to_owned(), (number, mark));
        }
        let (course, id) = (Rc::clone(&self.course), id.to_owned());
        let turn = course.line.enter();
        self.tasks.spawn("told", |_| async move {
            let _turn = spawn::wait(turn).await?;
            let done = Box::pin(async {
                course.flush_marks().await?;
                if course.ready() && course.has(Table::Told, &id) {
                    course.ack(&id).await?;
                }
                Ok(())
            })
            .await;
            course.ended_with(done)
        });
    }

    /// An order that was given up is no longer to be remembered.
    pub fn forget(&self, key: &str) {
        self.course.state.borrow_mut().forgotten.insert(key.to_owned());
        let course = Rc::clone(&self.course);
        let turn = course.line.enter();
        self.tasks.spawn("forget", |_| async move {
            let _turn = spawn::wait(turn).await?;
            let done = course.flush_marks().await;
            course.ended_with(done)
        });
    }

    /// # Errors
    /// When the wait cannot go on.
    pub async fn cancel(&self, id: &str) -> Result<QueueAnswer, Stop> {
        self.course.act(id, "cancel", "").await
    }

    /// # Errors
    /// When the wait cannot go on.
    pub async fn approve(&self, id: &str, n: i64, hash: &str) -> Result<QueueAnswer, Stop> {
        let body = rules::encode(&json!({"payload_hash": hash}));
        self.course.act(id, &format!("effects/{n}/approve"), &body).await
    }

    /// # Errors
    /// When the wait cannot go on.
    pub async fn decline(&self, id: &str, n: i64) -> Result<QueueAnswer, Stop> {
        self.course.act(id, &format!("effects/{n}/decline"), "").await
    }

    /// # Errors
    /// When the wait cannot go on.
    pub async fn resolve(&self, id: &str, n: i64, answer: &str) -> Result<QueueAnswer, Stop> {
        let body = rules::encode(&json!({"effect": n, "answer": answer}));
        self.course.act(id, "resolve", &body).await
    }
}

/// An order on its way into the outbox.
struct Order {
    key: String,
    device: String,
    title: String,
    body: String,
}

impl Course {
    fn ready(&self) -> bool {
        self.state.borrow().ready
    }

    /// The line or the disk has failed: the next handshake says when it is whole again.
    fn broke(&self, fail: &Fail) {
        match fail {
            Fail::Disk(why) => tracing::warn!(target: LOG, "the outbox did not reach the disk: {}", why.kind()),
            Fail::Line(why) => tracing::debug!(target: LOG, "the queue line: {why}"),
            Fail::Stop(_) => return,
        }
        self.state.borrow_mut().ready = false;
    }

    /// Python's `guarded`: what a task of its own came to.
    fn ended_with(&self, done: Result<(), Fail>) -> Result<(), Stop> {
        match done {
            Err(Fail::Stop(stop)) => Err(stop),
            Err(fail) => {
                self.broke(&fail);
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    fn has(&self, table: Table, key: &str) -> bool {
        self.desk.book().data.as_ref().is_some_and(|data| data.row(table, key).is_some())
    }

    fn row(&self, table: Table, key: &str) -> Option<Value> {
        self.desk.book().data.as_ref().and_then(|data| data.row(table, key)).cloned()
    }

    /// The rows of a table that `keep` chooses, as they stand now.
    fn rows(&self, table: Table, keep: impl Fn(&str, &Value) -> bool) -> Result<Vec<(String, Value)>, Fail> {
        let book = self.desk.book();
        let data = book.data.as_ref().ok_or(DiskError::Unread)?;
        let rows = data.rows(table).filter(|(key, row)| keep(key, row)).map(|(key, row)| (key.clone(), row.clone())).collect();
        drop(book);
        Ok(rows)
    }

    /// The table without the rows that `gone` names, as it is to be written.
    fn table_without(&self, table: Table, gone: impl Fn(&str) -> bool) -> Result<Map<String, Value>, Fail> {
        Ok(self.rows(table, |key, _| !gone(key))?.into_iter().collect())
    }

    fn taken_back(&self, id: &str) -> bool {
        self.desk.book().taken_back(id)
    }

    fn after(&self) -> Result<(u64, u64), Fail> {
        let book = self.desk.book();
        let data = book.data.as_ref().ok_or(DiskError::Unread)?;
        let said = (data.after(), data.order_no());
        drop(book);
        Ok(said)
    }

    async fn load(&self) -> Result<(), Fail> {
        spawn::wait(self.desk.load()).await?.map_err(|why| Fail::Line(why.to_string()))
    }

    fn changed(&self, devices: HashSet<String>) {
        let changed = self.state.borrow().hands.as_ref().map(|hands| Rc::clone(&hands.changed));
        if let Some(changed) = changed {
            changed(devices);
        }
    }

    fn drop_order(&self, order: Dropped) {
        let dropped = self.state.borrow().hands.as_ref().map(|hands| Rc::clone(&hands.dropped));
        if let Some(dropped) = dropped {
            dropped(order);
        }
    }

    /// The episode that is to be saved, and its order.
    fn episode(&self) -> (String, i64) {
        let episode = self.state.borrow().hands.as_ref().map(|hands| Rc::clone(&hands.episode));
        episode.map_or_else(|| (String::new(), 0), |episode| episode())
    }

    fn heard(&self) {
        let now = self.clock.mono();
        self.desk.book().heard = Some(now);
    }

    /// The queue has said nothing for so long that what it showed no longer counts.
    fn silent(&self) -> bool {
        let now = self.clock.mono();
        self.desk.book().heard.is_none_or(|heard| now - heard >= rules::SEEN_S)
    }

    /// The jobs the queue shows now; the devices of which one has changed hear of it.
    fn install(&self, jobs: Vec<Summary>) {
        let devices: HashSet<String> = {
            let mut book = self.desk.book();
            let old = std::mem::replace(&mut book.seen, jobs);
            let beside = |rows: &[Summary], other: &[Summary]| -> Vec<String> {
                rows.iter().filter(|row| other.iter().find(|one| one.id == row.id) != Some(row)).map(|row| row.device.clone()).collect()
            };
            beside(&old, &book.seen).into_iter().chain(beside(&book.seen, &old)).collect()
        };
        if !devices.is_empty() {
            self.changed(devices);
        }
    }

    /// What the file keeps of a job on its way to a phone.
    fn entry(&self, id: &str, job: &Value, matched: Option<&Value>) -> Result<Value, Fail> {
        let matched = matched
            .filter(|matched| value::truthy(matched))
            .cloned()
            .unwrap_or_else(|| self.row(Table::Open, id).and_then(|row| row.get("match").cloned()).unwrap_or_else(|| "".into()));
        let mut entry = Map::new();
        for name in ["device", "kind", "title"] {
            entry.insert(name.to_owned(), field(job, name)?.clone());
        }
        entry.insert("match".to_owned(), matched);
        if self.taken_back(id) {
            entry.insert("back".to_owned(), true.into());
        }
        Ok(Value::Object(entry))
    }

    /// The jobs on their way to a phone, kept in the file: through an outage and a restart.
    async fn set_open(&self, id: &str, entry: Option<Value>) -> Result<(), Fail> {
        if self.row(Table::Open, id) != entry {
            self.desk.map(Table::Open, id, entry).await?;
        }
        Ok(())
    }

    /// One request on a connection of its own.
    async fn call(&self, method: &str, target: &str, body: &str) -> Result<Result<queue::Reply, Lost>, Cancelled> {
        spawn::wait(Box::pin(queue::call(self.port, &self.token, method, target, body.as_bytes()))).await
    }

    async fn connect(&self) -> Result<Line, Fail> {
        Ok(spawn::wait(Box::pin(Line::connect(self.port, &self.token))).await??)
    }

    /// Looks at a job and does what it asks for: its row, the file, and its end handed out once. The job as the queue
    /// said it; `None`: it was not to be had, and is looked at again. The line is held.
    async fn inspect(&self, id: &str, applied: Vec<i64>) -> Result<Option<Value>, Fail> {
        let (status, job) = match self.call("GET", &format!("/v1/jobs/{id}"), "").await? {
            Ok(reply) => (reply.status, reply.body),
            Err(_) => (0, Value::Object(Map::new())),
        };
        {
            let mut state = self.state.borrow_mut();
            // a failed look goes to the back of the next pass
            state.again.shift_remove(id);
            if status != 200 && status != 404 {
                state.again.insert(id.to_owned(), applied);
                return Ok(None);
            }
        }
        if !job.is_object() {
            return Err(Fail::Line("an answer that is no object".to_owned()));
        }
        let shown = job.get("state").and_then(Value::as_str).and_then(active);
        let row = shown.map(|s| rules::summary(&job, s).ok_or_else(|| Fail::Line("a job that lacks a field".to_owned()))).transpose()?;
        if row.is_some() {
            self.state.borrow_mut().handed.remove(id);
        }
        if job.get("order_no").is_some() {
            let order_no = u64::try_from(whole(&job, "order_no")?).unwrap_or(0);
            if order_no > self.after()?.1 {
                self.desk.keep(Changes { order_no: Some(order_no), ..Changes::default() }).await?;
            }
        }
        if status == 200 {
            self.heard();
        }
        if status == 404 || truthy(&job, "ended_at") && truthy(&job, "told_at") {
            self.set_open(id, None).await?;
        } else if row.is_some() {
            let entry = self.entry(id, &job, None)?;
            self.set_open(id, Some(entry)).await?;
        }
        let mut seen = self.desk.book().seen.clone();
        match (row, seen.iter_mut().find(|one| one.id == id)) {
            (Some(row), Some(old)) => *old = row,
            (Some(row), None) => seen.push(row),
            (None, _) => seen.retain(|one| one.id != id),
        }
        self.install(seen);
        let due = truthy(&job, "ended_at")
            && !(truthy(&job, "told_at") || self.state.borrow().handed.contains_key(id) || self.has(Table::Told, id));
        if !due {
            return Ok(Some(job));
        }
        if word(&job, "kind")? == "podcast" && self.may_be_taken_back(field(&job, "device")?)? {
            // it may be the one he took back: the answer to that order will say
            self.state.borrow_mut().again.insert(id.to_owned(), applied);
            return Ok(Some(job));
        }
        let end = ended(id, &job, applied)?;
        self.state.borrow_mut().handed.insert(id.to_owned(), end.state.clone());
        let ended = self.state.borrow().hands.as_ref().map(|hands| Rc::clone(&hands.ended));
        if let Some(ended) = ended {
            ended(end);
        }
        Ok(Some(job))
    }

    /// An order he has taken back was sent for this phone, and no answer has named its job yet.
    fn may_be_taken_back(&self, device: &Value) -> Result<bool, Fail> {
        let sent =
            self.rows(Table::Orders, |_, row| row.get("device") == Some(device) && truthy(row, "sent") && row.get("dropped").is_none())?;
        Ok(sent.iter().any(|(key, _)| self.taken_back(key)))
    }

    /// Sends what he has taken back. It goes before any order: an order sent without an answer is sent again until an
    /// answer names its job, and each such job is cancelled. The line is held.
    async fn send_stops(&self) -> Result<Vec<(String, QueueAnswer)>, Fail> {
        let mut answers = Vec::new();
        for (key, row) in self.rows(Table::Orders, |_, row| truthy(row, "sent") && row.get("dropped").is_none())? {
            drop(row);
            if !self.taken_back(&key) {
                continue;
            }
            match Box::pin(self.send(&key, true, None)).await {
                Ok(_) => {}
                Err(Fail::Line(_)) => return Ok(answers),
                Err(fail) => return Err(fail),
            }
        }
        for (job, _) in self.rows(Table::Open, |_, _| true)? {
            if !self.taken_back(&job) || self.state.borrow().answered.contains(&job) {
                continue;
            }
            let reply = self.post(&job, "cancel", "").await?;
            let lost = reply.code == "unavailable" || reply.code == "unknown";
            answers.push((job.clone(), reply));
            if lost {
                break;
            }
            // cancelled, or it had ended before: its end is told as it comes
            self.state.borrow_mut().answered.insert(job);
        }
        Ok(answers)
    }

    /// What he has ordered and is not admitted yet is sent, the oldest first. `newest`: the order somebody waits for,
    /// with `caller`. The line is held.
    async fn send_orders(&self, newest: &str, caller: Option<&Promise<Option<QueueAnswer>>>) -> Result<QueueAnswer, Fail> {
        Box::pin(self.send_stops()).await?;
        // What would be merged into a job he has taken back waits until the queue has answered for that one.
        let mut held = Vec::new();
        for (job, row) in self.rows(Table::Open, |_, _| true)? {
            if self.taken_back(&job) && !self.state.borrow().answered.contains(&job) {
                held.push(field(&row, "match")?.clone());
            }
        }
        let orders = self.rows(Table::Orders, |_, _| true)?;
        let match_key = |row: &Value| Ok::<_, Fail>(body_of(row)?.get("match_key").cloned().unwrap_or_default());
        for (key, row) in &orders {
            if self.taken_back(key) {
                held.push(match_key(row)?);
            }
        }
        for (key, row) in &orders {
            if row.get("dropped").is_some() || self.taken_back(key) || held.contains(&match_key(row)?) {
                continue;
            }
            let mine = key == newest;
            match Box::pin(self.send(key, !mine, caller.filter(|_| mine))).await {
                Ok(reply) if mine || reply.code == "unavailable" => return Ok(reply),
                Ok(_) => {}
                Err(Fail::Line(_)) => break,
                Err(fail) => return Err(fail),
            }
        }
        Ok(answer("unavailable"))
    }

    /// Hands one order of the outbox to the queue. `retry`: nobody waits for it. The line is held.
    async fn send(&self, key: &str, retry: bool, caller: Option<&Promise<Option<QueueAnswer>>>) -> Result<QueueAnswer, Fail> {
        let mut row = self.row(Table::Orders, key).ok_or_else(|| Fail::Line("the order is gone".to_owned()))?;
        let at = field(&row, "at")?.as_f64().unwrap_or(0.0);
        let stale = |course: &Self| !course.taken_back(key) && course.clock.wall() - at >= ORDER_S;
        let mut line = self.connect().await?;
        if stale(self) {
            return Ok(answer("unavailable"));
        }
        if !truthy(&row, "sent") {
            if let Value::Object(fields) = &mut row {
                fields.insert("sent".to_owned(), true.into());
            }
            self.desk.map(Table::Orders, key, Some(row.clone())).await?;
            // before a byte of it left: there is nothing to send
            if self.taken_back(key) {
                self.desk.map(Table::Orders, key, None).await?;
                return Ok(QueueAnswer::default());
            }
        }
        if stale(self) {
            return Ok(answer("unavailable"));
        }
        let body = word(&row, "body")?;
        let headers = [("Idempotency-Key", key)];
        let reply = spawn::wait(Box::pin(line.exchange("POST", "/v1/jobs", body.as_bytes(), &headers, false))).await??;
        drop(line);
        match reply.status {
            200 | 201 => self.admitted(key, &body, &reply.body).await,
            400 | 409 | 422 | 429 => {
                if self.taken_back(key) {
                    self.desk.map(Table::Orders, key, None).await?;
                    return Ok(QueueAnswer::default());
                }
                let code = field(&reply.body, "error")?.clone();
                let said = value::str(&code);
                if let Value::Object(fields) = &mut row {
                    fields.insert("dropped".to_owned(), code);
                    fields.insert("dropped_at".to_owned(), self.clock.wall().into());
                }
                let gone = || caller.is_some_and(|caller| caller.get().is_some());
                let keep = retry || gone();
                self.desk.map(Table::Orders, key, keep.then(|| row.clone())).await?;
                if !keep && gone() {
                    self.desk.map(Table::Orders, key, Some(row)).await?;
                }
                Ok(QueueAnswer { code: said, ..QueueAnswer::default() })
            }
            _ => Ok(answer("unavailable")),
        }
    }

    /// The queue has taken the order in as a job.
    async fn admitted(&self, key: &str, body: &str, reply: &Value) -> Result<QueueAnswer, Fail> {
        let id = word(reply, "id")?;
        {
            let mut state = self.state.borrow_mut();
            state.again.insert(id.clone(), Vec::new());
            state.job_of_order.insert(key.to_owned(), id.clone());
        }
        {
            let mut book = self.desk.book();
            if book.taken_back(key) {
                book.back.insert(id.clone());
            }
        }
        let order: Value = serde_json::from_str(body).map_err(|_why| Fail::Line("a body that is no JSON".to_owned()))?;
        let entry = self.entry(&id, &order, order.get("match_key"))?;
        let orders = self.table_without(Table::Orders, |one| one == key)?;
        let mut open = self.table_without(Table::Open, |_| false)?;
        open.insert(id.clone(), entry);
        self.desk.keep(Changes { tables: vec![(Table::Orders, orders), (Table::Open, open)], ..Changes::default() }).await?;
        Ok(QueueAnswer { id, merged: truthy(reply, "merged"), ..QueueAnswer::default() })
    }

    /// Gives up the orders that have been tried for an hour, and tells of each given up order once.
    async fn expire(&self) -> Result<(), Fail> {
        let now = self.clock.wall();
        let due = {
            let state = self.state.borrow();
            let old = |row: &Value| now - row.get("at").and_then(Value::as_f64).unwrap_or(0.0) >= ORDER_S;
            match self.rows(Table::Orders, |key, row| match row.get("dropped") {
                Some(_) => !state.dropped.contains(key),
                None => old(row),
            }) {
                Ok(due) => due,
                // Python reads an outbox that is not there as one without orders
                Err(_) => return Ok(()),
            }
        };
        for (key, mut row) in due {
            // one that was sent is kept until an answer names its job; one never sent goes with the note
            if self.taken_back(&key) {
                continue;
            }
            if row.get("dropped").is_none() {
                let code = if truthy(&row, "sent") { "unknown" } else { "gave_up" };
                if let Value::Object(fields) = &mut row {
                    fields.insert("dropped".to_owned(), code.into());
                    fields.insert("dropped_at".to_owned(), now.into());
                }
                self.desk.map(Table::Orders, &key, Some(row.clone())).await?;
            }
            if self.state.borrow_mut().dropped.insert(key.clone()) {
                let at = field(&row, "dropped_at")?.as_f64().unwrap_or(0.0);
                let (device, title, code) = (word(&row, "device")?, word(&row, "title")?, word(&row, "dropped")?);
                self.drop_order(Dropped { key, device, title, code, at });
            }
        }
        Ok(())
    }

    /// Writes what the gateway has told of, what is forgotten and what he has taken back, when any of it is not written.
    async fn flush_marks(&self) -> Result<(), Fail> {
        let (marks, forgotten) = {
            let state = self.state.borrow();
            let marks: Vec<(String, u64, Value)> =
                state.marks.iter().map(|(id, (number, mark))| (id.clone(), *number, mark.clone())).collect();
            (marks, state.forgotten.clone())
        };
        let unnoted = {
            let book = self.desk.book();
            book.data.as_ref().is_some_and(|data| {
                [Table::Orders, Table::Open]
                    .into_iter()
                    .any(|table| book.back.iter().any(|id| data.row(table, id).is_some_and(|row| row.get("back").is_none())))
            })
        };
        if marks.is_empty() && forgotten.is_empty() && !unnoted {
            return Ok(());
        }
        let mut told = self.table_without(Table::Told, |_| false)?;
        for (id, _, mark) in &marks {
            told.insert(id.clone(), mark.clone());
        }
        let orders = self.table_without(Table::Orders, |key| forgotten.contains(key))?;
        let open = self.table_without(Table::Open, |id| marks.iter().any(|(marked, ..)| marked == id))?;
        let tables = vec![(Table::Told, told), (Table::Orders, orders), (Table::Open, open)];
        self.desk.keep(Changes { tables, ..Changes::default() }).await?;
        let mut state = self.state.borrow_mut();
        for (id, number, _) in marks {
            // one told anew meanwhile is still to be written
            if state.marks.get(&id).is_some_and(|(now, _)| *now == number) {
                state.marks.shift_remove(&id);
            }
        }
        state.forgotten.retain(|key| !forgotten.contains(key));
        Ok(())
    }

    /// Tells the queue that the end of a job was told; `false`: it is to be tried again. The line is held.
    async fn ack(&self, id: &str) -> Result<bool, Fail> {
        let mark = self.row(Table::Told, id).ok_or_else(|| Fail::Line("no mark".to_owned()))?;
        let (episode, order) = self.episode();
        let saved = truthy(&mark, "episode") && mark.get("episode").and_then(Value::as_str) == Some(episode.as_str());
        let same = mark.get("order_no").and_then(Value::as_i64) == Some(order);
        let body = if saved && same { rules::encode(&mark) } else { rules::encode(&json!({"state": field(&mark, "state")?})) };
        let Ok(reply) = self.call("POST", &format!("/v1/jobs/{id}/told"), &body).await? else { return Ok(false) };
        if !matches!(reply.status, 200 | 404 | 409 | 422) {
            return Ok(false);
        }
        {
            let mut state = self.state.borrow_mut();
            // the queue knows it now; should it come up untold again, an older copy was restored
            if reply.status == 200 {
                state.handed.remove(id);
            }
            // another phone's job has a later number, so a told cannot name what is saved: the next handshake does
            if saved && !same {
                state.ready = false;
            }
        }
        self.desk.map(Table::Told, id, None).await?;
        Ok(true)
    }

    /// Something of him about a job: sent once, and only over a line that stands.
    async fn act(&self, id: &str, path: &str, body: &str) -> Result<QueueAnswer, Stop> {
        let _turn = spawn::wait(self.line.enter()).await?;
        if !self.ready() || !rules::is_job_id(id) {
            return Ok(answer("unavailable"));
        }
        Ok(self.post(id, path, body).await?)
    }

    /// The line is held.
    async fn post(&self, id: &str, path: &str, body: &str) -> Result<QueueAnswer, Fail> {
        let look = |course: &Self| {
            course.state.borrow_mut().again.insert(id.to_owned(), Vec::new());
        };
        Ok(match self.call("POST", &format!("/v1/jobs/{id}/{path}"), body).await? {
            Ok(reply) if reply.status < 500 => {
                look(self);
                let text = |name: &str, fallback: &str| reply.body.get(name).map_or_else(|| fallback.to_owned(), value::str);
                QueueAnswer { code: text("error", ""), id: text("id", id), state: text("state", ""), merged: false }
            }
            Err(lost) if lost.sent => {
                look(self);
                answer("unknown")
            }
            Ok(_) | Err(_) => answer("unavailable"),
        })
    }

    /// Writes an order down and tries to hand it in; `found` hears what became of it. The line is held.
    async fn hand_in(&self, order: Order, found: &Promise<Option<QueueAnswer>>) -> Result<(), Stop> {
        let Order { key, device, title, body } = order;
        let row = json!({"device": device, "title": title, "body": body, "at": self.clock.wall()});
        let written = async {
            if self.desk.book().data.is_none() {
                self.load().await?;
            }
            self.desk.map(Table::Orders, &key, Some(row)).await?;
            Ok::<_, Fail>(())
        }
        .await;
        let result = match written {
            Err(Fail::Stop(stop)) => return Err(stop),
            Err(fail) => {
                self.broke(&fail);
                // he was told that it is still being tried
                if found.get().is_some() {
                    let at = self.clock.wall();
                    self.drop_order(Dropped { key: key.clone(), device, title, code: "gave_up".to_owned(), at });
                }
                answer("disk")
            }
            Ok(()) if self.ready() => {
                let sent = match self.expire().await {
                    Ok(()) => self.send_orders(&key, Some(found)).await,
                    Err(fail) => Err(fail),
                };
                match sent {
                    Ok(result) => result,
                    Err(Fail::Stop(stop)) => return Err(stop),
                    Err(Fail::Disk(why)) => {
                        self.broke(&Fail::Disk(why));
                        answer("unavailable")
                    }
                    Err(Fail::Line(_)) => answer("unavailable"),
                }
            }
            Ok(()) => answer("unavailable"),
        };
        // in the file, or never to be
        self.desk.book().unwritten.remove(&key);
        let result = if result.code == "unavailable" { unavailable(&key) } else { result };
        found.set(Some(result));
        Ok(())
    }

    /// Asks the queue for all there is, and says what it has not heard.
    async fn handshake(&self) -> Result<(), Fail> {
        let _turn = spawn::wait(self.line.enter()).await?;
        if self.desk.book().data.is_none() {
            self.load().await?;
        }
        let (episode, order) = self.episode();
        let (after, order_no) = self.after()?;
        let order = u64::try_from(order).unwrap_or(0).max(order_no);
        let target = format!("/v1/jobs?order_no={order}&after={after}&episode={}", text::quote_plus(&episode));
        let reply = self.call("GET", &target, "").await??;
        if reply.status != 200 {
            return Err(Fail::Line("queue snapshot unavailable".to_owned()));
        }
        let jobs = field(&reply.body, "jobs")?.as_array().ok_or_else(|| Fail::Line("jobs are no list".to_owned()))?;
        let latest = u64::try_from(whole(&reply.body, "latest_seq")?).map_err(|_why| Fail::Line("latest_seq".to_owned()))?;
        let mut order_no = order;
        for job in jobs {
            order_no = order_no.max(u64::try_from(whole(job, "order_no")?).unwrap_or(0));
        }
        let mut open = Map::new();
        for job in jobs {
            let id = word(job, "id")?;
            if !self.has(Table::Told, &id) {
                let entry = self.entry(&id, job, None)?;
                open.insert(id, entry);
            }
        }
        self.desk.keep(Changes { after: Some(latest), order_no: Some(order_no), tables: vec![(Table::Open, open)] }).await?;
        self.heard();
        let mut shown: IndexMap<String, Summary> = IndexMap::new();
        for job in jobs {
            let s = field(job, "s")?;
            if value::truthy(s) {
                let row =
                    s.as_str().and_then(|s| rules::summary(job, s)).ok_or_else(|| Fail::Line("a job that lacks a field".to_owned()))?;
                shown.insert(row.id.clone(), row);
            }
        }
        {
            let mut state = self.state.borrow_mut();
            for id in shown.keys() {
                state.handed.remove(id);
            }
        }
        self.install(shown.into_values().collect());
        {
            let mut state = self.state.borrow_mut();
            let mut again = IndexMap::new();
            for job in jobs {
                let id = word(job, "id")?;
                if !truthy(job, "s") {
                    if !state.handed.contains_key(&id) {
                        again.insert(id, Vec::new());
                    }
                } else if field(job, "state")? != "cancelling" {
                    // a restore brought it back
                    state.answered.remove(&id);
                }
            }
            state.again = again;
        }
        // before an end is handed out: an order sent without an answer names its job first
        self.send_stops().await?;
        self.state.borrow_mut().ready = true;
        Ok(())
    }

    /// The news of the queue, until it says goodbye.
    async fn stream(&self) -> Result<(), Fail> {
        let mut line = self.connect().await?;
        let after = self.after()?.0;
        let target = format!("/v1/news?after={after}");
        let reply = spawn::wait(Box::pin(line.exchange("GET", &target, b"", &[], true))).await??;
        if reply.status != 200 {
            return Err(Fail::Line("queue news unavailable".to_owned()));
        }
        let mut buffer = Vec::new();
        loop {
            let now = self.clock.mono();
            // ten seconds after the last word of the queue the line is taken to be lost
            let within = (self.desk.book().heard.unwrap_or(0.0) + rules::SEEN_S - now).clamp(0.0, rules::SEEN_S);
            let chunk = spawn::wait(line.chunk(Duration::from_secs_f64(within))).await??;
            buffer.extend_from_slice(&chunk);
            if buffer.len() > FRAME_BYTES {
                return Err(Fail::Line("queue frame too large".to_owned()));
            }
            while let Some(at) = buffer.windows(2).position(|pair| pair == b"\n\n") {
                let rest = buffer.split_off(at.saturating_add(2));
                let mut frame = std::mem::replace(&mut buffer, rest);
                frame.truncate(at);
                match frame.as_slice() {
                    b": bye" => return Ok(()),
                    b": beat" => self.heard(),
                    _ => {
                        if let Some(news) = frame.strip_prefix(b"data: ") {
                            let news: Value = serde_json::from_slice(news).map_err(|_why| Fail::Line("news that is no JSON".to_owned()))?;
                            self.clock
                                .timeout(NEWS_S, Box::pin(self.news(&news)))
                                .await
                                .map_err(|_late| Fail::Line("news took too long".to_owned()))??;
                        }
                    }
                }
            }
        }
    }

    async fn news(&self, news: &Value) -> Result<(), Fail> {
        let _turn = spawn::wait(self.line.enter()).await?;
        let seq = u64::try_from(whole(news, "seq")?).unwrap_or(0);
        let after = seq.max(self.after()?.0);
        self.desk.keep(Changes { after: Some(after), ..Changes::default() }).await?;
        let id = word(news, "id")?;
        let applied = news.get("applied").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_i64).collect();
        if rules::is_job_id(&id) && Box::pin(self.inspect(&id, applied)).await?.is_none() {
            return Err(Fail::Line("queue frame could not be inspected".to_owned()));
        }
        Ok(())
    }

    /// What goes on beside the news while the line stands: what is old, what waits to be said and to be looked at.
    async fn tick(&self) -> Result<(), Fail> {
        let mut resend = 0.0;
        while self.ready() {
            {
                let _turn = spawn::wait(self.line.enter()).await?;
                self.expire().await?;
                self.flush_marks().await?;
            }
            let now = self.clock.mono();
            if now >= resend {
                resend = now + RESEND_S;
                {
                    let mut state = self.state.borrow_mut();
                    for id in std::mem::take(&mut state.look_again) {
                        state.handed.remove(&id);
                        state.again.insert(id, Vec::new());
                    }
                }
                {
                    let _turn = spawn::wait(self.line.enter()).await?;
                    Box::pin(self.send_orders("", None)).await?;
                }
                for (id, _) in self.rows(Table::Told, |_, _| true)? {
                    let _turn = spawn::wait(self.line.enter()).await?;
                    if self.has(Table::Told, &id) && !self.ack(&id).await? {
                        break;
                    }
                }
            }
            let again: Vec<String> = self.state.borrow().again.keys().cloned().collect();
            for id in again {
                let _turn = spawn::wait(self.line.enter()).await?;
                let applied = self.state.borrow().again.get(&id).cloned();
                if let Some(applied) = applied
                    && Box::pin(self.inspect(&id, applied)).await?.is_none()
                {
                    break;
                }
            }
            spawn::wait(self.clock.sleep(TICK_S)).await?;
        }
        Err(Fail::Line("queue line lost".to_owned()))
    }

    /// One life of the line: the file brought up to date, the handshake, and the news with the tick beside it until
    /// either ends.
    async fn round(&self, delay: &mut f64, outage: &mut bool) -> Result<(), Fail> {
        {
            let _turn = spawn::wait(self.line.enter()).await?;
            if self.desk.book().data.is_none() {
                self.load().await?;
            }
            self.expire().await?;
            self.flush_marks().await?;
        }
        Box::pin(self.handshake()).await?;
        (*delay, *outage) = (FIRST_S, false);
        let stream = pin!(self.stream());
        let tick = pin!(self.tick());
        match select(stream, tick).await {
            Either::Left((ended, _)) | Either::Right((ended, _)) => ended,
        }
    }
}

/// The end of a job as the gateway is told it.
fn ended(id: &str, job: &Value, applied: Vec<i64>) -> Result<Ended, Fail> {
    let odd = |what: &str| Fail::Line(what.to_owned());
    let ended_at =
        DateTime::fromisoformat(&word(job, "ended_at")?).and_then(DateTime::timestamp).map_err(|_why| odd("ended_at is no time"))?;
    let mut applied = applied;
    for effect in field(job, "effects")?.as_array().ok_or_else(|| odd("effects are no list"))? {
        if field(effect, "state")? == "applied" {
            applied.push(whole(effect, "n")?);
        }
    }
    applied.sort_unstable();
    applied.dedup();
    Ok(Ended {
        id: id.to_owned(),
        device: word(job, "device")?,
        title: word(job, "title")?,
        state: word(job, "state")?,
        kind: word(job, "kind")?,
        strict: field(job, "strict")?.as_bool().ok_or_else(|| odd("strict is no answer"))?,
        ended_at,
        order_no: whole(job, "order_no")?,
        result: job.get("result").and_then(Value::as_object).cloned(),
        text: said(job, "result_text"),
        applied,
        result_state: said(job, "result_state"),
    })
}
