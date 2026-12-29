//! His files as a job may find them and take copies of them (`agent_reach.find_files`, `bring`, `mac_bring`). The originals are
//! never within its reach. Hidden files and what is called like a secret are not looked into.

use super::{Error, Reach, bytes, captured, child_failed, io};
use crate::acts::files::{order, realpath, strerror};
use crate::run::{self, CollectSpec, CommandSpec, Decode, ResolveSpec, StderrSpec, StdinSpec, StdoutSpec};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, ResolveFlags, Timespec, Timestamps};
use serde_json::{Map, Value};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{Seek, SeekFrom};
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use velody_logic::agent_reach::{self as rules, SHUT, secret_name};
use velody_logic::py::{date::DateTime, num, text, value};
use velody_logic::sys;

/// So long the folders of one brought folder are gone through, and so long a search of names takes.
const WALK: Duration = Duration::from_secs(30);
const FIND: Duration = Duration::from_secs(25);
const BRING_BYTES: u64 = 4 << 30;
const BRING_FILES: usize = 5000;
const FILE_BYTES: u64 = 200 << 20;

/// Whether an open file of this name holds a secret (`agent_secrets.has_secret`, which the store has): blocking, with the
/// runtime that starts what reads a packed file out.
pub type Screen = fn(&mut File, &OsStr, &Handle) -> bool;

/// The moment so long from now.
pub(super) fn deadline(after: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(after).unwrap_or(now)
}

/// A name as it is matched against: a byte that is no character stands for one, as Python's surrogate does.
pub(super) fn matched(name: &OsStr) -> String {
    marked(name, '\u{fffd}')
}

/// A name as it is told him or the job: Python's answer encodes a surrogate as `?`.
pub(super) fn said(name: &OsStr) -> String {
    marked(name, '?')
}

fn marked(name: &OsStr, mark: char) -> String {
    let mut out = String::with_capacity(name.len());
    for chunk in name.as_bytes().utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|_| mark));
    }
    out
}

/// `~` or `~/...` of a place in his home.
pub(super) fn told(path: &Path, home: &Path) -> Result<String, Error> {
    let below = path.strip_prefix(home).map_err(|_outside| Error::Failed("ValueError"))?;
    if below.as_os_str().is_empty() {
        return Ok("~".to_owned());
    }
    Ok(format!("~/{}", said(below.as_os_str())))
}

pub(super) fn in_home(home: &Path, path: &str) -> Result<PathBuf, Error> {
    Ok(rules::in_home(home, path, |asked| Ok(realpath(asked)))?)
}

fn whole(x: f64) -> Result<i128, Error> {
    if x.is_nan() {
        return Err(Error::Failed("ValueError"));
    }
    if x.is_infinite() {
        return Err(Error::Failed("OverflowError"));
    }
    num::round(x.trunc()).map_err(|_huge| Error::Failed("OverflowError"))
}

/// `int(value)`
pub fn py_int(value: &Value) -> Result<i128, Error> {
    match value {
        Value::Bool(yes) => Ok(i128::from(*yes)),
        Value::Number(n) => match value::int(value) {
            Some(n) => Ok(n),
            None => whole(n.as_f64().ok_or(Error::Failed("ValueError"))?),
        },
        Value::String(said) => num::int_of(said).map_err(|why| {
            Error::Failed(match why {
                num::NumError::Value => "ValueError",
                num::NumError::Overflow => "OverflowError",
            })
        }),
        Value::Null | Value::Array(_) | Value::Object(_) => Err(Error::Failed("TypeError")),
    }
}

/// `float(given.get(key) or 0)`
fn or_nothing(given: &Map<String, Value>, key: &str) -> Result<f64, Error> {
    let Some(value) = given.get(key).filter(|value| value::truthy(value)) else { return Ok(0.0) };
    match value {
        Value::String(said) => num::float_of(said).map_err(|_why| Error::Failed("ValueError")),
        Value::Null | Value::Bool(_) | Value::Number(_) => value::number(value).ok_or(Error::Failed("ValueError")),
        Value::Array(_) | Value::Object(_) => Err(Error::Failed("TypeError")),
    }
}

/// His home, held open: what lies in it is opened from here with no link anywhere on the way. A folder that is swapped for a link
/// between the look at a path and the opening of it is not gone through.
pub(super) struct Home {
    root: PathBuf,
    held: OwnedFd,
}

