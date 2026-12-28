//! S15, asset directories on the NAS, used only through a verified CIFS mount handle (`asset_mount.py`), and where the
//! textures are written and looked at (`common.texture_directory`). All of it blocks: run it with `sys::blocking`.
#![allow(dead_code, reason = "S2 and S4 do not order pictures yet; whoever collects the last of them takes this line away")]

use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags, fstat, openat, renameat, unlinkat};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Component, Path, PathBuf};

const DIRECTORY: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

/// The share that the textures lie on (`CUE_ASSET_MOUNT`, `CUE_ASSET_SOURCE`).
#[derive(Clone, Debug)]
pub(crate) struct Nas {
    pub point: PathBuf,
    pub source: String,
    /// The mounts of this process: `/proc/self/mountinfo`.
    pub table: PathBuf,
}

fn refused(why: &str) -> io::Error {
    io::Error::other(why.to_owned())
}

/// A missing directory of the share is the share's fault, not a file that is not there.
fn away(why: rustix::io::Errno, words: &str) -> io::Error {
    if why == rustix::io::Errno::NOENT { refused(words) } else { why.into() }
}

fn mount_id(fd: &OwnedFd) -> io::Result<String> {
    let info = fs::read_to_string(format!("/proc/self/fdinfo/{}", fd.as_raw_fd()))?;
    info.lines()
        .find(|line| line.starts_with("mnt_id:"))
        .and_then(|line| line.split_whitespace().nth(1))
        .map(str::to_owned)
        .ok_or_else(|| refused("asset directory without a mount"))
}

/// The open directory `path` under the share, after the mount that carries it has been seen to be the writable one that is
/// expected (`asset_mount.directory`).
fn verified(path: &Path, nas: &Nas) -> io::Result<OwnedFd> {
    let under = || refused("asset directory must be under its NAS mount");
    if !path.is_absolute() || !nas.point.is_absolute() {
        return Err(under());
    }
    let parts = path.strip_prefix(&nas.point).map_err(|_outside| under())?;
    if parts.as_os_str().is_empty() || parts.components().any(|part| part == Component::ParentDir) {
        return Err(under());
    }
    let mut current = openat(CWD, &nas.point, DIRECTORY, Mode::empty()).map_err(|why| away(why, "NAS mount is unavailable"))?;
    let expected = mount_id(&current)?;
    // `str(mount)`: without the slash at its end that the environment may have given it.
    let point: PathBuf = nas.point.components().collect();
    if !mounted(&fs::read_to_string(&nas.table)?, &expected, &point, &nas.source) {
        return Err(refused("expected writable CIFS asset mount is unavailable"));
    }
    for part in parts.components() {
        current = openat(&current, part.as_os_str(), DIRECTORY, Mode::empty())
            .map_err(|why| away(why, "NAS texture directory is unavailable"))?;
        if mount_id(&current)? != expected {
            return Err(refused("asset directory crossed its mount boundary"));
        }
    }
    Ok(current)
}

fn mounted(table: &str, id: &str, point: &Path, source: &str) -> bool {
    table.lines().any(|row| {
        let Some((before, after)) = row.split_once(" - ") else { return false };
        let fields: Vec<&str> = before.split_whitespace().collect();
        let mut after = after.splitn(3, ' ');
        let (kind, remote, options) = (after.next(), after.next(), after.next());
        let writable = |options: &str| options.split(',').any(|option| option == "rw");
        fields.first() == Some(&id)
            && fields.get(4).copied() == point.to_str()
            && kind == Some("cifs")
            && remote == Some(source)
            && fields.get(5).is_some_and(|options| writable(options))
            && options.is_some_and(|options| writable(options.trim()))
    })
}

/// The directory of the textures: through the verified mount when they lie on the share.
pub(crate) fn textures(tiles: &Path, nas: Option<&Nas>) -> io::Result<OwnedFd> {
    match nas {
        Some(nas) => verified(tiles, nas),
        None => Ok(openat(CWD, tiles, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())?),
    }
}

/// `tile_index.stamp` of a texture: when it was written, in nanoseconds. `NotFound`: there is no such file, or no file.
pub(crate) fn stamp(tiles: &Path, nas: Option<&Nas>, name: &str) -> io::Result<i64> {
    let folder = textures(tiles, nas)?;
    let file = openat(&folder, name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())?;
    let stat = fstat(&file)?;
    if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
        return Err(io::Error::from(io::ErrorKind::IsADirectory)); // no missing tile: it would be painted for every song anew
    }
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(io::Error::from(io::ErrorKind::NotFound));
    }
    let nanos = i64::try_from(stat.st_mtime_nsec).unwrap_or_default();
    Ok(stat.st_mtime.saturating_mul(1_000_000_000).saturating_add(nanos))
}

/// A finished texture onto the share whole or not at all: written beside, synced, renamed (`painter.publish_tile`).
pub(crate) fn publish(tiles: &Path, nas: &Nas, part: &str, name: &str, bytes: &[u8]) -> io::Result<()> {
    let folder = textures(tiles, Some(nas))?;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut file = File::from(openat(&folder, part, flags, Mode::RUSR | Mode::WUSR)?);
    let written = file.write_all(bytes).and_then(|()| file.sync_all()).and_then(|()| Ok(renameat(&folder, part, &folder, name)?));
    if written.is_err() {
        unlinkat(&folder, part, AtFlags::empty())?;
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_writable_cifs_mount_of_the_share_itself_will_do() {
        let row = |options: &str, kind: &str, source: &str, super_options: &str| {
            format!("41 29 0:38 / /mnt/nas {options} shared:1 - {kind} {source} {super_options}\n")
        };
        let holds = |table: &str| mounted(table, "41", Path::new("/mnt/nas"), "//nas/home");
        assert!(holds(&row("rw,relatime", "cifs", "//nas/home", "rw,vers=3")));
        for broken in [
            row("ro,relatime", "cifs", "//nas/home", "rw"),
            row("rw", "cifs", "//nas/home", "ro"),
            row("rw", "ext4", "//nas/home", "rw"),
            row("rw", "cifs", "//other/home", "rw"),
        ] {
            assert!(!holds(&broken), "{broken}");
        }
        assert!(!mounted(&row("rw", "cifs", "//nas/home", "rw"), "42", Path::new("/mnt/nas"), "//nas/home"));
    }
}
