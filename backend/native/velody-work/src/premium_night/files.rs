//! A recording is a private, local handoff. Never follow a link when opening a control file or a writable directory.

use super::{invalid, short};
use rustix::fs::{self as at, AtFlags, FlockOperation, Mode, OFlags};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use velody_logic::py::{num, text};
use velody_logic::{editions, premium_scout};

pub(super) const MAX_JSON: usize = 8 << 20;
const PRIVATE: Mode = Mode::from_raw_mode(0o600);
const SAFE: OFlags = OFlags::NOFOLLOW.union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);
const VIDEOS: &[&str] = &[".m4v", ".mkv", ".mov", ".mp4", ".webm"];
pub(super) const ARCHIVES: &[&str] = &[".npz"];

fn directory(path: &Path) -> io::Result<File> {
    Ok(File::from(at::open(path, SAFE | OFlags::RDONLY | OFlags::DIRECTORY, Mode::empty())?))
}

/// The open file description owns the nonblocking lock across all the awaits of this pass.
pub(super) fn alone(root: &Path) -> io::Result<Option<File>> {
    let file = File::from(at::openat(directory(root)?, ".lock", SAFE | OFlags::CREATE | OFlags::RDWR, PRIVATE)?);
    if !file.metadata()?.is_file() {
        return Err(invalid(".lock is not a file"));
    }
    match at::flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(file)),
        Err(Errno::WOULDBLOCK) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn read<T: for<'de> Deserialize<'de>>(folder: &Path, name: &str) -> io::Result<T> {
    let file = File::from(at::openat(directory(folder)?, name, SAFE | OFlags::RDONLY, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(invalid(format!("{name} is not a regular file")));
    }
    let mut raw = Vec::new();
    file.take((MAX_JSON as u64).saturating_add(1)).read_to_end(&mut raw)?;
    if raw.len() > MAX_JSON {
        return Err(invalid(format!("{name} is too long")));
    }
    serde_json::from_slice(&raw).map_err(|e| invalid(format!("{name} cannot be read: {e}")))
}

pub(super) fn saved<T: for<'de> Deserialize<'de> + Default>(folder: &Path, name: &str) -> io::Result<T> {
    match read(folder, name) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        result => result,
    }
}

fn remove(dir: &File, name: &str) -> io::Result<()> {
    match at::unlinkat(dir, name, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Both names are relative to the same pinned parent, even if the folder is moved during a write.
pub(super) fn write(folder: &Path, name: &str, value: &impl Serialize) -> io::Result<()> {
    write_at(&directory(folder)?, name, value)
}

fn write_at(dir: &File, name: &str, value: &impl Serialize) -> io::Result<()> {
    let part = format!("{name}.part");
    let mut bytes = Vec::new();
    let format = serde_json::ser::PrettyFormatter::with_indent(b" ");
    value.serialize(&mut serde_json::Serializer::with_formatter(&mut bytes, format))?;
    if bytes.len() > MAX_JSON {
        return Err(invalid(format!("{name} is too long")));
    }
    remove(dir, &part)?;
    let mut file = File::from(at::openat(dir, part.as_str(), SAFE | OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL, PRIVATE)?);
    let result = (|| -> io::Result<()> {
        file.write_all(&bytes)?;
        file.sync_all()?;
        at::renameat(dir, part.as_str(), dir, name)?;
        dir.sync_all()
    })();
    if result.is_err() {
        remove(dir, &part)?;
    }
    result
}

pub(super) fn digest(value: &Value) -> String {
    editions::sha(num::json_dumps(value, true, false, true).as_bytes())
}

pub(super) fn stamp(file: &Path) -> io::Result<Value> {
    let meta = file.symlink_metadata()?;
    if !meta.is_file() {
        return Err(invalid("not a regular file"));
    }
    let ns = meta.mtime().checked_mul(1_000_000_000).and_then(|s| s.checked_add(meta.mtime_nsec())).ok_or_else(|| invalid("file date"))?;
    Ok(json!([file.file_name().and_then(|s| s.to_str()), meta.len(), ns]))
}

fn matches(path: &Path, kinds: &[&str]) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| kinds.iter().any(|kind| kind.trim_start_matches('.').eq_ignore_ascii_case(ext)))
}

