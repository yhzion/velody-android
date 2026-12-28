//! The degraded state (design 4.6): the state is `db.rs`'s; here are the socket a helper
//! reports a full disk on, the probes of the two filesystems and the way back. While it
//! lasts a pass does nothing: nothing starts, nothing is stopped, nothing is admitted; the
//! units go on, and the health answer says why.

use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use std::time::Duration;

use tokio::net::UnixDatagram;
use tracing::{error, info};

use crate::db::{Database, DegradedReason, reopen_database};
use crate::helpers;
use crate::sched::Runner;

/// The socket in the runtime folder: any datagram wakes the loop, `disk_full` degrades
/// first. Without it, and after a failed receive, the tick still finds every record.
pub(crate) fn listen(run: &Arc<Runner>) -> io::Result<tokio::task::JoinHandle<()>> {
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
    Ok(crate::sys::task(async move {
        let mut message = [0; 64];
        loop {
            match socket.recv(&mut message).await {
                Ok(length) if message.get(..length) == Some(&b"disk_full"[..]) => {
                    run.degrade(DegradedReason::DiskFull, "a helper reports disk_full");
                }
                Ok(_) => {}
                Err(e) => return error!("the runtime socket failed: {e}"),
            }
            run.wake();
        }
    }))
}

/// An error of a write of ours: a full disk degrades the service, whatever was written.
pub(crate) fn on_write_error(run: &Runner, e: &io::Error) {
    if e.raw_os_error() == Some(helpers::ENOSPC) {
        run.degrade(DegradedReason::DiskFull, "disk_full: a file of the queue");
    }
}

/// A block written and synced in `folder`, the folder synced, and the file gone again. A
/// folder that is gone is made; one that is there is not mended: one that takes no write
/// fails.
pub(crate) fn probe(folder: &Path, name: &str) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    if !fs::symlink_metadata(folder)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "invalid probe directory",
        ));
    }
    // A settle may already be probing when the recovery thread wakes.
    let path = folder.join(name);
    match fs::remove_file(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = helpers::create_private(&path)?;
    let written = file.write_all(&[0; 4096]).and_then(|()| file.sync_all());
    let removed = fs::remove_file(&path);
    written?;
    removed?;
    helpers::sync_dir(folder)
}

/// Settling and recovery probe at the same time: each has a file of its own.
pub(crate) const SETTLE_PROBE: &str = "probe-settle";
const RECOVERY_PROBE: &str = "probe-recovery";

/// Both filesystems, the persistent and the runtime one (4.6).
pub(crate) fn probe_both(home: &Path, runtime: &Path, name: &str) -> io::Result<()> {
    probe(home, name)?;
    probe(runtime, name)
}

/// The one way back, a thread of its own: while the database is degraded, says why every
/// `interval`; after a full disk, once both filesystems took a write and its fsync, the
/// whole opening runs again. Restore the socket (`back`) before exposing `Ready`. A
/// corrupt database is left alone. Whoever degrades a ready database unparks the thread.
pub fn watch(
    database: Arc<Mutex<Database>>,
    db_path: PathBuf,
    backups_dir: PathBuf,
    runtime: PathBuf,
    interval: Duration,
    stopping: Arc<AtomicBool>,
    back: impl FnMut() -> io::Result<()> + Send + 'static,
) -> io::Result<std::thread::JoinHandle<()>> {
    watch_with(
        database,
        db_path,
        backups_dir,
        runtime,
        interval,
        stopping,
        (back, ignore_reading),
    )
}

fn ignore_reading(_db: &Database) {}

