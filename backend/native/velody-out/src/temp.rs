//! `tempfile`: a file or folder of its own beside what it is for.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";

fn name(prefix: &str) -> io::Result<String> {
    let mut chance = [0_u8; 8];
    getrandom::fill(&mut chance).map_err(|wrong| io::Error::other(wrong.to_string()))?;
    let end =
        chance.iter().filter_map(|byte| LETTERS.get(usize::from(*byte).checked_rem(LETTERS.len())?)).map(|&letter| char::from(letter));
    Ok(prefix.chars().chain(end).collect())
}

fn made<T>(parent: &Path, prefix: &str, make: impl Fn(&Path) -> io::Result<T>) -> io::Result<(PathBuf, T)> {
    loop {
        let path = parent.join(name(prefix)?);
        match make(&path) {
            Ok(made) => return Ok((path, made)),
            Err(wrong) if wrong.kind() == io::ErrorKind::AlreadyExists => {}
            Err(wrong) => return Err(wrong),
        }
    }
}

/// `tempfile.mkdtemp`: a new folder under `parent`, the owner's alone.
///
/// # Errors
/// When it cannot be made.
pub fn folder(parent: &Path, prefix: &str) -> io::Result<PathBuf> {
    Ok(made(parent, prefix, |path| fs::DirBuilder::new().mode(0o700).create(path))?.0)
}

/// `NamedTemporaryFile(delete=False)`: a new empty file under `parent`, the owner's alone.
///
/// # Errors
/// When it cannot be made.
pub fn file(parent: &Path, prefix: &str) -> io::Result<PathBuf> {
    Ok(made(parent, prefix, |path| fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path))?.0)
}
