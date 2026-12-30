use crate::{blocking, config::Config, files::Payload};
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
use std::ffi::OsStr;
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
        let mount = config.nas.as_ref().ok_or_else(storage)?;
        if path.parent() != Some(mount.directory.as_path()) {
            return Err(storage());
        }
        let name = path.file_name().ok_or_else(storage)?;
        let share = Share { point: &mount.point, source: &mount.source, table: &mountinfo() };
        share.read(&mount.directory, name, Access::Writable, |mut file, stat| Ok((stat, Payload::copy(&mut file)?)))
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

pub(crate) fn mountinfo() -> PathBuf {
    #[cfg(feature = "test-hooks")]
    if let Some(path) = crate::test_hooks::mountinfo() {
        return path;
    }
    PathBuf::from("/proc/self/mountinfo")
}

pub(crate) struct Share<'a> {
    pub point: &'a Path,
    pub source: &'a str,
    pub table: &'a Path,
}

pub(crate) enum Access {
    Writable,
    Read,
}

impl Share<'_> {
    fn open_point(&self) -> io::Result<OwnedFd> {
        openat2(CWD, self.point, DIRECTORY, Mode::empty(), ResolveFlags::NO_SYMLINKS).map_err(io::Error::other)
    }

    /// Only ENOENT at the final open means a missing member. Missing parents, mount table or fdinfo are storage faults.
    pub(crate) fn read<T>(
        &self,
        directory: &Path,
        name: &OsStr,
        access: Access,
        consume: impl FnOnce(File, fs::Metadata) -> io::Result<T>,
    ) -> io::Result<T> {
        let relative = directory.strip_prefix(self.point).map_err(io::Error::other)?;
        if !self.point.is_absolute() || relative.as_os_str().is_empty() || Path::new(name).file_name() != Some(name) {
            return Err(storage());
        }
        let mut dir = self.open_point()?;
        let expected = mount_id(&dir)?;
        self.verify(&expected, &access)?;
        let within = ResolveFlags::BENEATH | ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS;
        for part in relative.components() {
            let Component::Normal(part) = part else {
                return Err(storage());
            };
            dir = openat2(&dir, part, DIRECTORY, Mode::empty(), within).map_err(io::Error::other)?;
            if mount_id(&dir)? != expected {
                return Err(storage());
            }
        }
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let result = match openat2(&dir, name, flags, Mode::empty(), within) {
            Ok(fd) => {
                if mount_id(&fd)? != expected {
                    return Err(storage());
                }
                let file = File::from(fd);
                let stat = file.metadata().map_err(io::Error::other)?;
                if !stat.is_file() {
                    return Err(storage());
                }
                consume(file, stat).map_err(io::Error::other)
            }
            Err(error) => Err(error.into()),
        };
        // The directory still pins the ID. Detect a detach or overmount during a model read without reopening the file.
        if matches!(access, Access::Read) {
            if mount_id(&self.open_point()?)? != expected {
                return Err(storage());
            }
            self.verify(&expected, &access)?;
        }
        result
    }

    fn verify(&self, id: &str, access: &Access) -> io::Result<()> {
        let info = fs::read_to_string(self.table).map_err(io::Error::other)?;
        for row in info.lines() {
            let Some((before, after)) = row.split_once(" - ") else {
                continue;
            };
            let mut fields = before.split_ascii_whitespace();
            if fields.next() != Some(id) || !same_field(fields.nth(3), self.point.as_os_str().as_encoded_bytes()) {
                continue;
            }
            let mut fs = after.split_ascii_whitespace();
            if fs.next() == Some("cifs")
                && same_field(fs.next(), self.source.as_bytes())
                && fields.next().is_some_and(|options| access.permitted(options))
                && fs.next().is_some_and(|options| access.permitted(options))
            {
                return Ok(());
            }
        }
        Err(storage())
    }
}

// mountinfo escapes these bytes even in the source. A literal backslash followed by digits is not a space.
fn same_field(field: Option<&str>, expected: &[u8]) -> bool {
    let Some(mut field) = field.map(str::as_bytes) else { return false };
    for byte in expected {
        let encoded: &[u8] = match byte {
            b' ' => br"\040",
            b'\t' => br"\011",
            b'\n' => br"\012",
            b'\\' => br"\134",
            _ => std::slice::from_ref(byte),
        };
        let Some(rest) = field.strip_prefix(encoded) else { return false };
        field = rest;
    }
    field.is_empty()
}

impl Access {
    fn permitted(&self, options: &str) -> bool {
        options.split(',').any(|option| option == "rw" || (matches!(self, Self::Read) && option == "ro"))
    }
}

fn mount_id(fd: &OwnedFd) -> io::Result<String> {
    let text = fs::read_to_string(format!("/proc/self/fdinfo/{}", fd.as_raw_fd())).map_err(io::Error::other)?;
    text.lines().find_map(|line| line.strip_prefix("mnt_id:").map(|value| value.trim().to_owned())).ok_or_else(storage)
}

fn storage() -> io::Error {
    io::Error::other("surface storage unavailable")
}
