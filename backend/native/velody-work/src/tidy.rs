//! Hourly cleanup of replaceable stage files and the 03:00 surface review.

use rustix::fs::{self, AtFlags, CWD, Dir, FileType, Mode, OFlags, ResolveFlags, Stat};
use rustix::io::Errno;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use velody_logic::py::{date::DateTime, num};
use velody_logic::sys;
use velody_out::net::{self, Decode, Headers, HttpReq, HttpValue, Method, Redirects};
use velody_store::mount;
use velody_store::tiles::{self, Tiles};

const IN_USE: f64 = 7200.0;
const DAY: f64 = 86400.0;
const GB: u64 = 1_000_000_000;

#[derive(Clone, Copy)]
enum Age {
    Made,
    Opened,
}

/// `share` is the user's `.local/share/velody`, not the stage's `CUE_DATA`.
fn folders(share: &Path, data: &Path) -> [(PathBuf, u64, Age); 6] {
    [
        (data.join("materials"), 8 * GB, Age::Made),
        (data.join("recordings"), GB, Age::Made),
        (data.join("heard"), GB, Age::Made),
        (share.join("images"), GB, Age::Made),
        (share.join("music"), 4 * GB, Age::Made),
        (share.join("songs/stage"), 4 * GB, Age::Opened),
    ]
}

#[derive(Default)]
struct Thing {
    first: usize,
    made: f64,
    opened: f64,
    size: u64,
    files: Vec<PathBuf>,
}

fn times(stat: &Stat) -> (f64, f64) {
    let made = stat.st_mtime as f64 + stat.st_mtime_nsec as f64 * 1e-9;
    (made, made.max(stat.st_atime as f64 + stat.st_atime_nsec as f64 * 1e-9))
}

/// Do not follow a directory that has been replaced by a link since the scan.
fn directory(root: &OwnedFd, relative: &Path) -> io::Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let path = if relative.as_os_str().is_empty() { Path::new(".") } else { relative };
    Ok(fs::openat2(root, path, flags, Mode::empty(), ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS)?)
}

/// Paths relative to a pinned root, in the order they were encountered within each group.
#[derive(Default)]
struct Plan {
    gone: Vec<Thing>,
    directories: Vec<PathBuf>,
}

fn plan(root: &OwnedFd, room: u64, now: f64, age: Age) -> io::Result<Plan> {
    let mut things: HashMap<OsString, Thing> = HashMap::new();
    let mut plan = Plan::default();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        let parent = directory(root, &relative)?;
        let children = pending.len();
        for entry in Dir::read_from(&parent)? {
            let entry = entry?;
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            let stat = fs::statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
            let name = OsStr::from_bytes(name.to_bytes());
            let file = relative.join(name);
            let kind = FileType::from_raw_mode(stat.st_mode);
            if kind == FileType::Directory {
                pending.push(file);
                continue;
            }
            if kind != FileType::RegularFile {
                continue;
            }
            // At the root, foo.beats.json belongs to foo. Below it, even a dotted directory is one thing.
            let key = relative
                .iter()
                .next()
                .unwrap_or_else(|| OsStr::from_bytes(name.as_bytes().split(|&b| b == b'.').next().unwrap_or_default()));
            let first = things.len();
            let thing = match things.get_mut(key) {
                Some(thing) => thing,
                None => things.entry(key.to_owned()).or_insert_with(|| Thing { first, ..Thing::default() }),
            };
            let (made, opened) = times(&stat);
            thing.made = thing.made.max(made);
            thing.opened = thing.opened.max(opened);
            thing.size = thing.size.saturating_add(u64::try_from(stat.st_size).unwrap_or_default());
            thing.files.push(file);
        }
        // rglob visits the files here first, then descends in directory encounter order.
        if let Some(added) = pending.get_mut(children..) {
            added.reverse();
        }
        if !relative.as_os_str().is_empty() {
            plan.directories.push(relative);
        }
    }
    let mut ordered: Vec<_> = things.into_values().collect();
    ordered.sort_unstable_by(|a, b| b.opened.total_cmp(&a.opened).then(a.first.cmp(&b.first)));
    let mut kept = 0_u64;
    for thing in ordered {
        // Python charges even an expired group against the room of those after it.
        kept = kept.saturating_add(thing.size);
        let since = match age {
            Age::Made => thing.made,
            Age::Opened => thing.opened,
        };
        if now - thing.opened > IN_USE && (now - since > DAY || kept > room) {
            plan.gone.push(thing);
        }
    }
    Ok(plan)
}

fn open(folder: &Path) -> io::Result<Option<OwnedFd>> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    match fs::openat2(CWD, folder, flags, Mode::empty(), ResolveFlags::NO_SYMLINKS) {
        Ok(fd) => Ok(Some(fd)),
        Err(Errno::NOENT | Errno::NOTDIR) => Ok(None),
        Err(why) => Err(why.into()),
    }
}

/// Which files would leave. No file is opened for reading or unlinked.
pub fn leaving(folder: &Path, room: u64, now: f64, by_use: bool) -> io::Result<Vec<PathBuf>> {
    let Some(root) = open(folder)? else { return Ok(Vec::new()) };
    let age = if by_use { Age::Opened } else { Age::Made };
    let plan = plan(&root, room, now, age)?;
    Ok(plan.gone.into_iter().flat_map(|group| group.files).map(|file| folder.join(file)).collect())
}

