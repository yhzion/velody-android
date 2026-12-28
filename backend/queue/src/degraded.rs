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
    mut back: impl FnMut() -> io::Result<()> + Send + 'static,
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
            if reason != DegradedReason::DiskFull {
                continue;
            }
            if let Err(e) = probe_both(home, &runtime, "probe-recovery") {
                error!("still degraded (disk_full): a write does not take: {e}");
                continue;
            }
            if stopping.load(Ordering::SeqCst) {
                return;
            }
            match reopen_database(&db_path, &backups_dir) {
                Ok(found) => {
                    let ready = matches!(found, Database::Ready(_));
                    if stopping.load(Ordering::SeqCst) {
                        return;
                    }
                    if ready && let Err(e) = back() {
                        error!(
                            "still degraded (disk_full): the runtime socket cannot be laid: {e}"
                        );
                        continue;
                    }
                    let mut db = lock();
                    if stopping.load(Ordering::SeqCst) {
                        return;
                    }
                    *db = found;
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
