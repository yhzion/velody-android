//! The scheduler (design 4.5, 6.2): one task that owns nothing that outlives a pass. A pass
//! finishes committed dispatches, settles, stops, raises deadlines, looks for strays and
//! starts; between two passes it sleeps until it is woken or the tick comes. While the
//! database is degraded a pass does nothing (4.6).
//!
//! The one connection is behind a `std::sync::Mutex`, taken for one transaction or a few
//! reads and writes of it, and never held over an `.await`, a process or an fsync of our own
//! files.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::Thread;
use std::time::Duration;

use rusqlite::Connection;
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
    warn_no_workers: LazyLock<()>,
    /// The dispatches this process has taken up; true while the task runs. Such a number is
    /// not fenced, and it is never taken up twice.
    flights: Mutex<HashMap<Key, bool>>,
    strays: Mutex<strays::Watch>,
    /// The thread that brings a degraded database back.
    watcher: OnceLock<Thread>,
    /// The upkeep thread, the watcher thread and the pass loop, held so their death is heard.
    watcher_handle: Mutex<Option<std::thread::JoinHandle<()>>>,
    upkeep: Mutex<Option<std::thread::JoinHandle<()>>>,
    passes: Mutex<Option<tokio::task::JoinHandle<()>>>,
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
        let strays = Mutex::new(strays::Watch::new(settings.worker_dir.is_some()));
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
            warn_no_workers: LazyLock::new(|| {
                warn!("no worker folder configured; queued jobs will not be launched");
            }),
            flights: Mutex::default(),
            strays,
            watcher: OnceLock::new(),
            watcher_handle: Mutex::new(None),
            upkeep: Mutex::new(None),
            passes: Mutex::new(None),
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

    /// No write begins after this; one that is open ends first (9.6).
    pub fn close(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.wake();
        if let Some(watcher) = self.watcher.get() {
            watcher.unpark();
        }
        drop(self.database());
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
        match &mut *db {
            Database::Ready(conn) => work(conn),
            Database::Degraded { reason, .. } => Err(Error::Degraded(*reason)),
        }
    }

    /// The database is given up (4.6).
    pub(crate) fn degrade(&self, reason: DegradedReason, cause: &str) {
        self.give_up(&mut self.database(), reason, cause);
    }

    fn give_up(&self, db: &mut Database, reason: DegradedReason, cause: &str) {
        if db.degrade(reason, cause) {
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
        if self.stopping() {
            return Err(Error::Refused("stopping"));
        }
        let answer = match &mut *db {
            Database::Ready(conn) => work(conn),
            Database::Degraded { reason, .. } => return Err(Error::Degraded(*reason)),
        };
        match &answer {
            Err(Error::DiskFull) => {
                let cause = "disk_full: the database takes no write";
                self.give_up(&mut db, DegradedReason::DiskFull, cause);
            }
            Err(Error::Corrupt(why)) => {
                self.give_up(&mut db, DegradedReason::DatabaseCorrupt, why);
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
        drop(db);
        answer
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
    match degraded::watch(
        Arc::clone(&run.db),
        run.db_path.clone(),
        run.backups_dir.clone(),
        run.settings.runtime.clone(),
        run.settings.times.disk_recheck,
        Arc::clone(&run.stopping),
        back,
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
    match crate::sys::thread("upkeep", move || crate::keep::upkeep(upkeep)) {
        Ok(handle) => {
            let mut held = run.upkeep.lock().unwrap_or_else(PoisonError::into_inner);
            *held = Some(handle);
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
            if let Some(event) = due(&job, &Now::take().text()) {
                moved |=
                    store::apply(conn, &run.settings.prefix, &job.id, job.version, event)?.changed;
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
    if run.settings.worker_dir.is_none() {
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
        worker_dir: workers.then(|| home.join("workers")),
        python: "python3".into(),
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
}
