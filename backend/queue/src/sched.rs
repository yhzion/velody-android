//! The scheduler (design 4.5, 6.2): one task that owns nothing that outlives a pass. A pass
//! finishes committed dispatches, settles, stops, raises deadlines, looks for strays and
//! starts; between two passes it sleeps until it is woken or the tick comes. While the
//! database is degraded a pass does nothing (4.6).
//!
//! The one connection is behind a `std::sync::Mutex`, taken for one transaction or a few
//! reads and writes of it, and never held over an `.await`, a process or an fsync of our own
//! files. Health never waits for it (9.2 operation 11): what it says is renewed under the
//! lock after every committed change and at every degrading.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};
use std::thread::Thread;
use std::time::{Duration, Instant};

use rusqlite::{Connection, InterruptHandle};
use tokio::sync::{Notify, Semaphore, watch};
use tracing::{error, warn};

use crate::config::Settings;
use crate::db::{BOOT_ID, Database, DegradedReason, Storage};
use crate::store::reads::{Queued, Timed, Unsettled};
use crate::store::rules::{Now, fits};
use crate::store::{self, Answer, Error, Event, State, reads};
use crate::{degraded, launch, settle, stop, strays};

/// The job and number of an attempt.
type Key = (String, i64);

/// What health shows of the file (9.2 operation 11): the high-water of `news` and the
/// jobs not ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Well {
    pub latest_seq: i64,
    pub unfinished: i64,
}

/// Why health shows no counters: 503 `stopping`, 503 `degraded` with its reason, or 500
/// for a read that failed otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unwell {
    Stopping,
    Degraded(DegradedReason),
    Unreadable,
}

/// How long health waits for a writer before it answers from its last reading.
const HEALTH_WAIT: Duration = Duration::from_millis(200);
/// Total stop budget (9.6), with margin before the service's 10 s limit.
pub const SHUTDOWN_BOUND: Duration = Duration::from_millis(9500);
/// How long the end waits for the upkeep thread (9.6); a hanging disk never holds it longer.
const UPKEEP_BOUND: Duration = Duration::from_secs(1);

impl Well {
    fn of(counters: reads::Counters) -> Self {
        Self {
            latest_seq: counters.latest_seq,
            unfinished: counters.unfinished,
        }
    }
}

impl Unwell {
    /// What a failed use of the database means to health, as `storage_error` answers it.
    fn of(error: &Error) -> Self {
        match error {
            Error::Refused("stopping") => Self::Stopping,
            Error::DiskFull => Self::Degraded(DegradedReason::DiskFull),
            Error::Corrupt(_) => Self::Degraded(DegradedReason::DatabaseCorrupt),
            Error::Degraded(reason) => Self::Degraded(*reason),
            Error::Busy | Error::NotFound | Error::Refused(_) | Error::Sqlite(_) => {
                Self::Unreadable
            }
        }
    }
}

/// Health's reading of the database as it stands, under its lock.
fn reading(db: &Database) -> Result<Well, Unwell> {
    match db {
        Database::Ready(conn) => reads::counters(conn)
            .map(Well::of)
            .map_err(|e| Unwell::of(&e)),
        Database::Degraded { reason, .. } => Err(Unwell::Degraded(*reason)),
    }
}

/// Rows the connection has changed since it was opened; a degraded database holds none.
fn changes(db: &Database) -> u64 {
    match db {
        Database::Ready(conn) => conn.total_changes(),
        Database::Degraded { .. } => 0,
    }
}

pub struct Runner {
    pub(crate) settings: Settings,
    pub(crate) boot_id: String,
    db: Arc<Mutex<Database>>,
    db_path: PathBuf,
    backups_dir: PathBuf,
    /// One permit: a wake that comes during a pass makes the next one follow at once, and
    /// any number of them are one. Nothing is queued, so nothing overflows.
    wake: Notify,
    /// Says "look" to the readers of news (9.4); the file is the truth, a wake is a hint.
    /// A watch: wakes that come before a reader looks again are one, and none is kept.
    pub(crate) news: watch::Sender<u64>,
    /// The places of the streams of news (9.4).
    pub(crate) streams: Arc<Semaphore>,
    stopping: Arc<AtomicBool>,
    // Read or changed under the database lock when admitting a write or taking a snapshot.
    pub(crate) snapshot_taken: AtomicBool,
    /// Raised under the database lock at every degrading (4.6). A stream remembers it when
    /// it opens and ends with `: bye` when it has changed, also when the database came
    /// back before the reader looked.
    pub(crate) degrades: AtomicU64,
    /// The strict results whose text a reboot took have been stored as lost since the start.
    text_checked: AtomicBool,
    warn_no_workers: LazyLock<()>,
    /// The dispatches this process has taken up; true while the task runs. Such a number is
    /// not fenced, and it is never taken up twice.
    flights: Mutex<HashMap<Key, bool>>,
    strays: Mutex<strays::Watch>,
    /// The jobs a commit has changed whose folders the upkeep thread has yet to look at.
    due: Mutex<HashSet<String>>,
    /// The thread that brings a degraded database back.
    watcher: OnceLock<Thread>,
    /// The upkeep thread, the watcher thread and the pass loop, held so their death is heard.
    watcher_handle: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The upkeep thread and the channel that says it has ended.
    upkeep: Mutex<Option<(std::thread::JoinHandle<()>, Receiver<()>)>>,
    passes: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The daily copy's own connection, so stopping cuts it short. Set and cleared by
    /// the upkeep thread under this lock.
    copy: Mutex<Option<InterruptHandle>>,
    /// Health's last reading of the file (9.2 operation 11), renewed under the database
    /// lock after every committed change, degradation and recovery; health answers from
    /// it while a write holds the database.
    vital: Mutex<Result<Well, Unwell>>,
}