/// Like `watch`, with a reading published under the database lock at the same time.
pub(crate) fn watch_with(
    database: Arc<Mutex<Database>>,
    db_path: PathBuf,
    backups_dir: PathBuf,
    runtime: PathBuf,
    interval: Duration,
    stopping: Arc<AtomicBool>,
    (mut back, mut keep_reading): (
        impl FnMut() -> io::Result<()> + Send + 'static,
        impl FnMut(&Database) + Send + 'static,
    ),
) -> io::Result<std::thread::JoinHandle<()>> {
    let run = move || {
        let lock = || database.lock().unwrap_or_else(PoisonError::into_inner);
        let path = db_path.display();
        let home = db_path.parent().unwrap_or(&db_path);
        while !stopping.load(Ordering::SeqCst) {
            let found = match &*lock() {
                Database::Ready(_) => None,
                Database::Degraded { reason, cause } => Some((*reason, cause.clone())),
            };
            let Some((reason, cause)) = found else {
                std::thread::park();
                continue;
            };
            error!(
                "database {path} is degraded ({}): {cause}; {}; next report in {interval:?}",
                reason.as_str(),
                reason.advice()
            );
            crate::sys::sleep(interval);
            if stopping.load(Ordering::SeqCst) {
                return;
            }
            let Some(recheck) = reason.recheck() else {
                continue;
            };
            if let Err(e) = probe_both(home, &runtime, RECOVERY_PROBE) {
                error!("still degraded (disk_full): a write does not take: {e}");
                continue;
            }
            if stopping.load(Ordering::SeqCst) {
                return;
            }
            match reopen_database(&db_path, &backups_dir, recheck) {
                Ok(mut found) => {
                    let ready = matches!(found, Database::Ready(_));
                    if stopping.load(Ordering::SeqCst) {
                        return;
                    }
                    let ready = if ready && let Err(e) = back() {
                        let cause = format!("the runtime socket cannot be laid: {e}");
                        error!("still degraded (disk_full): {cause}");
                        // The schema was committed; subsequent retries must not recreate it.
                        found.degrade(DegradedReason::DiskFull, &cause);
                        false
                    } else {
                        ready
                    };
                    let mut db = lock();
                    if stopping.load(Ordering::SeqCst) {
                        return;
                    }
                    *db = found;
                    keep_reading(&db);
                    drop(db);
                    if ready {
                        info!("database {path} is open again; serving");
                    }
                }
                Err(e) => error!("opening {path} failed: {e}; degraded, next try in {interval:?}"),
            }
        }
    };
    crate::sys::thread("degraded-watch", run)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[tokio::test]
    async fn only_disk_full_degrades_and_every_datagram_wakes() {
        let (run, _home) = crate::sched::test_runner("listen");
        let listener = listen(&run).unwrap();
        let socket = std::os::unix::net::UnixDatagram::unbound().unwrap();
        let path = run.settings.runtime.join(helpers::SOCKET);
        for (message, degraded) in [("exit", false), ("disk_full", true)] {
            socket.send_to(message.as_bytes(), &path).unwrap();
            let woken = async {
                while !run.take_wake().await {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            };
            let woken = tokio::time::timeout(Duration::from_secs(5), woken);
            woken.await.expect("a wake");
            assert_eq!(run.degraded(), degraded, "{message}");
        }
        listener.abort();
        match listener.await {
            Ok(()) | Err(_) => {}
        }
    }

    #[test]
    fn recovery_never_removes_a_probe_through_a_replaced_directory() {
        let top = helpers::test_folder("probe-link");
        let outside = helpers::test_folder("probe-target");
        let marker = outside.join("probe-test");
        crate::sys::write_file(&marker, "unrelated").unwrap();
        let linked = top.join("replacement");
        std::os::unix::fs::symlink(&outside, &linked).unwrap();
        for (home, runtime) in [
            (linked.as_path(), top.as_ref()),
            (top.as_ref(), linked.as_path()),
        ] {
            assert!(probe_both(home, runtime, "probe-test").is_err());
            assert_eq!(fs::read(&marker).unwrap(), b"unrelated");
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
        }
    }

    #[test]
    fn a_folder_that_takes_no_write_fails_the_probe_and_is_not_mended() {
        let home = helpers::test_folder("probe-home");
        let runtime = helpers::test_folder("probe-runtime");
        assert!(probe_both(&home, &runtime, "probe-test").is_ok());
        assert_eq!(fs::read_dir(&runtime).unwrap().count(), 0, "nothing stays");
        fs::set_permissions(&runtime, Permissions::from_mode(0o500)).unwrap();
        assert!(probe_both(&home, &runtime, "probe-test").is_err());
        assert!(probe_both(&runtime, &home, "probe-test").is_err());
        let mode = fs::metadata(&runtime).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o500);
        fs::set_permissions(&runtime, Permissions::from_mode(0o700)).unwrap();
        // A folder that is gone is made again; a file in its place takes nothing.
        assert!(probe_both(&home, &runtime.join("gone"), "probe-test").is_ok());
        let file = home.join("file");
        crate::sys::write_file(&file, "").unwrap();
        assert!(probe_both(&home, &file, "probe-test").is_err());
    }
}

#[cfg(test)]
mod guard_storage {
    use std::io::Write;

    use super::*;