/// Both the declared name and the resolved file must have the right kind. Missing files are evidence gaps.
pub(super) fn local(folder: &Path, name: &str, kinds: &[&str]) -> io::Result<Option<PathBuf>> {
    let path = Path::new(name);
    if path.is_absolute() || name.contains("://") || name.contains('\0') || !matches(path, kinds) {
        return Err(invalid(format!("{} is no relative {}", text::repr_str(name), kinds.join(" or "))));
    }
    let outside = || invalid(format!("{} leads out of the folder, or to another kind of file", text::repr_str(name)));
    let mut file = folder.to_owned();
    for part in path.components() {
        match part {
            Component::Normal(piece) => file.push(piece),
            Component::CurDir => continue,
            Component::ParentDir if file != folder => {
                file.pop();
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return Err(outside()),
        }
        if file.is_symlink() {
            file = file.canonicalize().map_err(|_dangling| outside())?;
            if !file.starts_with(folder) {
                return Err(outside());
            }
        }
    }
    if file.to_str().is_none() || !matches(&file, kinds) {
        return Err(outside());
    }
    match file.symlink_metadata() {
        Ok(meta) if meta.is_file() => Ok(Some(file)),
        Ok(_) => Err(invalid(format!("{} is not a regular file", text::repr_str(name)))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[derive(Deserialize)]
pub(super) struct Source {
    pub id: String,
    pub video: Option<String>,
    pub archive: Option<String>,
}

impl Source {
    pub(super) fn video(&self, folder: &Path) -> io::Result<Option<PathBuf>> {
        self.video.as_deref().map_or(Ok(None), |name| local(folder, name, VIDEOS))
    }

    pub(super) fn archive(&self, folder: &Path) -> io::Result<Option<PathBuf>> {
        self.archive.as_deref().map_or(Ok(None), |name| local(folder, name, ARCHIVES))
    }

    pub(super) fn measured(&self) -> String {
        format!("{}.npz", digest(&json!(self.id)).chars().take(24).collect::<String>())
    }
}

/// The builder takes `--request FILE`. Its private working copy belongs in the output tree, never over request.json.
/// The parent also holds this guard so killing a worker cannot leave its input behind.
pub(super) struct BuildInput(File);

impl BuildInput {
    const NAME: &str = ".night-request.json";

    pub(super) fn open(folder: &Path) -> io::Result<Self> {
        let parent = directory(folder)?;
        match at::mkdirat(&parent, "prepared", Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(e) => return Err(e.into()),
        }
        let dir = File::from(at::openat(&parent, "prepared", SAFE | OFlags::RDONLY | OFlags::DIRECTORY, Mode::empty())?);
        Ok(Self(dir))
    }

    pub(super) fn save(&self, value: &Value) -> io::Result<PathBuf> {
        write_at(&self.0, Self::NAME, value)?;
        Ok(Path::new("prepared").join(Self::NAME))
    }
}

impl Drop for BuildInput {
    fn drop(&mut self) {
        for name in [Self::NAME, &format!("{}.part", Self::NAME)] {
            if let Err(e) = remove(&self.0, name) {
                velody_logic::sys::report(format_args!("premium request cleanup: {e}"));
            }
        }
    }
}

pub(super) fn request(folder: &Path) -> io::Result<(Value, Vec<Source>)> {
    for name in ["state.json", "measured", "prepared", "suggested.json", "discovered.json"] {
        if folder.join(name).is_symlink() {
            return Err(invalid(format!("{name} is a link")));
        }
    }
    if folder.to_str().is_none() {
        return Err(invalid("recording folder is not UTF-8"));
    }
    let raw: Value = read(folder, "request.json").map_err(|e| invalid(short(&format!("request.json cannot be read: {e}"))))?;
    let manifest = raw.get("manifest").ok_or_else(|| invalid("request.json cannot be read: KeyError('manifest')"))?;
    let manifest = editions::check(manifest).map_err(|e| invalid(format!("{}: invalid manifest", e.name())))?;
    let mut usable: BTreeSet<_> = premium_scout::pictures(&manifest).collect();
    let sources = raw.get("sources").ok_or_else(|| invalid("request.json cannot be read: KeyError('sources')"))?;
    let sources = Vec::<Source>::deserialize(sources).map_err(|e| invalid(format!("request.json cannot be read: {e}")))?;
    for s in &sources {
        if !usable.remove(s.id.as_str()) {
            return Err(invalid("a source is there twice, or the manifest has no such pictures"));
        }
        s.video(folder)?;
        s.archive(folder)?;
    }
    Ok((raw, sources))
}

/// A watcher never gets a previous result as its output. A successful report must accompany a fresh, whole, private file.
pub(super) struct Pending {
    dir: File,
    name: String,
    temporary: String,
}

impl Pending {
    pub(super) fn new(folder: &Path, name: &str) -> io::Result<Self> {
        match at::mkdirat(directory(folder)?, "measured", Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(e) => return Err(e.into()),
        }
        let dir = directory(&folder.join("measured"))?;
        at::fchmod(&dir, Mode::from_raw_mode(0o700))?;
        let temporary = format!(".pending-{name}");
        remove(&dir, &temporary)?;
        remove(&dir, &format!("{temporary}.part"))?;
        remove(&dir, &format!("{name}.part"))?;
        Ok(Self { dir, name: name.to_owned(), temporary })
    }

    pub(super) fn path(&self, folder: &Path) -> PathBuf {
        folder.join("measured").join(&self.temporary)
    }

    pub(super) fn publish(&self) -> io::Result<()> {
        let file = File::from(at::openat(&self.dir, self.temporary.as_str(), SAFE | OFlags::RDONLY, Mode::empty())?);
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() == 0 || meta.nlink() != 1 {
            return Err(invalid("the watcher has left no measurement"));
        }
        at::fchmod(&file, PRIVATE)?;
        file.sync_all()?;
        at::renameat(&self.dir, self.temporary.as_str(), &self.dir, self.name.as_str())?;
        self.dir.sync_all()
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        for name in [&self.temporary, &format!("{}.part", self.temporary)] {
            if let Err(e) = remove(&self.dir, name) {
                velody_logic::sys::report(format_args!("premium measurement cleanup: {e}"));
            }
        }
    }
}