/// Held by a launch task. Its drop, however the task ends (return, panic, a dropped
/// future), hands the attempt to the settle.
pub(crate) struct Flight {
    run: Arc<Runner>,
    key: Key,
}

impl Drop for Flight {
    fn drop(&mut self) {
        if let Some(running) = self.run.flights().get_mut(&self.key) {
            *running = false;
        }
        self.run.wake();
    }
}

impl Runner {
    pub fn new(
        settings: Settings,
        storage: &Storage,
        db: Arc<Mutex<Database>>,
        stopping: Arc<AtomicBool>,
    ) -> io::Result<Arc<Self>> {
        let boot_id = fs::read_to_string(BOOT_ID)?.trim().to_owned();
        let strays = Mutex::new(strays::Watch::new(settings.workers.is_some()));
        let vital = Mutex::new(reading(&db.lock().unwrap_or_else(PoisonError::into_inner)));
        Ok(Arc::new(Self {
            settings,
            boot_id,
            db,
            db_path: storage.db_path.clone(),
            backups_dir: storage.backups_dir.clone(),
            wake: Notify::new(),
            news: watch::channel(0).0,
            streams: Arc::new(Semaphore::new(crate::http::news::MAX_STREAMS)),
            stopping,
            snapshot_taken: AtomicBool::new(false),
            degrades: AtomicU64::new(0),
            text_checked: AtomicBool::new(false),
            warn_no_workers: LazyLock::new(|| {
                warn!("no worker folder configured; queued jobs will not be launched");
            }),
            flights: Mutex::default(),
            strays,
            due: Mutex::default(),
            watcher: OnceLock::new(),
            watcher_handle: Mutex::new(None),
            upkeep: Mutex::new(None),
            passes: Mutex::new(None),
            copy: Mutex::new(None),
            vital,
        }))
    }

    /// After every committed change of a job, and when a record may be there. The readers
    /// of the news hear it too.
    pub fn wake(&self) {
        self.wake.notify_one();
        self.tell();
    }

    /// A change is news (9.4): every reader looks at the file again. The scheduler's own
    /// events tell the readers alone.
    pub(crate) fn tell(&self) {
        self.news
            .send_modify(|count| *count = count.saturating_add(1));
    }

    /// 9.4, "at that commit": what a commit closed in the job's folders goes right after it,
    /// by the thread that owns the files. The committer does not wait for it.
    pub(crate) fn sweep_soon(&self, job: &str) {
        let mut due = self.due.lock().unwrap_or_else(PoisonError::into_inner);
        due.insert(job.to_owned());
    }

    pub(crate) fn take_due(&self) -> HashSet<String> {
        std::mem::take(&mut *self.due.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    fn flights(&self) -> MutexGuard<'_, HashMap<Key, bool>> {
        self.flights.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn strays(&self) -> MutexGuard<'_, strays::Watch> {
        self.strays.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn database(&self) -> MutexGuard<'_, Database> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the dispatch up, once in the life of this process.
    pub(crate) fn take(self: &Arc<Self>, job: &str, n: i64) -> Option<Flight> {
        let key = (job.to_owned(), n);
        match self.flights().entry(key.clone()) {
            Entry::Occupied(_) => return None,
            Entry::Vacant(entry) => entry.insert(true),
        };
        Some(Flight {
            run: Arc::clone(self),
            key,
        })
    }

    /// `Some(true)` while a task of this process works on the number, `Some(false)` after it.
    pub(crate) fn flight(&self, job: &str, n: i64) -> Option<bool> {
        self.flights().get(&(job.to_owned(), n)).copied()
    }

    /// Stop admitting writes and interrupt the daily copy before draining connections.
    pub fn begin_stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.cut_copy();
        self.wake();
        if let Some(watcher) = self.watcher.get() {
            watcher.unpark();
        }
    }

    /// Stop without a connection drain, for callers that have no HTTP door.
    pub fn close(&self) {
        let now = Instant::now();
        self.close_by(now.checked_add(SHUTDOWN_BOUND).unwrap_or(now));
    }

    /// Let an open transaction end and upkeep remove its part, but never wait past the
    /// common deadline. SQLite will roll back an unfinished transaction on restart.
    pub fn close_by(&self, deadline: Instant) {
        self.begin_stop();
        let upkeep = self
            .upkeep
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(self.database_until(deadline));
        if let Some((thread, ended)) = upkeep {
            let left = deadline.saturating_duration_since(Instant::now());
            Self::join_within(thread, ended, left.min(UPKEEP_BOUND));
        }
    }

    /// Joins the upkeep thread unless `bound` passes first; a panic of it was heard as it
    /// happened.
    fn join_within(thread: std::thread::JoinHandle<()>, ended: Receiver<()>, bound: Duration) {
        match ended.recv_timeout(bound) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => drop(thread.join()),
            Err(mpsc::RecvTimeoutError::Timeout) => warn!(
                "the upkeep thread is still busy at the end; a copy it was making is thrown away at the next start"
            ),
        }
    }

    /// The daily copy being made, for shutdown to cut; `None` once it is over.
    pub(crate) fn copying(&self, copy: Option<InterruptHandle>) {
        *self.copy.lock().unwrap_or_else(PoisonError::into_inner) = copy;
    }