impl Home {
    pub(super) fn at(root: &Path) -> Result<Self, Error> {
        let held = rustix::fs::open(root, OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_why| Error::Failed("OSError"))?;
        Ok(Self { root: root.to_path_buf(), held })
    }

    /// `path`: a true place in his home.
    fn open(&self, path: &Path, flags: OFlags) -> rustix::io::Result<OwnedFd> {
        let below = path.strip_prefix(&self.root).map_err(|_outside| rustix::io::Errno::XDEV)?;
        let below = if below.as_os_str().is_empty() { Path::new(".") } else { below };
        rustix::fs::openat2(&self.held, below, flags | OFlags::CLOEXEC, Mode::empty(), ResolveFlags::NO_SYMLINKS | ResolveFlags::BENEATH)
    }

    /// What `lstat` tells, of what lies there and not of where a link on the way leads.
    fn about(&self, path: &Path) -> Option<fs::Metadata> {
        File::from(self.open(path, OFlags::PATH | OFlags::NOFOLLOW).ok()?).metadata().ok()
    }
}

/// Files and folders below `top` that may be looked at; links are not followed. `each` says whether to go on.
pub(super) fn walk(
    home: &Home,
    top: &Path,
    until: Instant,
    each: &mut dyn FnMut(PathBuf, FileType) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut left = vec![top.to_path_buf()];
    while Instant::now() < until {
        let Some(folder) = left.pop() else { break };
        let Ok(mut entries) = home.open(&folder, OFlags::RDONLY | OFlags::DIRECTORY).and_then(Dir::new) else { continue };
        while let Some(entry) = entries.next() {
            let Ok(entry) = entry else { break };
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            let written = matched(name);
            let mut kind = entry.file_type();
            if kind == FileType::Unknown {
                let Ok(about) = entries.fd().and_then(|held| rustix::fs::statat(held, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW)) else {
                    break;
                };
                kind = FileType::from_raw_mode(about.st_mode);
            }
            if written.starts_with('.') || SHUT.contains(&written.as_str()) || secret_name(&written)? || kind.is_symlink() {
                continue;
            }
            let path = folder.join(name);
            if kind.is_dir() {
                left.push(path.clone());
            }
            each(path, kind)?;
        }
    }
    Ok(())
}

/// One part of a shell pattern, as `fnmatch.translate` reads it.
enum Part {
    Star,
    One,
    Is(char),
    /// Characters and ranges, and whether it is these or all others.
    Of(Vec<(char, char)>, bool),
    Never,
}

/// `fnmatch.translate`, part by part: there is no way to quote, and a `[` without an end is itself. Python raises on some
/// sets, and so does this.
fn pattern(written: &str) -> Result<Vec<Part>, Error> {
    let chars: Vec<char> = written.chars().collect();
    let mut parts = Vec::new();
    let mut at: usize = 0;
    while let Some(&c) = chars.get(at) {
        at = at.saturating_add(1);
        match c {
            '*' => parts.push(Part::Star),
            '?' => parts.push(Part::One),
            '[' => {
                let mut end = at;
                if chars.get(end) == Some(&'!') {
                    end = end.saturating_add(1);
                }
                if chars.get(end) == Some(&']') {
                    end = end.saturating_add(1);
                }
                while chars.get(end).is_some_and(|c| *c != ']') {
                    end = end.saturating_add(1);
                }
                if end >= chars.len() {
                    parts.push(Part::Is('['));
                } else {
                    parts.push(class(chars.get(at..end).unwrap_or_default())?);
                    at = end.saturating_add(1);
                }
            }
            other => parts.push(Part::Is(other)),
        }
    }
    Ok(parts)
}