fn parent_at<'a>(root: &OwnedFd, file: &'a Path) -> io::Result<(OwnedFd, &'a OsStr)> {
    let parent = directory(root, file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    Ok((parent, file.file_name().ok_or(io::ErrorKind::InvalidInput)?))
}

fn sweep(folder: &Path, room: u64, now: f64, age: Age) -> io::Result<(usize, u64)> {
    let Some(root) = open(folder)? else { return Ok((0, 0)) };
    let mut plan = plan(&root, room, now, age)?;
    let mut count = 0_usize;
    let mut freed = 0_u64;
    'groups: for group in plan.gone {
        let mut size = 0_u64;
        for file in &group.files {
            let (parent, name) = parent_at(&root, file)?;
            let stat = fs::statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
            // A fresh access while scanning protects every sidecar, not just this file.
            if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || now - times(&stat).1 <= IN_USE {
                continue 'groups;
            }
            size = size.saturating_add(u64::try_from(stat.st_size).unwrap_or_default());
        }
        for file in &group.files {
            let (parent, name) = parent_at(&root, file)?;
            fs::unlinkat(parent, name, AtFlags::empty())?;
        }
        count = count.saturating_add(group.files.len());
        freed = freed.saturating_add(size);
    }
    plan.directories.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));
    for dir in plan.directories {
        let (parent, name) = parent_at(&root, &dir)?;
        match fs::unlinkat(parent, name, AtFlags::REMOVEDIR) {
            Ok(()) | Err(Errno::NOTEMPTY) => {}
            Err(why) => return Err(why.into()),
        }
    }
    Ok((count, freed))
}

pub fn run(
    share: &Path,
    data: &Path,
    mut now: impl FnMut() -> f64,
    review: impl FnOnce(i64, i64) -> io::Result<(u64, u64)>,
    out: &mut impl Write,
) -> io::Result<()> {
    for (folder, room, age) in folders(share, data) {
        let (count, size) = sweep(&folder, room, now(), age).map_err(|why| io::Error::other(format!("{}: {why}", folder.display())))?;
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        writeln!(out, "{name}: {count} files deleted, {} MB freed", num::fixed(size as f64 / 1e6, 1))?;
    }
    if DateTime::from_timestamp(now().floor()).map_err(io::Error::other)?.hour() == 3 {
        let at = i64::try_from(num::round(now().trunc()).map_err(io::Error::other)?).map_err(io::Error::other)?;
        let (done, failed) = review(at, 96)?;
        writeln!(out, "tiles: {done} classified, {failed} to retry")?;
    }
    out.flush()
}

fn index(data: &Path, library: PathBuf) -> Tiles {
    let local = data.join("tiles");
    let database = local.join("index.db");
    let Some(folder) = std::env::var_os("CUE_TEXTURES").map(PathBuf::from) else {
        return Tiles::new(database, library, local, None);
    };
    let nas = mount::Nas {
        point: std::env::var_os("CUE_ASSET_MOUNT").map_or_else(|| PathBuf::from("/mnt/nas-home"), PathBuf::from),
        source: sys::env_var("CUE_ASSET_SOURCE").unwrap_or_default(),
        table: "/proc/self/mountinfo".into(),
    };
    let painted = folder.clone();
    Tiles::new(database, library, folder, Some(Box::new(move || mount::textures(&painted, Some(&nas)))))
}

fn review(data: &Path, now: i64, limit: i64) -> io::Result<(u64, u64)> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let mut ask = |body: &str| {
        let mut headers = Headers::default();
        headers.set("Content-Type", "application/json");
        let request = HttpReq {
            url: tiles::CLASSIFIER_URL.into(),
            method: Method::Post,
            headers,
            body: Some(body.as_bytes().to_vec()),
            timeout_s: tiles::CLASSIFIER_WAIT.as_secs_f64(),
            use_proxy: false,
            redirects: Redirects::None,
            decode: Decode::Raw,
            any_status: true,
            ..HttpReq::default()
        };
        let answer = runtime.block_on(net::http(request)).map_err(|why| why.to_string())?;
        match answer.value {
            HttpValue::Raw(bytes) => Ok((answer.status, bytes)),
            HttpValue::Json(_) | HttpValue::Text(_) => Err("raw classifier answer required".to_owned()),
        }
    };
    let library = crate::backend()?.join("stage/web/tiles");
    index(data, library).review(now, limit, &mut ask).map_err(io::Error::other)
}

pub fn main() -> ExitCode {
    let share = sys::home_dir().join(".local/share/velody");
    let data = std::env::var_os("CUE_DATA").map_or_else(|| share.join("stage"), PathBuf::from);
    let tidy = || {
        for path in [data.join("materials"), data.join("tiles"), data.join("recordings"), share.join("songs/stage")] {
            std::fs::create_dir_all(path)?;
        }
        run(&share, &data, sys::wall_secs, |now, limit| review(&data, now, limit), &mut io::stdout().lock())
    };
    match tidy() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            sys::report(format_args!("tidy: {why}"));
            ExitCode::FAILURE
        }
    }
}