    fn cut_copy(&self) {
        if let Some(handle) = self
            .copy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            handle.interrupt();
        }
    }

    /// What health says (9.2 operation 11). Stopping is said at once. A database that is
    /// free within `HEALTH_WAIT` is read as it stands and the reading is kept; one that a
    /// write still holds answers from the kept reading, renewed under the lock after
    /// committed changes and at every degradation and recovery.
    pub fn health(&self) -> Result<Well, Unwell> {
        self.health_after_read(HEALTH_WAIT, || {})
    }

    fn health_after_read(&self, wait: Duration, after_read: impl FnOnce()) -> Result<Well, Unwell> {
        if self.stopping() {
            return Err(Unwell::Stopping);
        }
        if let Some(mut db) = self.database_within(wait) {
            let answer = self
                .using(&mut db, |conn| reads::counters(conn))
                .map(Well::of)
                .map_err(|e| Unwell::of(&e));
            after_read();
            self.keep_reading(answer);
            drop(db);
            answer
        } else {
            *self.vital.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    /// Publish only under the database lock: a later health, write or degradation wins.
    fn keep_reading(&self, answer: Result<Well, Unwell>) {
        *self.vital.lock().unwrap_or_else(PoisonError::into_inner) = answer;
    }

    /// The database if a writer frees it within `bound`, else `None`.
    fn database_within(&self, bound: Duration) -> Option<MutexGuard<'_, Database>> {
        let now = Instant::now();
        self.database_until(now.checked_add(bound).unwrap_or(now))
    }

    fn database_until(&self, until: Instant) -> Option<MutexGuard<'_, Database>> {
        loop {
            match self.db.try_lock() {
                Ok(db) => return Some(db),
                Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
                Err(TryLockError::WouldBlock) => {
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return None;
                    }
                    crate::sys::sleep(left.min(Duration::from_millis(1)));
                }
            }
        }
    }

    pub(crate) fn degraded(&self) -> bool {
        self.database().ready().is_none()
    }

    pub(crate) fn degrades(&self) -> u64 {
        self.degrades.load(Ordering::Relaxed)
    }

    pub(crate) fn backup_allowed(&self) -> bool {
        !self.stopping() && !self.degraded()
    }

    pub(crate) fn db_path(&self) -> &std::path::Path {
        &self.db_path
    }

    pub(crate) fn backups_dir(&self) -> &std::path::Path {
        &self.backups_dir
    }

    /// Maintenance work: a failure is logged by the caller and retried, never degrading
    /// the service (9.4, 10).
    pub(crate) fn with_maintenance<T>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut db = self.database();
        if self.stopping() {
            return Err(Error::Refused("stopping"));
        }
        let before = changes(&db);
        let answer = match &mut *db {
            Database::Ready(conn) => work(conn),
            Database::Degraded { reason, .. } => Err(Error::Degraded(*reason)),
        };
        self.refreshed(&db, before);
        drop(db);
        answer
    }

    /// The database is given up (4.6).
    pub(crate) fn degrade(&self, reason: DegradedReason, cause: &str) {
        self.give_up(&mut self.database(), reason, cause);
    }

    fn give_up(&self, db: &mut Database, reason: DegradedReason, cause: &str) {
        if db.degrade(reason, cause) {
            self.keep_reading(reading(db));
            self.snapshot_taken.store(false, Ordering::Relaxed);
            self.degrades.fetch_add(1, Ordering::Relaxed);
            warn!("degraded ({}): {cause}", reason.as_str());
            // 4.6: every stream ends with `: bye`; the readers look and see why.
            self.tell();
            if let Some(watcher) = self.watcher.get() {
                watcher.unpark();
            }
        }
    }

    /// One transaction or a few. Nothing is written once the service stops (9.6), nor while
    /// the database is degraded (4.6); a full or corrupt database found here degrades it. A
    /// panic inside rolls the open transaction back.
    pub fn with<T>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut db = self.database();
        let answer = self.using(&mut db, work);
        drop(db);
        answer
    }

    /// `with` under the database lock, where health reads too without waiting for a writer.
    fn using<T>(
        &self,
        db: &mut Database,
        work: impl FnOnce(&mut Connection) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if self.stopping() {
            return Err(Error::Refused("stopping"));
        }
        let before = changes(db);
        let answer = match &mut *db {
            Database::Ready(conn) => work(conn),
            Database::Degraded { reason, .. } => return Err(Error::Degraded(*reason)),
        };
        self.refreshed(db, before);
        match &answer {
            Err(Error::DiskFull) => {
                let cause = "disk_full: the database takes no write";
                self.give_up(db, DegradedReason::DiskFull, cause);
            }
            Err(Error::Corrupt(why)) => {
                self.give_up(db, DegradedReason::DatabaseCorrupt, why);
            }
            Ok(_)
            | Err(
                Error::Refused(_)
                | Error::NotFound
                | Error::Busy
                | Error::Degraded(_)
                | Error::Sqlite(_),
            ) => {}
        }
        answer
    }

    /// After work under the lock: what changed is read back at once, so health, held off
    /// by a later write, shows the last committed change and nothing older.
    fn refreshed(&self, db: &Database, before: u64) {
        if changes(db) != before {
            self.keep_reading(reading(db));
        }
    }

    /// `with`, the failure logged: the pass goes on without the answer.
    pub(crate) fn with_logged<T>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T, Error>,
    ) -> Option<T> {
        match self.with(work) {
            Ok(found) => Some(found),
            Err(Error::Refused("stopping") | Error::Degraded(_)) => None,
            Err(e) => {
                error!("the database could not be used: {e}");
                None
            }
        }
    }

    /// An event on the job as it stands now; the rules guard state and attempt. What it
    /// commits is news: the readers look.
    pub(crate) fn raise(&self, job: &str, event: Event) -> Result<Answer, Error> {
        let answer = self.with(|conn| {
            let version = reads::version(conn, job)?;
            store::apply(conn, &self.settings.prefix, job, version, event)
        });
        if answer.as_ref().is_ok_and(|a| a.changed) {
            self.tell();
        }
        answer
    }

    /// `raise` where a refusal means only that the job has moved on.
    pub(crate) fn report(&self, job: &str, event: Event) -> Option<Answer> {
        self.raise(job, event)
            .inspect_err(|e| warn!("event on {job}: {e}"))
            .ok()
    }

    /// The tick, or the interval of the strays when that is shorter, or a second while a
    /// retry or an escalation is pending (stored times are whole seconds). The deadlines of
    /// 6.1 are minutes to days: the tick sees them.
    fn next_wait(&self) -> Duration {
        let times = &self.settings.times;
        let tick = times.settle_every.min(times.stray_every);
        match self.with_logged(|conn| reads::awaits_time(conn)) {
            Some(true) => tick.min(Duration::from_secs(1)),
            _ => tick,
        }
    }
}