/// What stands between `[` and `]`, as a set of `re` reads it once `fnmatch` has taken out the ranges that run backwards. A
/// character of a set is written with whether it is the `-` of a range.
fn class(stuff: &[char]) -> Result<Part, Error> {
    let mut chunks: Vec<Vec<char>> = Vec::new();
    let mut from = 0;
    let mut look = if stuff.first() == Some(&'!') { 2 } else { 1 };
    while let Some(dash) = stuff.iter().enumerate().skip(look).find_map(|(at, c)| (*c == '-').then_some(at)) {
        chunks.push(stuff.get(from..dash).unwrap_or_default().to_vec());
        from = dash.saturating_add(1);
        look = dash.saturating_add(3);
    }
    let rest = stuff.get(from..).unwrap_or_default();
    if !rest.is_empty() || chunks.is_empty() {
        chunks.push(rest.to_vec());
    } else if let Some(last) = chunks.last_mut() {
        last.push('-');
    }
    for at in (1..chunks.len()).rev() {
        let before = at.saturating_sub(1);
        let last = chunks.get(before).and_then(|c| c.last().copied()).ok_or(Error::Failed("IndexError"))?;
        let first = chunks.get(at).and_then(|c| c.first().copied()).ok_or(Error::Failed("IndexError"))?;
        if last > first {
            let right = chunks.remove(at);
            if let Some(left) = chunks.get_mut(before) {
                left.pop();
                left.extend(right.into_iter().skip(1));
            }
        }
    }
    let mut written: Vec<(char, bool)> = Vec::new();
    for (index, chunk) in chunks.into_iter().enumerate() {
        if index > 0 {
            written.push(('-', true));
        }
        written.extend(chunk.into_iter().map(|c| (c, false)));
    }
    let negated = written.first() == Some(&('!', false));
    let mut written = written.as_slice().get(usize::from(negated)..).unwrap_or_default().iter().copied().peekable();
    let mut ranges: Vec<(char, char)> = Vec::new();
    while let Some((low, _)) = written.next() {
        if written.next_if(|&(_, range)| range).is_none() {
            ranges.push((low, low));
        } else if let Some((high, _)) = written.next() {
            if high < low {
                return Err(Error::Failed("error"));
            }
            ranges.push((low, high));
        } else {
            ranges.extend([(low, low), ('-', '-')]);
        }
    }
    Ok(match (ranges.is_empty(), negated) {
        (true, false) => Part::Never,
        (true, true) => Part::One,
        _ => Part::Of(ranges, negated),
    })
}

fn fits(part: &Part, c: char) -> bool {
    match part {
        Part::One => true,
        Part::Is(is) => *is == c,
        Part::Of(ranges, negated) => ranges.iter().any(|(low, high)| (*low..=*high).contains(&c)) != *negated,
        Part::Star | Part::Never => false,
    }
}

/// `fnmatch.fnmatchcase`: the whole name, in one pass back to the last star.
fn fnmatch(name: &str, parts: &[Part]) -> bool {
    let name: Vec<char> = name.chars().collect();
    let (mut at, mut part) = (0_usize, 0_usize);
    let mut star: Option<(usize, usize)> = None;
    while at < name.len() {
        match parts.get(part) {
            Some(Part::Star) => {
                star = Some((part, at));
                part = part.saturating_add(1);
            }
            Some(one) if name.get(at).is_some_and(|c| fits(one, *c)) => {
                at = at.saturating_add(1);
                part = part.saturating_add(1);
            }
            _ => {
                let Some((back, from)) = star else { return false };
                part = back.saturating_add(1);
                at = from.saturating_add(1);
                star = Some((back, at));
            }
        }
    }
    parts.iter().skip(part).all(|one| matches!(one, Part::Star))
}

/// What a search of names looks for.
struct Sought {
    top: PathBuf,
    pattern: String,
    /// Bytes at least, and days at most since it was changed; 0 when not asked.
    least: f64,
    newer: f64,
}

