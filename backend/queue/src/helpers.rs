//! The two helpers of a unit, `velody-queue claim|exit-record <attempt folder>` (design 4.2),
//! and the one way a file of the queue is made: private, synced, published in one piece.

use std::env;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};

use crate::config::TestConfig;
use crate::db::O_NOFOLLOW;

/// The service's socket in its runtime folder (4.6). Named for `disk_full`, it carries the
/// `exit` wake too.
pub const SOCKET: &str = "disk-full.sock";
/// The unit's environment names that folder by this.
pub const RUNTIME_VAR: &str = "VELODY_QUEUE_RUNTIME_DIR";
pub(crate) const ENOSPC: i32 = 28;

pub fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

/// The folder and what is missing above it, 0700. A link in its place is an error.
pub fn make_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    if !fs::symlink_metadata(path)?.is_dir() {
        let why = "a link stands where a folder of ours belongs";
        return Err(io::Error::new(io::ErrorKind::NotADirectory, why));
    }
    fs::set_permissions(path, Permissions::from_mode(0o700))
}

/// Opens the file at `path` itself for reading. A link is an error. `None`: what is there
/// is no regular file, and it is not opened (a FIFO would hold the reader).
pub(crate) fn open_record(path: &Path) -> io::Result<Option<File>> {
    let meta = fs::symlink_metadata(path)?;
    let kind = meta.file_type();
    if !meta.is_file() && !kind.is_symlink() {
        return Ok(None);
    }
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(O_NOFOLLOW | crate::db::O_NONBLOCK);
    let file = options.open(path)?;
    Ok(file.metadata()?.is_file().then_some(file))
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
/// sudden end left is dropped first; no two writers of one name run at once. False: the
/// name was taken, and what holds it stands.
pub fn publish(folder: &Path, name: &str, data: &[u8]) -> io::Result<bool> {
    let part = folder.join(format!("{name}.part"));
    match fs::remove_file(&part) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    write_new(&part, data)?;
    link_new(&part, folder, name)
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
        drop(socket.send_to(message, PathBuf::from(runtime).join(SOCKET)));
    }
}

/// The candidate with `$INVOCATION_ID`, hard-linked to `claim`: only one invocation ever
/// holds the number, and none after the service's fence. False: it is held already.
fn claim(folder: &Path, invocation: &str) -> io::Result<bool> {
    let candidate = folder.join(format!("claim.{}.cand", std::process::id()));
    write_new(&candidate, invocation.as_bytes())?;
    link_new(&candidate, folder, "claim")
}

/// `exit.json` for the invocation that holds `claim`, and only once. An error: the record
/// could not be published.
fn exit_record(folder: &Path, invocation: &str) -> io::Result<()> {
    let claim = match open_record(&folder.join("claim")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        claim => claim?.ok_or_else(|| io::Error::other("claim is no regular file"))?,
    };
    let mut held = Vec::new();
    // One byte more than ours tells a longer claim from it.
    let bound = u64::try_from(invocation.len())
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    claim.take(bound).read_to_end(&mut held)?;
    if held != invocation.as_bytes() {
        return Ok(());
    }
    if fs::symlink_metadata(folder.join("exit.json")).is_ok_and(|md| md.is_file()) {
        return Ok(());
    }
    let field = |name: &str| serde_json::to_string(&crate::sys::env_var(name).ok());
    // Spelled as Python's `json.dumps` spells it: one text for a record, whoever writes it.
    let record = format!(
        r#"{{"result": {}, "code": {}, "status": {}}}"#,
        field("SERVICE_RESULT")?,
        field("EXIT_CODE")?,
        field("EXIT_STATUS")?
    );
    if !publish(folder, "exit.json", record.as_bytes())? {
        let why = "exit.json is taken by what is no record";
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, why));
    }
    say(b"exit");
    Ok(())
}

/// The exit status of the helper: 2 for a refused test configuration, 1 when the command of
/// the unit must not run or the record is not there.
pub fn run(mode: &str, folder: &Path) -> i32 {
    let faults = match TestConfig::from_env() {
        Ok(config) => config.unwrap_or_default().helper_faults,
        Err(e) => {
            crate::sys::report(format_args!("{e}"));
            return e.exit_code();
        }
    };
    let Ok(invocation) = crate::sys::env_var("INVOCATION_ID") else {
        crate::sys::report(format_args!(
            "no INVOCATION_ID: a helper runs inside a unit"
        ));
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
            crate::sys::sleep(delay);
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
            crate::sys::report(format_args!("{mode}: {e}"));
            1
        }
    }
}