/// Start listening before either door serves. After a full disk, lay the socket again
/// before resuming, even if the old socket was unlinked while we were degraded.
pub fn serve(run: Arc<Runner>) {
    let mut listener = degraded::listen(&run)
        .inspect_err(|e| {
            degraded::on_write_error(&run, e);
            error!("no socket in the runtime folder, records are found by the tick: {e}");
        })
        .ok();
    let handle = tokio::runtime::Handle::current();
    let back = {
        let run = Arc::clone(&run);
        move || {
            let _runtime = handle.enter();
            let next = degraded::listen(&run)?;
            if let Some(old) = listener.replace(next) {
                old.abort();
            }
            run.wake();
            Ok(())
        }
    };
    let recovering = Arc::clone(&run);
    match degraded::watch_with(
        Arc::clone(&run.db),
        run.db_path.clone(),
        run.backups_dir.clone(),
        run.settings.runtime.clone(),
        run.settings.times.disk_recheck,
        Arc::clone(&run.stopping),
        (back, move |db: &Database| {
            recovering.keep_reading(reading(db))
        }),
    ) {
        Ok(watcher) => {
            // `serve` is called once for a runner.
            drop(run.watcher.set(watcher.thread().clone()));
            let mut held = run
                .watcher_handle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *held = Some(watcher);
        }
        Err(e) => error!("the watcher thread cannot start: {e}"),
    }
    let upkeep = Arc::clone(&run);
    let (done, ended) = mpsc::sync_channel::<()>(0);
    match crate::sys::thread("upkeep", move || {
        crate::keep::upkeep(upkeep);
        drop(done);
    }) {
        Ok(handle) => {
            let mut held = run.upkeep.lock().unwrap_or_else(PoisonError::into_inner);
            *held = Some((handle, ended));
        }
        Err(e) => error!("the upkeep thread cannot start: {e}"),
    }
    let pass_run = Arc::clone(&run);
    let task = crate::sys::task(passes(pass_run));
    let mut held = run.passes.lock().unwrap_or_else(PoisonError::into_inner);
    *held = Some(task);
}

async fn passes(run: Arc<Runner>) {
    while !run.stopping() {
        // A task of its own: a panic ends this pass, not the loop.
        if let Err(e) = crate::sys::task(pass(Arc::clone(&run))).await {
            error!("a pass ended early: {e}");
        }
        match tokio::time::timeout(run.next_wait(), run.wake.notified()).await {
            Ok(()) | Err(_) => {}
        }
    }
}

async fn pass(run: Arc<Runner>) {
    let Some(items) = run
        .with_logged(|conn| {
            if reads::restore_pending(conn)? {
                return Ok(None);
            }
            let mut owned = reads::unsettled(conn)?;
            owned.retain(|item| strays::owns(&run, item));
            Ok(Some(owned))
        })
        .flatten()
    else {
        return;
    };
    forget(&mut run.flights(), &items);
    launch::finish(&run, &items);
    let shown = settle::settle(&run, &items).await;
    stop::carry_out(&run, &items, &shown).await;
    settle::sweep_tmp(&run).await;
    // 8.1: after the settle, so that what the start itself ended is seen too.
    if !run.text_checked.load(Ordering::Relaxed) {
        let done = crate::keep::record_gone_text(&run);
        run.text_checked.store(done, Ordering::Relaxed);
    }
    // 4.5 step 6: what is due comes before the choice of the next start, and after the
    // settle: a number that never ran is due at once and keeps its place (6.2).
    raise_due(&run);
    start(&run).await;
}

/// Drops what no pass asks for any more: an ended task whose attempt has its outcome.
fn forget(flights: &mut HashMap<Key, bool>, items: &[Unsettled]) {
    flights
        .retain(|(job, n), running| *running || items.iter().any(|i| i.job == *job && i.n == *n));
}

/// The event a stored time of the job has made due (6.1): the age before a retry.
fn due(job: &Timed, now: &str) -> Option<Event> {
    let passed = |at: &Option<String>| at.as_deref().is_some_and(|at| at <= now);
    match job.state {
        State::Queued | State::RetryWait if passed(&job.age_deadline) => {
            Some(Event::AgeDeadline {})
        }
        State::RetryWait if passed(&job.retry_at) => Some(Event::RetryDue {}),
        State::AwaitingUser if passed(&job.approval_deadline) => Some(Event::ApprovalDeadline {}),
        State::Uncertain if passed(&job.uncertain_deadline) => Some(Event::UncertainDeadline {}),
        State::Queued
        | State::Starting
        | State::Running
        | State::AwaitingUser
        | State::RetryWait
        | State::Cancelling
        | State::Uncertain
        | State::Succeeded
        | State::Failed
        | State::Cancelled
        | State::Declined
        | State::Unanswered
        | State::Expired
        | State::Replaced
        | State::Unknown => None,
    }
}