    /// Run the watch over a degraded database of a healthy folder until `finished` sees
    /// the state it waits for (three seconds at most), stop it, and say what is left.
    fn watch_fixture(
        home: &Path,
        runtime: &Path,
        finished: impl Fn(&Database) -> bool,
    ) -> Option<DegradedReason> {
        let database = Arc::new(Mutex::new(Database::Degraded {
            reason: DegradedReason::DiskFull,
            cause: "a write of the test failed".into(),
        }));
        let stopping = Arc::new(AtomicBool::new(false));
        let worker = watch(
            Arc::clone(&database),
            home.join("queue.db"),
            home.join("backups"),
            runtime.to_owned(),
            Duration::from_millis(5),
            Arc::clone(&stopping),
            || Ok(()),
        )
        .unwrap();
        let deadline = std::time::Instant::now()
            .checked_add(Duration::from_secs(3))
            .unwrap();
        while !worker.is_finished() && std::time::Instant::now() < deadline {
            let done = finished(&database.lock().unwrap());
            if done {
                break;
            }
            crate::sys::sleep(Duration::from_millis(2));
        }
        stopping.store(true, Ordering::SeqCst);
        worker.thread().unpark();
        worker.join().unwrap();
        match &*database.lock().unwrap() {
            Database::Ready(_) => None,
            Database::Degraded { reason, .. } => Some(*reason),
        }
    }

    #[test]
    fn recovery_does_not_share_settling_probe_names() {
        let home = helpers::test_folder("probe-distinct");
        let runtime = helpers::test_folder("probe-distinct-run");
        let storage = crate::db::prepare_storage(&home).unwrap();
        drop(crate::db::open_database(&storage.db_path, &storage.backups_dir).unwrap());
        // Both names of the settle's probe, held as if it paused between its write
        // and its sync.
        let names = [home.join(SETTLE_PROBE), runtime.join(SETTLE_PROBE)];
        let outcome = {
            let files = names.each_ref().map(|path| {
                let mut file = helpers::create_private(path).unwrap();
                file.write_all(b"in flight").unwrap();
                file
            });
            let reason = watch_fixture(&home, &runtime, |db| matches!(db, Database::Ready(_)));
            let kept = names
                .each_ref()
                .map(|path| fs::read(path).is_ok_and(|b| b == b"in flight"));
            (reason, kept, files)
        };
        assert_eq!(
            (outcome.0, outcome.1),
            (None, [true, true]),
            "recovery must leave the settling probes alone"
        );
    }

    #[test]
    fn shutdown_during_recovery_never_publishes_ready() {
        let home = helpers::test_folder("stop-recovery");
        let runtime = helpers::test_folder("stop-recovery-run");
        let storage = crate::db::prepare_storage(&home).unwrap();
        drop(crate::db::open_database(&storage.db_path, &storage.backups_dir).unwrap());
        let stopping = Arc::new(AtomicBool::new(false));
        let database = Arc::new(Mutex::new(Database::Degraded {
            reason: DegradedReason::DiskFull,
            cause: "a write of the test failed".into(),
        }));
        let (signalled, observed) = std::sync::mpsc::sync_channel(1);
        let worker = watch(
            Arc::clone(&database),
            storage.db_path.clone(),
            storage.backups_dir.clone(),
            runtime.to_path_buf(),
            Duration::from_millis(5),
            Arc::clone(&stopping),
            move || {
                // The socket is back and the database lies open for publishing: the
                // service is told to stop right here.
                stopping.store(true, Ordering::SeqCst);
                signalled.try_send(()).unwrap();
                Ok(())
            },
        )
        .unwrap();
        let callback_ran = observed.recv_timeout(Duration::from_secs(3)).is_ok();
        worker.thread().unpark();
        worker.join().unwrap();
        let left = match &*database.lock().unwrap() {
            Database::Ready(_) => None,
            Database::Degraded { reason, .. } => Some(*reason),
        };
        assert_eq!(
            (callback_ran, left),
            (true, Some(DegradedReason::DiskFull)),
            "shutdown must win over publishing a recovered database"
        );
    }

    #[test]
    fn disk_full_recovery_never_initializes_lost_storage() {
        // Absent and empty: a lost database stays refused, however often the disk is back.
        let actual = [false, true].map(|empty| {
            let home = helpers::test_folder("lost-recovery");
            let runtime = helpers::test_folder("lost-recovery-run");
            let storage = crate::db::prepare_storage(&home).unwrap();
            if empty {
                crate::sys::write_file(&storage.db_path, b"").unwrap();
            }
            let reason = watch_fixture(&home, &runtime, |db| {
                matches!(
                    db,
                    Database::Ready(_)
                        | Database::Degraded {
                            reason: DegradedReason::DatabaseCorrupt,
                            ..
                        }
                )
            });
            let size = storage.db_path.metadata().ok().map(|md| md.len());
            (reason, size)
        });
        let corrupt = Some(DegradedReason::DatabaseCorrupt);
        assert_eq!(
            actual,
            [(corrupt, None), (corrupt, Some(0))],
            "disk-full recovery must not replace lost storage with an empty queue"
        );
    }
}