/// A fresh, empty folder of a unit test.
#[cfg(test)]
pub(crate) fn test_folder(tag: &str) -> crate::test_support::TestDir {
    crate::test_support::TestDir::new(&format!("velody-queue-{tag}"))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn read(folder: &Path, name: &str) -> String {
        fs::read_to_string(folder.join(name)).unwrap()
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).unwrap().map(Result::unwrap);
        let mut names: Vec<_> = entries
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_test_folder_is_removed_during_unwind() {
        let folder = test_folder("unwind");
        let path = folder.to_path_buf();
        let another = test_folder("unwind");
        assert_ne!(path, another.as_ref());
        crate::sys::write_file(folder.join("record"), "made up").unwrap();
        fs::set_permissions(&folder, Permissions::from_mode(0o500)).unwrap();
        let failed = std::panic::catch_unwind(move || {
            let _folder = folder;
            panic!("fixture failure");
        });
        assert!(failed.is_err());
        assert!(!path.exists());
        assert!(another.is_dir());
    }

    #[test]
    fn the_first_claim_holds_the_number() {
        let folder = test_folder("claim");
        assert!(claim(&folder, "inv-a").unwrap());
        assert!(!claim(&folder, "inv-b").unwrap());
        assert_eq!(read(&folder, "claim"), "inv-a");
        assert_eq!(names(&folder), ["claim"], "no candidate stays");
        fs::remove_file(folder.join("claim")).unwrap();
        symlink(folder.join("nowhere"), folder.join("claim")).unwrap();
        assert!(!claim(&folder, "inv-a").unwrap(), "a link takes the name");
        assert!(!folder.join("nowhere").exists());
    }

    #[test]
    fn a_name_that_is_taken_keeps_what_holds_it() {
        let folder = test_folder("publish");
        assert!(publish(&folder, "r", b"first").unwrap());
        assert!(!publish(&folder, "r", b"second").unwrap());
        assert_eq!(read(&folder, "r"), "first");
        let candidate = folder.join("cand");
        write_new(&candidate, b"third").unwrap();
        assert!(!link_new(&candidate, &folder, "r").unwrap());
        write_new(&candidate, b"third").unwrap();
        assert!(link_new(&candidate, &folder, "s").unwrap());
        assert_eq!(read(&folder, "s"), "third");
        assert_eq!(names(&folder), ["r", "s"]);
    }

    #[test]
    fn the_exit_is_recorded_for_the_holder_and_once() {
        let folder = test_folder("record");
        exit_record(&folder, "inv-a").unwrap();
        claim(&folder, "inv-a").unwrap();
        exit_record(&folder, "inv-b").unwrap();
        exit_record(&folder, "inv-").unwrap();
        assert_eq!(
            names(&folder),
            ["claim"],
            "nothing for no and another claim"
        );
        exit_record(&folder, "inv-a").unwrap();
        assert!(read(&folder, "exit.json").starts_with(r#"{"result": "#));
        crate::sys::write_file(folder.join("exit.json"), "first").unwrap();
        exit_record(&folder, "inv-a").unwrap();
        assert_eq!(read(&folder, "exit.json"), "first");
    }

    #[test]
    fn an_exit_record_that_cannot_be_published_is_told() {
        let folder = test_folder("unreadable");
        let claim_path = folder.join("claim");
        fs::create_dir(&claim_path).unwrap();
        assert!(exit_record(&folder, "inv-a").is_err(), "no regular file");
        fs::remove_dir(&claim_path).unwrap();
        crate::sys::write_file(folder.join("held"), "inv-a").unwrap();
        symlink(folder.join("held"), &claim_path).unwrap();
        assert!(exit_record(&folder, "inv-a").is_err(), "a link");
        fs::remove_file(&claim_path).unwrap();
        claim(&folder, "inv-a").unwrap();
        symlink(folder.join("nowhere"), folder.join("exit.json")).unwrap();
        assert!(exit_record(&folder, "inv-a").is_err(), "the name is taken");
        assert!(!folder.join("nowhere").exists());
    }

    #[test]
    fn a_link_or_a_folder_sync_that_fails_is_told() {
        let folder = test_folder("fails");
        let candidate = folder.join("cand");
        write_new(&candidate, b"made up").unwrap();
        let linked = link_new(&candidate, &folder, "gone/claim");
        assert!(linked.is_err(), "that is not a name that is taken");
        assert!(sync_dir(&folder.join("gone")).is_err());
    }

    #[test]
    fn a_folder_of_ours_is_no_link() {
        let top = test_folder("folder");
        let target = top.join("target");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, Permissions::from_mode(0o755)).unwrap();
        symlink(&target, top.join("link")).unwrap();
        assert!(make_dir(&top.join("link")).is_err());
        let mode = fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755, "what it links to is not touched");
    }
}
