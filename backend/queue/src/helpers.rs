//! The two helpers of a unit, `velody-queue claim|exit-record <attempt folder>` (design 4.2),
//! and the one way a file of the queue is made: private, synced, published in one piece.

use std::env;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};

use crate::config::TestConfig;

/// The service's socket in its runtime folder (4.6).
pub const SOCKET: &str = "disk-full.sock";
/// The unit's environment names that folder by this.
pub const RUNTIME_VAR: &str = "VELODY_QUEUE_RUNTIME_DIR";
const ENOSPC: i32 = 28;

pub fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

/// The folder and what is missing above it, 0700.
pub fn make_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o700))
}

/// A new, empty file, 0600; fails when the name is taken.
pub fn create_private(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(Permissions::from_mode(0o600))?;
    Ok(file)
}

/// A new file, written and synced.
fn write_new(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = create_private(path)?;
    file.write_all(data)?;
    file.sync_all()
}

/// Gives the synced file `candidate` the name `name` unless that name is taken, syncs the
/// folder and drops the candidate. False: the name was taken, its content stands.
fn link_new(candidate: &Path, folder: &Path, name: &str) -> io::Result<bool> {
    let linked = match fs::hard_link(candidate, folder.join(name)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    };
    fs::remove_file(candidate)?;
    sync_dir(folder)?;
    linked
}

/// `.part`, fsync, publish without replacement, fsync the folder (4.2). A `.part` that a
/// sudden end left is dropped first; no two writers of one name run at once.
pub fn publish(folder: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    let part = folder.join(format!("{name}.part"));
    match fs::remove_file(&part) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    write_new(&part, data)?;
    link_new(&part, folder, name).map(drop)
}

/// A datagram to the service. It never blocks the helper: without a service, or with its
/// queue full, the next pass finds what was recorded.
fn say(message: &[u8]) {
    let Some(runtime) = env::var_os(RUNTIME_VAR) else {
        return;
    };
    if let Ok(socket) = UnixDatagram::unbound()
        && socket.set_nonblocking(true).is_ok()
    {
        let _ = socket.send_to(message, PathBuf::from(runtime).join(SOCKET));
    }
}

/// The candidate with `$INVOCATION_ID`, hard-linked to `claim`: only one invocation ever
/// holds the number, and none after the service's fence. False: it is held already.
fn claim(folder: &Path, invocation: &str) -> io::Result<bool> {
    let candidate = folder.join(format!("claim.{}.cand", std::process::id()));
    write_new(&candidate, invocation.as_bytes())?;
    link_new(&candidate, folder, "claim")
}

/// `exit.json` for the invocation that holds `claim`, and only once.
fn exit_record(folder: &Path, invocation: &str) -> io::Result<()> {
    match fs::read(folder.join("claim")) {
        Ok(held) if held == invocation.as_bytes() => {}
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    }
    if folder.join("exit.json").try_exists()? {
        return Ok(());
    }
    let field = |name: &str| serde_json::to_string(&env::var(name).ok());
    // Spelled as Python's `json.dumps` spells it: one text for a record, whoever writes it.
    let record = format!(
        r#"{{"result": {}, "code": {}, "status": {}}}"#,
        field("SERVICE_RESULT")?,
        field("EXIT_CODE")?,
        field("EXIT_STATUS")?
    );
    publish(folder, "exit.json", record.as_bytes())?;
    say(b"exit");
    Ok(())
}

/// The exit status of the helper: 2 for a refused test configuration, 1 when the command of
/// the unit must not run or the record is not there.
pub fn run(mode: &str, folder: &Path) -> i32 {
    let faults = match TestConfig::from_env() {
        Ok(config) => config.unwrap_or_default().helper_faults,
        Err(e) => {
            eprintln!("{e}");
            return e.exit_code();
        }
    };
    let Ok(invocation) = env::var("INVOCATION_ID") else {
        eprintln!("no INVOCATION_ID: a helper runs inside a unit");
        return 1;
    };
    let full = || Err(io::Error::from_raw_os_error(ENOSPC));
    let done = if mode == "claim" {
        match faults.claim.as_deref() {
            Some("enospc") => full(),
            _ => claim(folder, &invocation),
        }
    } else {
        if let Some(delay) = faults.exit_record_delay
            && let Ok(delay) = std::time::Duration::try_from_secs_f64(delay)
        {
            std::thread::sleep(delay);
        }
        match faults.exit_record.as_deref() {
            Some("enospc") => full(),
            _ => exit_record(folder, &invocation).map(|()| true),
        }
    };
    match done {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            if e.raw_os_error() == Some(ENOSPC) {
                say(b"disk_full");
            }
            eprintln!("{mode}: {e}");
            1
        }
    }
}