/// What is called like the pattern below the top: `fd` goes through a million files in a second or two.
async fn named(home: &Path, sought: &Sought, until: Instant) -> Result<Vec<PathBuf>, Error> {
    let looked = ResolveSpec {
        names: vec!["fd".to_owned(), "fdfind".to_owned()],
        extra_dirs: vec![home.join(".cargo/bin")],
        ..ResolveSpec::default()
    };
    let Some(fd) = run::resolve(&looked).ok().flatten() else {
        let (home, top, parts) = (home.to_path_buf(), sought.top.clone(), sought.pattern.clone());
        let walked = sys::blocking(move || {
            let parts = pattern(&parts)?;
            let mut found = Vec::new();
            walk(&Home::at(&home)?, &top, until, &mut |path, _| {
                if path.file_name().is_some_and(|name| fnmatch(&text::lower(&matched(name)), &parts)) {
                    found.push(path);
                }
                Ok(())
            })?;
            Ok::<_, Error>(found)
        });
        return walked.await.map_err(|_lost| Error::Failed("RuntimeError"))?;
    };
    let mut argv: Vec<OsString> = vec![fd.into()];
    argv.extend(["--no-ignore", "--ignore-case", "--absolute-path", "--print0"].map(OsString::from));
    argv.extend(SHUT.map(|name| OsString::from(format!("--exclude={name}"))));
    if sought.least != 0.0 {
        argv.push(format!("--size=+{}b", whole(sought.least)?).into());
    }
    if sought.newer != 0.0 {
        let hours = whole(sought.newer * 24.0)?;
        argv.push(format!("--changed-within={}h", if hours == 0 { 1 } else { hours }).into());
    }
    argv.extend(["--glob", "--", &sought.pattern].map(OsString::from));
    argv.push(sought.top.clone().into());
    let done = captured(argv, StdinSpec::Null, Duration::from_secs(90)).await.map_err(|why| Error::Failed(child_failed(&why)))?;
    let mut found = Vec::new();
    for name in bytes(done.stdout).split(|byte| *byte == 0).filter(|name| !name.is_empty()) {
        let end = name.iter().rposition(|byte| *byte != b'/').map_or(0, |at| at.saturating_add(1));
        let path = PathBuf::from(OsString::from_vec(name.get(..end).unwrap_or_default().to_vec()));
        let below = path.strip_prefix(home).map_err(|_outside| Error::Failed("ValueError"))?;
        let mut secret = false;
        for part in below.components() {
            secret = secret || secret_name(&matched(part.as_os_str()))?;
        }
        if !secret && !path.is_symlink() {
            found.push(path);
        }
    }
    Ok(found)
}

/// A file or folder that was found.
struct Found {
    size: u64,
    at: f64,
    folder: bool,
    path: PathBuf,
}

fn modified(about: &fs::Metadata) -> f64 {
    // as `st_mtime` of Python: the seconds and the fraction
    #[expect(clippy::cast_precision_loss, reason = "Python's float of the time")]
    let (seconds, nanos) = (about.mtime() as f64, about.mtime_nsec() as f64);
    seconds + nanos * 1e-9
}

