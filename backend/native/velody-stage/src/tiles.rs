use crate::{blocking, config::Config, files::Payload};
use rustix::fs::{CWD, Mode, OFlags, openat};
use std::fs::{self, File};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::timeout;
use velody_logic::sys;

static READERS: Semaphore = Semaphore::const_new(4);
const DIRECTORY: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

pub(crate) struct Mount {
    pub directory: PathBuf,
    pub point: PathBuf,
    pub source: String,
}

pub(crate) enum Error {
    Missing,
    Storage,
    Timeout,
}

pub(crate) async fn read(config: Arc<Config>, path: PathBuf) -> Result<(fs::Metadata, Payload), Error> {
    let task = blocking(&READERS, move || {
        let mut file = open(config.nas.as_ref().ok_or_else(storage)?, &path)?;
        let stat = file.metadata()?;
        if !stat.is_file() {
            return Err(storage());
        }
        let body = Payload::copy(&mut file)?;
        Ok((stat, body))
    })
    .map_err(|_all_taken| Error::Timeout)?;
    match timeout(Duration::from_secs(3), task).await {
        Ok(Ok(Ok(tile))) => Ok(tile),
        Ok(Ok(Err(error))) if error.kind() == io::ErrorKind::NotFound => Err(Error::Missing),
        Ok(Ok(Err(why))) => {
            sys::report(format_args!("velody-stage: a tile on the storage: {why}"));
            Err(Error::Storage)
        }
        Ok(Err(_)) | Err(_) => Err(Error::Timeout),
    }
}

fn open(mount: &Mount, path: &Path) -> io::Result<File> {
    let relative = mount.directory.strip_prefix(&mount.point).map_err(io::Error::other)?;
    if !mount.point.is_absolute()
        || !mount.directory.is_absolute()
        || relative.as_os_str().is_empty()
        || path.parent() != Some(mount.directory.as_path())
    {
        return Err(storage());
    }
    let name = path.file_name().ok_or_else(storage)?;
    let mut dir = openat(CWD, &mount.point, DIRECTORY, Mode::empty()).map_err(io::Error::other)?;
    let expected = mount_id(&dir)?;
    verify_mount(mount, &expected)?;
    for part in relative.components() {
        let Component::Normal(part) = part else {
            return Err(storage());
        };
        dir = openat(&dir, part, DIRECTORY, Mode::empty()).map_err(io::Error::other)?;
        if mount_id(&dir)? != expected {
            return Err(storage());
        }
    }
    let fd = openat(&dir, name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())?;
    if mount_id(&fd)? != expected {
        return Err(storage());
    }
    Ok(File::from(fd))
}

fn mount_id(fd: &OwnedFd) -> io::Result<String> {
    let text = fs::read_to_string(format!("/proc/self/fdinfo/{}", fd.as_raw_fd())).map_err(io::Error::other)?;
    text.lines().find_map(|line| line.strip_prefix("mnt_id:").map(|value| value.trim().to_owned())).ok_or_else(storage)
}

fn verify_mount(mount: &Mount, id: &str) -> io::Result<()> {
    let path = PathBuf::from("/proc/self/mountinfo");
    #[cfg(feature = "test-hooks")]
    let path = crate::test_hooks::mountinfo().unwrap_or(path);
    let info = fs::read_to_string(path).map_err(io::Error::other)?;
    for row in info.lines() {
        let Some((before, after)) = row.split_once(" - ") else {
            continue;
        };
        let mut fields = before.split_whitespace();
        if fields.next() != Some(id) || fields.nth(3) != mount.point.to_str() {
            continue;
        }
        let mut fs = after.split_whitespace();
        if fs.next() == Some("cifs")
            && fs.next() == Some(mount.source.as_str())
            && fields.next().is_some_and(rw)
            && fs.next().is_some_and(rw)
        {
            return Ok(());
        }
    }
    Err(storage())
}

fn rw(options: &str) -> bool {
    options.split(',').any(|option| option == "rw")
}
fn storage() -> io::Error {
    io::Error::other("surface storage unavailable")
}
