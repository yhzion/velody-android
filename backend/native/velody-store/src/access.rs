//! The files of who may connect (`backend/access.py`): whom the boss has named by their address, and the token beside it
//! (`voice_gateway.load_token`, `director.token_of`). The rules are `velody_logic::access`. Gateway and stage read them here.

use std::fmt;
use std::fs::{self, File, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, CWD, Mode, OFlags, linkat, openat};
use velody_logic::access::{Network, Unreadable, networks};
use velody_logic::py::{os, text};
use velody_logic::secret::SecretString;

/// What cannot be read is an error, never a guess. No error holds the token.
#[derive(Debug)]
pub enum Wrong {
    File(PathBuf, io::Error),
    /// Others than its owner can write it.
    Open(PathBuf),
    Network(Unreadable),
}

impl fmt::Display for Wrong {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(file, why) => write!(out, "{}: {why}", file.display()),
            Self::Open(file) => write!(out, "{} can be written by others than its owner: chmod 600 it", file.display()),
            Self::Network(Unreadable(words)) => out.write_str(words),
        }
    }
}

impl std::error::Error for Wrong {}

fn about(file: &Path) -> impl FnOnce(io::Error) -> Wrong {
    move |why| Wrong::File(file.to_owned(), why)
}

/// Who is trusted: one address or network per line of the file, or what `listed` (`VELODY_TRUSTED_NETS`) holds, comma separated, in
/// its place (nobody, when it is set to nothing). No file names nobody.
///
/// # Errors
///
/// When the file or a line of it cannot be read, or others can write the file.
pub fn trusted_nets(file: &Path, listed: Option<&str>) -> Result<Vec<Network>, Wrong> {
    let read = match listed {
        Some(listed) => networks(listed.split(',')),
        None => networks(text::splitlines(&lines(file)?).iter().map(String::as_str)),
    };
    read.map_err(Wrong::Network)
}

fn lines(file: &Path) -> Result<String, Wrong> {
    let mut opened = match File::open(file) {
        Ok(opened) => opened,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(why) => return Err(about(file)(why)),
    };
    // asked of what was opened, so that nothing can be put in its place in between
    let opened_as = opened.metadata().map_err(about(file))?;
    // Python's `open` refuses a folder before anybody asks who may write it
    if opened_as.is_dir() {
        return Err(about(file)(io::ErrorKind::IsADirectory.into()));
    }
    if opened_as.mode() & 0o022 != 0 {
        return Err(Wrong::Open(file.to_owned()));
    }
    let mut all = String::new();
    opened.read_to_string(&mut all).map_err(about(file))?;
    Ok(all)
}

/// `file.read_text().strip()`: the token as the file holds it now. An empty file gives an empty token; who compares with it says
/// what that lets in.
///
/// # Errors
///
/// When the file cannot be read or holds no text.
pub fn read_token(file: &Path) -> io::Result<SecretString> {
    let said = os::newlines(fs::read_to_string(file)?);
    Ok(SecretString::new(text::strip(&said)))
}

/// The token in the file; one is made of `new` when there is no file. An empty file that is there is kept, and the gateway then lets
/// in a request without a token, as Python's does.
///
/// # Errors
///
/// When the file or its folder cannot be made or read, or `new` fails.
pub fn load_token(file: &Path, new: impl FnOnce() -> io::Result<SecretString>) -> Result<SecretString, Wrong> {
    let folder = file.parent().unwrap_or(Path::new(""));
    fs::create_dir_all(folder).map_err(about(folder))?;
    if !file.exists() {
        // Python writes through links that lead nowhere; the system follows at most 40 of them.
        let mut at = file.to_owned();
        for _ in 0..40 {
            let Ok(to) = fs::read_link(&at) else { break };
            at = at.parent().unwrap_or(folder).join(to);
        }
        create_whole(&at, new().map_err(about(file))?.expose_secret().as_bytes()).map_err(about(file))?;
    }
    read_token(file).map_err(about(file))
}

/// Writes a new file that nobody else may read, whole or not at all: it has no name before it is written, so a process that is
/// killed leaves nothing, and of two that write at once the first one's stays.
fn create_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut file = File::from(openat(CWD, folder, OFlags::TMPFILE | OFlags::WRONLY | OFlags::CLOEXEC, Mode::from_raw_mode(0o600))?);
    // whatever the umask says
    file.set_permissions(Permissions::from_mode(0o600))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    match linkat(CWD, format!("/proc/self/fd/{}", file.as_raw_fd()), CWD, path, AtFlags::SYMLINK_FOLLOW) {
        Err(rustix::io::Errno::EXIST) => Ok(()),
        done => Ok(done?),
    }
}

#[cfg(test)]
mod tests {
    use super::{load_token, trusted_nets};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use velody_logic::access::trusted;
    use velody_logic::sys::replace_file;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("velody-access-{name}-{}", std::process::id()));
            fs::create_dir_all(&folder).expect("made");
            Self(folder)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            drop(fs::remove_dir_all(&self.0));
        }
    }

    #[test]
    fn a_new_token_is_his_alone_and_the_first_one_stays() {
        let folder = Folder::new("token");
        let file = folder.0.join("velody/gateway.token");
        let first = load_token(&file, || Ok("made-up-first".into())).expect("made");
        assert_eq!(first.expose_secret(), "made-up-first");
        assert_eq!(fs::metadata(&file).expect("there").permissions().mode() & 0o777, 0o600);
        let second = load_token(&file, || panic!("there is one")).expect("read");
        assert_eq!(second.expose_secret(), "made-up-first");
        assert_eq!(format!("{second:?}"), "[redacted]");
        // nothing is left beside it
        assert_eq!(fs::read_dir(file.parent().expect("a folder")).expect("read").count(), 1);
        replace_file(&file, 0o600, b" \r\n").expect("emptied");
        assert_eq!(load_token(&file, || panic!("there is one")).expect("read").expose_secret(), "");
    }

    #[test]
    fn a_file_that_others_can_write_names_nobody() {
        let folder = Folder::new("nets");
        let file = folder.0.join("trusted-nets");
        assert!(trusted_nets(&file, None).is_ok_and(|nets| nets.is_empty()));
        replace_file(&file, 0o644, b"100.64.1.2 # the phone\r\n").expect("written");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o620)).expect("set");
        assert!(trusted_nets(&file, None).is_err());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).expect("set");
        let nets = trusted_nets(&file, None).expect("read");
        assert!(trusted("::ffff:100.64.1.2", &nets) && !trusted("100.64.1.3", &nets));
        // the variable goes before the file, also when it names nobody
        assert!(trusted_nets(&file, Some("")).is_ok_and(|nets| nets.is_empty()));
        assert!(trusted_nets(&file, Some("10.0.0.1/8")).is_err());
    }
}
