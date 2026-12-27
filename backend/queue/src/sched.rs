//! The scheduler (design 4.5, 6.2): one task that owns nothing that outlives a pass. A pass
//! raises what is due, finishes committed dispatches, settles, stops and starts; between two
//! passes it sleeps until it is woken or the tick comes.
//!
//! The one connection is behind a `std::sync::Mutex`, taken for one transaction or one read
//! and never held over an `.await`, a process or an fsync of our own files.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rusqlite::Connection;
use tokio::net::UnixDatagram;
use tokio::sync::Notify;
use tracing::{error, warn};

use crate::config::Settings;
use crate::db::Database;
use crate::store::rules::Now;
use crate::store::{self, Answer, Error, Event, reads};
use crate::{helpers, launch, settle, stop};

const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";

/// The job and number of an attempt.
type Key = (String, i64);

pub struct Runner {
    pub(crate) settings: Settings,
    pub(crate) boot_id: String,
    db: Arc<Mutex<Database>>,
    /// One permit: a wake that comes during a pass makes the next one follow at once, and
    /// any number of them are one. Nothing is queued, so nothing overflows.
    wake: Notify,
    stopping: Arc<AtomicBool>,
    /// The dispatches this process has taken up; true while the task runs. Such a number is
    /// not fenced, and it is never taken up twice.
    flights: Mutex<HashMap<Key, bool>>,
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
        db: Arc<Mutex<Database>>,
        stopping: Arc<AtomicBool>,
    ) -> io::Result<Arc<Self>> {
        let boot_id = fs::read_to_string(BOOT_ID)?.trim().to_owned();
        Ok(Arc::new(Self {
            settings,
            boot_id,
            db,
            wake: Notify::new(),
            stopping,
            flights: Mutex::default(),
        }))
    }

    /// After every committed change of a job, and when a record may be there.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    fn flights(&self) -> MutexGuard<'_, HashMap<Key, bool>> {
        self.flights.lock().unwrap_or_else(PoisonError::into_inner)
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
        drop(self.db.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// One transaction or read. Nothing is written once the service stops (9.6), nor while
    /// the database is degraded (4.6). A panic inside rolls the transaction back.
    pub(crate) fn with<T>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        if self.stopping() {
            return Err(Error::Refused("stopping"));
        }
        work(db.ready().ok_or(Error::Refused("degraded"))?)
    }

    /// `with`, the failure logged: the pass goes on without the answer.
    pub(crate) fn with_logged<T>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T, Error>,
    ) -> Option<T> {
        match self.with(work) {
            Ok(found) => Some(found),
            Err(Error::Refused("stopping" | "degraded")) => None,
            Err(e) => {
                error!("the database could not be read: {e}");
                None
            }
        }
    }

    /// An event on the job as it stands now; the rules guard state and attempt.
    pub(crate) fn raise(&self, job: &str, event: Event) -> Result<Answer, Error> {
        self.with(|conn| {
            let version = reads::version(conn, job)?;
            store::apply(conn, &self.settings.prefix, job, version, event)
        })
    }

    /// `raise` where a refusal means only that the job has moved on.
    pub(crate) fn report(&self, job: &str, event: Event) -> Option<Answer> {
        self.raise(job, event)
            .inspect_err(|e| warn!("event on {job}: {e}"))
            .ok()
    }

    /// The tick, or a second while a stored time (they are whole seconds) is pending.
    fn next_wait(&self) -> Duration {
        let tick = self.settings.times.settle_every;
        match self.with_logged(|conn| reads::awaits_time(conn)) {
            Some(true) => tick.min(Duration::from_secs(1)),
            _ => tick,
        }
    }
}

/// The socket in the runtime folder: any datagram wakes the loop. Without it, and after a
/// failed receive, the tick still finds every record.
fn listen(run: &Arc<Runner>) -> io::Result<()> {
    let runtime = &run.settings.runtime;
    helpers::make_dir(runtime)?;
    let path = runtime.join(helpers::SOCKET);
    match fs::remove_file(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let socket = UnixDatagram::bind(&path)?;
    fs::set_permissions(&path, Permissions::from_mode(0o600))?;
    let run = Arc::clone(run);
    tokio::spawn(async move {
        let mut message = [0; 64];
        loop {
            match socket.recv(&mut message).await {
                // The degraded state of 4.6 (step 2) is entered here.
                Ok(length) if message[..length] == *b"disk_full" => {
                    warn!("a helper reports disk_full")
                }
                Ok(_) => {}
                Err(e) => return error!("the runtime socket failed: {e}"),
            }
            run.wake();
        }
    });
    Ok(())
}

pub async fn run(run: Arc<Runner>) {
    if let Err(e) = listen(&run) {
        error!("no socket in the runtime folder, records are found by the tick: {e}");
    }
    while !run.stopping() {
        // A task of its own: a panic ends this pass, not the loop.
        if let Err(e) = tokio::spawn(pass(Arc::clone(&run))).await {
            error!("a pass ended early: {e}");
        }
        let _ = tokio::time::timeout(run.next_wait(), run.wake.notified()).await;
    }
}

async fn pass(run: Arc<Runner>) {
    // 4.5 step 6: what is due comes before the choice of the next start. The deadlines of
    // 6.1 (step 2) are raised here, beside `retry_due`.
    let now = Now::take().text();
    for job in run
        .with_logged(|conn| reads::retries_due(conn, &now))
        .unwrap_or_default()
    {
        run.report(&job, Event::RetryDue {});
    }
    let Some(items) = run.with_logged(|conn| reads::unsettled(conn)) else {
        return;
    };
    run.flights()
        .retain(|(job, n), running| *running || items.iter().any(|i| i.job == *job && i.n == *n));
    launch::finish(&run, &items);
    let shown = settle::settle(&run, &items).await;
    stop::carry_out(&run, &items, &shown).await;
    settle::sweep_tmp(&run).await;
    // 4.4 (step 2): the units are listed here, and a stray blocks its resource below.
    start(&run);
}

/// 6.2: the `queued` jobs in `seq` order, each on a free resource it fits; the store
/// refuses a held job. Four slots bound the launches that run at once.
fn start(run: &Arc<Runner>) {
    let Some((queued, mut taken)) =
        run.with_logged(|conn| Ok((reads::queued(conn)?, reads::taken(conn)?)))
    else {
        return;
    };
    for job in queued {
        let fits: &[&str] = match (job.effect, job.gpu) {
            (false, Some(0)) => &["gpu0"],
            (false, Some(1)) => &["gpu1"],
            (false, Some(_)) => &[],
            _ => &["cpu1", "cpu2"],
        };
        let Some(resource) = fits.iter().find(|r| !taken.iter().any(|t| t == *r)) else {
            continue;
        };
        let resource = (*resource).to_owned();
        let event = Event::Start {
            resource: resource.clone(),
        };
        match run.raise(&job.id, event) {
            Ok(answer) => {
                taken.push(resource);
                if let Some(n) = answer.attempt {
                    launch::begin(run, &job.id, n);
                }
            }
            Err(Error::Refused("held" | "phase_limit" | "not_applicable" | "stopping")) => {}
            Err(e) => error!("start of {}: {e}", job.id),
        }
    }
}