/// Raises every due time, each at the version it was read at: the door writes nothing in
/// between. A job that moved is news: the readers look, also when a later commit failed.
fn raise_due(run: &Runner) {
    let mut moved = false;
    let _ = run.with_logged(|conn| {
        for job in reads::timed(conn)? {
            if let Some(event) = due(&job, &Now::take().text())
                && store::apply(conn, &run.settings.prefix, &job.id, job.version, event)?.changed
            {
                moved = true;
                run.sweep_soon(&job.id);
            }
        }
        Ok(())
    });
    if moved {
        run.tell();
    }
}

/// The resource the queued job would start on now: none past its age, none taken by a slot
/// or blocked by a stray.
fn free(job: &Queued, taken: &[String], blocked: &[&str], now: &str) -> Option<&'static str> {
    if job.age_deadline.as_deref().is_some_and(|at| at <= now) {
        return None;
    }
    let mut fits = fits(job.effect, job.gpu).iter().copied();
    fits.find(|r| !blocked.contains(r) && !taken.iter().any(|t| t == r))
}

/// 6.2: the `queued` jobs in `seq` order, each on a free resource it fits; the store
/// refuses a held job. Four slots bound the launches that run at once. 4.4: the units are
/// looked at before every start, and every `stray_every`.
async fn start(run: &Arc<Runner>) {
    if run.settings.workers.is_none() {
        LazyLock::force(&run.warn_no_workers);
        strays::blocked_resources(run, false).await;
        return;
    }
    let read = || run.with_logged(|conn| Ok((reads::queued(conn)?, reads::taken(conn)?)));
    let wanted = read().is_some_and(|(queued, taken)| {
        let now = Now::take().text();
        let mut queued = queued.iter();
        queued.any(|job| free(job, &taken, &[], &now).is_some())
    });
    let Some(blocked) = strays::blocked_resources(run, wanted).await else {
        return;
    };
    if !wanted {
        return;
    }
    // Read again: the door has gone on while systemd answered.
    let Some((queued, mut taken)) = read() else {
        return;
    };
    for job in queued {
        let Some(resource) = free(&job, &taken, &blocked, &Now::take().text()) else {
            continue;
        };
        let event = Event::Start {
            resource: resource.to_owned(),
        };
        match run.raise(&job.id, event) {
            Ok(answer) => {
                taken.push(resource.to_owned());
                if let Some(n) = answer.attempt {
                    launch::begin(run, &job.id, n);
                }
            }
            Err(
                Error::Refused(
                    "held" | "phase_limit" | "age_deadline" | "not_applicable" | "stopping",
                )
                | Error::Degraded(_),
            ) => {}
            Err(e) => error!("start of {}: {e}", job.id),
        }
    }
}

#[cfg(test)]
impl Runner {
    /// Whether a wake is waiting; it is taken.
    pub(crate) async fn take_wake(&self) -> bool {
        let woken = tokio::time::timeout(Duration::ZERO, self.wake.notified());
        woken.await.is_ok()
    }
}

/// A runner on a fresh folder and database, for a unit test; nothing runs by itself.
#[cfg(test)]
pub(crate) fn test_runner(tag: &str) -> (Arc<Runner>, crate::test_support::TestDir) {
    runner_for_test(tag, true)
}

#[cfg(test)]
fn runner_for_test(tag: &str, workers: bool) -> (Arc<Runner>, crate::test_support::TestDir) {
    use crate::config::{Times, UnitPrefix};

    let home = crate::helpers::test_folder(tag);
    let storage = crate::db::prepare_storage(&home).unwrap();
    let db = crate::db::open_database(&storage.db_path, &storage.backups_dir).unwrap();
    let long = Duration::from_secs(30);
    let settings = Settings {
        home: home.to_path_buf(),
        runtime: home.join("runtime"),
        xdg_runtime: home.to_path_buf(),
        prefix: UnitPrefix::parse(&format!("vqt-{tag}")).unwrap(),
        workers: workers.then(|| crate::config::Workers::Fixtures {
            dir: home.join("workers"),
            python: "python3".into(),
        }),
        memory_max: "200M".into(),
        episodes: home.join("podcasts"),
        helper: home.join("velody-queue"),
        times: Times {
            settle_every: long,
            launch_limit: long,
            stop_escalate: 30,
            runtime_max: 30,
            timeout_stop: 1,
            stray_every: long.saturating_mul(2),
            disk_recheck: long,
            sweep_every: Duration::from_secs(300),
            backup_check: Duration::from_secs(3600),
        },
        prepare_full: false,
        test_config: None,
    };
    let db = Arc::new(Mutex::new(db));
    let run = Runner::new(settings, &storage, db, Arc::default()).unwrap();
    (run, home)
}

#[cfg(test)]
impl Runner {
    pub(crate) fn test_recovery(&self) -> crate::test_watch::WatchStop {
        crate::test_watch::WatchStop::start(Arc::clone(&self.stopping), |stopping, back| {
            degraded::watch(
                Arc::clone(&self.db),
                self.db_path.clone(),
                self.backups_dir.clone(),
                self.settings.runtime.clone(),
                Duration::from_millis(10),
                stopping,
                back,
            )
            .expect("watcher thread")
        })
    }
}