impl Reach {
    /// The names, sizes and times of what is called like `name` below `under`.
    pub async fn find_files(&self, home: &Path, given: &Map<String, Value>) -> Result<String, Error> {
        let top = in_home(home, &value::str_or(given.get("under"), "~"))?;
        let name = value::str_or(given.get("name"), "*");
        let name = if name.contains(['*', '?', '[']) { name } else { format!("*{name}*") };
        let least = or_nothing(given, "min_mb")? * 1e6;
        let newer = or_nothing(given, "newer_days")?;
        let sort = given.get("sort").and_then(Value::as_str);
        let until = deadline(FIND);
        let sought = Sought { top, pattern: text::lower(&name), least, newer };
        let now = sys::wall_secs();
        let held = Home::at(home)?;
        let mut found = Vec::new();
        for path in named(home, &sought, until).await? {
            let Some(about) = held.about(&path) else { continue };
            let (folder, size, at) = (about.is_dir(), about.size(), modified(&about));
            #[expect(clippy::cast_precision_loss, reason = "compared with a float, as in Python")]
            let small = sought.least != 0.0 && (folder || (size as f64) < sought.least);
            if small || sought.newer != 0.0 && at < now - sought.newer * 86400.0 {
                continue;
            }
            found.push(Found { size: if folder { 0 } else { size }, at, folder, path });
        }
        match sort {
            Some("size") => found.sort_by_key(|one| std::cmp::Reverse(one.size)),
            Some("newest") => found.sort_by(|a, b| b.at.total_cmp(&a.at)),
            _ => found.sort_by_cached_key(|one| order(one.path.as_os_str())),
        }
        let limit = match given.get("limit").filter(|limit| value::truthy(limit)) {
            Some(limit) => py_int(limit)?.min(300),
            None => 60,
        };
        let count = i128::try_from(found.len()).unwrap_or(i128::MAX);
        let lines = value::slice(&found, 0, limit)
            .iter()
            .map(|one| {
                let at = DateTime::from_timestamp(one.at).map_err(|why| Error::Failed(why.py_exception()))?;
                let at = at.strftime("%Y-%m-%d %H:%M").map_err(|why| Error::Failed(why.py_exception()))?;
                #[expect(clippy::cast_precision_loss, reason = "megabytes with one decimal, as Python writes them")]
                let size = one.size as f64 / 1e6;
                Ok(format!("{}{}  {}MB  {at}", told(&one.path, home)?, if one.folder { "/" } else { "" }, num::fixed(size, 1)))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let mut out = if lines.is_empty() { "없다".to_owned() } else { lines.join("\n") };
        if count > limit {
            out.push_str(&format!("\n({count}개 가운데 {limit}개)"));
        }
        if Instant::now() > until {
            out.push_str("\n(시간이 다 돼서 일부만 봤다)");
        }
        Ok(out)
    }

    /// Copies of his files under `into`, for the box to work on.
    pub async fn bring(&self, home: &Path, given: &Map<String, Value>, into: &Path, secret: Screen) -> Result<String, Error> {
        let asked = given.get("paths").and_then(Value::as_array).filter(|paths| !paths.is_empty());
        let asked = asked.ok_or_else(|| Error::Refused("paths에 가져올 파일이나 폴더를 적는다".to_owned()))?;
        // all of them are looked at before the first is copied
        let tops = asked.iter().take(200).map(|one| in_home(home, &value::str(one))).collect::<Result<Vec<_>, _>>()?;
        let (home, into, runtime) = (home.to_path_buf(), into.to_path_buf(), Handle::current());
        let copied = sys::blocking(move || {
            let held = Home::at(&home)?;
            let mut bringing = Bringing { home, held, into, secret, runtime, brought: Vec::new(), skipped: Vec::new(), size: 0 };
            for top in tops {
                bringing.top(&top)?;
            }
            Ok::<_, Error>(bringing.told())
        });
        copied.await.map_err(|_lost| Error::Failed("RuntimeError"))?
    }

    /// A file of the Mac, looked through for a secret before the box sees it.
    pub async fn mac_bring(&self, given: &Map<String, Value>, into: &Path, secret: Screen) -> Result<String, Error> {
        let path = rules::mac_path(&value::str_or(given.get("path"), ""))?;
        let written = value::str(given.get("path").unwrap_or(&Value::Null));
        let name = written.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned();
        fs::create_dir_all(into.join("mac")).map_err(io)?;
        let mut chance = [0_u8; 4];
        getrandom::fill(&mut chance).map_err(|_why| Error::Failed("OSError"))?;
        let token: String = chance.iter().map(|byte| format!("{byte:02x}")).collect();
        // no name until it has been looked through, and not where the box sees it: a broker that is killed while it comes leaves
        // nothing of it behind
        let copy = into.parent().unwrap_or(into).join(format!("mac-{token}"));
        let mut held = File::options().read(true).write(true).create_new(true).mode(0o600).open(&copy).map_err(io)?;
        fs::remove_file(&copy).map_err(io)?;
        let unnamed = PathBuf::from(format!("/proc/self/fd/{}", held.as_raw_fd()));
        let command = format!("test -f {path} && head -c {FILE_BYTES} {path}");
        let argv = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=8", &self.mac, &command].map(OsString::from);
        let done = run::collect(&CollectSpec {
            command: CommandSpec { argv: argv.into(), ..CommandSpec::default() },
            stdout: StdoutSpec::File(unnamed),
            stderr: StderrSpec::Null,
            decode: Decode::Bytes,
            timeout: Some(Duration::from_secs(600)),
            ..CollectSpec::default()
        })
        .await
        .map_err(|why| Error::Failed(child_failed(&why)))?;
        let ended = done.exit.ok();
        let (file_name, runtime) = (name.clone(), Handle::current());
        let found = sys::blocking(move || {
            held.rewind().map_err(io)?;
            let found = secret(&mut held, OsStr::new(&file_name), &runtime);
            Ok::<_, Error>((held, found))
        });
        let (mut held, found) = found.await.map_err(|_lost| Error::Failed("RuntimeError"))??;
        if !ended || found {
            let why = if found {
                "비밀이 들어 있거나 들어 있는지 볼 수 없어서 가져오지 않았다"
            } else {
                "맥에 닿지 않거나 그런 파일이 없다"
            };
            return Err(Error::Refused(why.to_owned()));
        }
        // whole before the box sees it
        let placed = into.join("mac").join(&name);
        let whole = held.rewind().and_then(|()| File::create(&copy)).and_then(|mut target| std::io::copy(&mut held, &mut target));
        let moved = whole.and_then(|_written| sys::rename_file(&copy, &placed));
        if moved.is_err() {
            // nothing is there when the rename was the last thing that went well
            drop(fs::remove_file(&copy));
        }
        moved.map_err(io)?;
        let size = fs::metadata(&placed).map_err(io)?.len();
        Ok(format!("/in/mac/{name} ({size} bytes)"))
    }
}

/// The course of one `bring`.
struct Bringing {
    home: PathBuf,
    held: Home,
    into: PathBuf,
    secret: Screen,
    runtime: Handle,
    brought: Vec<String>,
    skipped: Vec<String>,
    size: u64,
}

/// Why one file was left out, or why the whole bringing ends.
enum Left {
    Skipped(std::io::Error),
    Ended(Error),
}

impl From<std::io::Error> for Left {
    fn from(why: std::io::Error) -> Self {
        Self::Skipped(why)
    }
}

impl From<rustix::io::Errno> for Left {
    fn from(why: rustix::io::Errno) -> Self {
        Self::Skipped(why.into())
    }
}

impl Bringing {
    fn top(&mut self, top: &Path) -> Result<(), Error> {
        let until = deadline(WALK);
        let folder = top.is_dir();
        let files = if folder {
            let mut files = Vec::new();
            walk(&self.held, top, until, &mut |path, kind| {
                if kind == FileType::RegularFile {
                    files.push(path);
                }
                Ok(())
            })?;
            files
        } else {
            vec![top.to_path_buf()]
        };
        if folder && Instant::now() > until {
            self.skipped.push(format!(
                "{}의 나머지 (너무 커서 시간 안에 다 보지 못했다. 일부만 가져왔으니, 폴더 안의 폴더를 하나씩 다시 가져온다)",
                told(top, &self.home)?
            ));
        }
        for path in files {
            match self.one(&path) {
                Ok(()) => {}
                Err(Left::Ended(why)) => return Err(why),
                Err(Left::Skipped(why)) => self.skipped.push(format!("{} ({})", told(&path, &self.home)?, strerror(&why))),
            }
        }
        Ok(())
    }

    fn one(&mut self, path: &Path) -> Result<(), Left> {
        let mut source = File::from(self.held.open(path, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK)?);
        let about = source.metadata()?;
        if !about.is_file() {
            return Ok(());
        }
        let name = path.file_name().unwrap_or_default();
        if (self.secret)(&mut source, name, &self.runtime) {
            let told = told(path, &self.home).map_err(Left::Ended)?;
            self.skipped.push(format!("{told} (비밀이 들어 있거나, 들어 있는지 볼 수 없다. 보스가 허락해도 가져올 수 없다)"));
            return Ok(());
        }
        self.size = self.size.saturating_add(about.len());
        if self.size > BRING_BYTES || self.brought.len() >= BRING_FILES {
            return Err(Left::Ended(Error::Refused("한 번에 가져오기에는 너무 많다. 필요한 것만 고른다".to_owned())));
        }
        source.seek(SeekFrom::Start(0))?;
        let below = path.strip_prefix(&self.home).map_err(|_outside| Left::Ended(Error::Failed("ValueError")))?;
        let copy = self.into.join("files").join(below);
        if let Some(parent) = copy.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut target = File::create(&copy)?;
        std::io::copy(&mut source, &mut target)?;
        let times = Timestamps {
            last_access: Timespec { tv_sec: about.atime(), tv_nsec: about.atime_nsec() },
            last_modification: Timespec { tv_sec: about.mtime(), tv_nsec: about.mtime_nsec() },
        };
        rustix::fs::futimens(&target, &times)?;
        let told = told(path, &self.home).map_err(Left::Ended)?;
        self.brought.push(format!("{told} -> /in/files/{}", said(below.as_os_str())));
        Ok(())
    }

    fn told(&self) -> String {
        let mut out = self.brought.iter().take(100).map(String::as_str).collect::<Vec<_>>().join("\n");
        if self.brought.len() > 100 {
            out.push_str(&format!("\n(모두 {}개)", self.brought.len()));
        }
        if !self.skipped.is_empty() {
            let shown = self.skipped.iter().take(40).map(String::as_str).collect::<Vec<_>>().join("\n");
            out.push_str(&format!("\n가져오지 않은 것 {}개:\n{shown}", self.skipped.len()));
        }
        if out.is_empty() { "없다".to_owned() } else { out }
    }
}