/// A podcast job admitted through `run`, its id.
#[cfg(test)]
pub(crate) fn test_job(run: &Runner, key: &str, gpu: i64) -> String {
    let order = serde_json::json!({"kind": "podcast", "match_key": key, "gpu": gpu});
    let admitted = run.with(|conn| store::admit(conn, key, store::Submission::read(&order)));
    admitted.unwrap().id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expired_stop_deadline_does_not_wait_for_upkeep() {
        let (run, _home) = test_runner("stop-deadline");
        let (finish, finishing) = mpsc::sync_channel::<()>(0);
        let (done, ended) = mpsc::sync_channel::<()>(0);
        let worker = crate::sys::thread("held-upkeep", move || {
            finishing.recv().unwrap();
            drop(done);
        })
        .unwrap();
        *run.upkeep.lock().unwrap() = Some((worker, ended));
        let now = Instant::now();
        run.close_by(now);
        let waited = now.elapsed();
        finish.send(()).unwrap();
        assert!(
            waited < Duration::from_millis(500),
            "an expired deadline must not start a new upkeep wait: {waited:?}"
        );
    }

    #[test]
    fn health_keeps_the_reading_before_releasing_the_database() {
        let (run, _home) = test_runner("health-order");
        // Give health something new to publish without going through the writes that
        // already refresh it. A second caller forced to use the cache must see it.
        let mut db = run.database();
        db.ready()
            .unwrap()
            .execute(
                "INSERT INTO sqlite_sequence (name, seq) VALUES ('news', 5)",
                [],
            )
            .unwrap();
        drop(db);
        let answer = run.health_after_read(Duration::ZERO, || {
            assert!(matches!(run.db.try_lock(), Err(TryLockError::WouldBlock)));
        });
        let db = run.database();
        assert_eq!(
            answer,
            Ok(Well {
                latest_seq: 5,
                unfinished: 0
            })
        );
        assert_eq!(
            run.health_after_read(Duration::ZERO, || panic!("the database is held")),
            answer
        );
        drop(db);
    }

    #[test]
    fn the_watcher_renews_health_before_the_first_write_after_recovery() {
        let (run, _home) = test_runner("health-recovery");
        drop(test_job(&run, "recover", 0));
        let before = run.health();
        run.degrade(DegradedReason::DiskFull, "fixture");
        let (published, observed) = mpsc::sync_channel(1);
        let recovering = Arc::clone(&run);
        let watcher = degraded::watch_with(
            Arc::clone(&run.db),
            run.db_path.clone(),
            run.backups_dir.clone(),
            run.settings.runtime.clone(),
            Duration::ZERO,
            Arc::clone(&run.stopping),
            (
                || Ok(()),
                move |db: &Database| {
                    recovering.keep_reading(reading(db));
                    if matches!(db, Database::Ready(_)) {
                        published.try_send(()).unwrap();
                    }
                },
            ),
        )
        .unwrap();
        let ready = observed.recv_timeout(Duration::from_secs(3));
        let db = run.database();
        let cached = run.health_after_read(Duration::ZERO, || panic!("the database is held"));
        drop(db);
        run.stopping.store(true, Ordering::SeqCst);
        watcher.thread().unpark();
        watcher.join().unwrap();
        ready.unwrap();
        assert!(before.is_ok());
        assert_eq!(cached, before);
    }

    fn state(run: &Runner, job: &str) -> serde_json::Value {
        run.with(|conn| store::get(conn, job)).unwrap()["job"]["state"].clone()
    }

    #[test]
    fn a_stored_time_is_raised_when_it_has_come_and_the_age_first() {
        let (early, now, late) = ("2026-01-01", "2026-01-02", "2026-01-03");
        let job = |state, age: &str, retry: &str| Timed {
            id: "q".into(),
            version: 1,
            state,
            age_deadline: Some(age.into()),
            approval_deadline: Some(retry.into()),
            uncertain_deadline: Some(retry.into()),
            retry_at: Some(retry.into()),
        };
        let name = |job: Timed| match due(&job, now) {
            Some(Event::AgeDeadline {}) => "age",
            Some(Event::RetryDue {}) => "retry",
            Some(Event::ApprovalDeadline {}) => "approval",
            Some(Event::UncertainDeadline {}) => "uncertain",
            _ => "none",
        };
        assert_eq!(name(job(State::Queued, now, early)), "age");
        assert_eq!(name(job(State::Queued, late, early)), "none");
        assert_eq!(name(job(State::RetryWait, early, early)), "age");
        assert_eq!(name(job(State::RetryWait, late, now)), "retry");
        assert_eq!(name(job(State::RetryWait, late, late)), "none");
        assert_eq!(name(job(State::AwaitingUser, early, now)), "approval");
        assert_eq!(name(job(State::AwaitingUser, early, late)), "none");
        assert_eq!(name(job(State::Uncertain, early, now)), "uncertain");
        assert_eq!(name(job(State::Uncertain, early, late)), "none");
    }

    #[test]
    fn a_start_takes_a_resource_that_is_free_fits_and_has_no_stray() {
        let job = |gpu, effect, age: &str| Queued {
            id: "q".into(),
            gpu,
            age_deadline: Some(age.into()),
            effect,
        };
        let taken = ["cpu1".to_owned()];
        let free = |job: Queued, blocked: &[&str]| free(&job, &taken, blocked, "2026-01-02");
        assert_eq!(free(job(Some(0), false, "2026-01-03"), &[]), Some("gpu0"));
        assert_eq!(free(job(Some(1), false, "2026-01-03"), &["gpu1"]), None);
        assert_eq!(free(job(None, false, "2026-01-03"), &[]), Some("cpu2"));
        assert_eq!(free(job(Some(0), true, "2026-01-03"), &[]), Some("cpu2"));
        assert_eq!(free(job(None, false, "2026-01-03"), &["cpu2"]), None);
        assert_eq!(free(job(Some(0), false, "2026-01-02"), &[]), None, "old");
        assert!(fits(false, Some(2)).is_empty(), "no CPU slot for a GPU");
    }

    #[test]
    fn a_task_is_forgotten_once_it_has_ended_and_its_attempt_is_settled() {
        let item = |job: &str, n| Unsettled {
            job: job.into(),
            n,
            state: State::Starting,
            strict: false,
            unit: "u".into(),
            boot_id: "boot".into(),
            claim: None,
            launched_at: None,
            effect_n: None,
            keyed: None,
            cancel_at: None,
            stop_sent_at: None,
            stop_escalated_at: None,
        };
        let key = |job: &str, n: i64| (job.to_owned(), n);
        let mut flights = HashMap::from([
            (key("runs", 1), true),
            (key("open", 2), false),
            (key("open", 1), false),
            (key("settled", 2), false),
        ]);
        forget(&mut flights, &[item("open", 2)]);
        let mut left: Vec<_> = flights.into_keys().collect();
        left.sort();
        assert_eq!(left, [key("open", 2), key("runs", 1)]);
    }

    #[test]
    fn the_loop_waits_a_tick_and_a_second_only_while_a_time_is_pending() {
        let (run, _home) = test_runner("wait");
        assert_eq!(run.next_wait(), Duration::from_secs(30));
        let job = test_job(&run, "a", 0);
        assert_eq!(run.next_wait(), Duration::from_secs(30));
        let resource = "gpu0".into();
        run.raise(&job, Event::Start { resource }).unwrap();
        run.raise(&job, Event::Cancel {}).unwrap();
        assert_eq!(run.next_wait(), Duration::from_secs(1));
    }

    #[test]
    fn a_due_time_of_the_file_moves_the_job() {
        let (run, _home) = test_runner("due");
        let job = test_job(&run, "a", 0);
        raise_due(&run);
        assert_eq!(state(&run, &job), "queued");
        let sql = "UPDATE jobs SET age_deadline = '2026-01-01T00:00:00Z'";
        run.with(|conn| Ok(conn.execute(sql, [])?)).unwrap();
        raise_due(&run);
        assert_eq!(state(&run, &job), "expired");
    }

    #[tokio::test]
    async fn no_worker_folder_leaves_jobs_queued_but_deadlines_run() {
        let (run, _home) = runner_for_test("no-workers", false);
        let queued = test_job(&run, "a", 0);
        let due = test_job(&run, "b", 1);
        run.with(|conn| {
            conn.execute(
                "UPDATE jobs SET age_deadline = '2000-01-01T00:00:00Z' WHERE id = ?1",
                [&due],
            )?;
            Ok(())
        })
        .unwrap();
        pass(Arc::clone(&run)).await;
        let job = run.with(|conn| store::get(conn, &queued)).unwrap();
        assert_eq!(job["job"]["state"], "queued");
        assert_eq!(job["job"]["attempts"], serde_json::json!([]));
        assert_eq!(state(&run, &due), "expired");
        assert!(run.with(|conn| reads::taken(conn)).unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_start_stores_a_strict_result_whose_text_is_gone_as_lost() {
        let (run, _home) = runner_for_test("gone-text", false);
        let gone = test_job(&run, "gone", 0);
        let kept = test_job(&run, "kept", 1);
        run.with(|conn| {
            conn.execute(
                "UPDATE jobs SET state='succeeded', strict=1, result_state='strict',
                 ended_at=admitted_at",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        let result = run.settings.runtime.join(&kept).join("result");
        fs::create_dir_all(&result).unwrap();
        crate::sys::write_file(result.join("result.txt"), "made up").unwrap();
        pass(Arc::clone(&run)).await;
        let stored = |id: &str| {
            run.with(|conn| store::get(conn, id)).unwrap()["job"]["result_state"].clone()
        };
        assert_eq!(
            (stored(&gone), stored(&kept)),
            ("lost".into(), "strict".into())
        );
    }

    #[tokio::test]
    async fn restore_waits_to_advance_jobs_until_snapshot_commits() {
        let (run, _home) = runner_for_test("restore-gate", false);
        let job = test_job(&run, "a", 0);
        run.with(|conn| {
            conn.execute_batch(
                "UPDATE jobs SET age_deadline = '2000-01-01T00:00:00Z';
                INSERT INTO meta VALUES ('restore_pending', '1');",
            )?;
            Ok(())
        })
        .unwrap();
        pass(Arc::clone(&run)).await;
        assert_eq!(state(&run, &job), "queued");
        run.with(|conn| reads::snapshot(conn, 0, 20, None)).unwrap();
        pass(Arc::clone(&run)).await;
        assert_eq!(state(&run, &job), "expired");
    }

    /// 9.4: what a door call or a stored time closes is gone right after that commit, with
    /// the periodic sweep an hour away.
    #[tokio::test]
    async fn a_commit_that_closes_files_removes_them_without_waiting_for_the_sweep() {
        use axum::body::Bytes;
        use axum::http::Request;
        use serde_json::json;

        let (mut run, home) = test_runner("at-commit");
        Arc::get_mut(&mut run).unwrap().settings.times.sweep_every = Duration::from_secs(3600);
        let app = crate::server::AppState {
            key: [0; 32],
            port: 0,
            nonces: Arc::new(Mutex::new(crate::auth::NonceCache::new(1))),
            runner: Arc::clone(&run),
        };
        let call = |method: &str, path: &str, body: serde_json::Value| {
            let request = Request::builder()
                .method(method)
                .uri(path)
                .header("Idempotency-Key", "k-again");
            let parts = request.body(()).unwrap().into_parts().0;
            let body = if body.is_null() {
                Bytes::new()
            } else {
                body.to_string().into()
            };
            let status = crate::http::dispatch(&app, parts, body).status();
            assert!(status.is_success(), "{method} {path}: {status}");
        };
        call("GET", "/v1/jobs?order_no=0&after=0", json!(null));
        let file = |path: PathBuf| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            crate::sys::write_file(&path, "made up").unwrap();
            path
        };
        let gone = |what: &str, paths: &[&PathBuf]| {
            let until = Instant::now().checked_add(Duration::from_secs(3)).unwrap();
            while paths.iter().any(|path| path.exists()) && Instant::now() < until {
                crate::sys::sleep(Duration::from_millis(10));
            }
            let left: Vec<_> = paths.iter().filter(|path| path.exists()).collect();
            assert!(left.is_empty(), "{what}: still there {left:?}");
        };
        let upkeep = Arc::clone(&run);
        let thread =
            crate::sys::thread("test-upkeep", move || crate::keep::upkeep(upkeep)).unwrap();
        // The first sweep is over once an orphan is gone; what follows cannot be its work.
        let orphan = file(
            run.settings
                .runtime
                .join(format!("q-{}/x", "ab".repeat(16))),
        );
        gone("the first sweep", &[&orphan]);

        // A question on a payload that he does not want, or does not answer in time.
        let asks = |key: &str| {
            let order = json!({"kind": "example", "match_key": key});
            let id = run
                .with(|c| store::admit(c, key, store::Submission::read(&order)))
                .unwrap()
                .id;
            let resource = "cpu1".into();
            run.raise(&id, Event::Start { resource }).unwrap();
            let effect =
                json!({"n":1,"payload_hash":"a".repeat(64),"receiver":"file_task","keyed":true});
            let report = json!({"attempt":1, "effects":[effect]});
            run.raise(&id, Event::read("exit_proposal", report).unwrap())
                .unwrap();
            let payload = run.settings.runtime.join(&id).join("payload/effect-1.json");
            (id, file(payload))
        };
        let (declined, payload) = asks("declined");
        call(
            "POST",
            &format!("/v1/jobs/{declined}/effects/1/decline"),
            json!(null),
        );
        gone("declined", &[&payload]);

        let (late, payload) = asks("unanswered");
        run.with(|conn| {
            conn.execute(
                "UPDATE jobs SET approval_deadline = '2000-01-01T00:00:00Z' WHERE id = ?1",
                [&late],
            )?;
            Ok(())
        })
        .unwrap();
        raise_due(&run);
        gone("unanswered", &[&payload]);

        let told = test_job(&run, "told", 0);
        run.with(|conn| {
            conn.execute(
                "UPDATE jobs SET state='succeeded', strict=1, result_state='strict',
                 ended_at=admitted_at WHERE id=?1",
                [&told],
            )?;
            Ok(())
        })
        .unwrap();
        let result = file(run.settings.runtime.join(&told).join("result/result.txt"));
        call(
            "POST",
            &format!("/v1/jobs/{told}/told"),
            json!({"state": "succeeded"}),
        );
        gone("told", &[&result]);

        let cancelled = test_job(&run, "cancelled", 0);
        let work = file(home.join("work").join(&cancelled).join("a1/order.json"));
        call("POST", &format!("/v1/jobs/{cancelled}/cancel"), json!(null));
        gone("cancelled", &[&work]);

        // A merge closes the revision before it.
        let merged = test_job(&run, "merged", 0);
        let script = file(home.join("work").join(&merged).join("script-1.json"));
        let request = json!({"since": "2026-12-21", "until": "2026-12-27", "about": "gardening", "label": "this week"});
        let order = json!({"kind": "podcast", "request": request, "title": "Garden", "device": "demo",
            "gpu": 0, "match_key": "merged", "replaces": []});
        call("POST", "/v1/jobs", order);
        gone("merged", &[&script]);

        run.close();
        thread.join().unwrap();
    }

    #[test]
    fn nothing_is_written_once_closed_or_degraded() {
        let (run, _home) = test_runner("closed");
        let read = || run.with(|conn| reads::taken(conn));
        assert!(read().is_ok());
        // What the store finds full or corrupt gives the database up.
        let full = run.with(|_| Err::<(), _>(Error::DiskFull));
        assert!(matches!(full, Err(Error::DiskFull)));
        assert!(matches!(
            read(),
            Err(Error::Degraded(DegradedReason::DiskFull))
        ));
        assert!(run.degraded() && !run.stopping());
        run.close();
        assert!(run.stopping());
        assert!(matches!(read(), Err(Error::Refused("stopping"))));
    }

    #[test]
    fn committed_deadlines_are_news_even_when_a_later_write_fails() {
        let (run, _home) = test_runner("due-news");
        let first = test_job(&run, "a", 0);
        let second = test_job(&run, "b", 1);
        run.with(|conn| {
            conn.execute_batch(
                "PRAGMA foreign_keys = ON;
                 UPDATE jobs SET age_deadline = '2000-01-01T00:00:00Z';
                 CREATE TABLE guard_deadline_parent (id INTEGER PRIMARY KEY);
                 CREATE TABLE guard_deadline_child (
                     parent INTEGER REFERENCES guard_deadline_parent(id)
                         DEFERRABLE INITIALLY DEFERRED
                 );
                 CREATE TEMP TRIGGER reject_second_deadline AFTER UPDATE ON jobs
                 WHEN OLD.seq = (SELECT max(seq) FROM jobs) AND NEW.state = 'expired'
                 BEGIN INSERT INTO guard_deadline_child VALUES (1); END;",
            )?;
            Ok(())
        })
        .unwrap();
        let news = run.news.subscribe();
        raise_due(&run);
        assert_eq!(
            (
                state(&run, &first),
                state(&run, &second),
                news.has_changed().unwrap(),
            ),
            (
                serde_json::json!("expired"),
                serde_json::json!("queued"),
                true
            ),
            "a committed deadline remains news after a later failure"
        );
    }
}
