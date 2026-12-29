//! What an act does with his files and the job's: looked at and copied when it is proposed, looked at again before it is done.

use super::{Done, Error, Places};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};
use velody_logic::agent_acts::{self as rules, Short};
use velody_logic::agent_reach::{self, line};
use velody_logic::py::{text, value};
use velody_logic::sys;

const PIECE: usize = 1 << 20;
/// So long it may take to count what stands at a place.
const COUNTING: Duration = Duration::from_secs(120);

/// A thing that failed on the way: an `OSError`, which some acts tell by its words, or anything else.
pub(super) enum Fault {
    Os(io::Error),
    Act(Error),
}

pub(super) type Result<T, E = Fault> = std::result::Result<T, E>;

impl From<io::Error> for Fault {
    fn from(why: io::Error) -> Self {
        Self::Os(why)
    }
}

impl From<rustix::io::Errno> for Fault {
    fn from(why: rustix::io::Errno) -> Self {
        Self::Os(why.into())
    }
}

impl From<Error> for Fault {
    fn from(why: Error) -> Self {
        Self::Act(why)
    }
}

impl From<rules::Error> for Fault {
    fn from(why: rules::Error) -> Self {
        Self::Act(why.into())
    }
}

impl From<velody_logic::py::raised::Raised> for Fault {
    fn from(why: velody_logic::py::raised::Raised) -> Self {
        Self::Act(why.into())
    }
}

impl From<Fault> for Error {
    fn from(why: Fault) -> Self {
        match why {
            Fault::Act(error) => error,
            Fault::Os(error) => Self::Failed(exception(&error)),
        }
    }
}

/// The name Python gives this `OSError`.
pub(crate) fn exception(why: &io::Error) -> &'static str {
    use io::ErrorKind as K;
    [
        (K::NotFound, "FileNotFoundError"),
        (K::PermissionDenied, "PermissionError"),
        (K::AlreadyExists, "FileExistsError"),
        (K::IsADirectory, "IsADirectoryError"),
        (K::NotADirectory, "NotADirectoryError"),
    ]
    .into_iter()
    .find_map(|(kind, name)| (why.kind() == kind).then_some(name))
    .unwrap_or("OSError")
}

/// `exc.strerror`
pub(crate) fn strerror(why: &io::Error) -> String {
    let said = why.to_string();
    match said.rfind(" (os error ") {
        Some(at) => said.get(..at).unwrap_or(&said).to_owned(),
        None => said,
    }
}

fn refuse(words: impl Into<String>) -> Fault {
    Fault::Act(Error::Refused(words.into()))
}

fn key_error() -> Fault {
    Fault::Act(Error::Failed("KeyError"))
}

fn type_error() -> Fault {
    Fault::Act(Error::Failed("TypeError"))
}

/// A field of a frozen act, which has it unless somebody else wrote the file.
pub(super) fn field<'a>(of: &'a Value, key: &str) -> Result<&'a Value> {
    of.as_object().ok_or_else(type_error)?.get(key).ok_or_else(key_error)
}

pub(super) fn text_field<'a>(of: &'a Value, key: &str) -> Result<&'a str> {
    field(of, key)?.as_str().ok_or_else(type_error)
}

pub(super) fn list_field<'a>(of: &'a Value, key: &str) -> Result<&'a [Value]> {
    Ok(field(of, key)?.as_array().ok_or_else(type_error)?)
}

/// `os.path.realpath`, as `CPython` has it: every link is followed, however many there are, and what each leads to is kept.
/// A link that leads to itself stays as it is written, and so does what is not there. Following less would leave the rest of a
/// path unjudged.
pub fn realpath(path: &Path) -> PathBuf {
    enum Step {
        Part(OsString),
        /// All of the link at this place has been followed.
        Followed(PathBuf),
    }
    let parts = |of: &Path| of.components().rev().map(|part| Step::Part(part.as_os_str().to_owned())).collect::<Vec<_>>();
    let mut left = parts(path);
    let mut real = PathBuf::from("/");
    // a link and where it leads; nothing while it is being followed
    let mut links: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
    while let Some(step) = left.pop() {
        let part = match step {
            Step::Part(part) => part,
            Step::Followed(link) => {
                links.insert(link, Some(real.clone()));
                continue;
            }
        };
        match Path::new(&part).components().next() {
            Some(Component::RootDir) => real = PathBuf::from("/"),
            Some(Component::ParentDir) => {
                real.pop();
            }
            Some(Component::Normal(_)) => {
                real.push(&part);
                match links.get(&real) {
                    Some(Some(known)) => real.clone_from(known),
                    // round in a circle
                    Some(None) => {}
                    None => {
                        if let Ok(target) = fs::read_link(&real) {
                            links.insert(real.clone(), None);
                            left.push(Step::Followed(real.clone()));
                            real.pop();
                            left.extend(parts(&target));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    real
}

/// The name a person reads of one that may not be a text: what is no letter of it is not shown.
fn readable(name: &OsStr) -> String {
    let mut said = String::new();
    for chunk in name.as_bytes().utf8_chunks() {
        said.push_str(chunk.valid());
        said.extend(chunk.invalid().iter().map(|_| ' '));
    }
    said
}

/// How Python orders names: by their characters, a byte that is none standing for U+DC80 and on.
pub(crate) fn order(name: &OsStr) -> Vec<u32> {
    let mut key = Vec::new();
    for chunk in name.as_bytes().utf8_chunks() {
        key.extend(chunk.valid().chars().map(u32::from));
        key.extend(chunk.invalid().iter().map(|byte| 0xdc00 | u32::from(*byte)));
    }
    key
}

fn told(path: &Path, places: &Places) -> Result<String> {
    Ok(agent_reach::told(path, &places.home)?)
}

/// Where something of his is, or is to be: in his home, not hidden, by a name he can read. The folder it stands in is the true one.
pub(super) fn place(places: &Places, given: Option<&Value>) -> Result<PathBuf> {
    let paths = rules::Paths { home: &places.home, code: &places.code };
    Ok(paths.place(&rules::given_text(given), |path| Ok(realpath(path)), |path| path.is_symlink())?)
}

/// The place as it is spelled on the disk. One name can be written in two ways that look the same (NFC, NFD): what is there in
/// either is this very place, and what is new is written in the usual one.
pub(super) fn same_name(places: &Places, place: &Path) -> Result<PathBuf> {
    let below = place.strip_prefix(&places.home).map_err(|_outside| Error::Failed("ValueError"))?;
    let mut at = places.home.clone();
    for part in below.components().map(|part| part.as_os_str()) {
        let mut part = part.to_owned();
        if at.join(&part).symlink_metadata().is_err() {
            let usual = nfc(&part)?;
            let there: Vec<OsString> = if at.is_dir() {
                fs::read_dir(&at)?.map(|entry| entry.map(|entry| entry.file_name())).collect::<io::Result<_>>()?
            } else {
                Vec::new()
            };
            let mut found = None;
            for name in there {
                if nfc(&name)? == usual {
                    found = Some(name);
                    break;
                }
            }
            part = found.unwrap_or(usual);
        }
        at.push(part);
    }
    Ok(at)
}

/// `unicodedata.normalize("NFC", name)`; what is no text stays.
fn nfc(name: &OsStr) -> Result<OsString> {
    let Some(written) = name.to_str() else { return Ok(name.to_owned()) };
    Ok(text::normalize("NFC", written).map_err(|_unknown| Error::Failed("ValueError"))?.into())
}

/// A regular file of the box, by the path it has there; no link on the way is followed, whatever the job does meanwhile.
fn open_in(boxes: &HashMap<String, PathBuf>, path: Option<&Value>) -> Result<File> {
    use rustix::fs::{CWD, Mode, OFlags, openat};
    let written = path.map_or_else(|| "None".to_owned(), value::str);
    let parts = parts(&written);
    let (top, rest) = match parts.as_slice() {
        ["/", top, rest @ ..] if !rest.is_empty() => (*top, rest),
        all => ("work", all),
    };
    let refused = || refuse(format!("/work나 /in 안의 파일이어야 한다: {written}"));
    let Some(inside) = boxes.get(top) else { return Err(refused()) };
    let Some((name, folders)) = rest.split_last() else { return Err(refused()) };
    // `//etc/x` is a root of its own, and would be opened from there
    if rest.iter().any(|part| *part == ".." || part.starts_with('/')) {
        return Err(refused());
    }
    let folder = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut at: OwnedFd = openat(CWD, inside, folder, Mode::empty())?;
    let walked = (|| -> rustix::io::Result<OwnedFd> {
        for part in folders {
            at = openat(&at, *part, folder | OFlags::NOFOLLOW, Mode::empty())?;
        }
        openat(&at, *name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())
    })();
    let found = File::from(walked.map_err(|why| refuse(format!("{written}: {}", strerror(&why.into()))))?);
    if !found.metadata()?.is_file() {
        return Err(refuse(format!("{written}: 파일이 아니다")));
    }
    Ok(found)
}

/// `Path(written).parts`
fn parts(written: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    if written.starts_with("//") && !written.starts_with("///") {
        parts.push("//");
    } else if written.starts_with('/') {
        parts.push("/");
    }
    parts.extend(written.split('/').filter(|part| !part.is_empty() && *part != "."));
    parts
}

/// `Path(written).name`
fn file_name(written: &str) -> &str {
    written.rsplit('/').find(|part| !part.is_empty() && *part != ".").unwrap_or_default()
}

fn pieces(mut reading: impl Read, mut each: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut piece = vec![0; PIECE];
    loop {
        let count = reading.read(&mut piece)?;
        if count == 0 {
            return Ok(());
        }
        each(piece.get(..count).unwrap_or_default())?;
    }
}

fn hex(digest: Sha256) -> String {
    digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn sha(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    pieces(File::open(path)?, |piece| {
        digest.update(piece);
        Ok(())
    })?;
    Ok(hex(digest))
}

/// The bytes of every `file*` of every act of this job.
fn taken_room(target: &Path) -> Result<u64> {
    let Some(acts) = target.parent().and_then(Path::parent) else { return Ok(0) };
    let mut sum = 0_u64;
    for act in fs::read_dir(acts)? {
        let Ok(files) = fs::read_dir(act?.path()) else { continue };
        for file in files {
            let file = file?;
            if file.file_name().as_bytes().starts_with(b"file") {
                sum = sum.saturating_add(fs::metadata(file.path())?.len());
            }
        }
    }
    Ok(sum)
}

/// A file of the box copied to `target`, which nobody changes after: its size and digest.
fn copy(source: File, target: &Path) -> Result<(u64, String)> {
    let room = rules::JOB_BYTES.saturating_sub(taken_room(target)?);
    let mut writing = OpenOptions::new().write(true).create_new(true).open(target)?;
    let (mut digest, mut size) = (Sha256::new(), 0_u64);
    pieces(source, |piece| {
        digest.update(piece);
        size = size.saturating_add(u64::try_from(piece.len()).unwrap_or(u64::MAX));
        if size > room {
            return Err(refuse(format!(
                "한 일에서 내놓는 파일은 모두 합쳐 {}까지다",
                rules::size(f64::from(u32::try_from(rules::JOB_BYTES).unwrap_or(u32::MAX)))
            )));
        }
        writing.write_all(piece)?;
        Ok(())
    })?;
    fs::set_permissions(target, fs::Permissions::from_mode(0o400))?;
    Ok((size, hex(digest)))
}

/// Every file and folder below `top`, as `os.walk` finds them: the files of a folder, links among them, before what is in its
/// folders. What cannot be listed is passed over.
fn walk(top: &Path, found: &mut impl FnMut(PathBuf) -> Result<()>) -> Result<()> {
    let Ok(entries) = fs::read_dir(top) else { return Ok(()) };
    let mut folders = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { return Ok(()) };
        let path = entry.path();
        if path.is_dir() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(path);
            }
        } else {
            found(path)?;
        }
    }
    folders.iter().try_for_each(|folder| walk(folder, found))
}

/// What stands at a place now, so that nothing else is touched after his press: all of it, however deep.
pub(super) fn state(place: &Path) -> Result<Map<String, Value>> {
    let about = place.symlink_metadata()?;
    let mut digest = Sha256::new();
    digest.update(format!("{} {} {}", about.dev(), about.ino(), about.mode()));
    let (mut files, mut size) = (0_u64, 0_u64);
    let started = Instant::now();
    let mut left = vec![place.to_path_buf()];
    while let Some(at) = left.pop() {
        let here = at.symlink_metadata()?;
        let nanos = i128::from(here.mtime()).saturating_mul(1_000_000_000).saturating_add(i128::from(here.mtime_nsec()));
        digest.update(at.as_os_str().as_bytes());
        digest.update(format!("\0{} {} {nanos}", here.ino(), here.size()));
        if here.is_dir() {
            let mut inside: Vec<PathBuf> = fs::read_dir(&at)?.map(|entry| entry.map(|entry| entry.path())).collect::<io::Result<_>>()?;
            inside.sort_by_cached_key(|path| std::cmp::Reverse(path.file_name().map(order)));
            left.append(&mut inside);
        } else {
            files = files.saturating_add(1);
            size = size.saturating_add(here.size());
        }
        if started.elapsed() > COUNTING {
            return Err(refuse("너무 커서 다 세지 못했다. 더 작은 단위로 나눈다"));
        }
    }
    let Value::Object(state) = json!({"folder": about.is_dir(), "files": files, "size": size, "sha": hex(digest)}) else {
        return Err(type_error());
    };
    Ok(state)
}

fn is_file_itself(path: &Path) -> bool {
    path.is_file() && !path.is_symlink()
}

/// The files in a folder, for him to read before it is moved or thrown away. In `OURS`, where jobs lay files without asking, all
/// of them, with what stands in those that are text.
fn holds(places: &Places, place: &Path) -> Result<Map<String, Value>> {
    if !place.is_dir() || place.is_symlink() {
        return Ok(Map::new());
    }
    let mut found = Vec::new();
    walk(place, &mut |path| {
        found.push(path);
        Ok(())
    })?;
    let below =
        |path: &PathBuf| path.strip_prefix(place).unwrap_or(path).components().map(|part| order(part.as_os_str())).collect::<Vec<_>>();
    found.sort_by_cached_key(below);
    let ours = place.starts_with(places.home.join(rules::OURS));
    if ours && found.len() > rules::FILES {
        return Err(refuse(format!(
            "{}: 파일이 {}개가 넘는 폴더는 여기서 통째로 옮길 수 없다. 나눠서 옮긴다",
            told(place, places)?,
            rules::FILES
        )));
    }
    let mut held = Vec::new();
    for file in found.iter().take(rules::FILES) {
        let name = file.file_name().map_or_else(String::new, readable);
        let text = if ours && is_file_itself(file) { text_of(file, &name)? } else { None };
        let shown = readable(file.strip_prefix(place).unwrap_or(file).as_os_str());
        let mut one = Map::from_iter([("name".to_owned(), line(&shown, 200).into())]);
        if let Some(text) = text {
            one.insert("text".to_owned(), text.into());
        }
        held.push(Value::Object(one));
    }
    let more = found.len().saturating_sub(held.len());
    Ok(Map::from_iter([("holds".to_owned(), held.into()), ("more".to_owned(), more.into())]))
}

/// All that stands in a file, to the last sign; none for a picture, a sound or a document that begins as its name says.
fn text_of(path: &Path, name: &str) -> Result<Option<String>> {
    let mut head = Vec::with_capacity(8);
    File::open(path)?.take(8).read_to_end(&mut head)?;
    if rules::is_document(name, &head) {
        return Ok(None);
    }
    if fs::metadata(path)?.len() > u64::try_from(rules::SCRIPT.saturating_mul(4)).unwrap_or(u64::MAX) {
        return Err(refuse(format!(
            "{name}: 글로 된 파일은 보스가 다 읽어야 해서 {}자까지만 된다. 더 긴 글은 ~/Documents/벨로디/에 놓는다",
            rules::SCRIPT
        )));
    }
    Ok(Some(rules::checked_text(name, &fs::read(path)?)?))
}

/// A file of the box, copied for an act. `is`: the file of his that it is a copy of, when it goes by another name; `text`: all
/// that stands in it, when it is text and `shown` to him.
fn frozen_copy(
    places: &Places,
    boxes: &HashMap<String, PathBuf>,
    path: Option<&Value>,
    name: &str,
    folder: &Path,
    n: usize,
    shown: bool,
) -> Result<Map<String, Value>> {
    let file = format!("file{n}");
    let (size, digest) = copy(open_in(boxes, path)?, &folder.join(&file))?;
    let mut about = Map::from_iter([("file".to_owned(), file.as_str().into())]);
    about.insert("size".to_owned(), size.into());
    about.insert("sha".to_owned(), digest.as_str().into());
    if shown && let Some(text) = text_of(&folder.join(&file), name)? {
        about.insert("text".to_owned(), text.into());
    }
    let brought = boxes.get("in").map(|inside| inside.join("files"));
    if let Some(brought) = brought.filter(|_| size != 0) {
        walk(&brought, &mut |his| {
            if his.file_name() == Some(OsStr::new(name)) {
                return Ok(());
            }
            if fs::metadata(&his)?.len() == size && sha(&his)? == digest {
                let below = his.strip_prefix(&brought).map_err(|_outside| Error::Failed("ValueError"))?;
                about.insert("is".to_owned(), readable(places.home.join(below).as_os_str()).into());
            }
            Ok(())
        })?;
    }
    Ok(about)
}

/// What Python's `enumerate(given or [])` goes over.
fn items(given: Option<&Value>) -> Result<Vec<Value>> {
    match given.filter(|given| value::truthy(given)) {
        None => Ok(Vec::new()),
        Some(Value::Array(many)) => Ok(many.clone()),
        Some(Value::String(written)) => Ok(written.chars().map(|c| c.to_string().into()).collect()),
        Some(Value::Object(map)) => Ok(map.keys().map(|key| key.as_str().into()).collect()),
        Some(_) => Err(type_error()),
    }
}

/// The files that go with a message, each copied.
pub(super) fn attached(
    places: &Places,
    boxes: &HashMap<String, PathBuf>,
    given: Option<&Value>,
    folder: &Path,
    limit: u64,
    shown: bool,
) -> Result<Vec<Value>> {
    let mut files = Vec::new();
    let mut sum = 0_u64;
    for (n, path) in items(given)?.iter().enumerate() {
        if n >= 10 {
            return Err(refuse("파일은 열 개까지다"));
        }
        let name = Value::from(file_name(&value::str(path)));
        let name = rules::clean(&rules::given_text(Some(&name)), "파일 이름", 120, false, false)?.to_owned();
        let shown = shown || !rules::paper(&name);
        let copied = frozen_copy(places, boxes, Some(path), &name, folder, n, shown)?;
        sum = sum.saturating_add(copied.get("size").and_then(Value::as_u64).unwrap_or(0));
        let mut file = Map::from_iter([("name".to_owned(), Value::from(name))]);
        file.extend(copied);
        files.push(Value::Object(file));
    }
    if sum > limit {
        return Err(refuse("파일이 너무 크다"));
    }
    Ok(files)
}

/// The places that a job has cleared lately, or has asked to: what comes there now takes the place of something of his.
fn left(folder: &Path) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    let Some(jobs) = folder.ancestors().nth(3) else { return Ok(out) };
    let Ok(jobs) = fs::read_dir(jobs) else { return Ok(out) };
    for job in jobs {
        let Ok(acts) = fs::read_dir(job?.path().join("acts")) else { continue };
        for act in acts {
            let written = act?.path().join("act.json");
            let Some(act) = fs::read_to_string(written).ok().and_then(|said| serde_json::from_str::<Value>(&said).ok()) else {
                continue;
            };
            let act = act.as_object().ok_or(Error::Failed("AttributeError"))?;
            for (list, key) in [("moves", "from"), ("paths", "path")] {
                for item in items(act.get(list))? {
                    let path = text_field(&item, key)?;
                    out.insert(text::normalize("NFC", path).map_err(|_unknown| Error::Failed("ValueError"))?);
                }
            }
        }
    }
    Ok(out)
}

fn written(path: &Path) -> Value {
    readable(path.as_os_str()).into()
}

fn nfc_of(path: &Path) -> Result<String> {
    Ok(readable(&nfc(path.as_os_str())?))
}

fn listed<'a>(given: &'a Map<String, Value>, key: &str, most: usize, words: impl FnOnce() -> String) -> Result<&'a [Value]> {
    match given.get(key).and_then(Value::as_array) {
        Some(items) if !items.is_empty() && items.len() <= most => Ok(items),
        _ => Err(refuse(words())),
    }
}

pub(super) fn freeze_place(
    places: &Places,
    given: &Map<String, Value>,
    boxes: &HashMap<String, PathBuf>,
    folder: &Path,
) -> Result<Map<String, Value>> {
    let items = listed(given, "files", rules::FILES, || format!("files에 {{from, to}}를 {}개까지 적는다", rules::FILES))?;
    let (mut out, left) = (Vec::<Value>::new(), left(folder)?);
    let mut taken = Vec::new();
    for (n, item) in items.iter().enumerate() {
        let item = item.as_object().ok_or_else(|| refuse("files의 모양이 틀렸다"))?;
        let place = same_name(places, &self::place(places, item.get("to"))?)?;
        if place.is_symlink() || place.exists() && !place.is_file() {
            return Err(refuse(format!("{}: 폴더나 바로가기를 파일로 바꿀 수 없다", told(&place, places)?)));
        }
        if taken.contains(&place) {
            return Err(refuse("같은 곳이 두 번 나온다"));
        }
        let name = place.file_name().map_or_else(String::new, readable);
        let ours = place.parent().is_some_and(|parent| parent.starts_with(places.home.join(rules::OURS)))
            && rules::paper(&name)
            && !place.exists();
        let mut one = Map::from_iter([("to".to_owned(), written(&place))]);
        one.extend(frozen_copy(places, boxes, item.get("from"), &name, folder, n, !ours)?);
        let over = if place.exists() { json!({"size": fs::metadata(&place)?.len(), "sha": sha(&place)?}) } else { Value::Null };
        one.insert("over".to_owned(), over);
        one.insert("left".to_owned(), left.contains(&nfc_of(&place)?).into());
        out.push(Value::Object(one));
        taken.push(place);
    }
    Ok(Map::from_iter([("files".to_owned(), out.into())]))
}

pub(super) fn freeze_move(places: &Places, given: &Map<String, Value>, folder: &Path) -> Result<Map<String, Value>> {
    let items = listed(given, "moves", rules::MOVES, || format!("moves에 {{from, to}}를 {}개까지 적는다", rules::MOVES))?;
    let (mut out, left) = (Vec::new(), left(folder)?);
    let mut asks = 0_usize;
    for item in items {
        let item = match item {
            item if !value::truthy(item) => &Map::new(),
            Value::Object(item) => item,
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
                return Err(Fault::Act(Error::Failed("AttributeError")));
            }
        };
        let source = self::place(places, item.get("from"))?;
        let place = same_name(places, &self::place(places, item.get("to"))?)?;
        let paths = rules::Paths { home: &places.home, code: &places.code };
        if !paths.own(&source)? || !paths.own(&place)? {
            return Err(refuse("문서, 다운로드, 바탕화면, 사진, 음악, 동영상 안에서만 옮길 수 있다"));
        }
        if source.symlink_metadata().is_err() {
            return Err(refuse(format!("없다: {}", told(&source, places)?)));
        }
        if place.symlink_metadata().is_ok() {
            return Err(refuse(format!("그 자리에 이미 있다: {}", told(&place, places)?)));
        }
        let name = place.file_name().map_or_else(String::new, readable);
        let renamed = source.file_name() != place.file_name();
        let suffix = |path: &Path| path.extension().map(|end| text::lower(&readable(end)));
        if renamed && (source.is_dir() || !rules::paper(&name) || suffix(&source) != suffix(&place)) {
            return Err(refuse(format!("이렇게 이름을 바꿀 수는 없다: {name}")));
        }
        let ours = source.starts_with(places.home.join(rules::OURS));
        // what jobs have laid there without a press does not get further without one
        let plain = !renamed && rules::paper(&name) && is_file_itself(&source) && !left.contains(&nfc_of(&place)?) && !ours;
        let source_name = source.file_name().map_or_else(String::new, readable);
        let text = if ours && is_file_itself(&source) { text_of(&source, &source_name)? } else { None };
        let digest = state(&source)?.remove("sha").ok_or_else(key_error)?;
        let mut one = Map::from_iter([("from".to_owned(), written(&source)), ("to".to_owned(), written(&place))]);
        one.insert("asks".to_owned(), (!plain).into());
        one.insert("sha".to_owned(), digest);
        one.extend(holds(places, &source)?);
        if let Some(text) = text {
            one.insert("text".to_owned(), text.into());
        }
        asks = asks.saturating_add(usize::from(!plain));
        out.push(Value::Object(one));
    }
    if asks > rules::FILES {
        return Err(refuse(format!(
            "이름을 바꾸거나 문서가 아닌 것을 옮기는 일은 한 번에 {}개까지다. 보스가 다 읽고 정해야 한다",
            rules::FILES
        )));
    }
    Ok(Map::from_iter([("moves".to_owned(), out.into())]))
}

pub(super) fn freeze_delete(places: &Places, given: &Map<String, Value>) -> Result<Map<String, Value>> {
    let paths = listed(given, "paths", rules::FILES, || format!("paths에 {}개까지 적는다. 더 많으면 폴더째로 적는다", rules::FILES))?;
    let mut out = Vec::new();
    let mut taken: Vec<PathBuf> = Vec::new();
    for path in paths {
        let place = self::place(places, Some(path))?;
        if place.symlink_metadata().is_err() {
            return Err(refuse(format!("없다: {}", told(&place, places)?)));
        }
        if taken.iter().any(|other| place.starts_with(other) || other.starts_with(&place)) {
            return Err(refuse("같은 것이 두 번 나온다"));
        }
        let mut one = Map::from_iter([("path".to_owned(), written(&place))]);
        one.extend(state(&place)?);
        one.extend(holds(places, &place)?);
        out.push(Value::Object(one));
        taken.push(place);
    }
    Ok(Map::from_iter([("paths".to_owned(), out.into())]))
}

/// The copy of a file of an act, when it still is what was frozen.
pub(super) fn frozen(file: &Value, folder: &Path) -> Result<PathBuf> {
    let path = folder.join(text_field(file, "file")?);
    if field(file, "size")?.as_u64() != Some(fs::metadata(&path)?.len()) || field(file, "sha")?.as_str() != Some(&sha(&path)?) {
        return Err(Fault::Act(Error::Changed("준비해 둔 파일이 달라졌다".to_owned())));
    }
    Ok(path)
}

fn changed(place: &Path, places: &Places) -> Fault {
    match told(place, places) {
        Ok(told) => Fault::Act(Error::Changed(format!("{told}: 그 사이 달라졌다"))),
        Err(why) => why,
    }
}

/// Rename that never replaces anything (`RENAME_NOREPLACE`).
fn rename_new(source: &Path, place: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, source, CWD, place, RenameFlags::NOREPLACE)?)
}

/// `shutil.copy2`: the bytes, the mode, the times and the extended attributes.
fn copy_kept(source: &Path, target: &Path) -> Result<()> {
    fs::copy(source, target)?;
    let about = fs::metadata(source)?;
    let times = fs::FileTimes::new().set_accessed(about.accessed()?).set_modified(about.modified()?);
    // a file that may not be written keeps the times of the copy
    if let Ok(writing) = OpenOptions::new().write(true).open(target) {
        writing.set_times(times)?;
    }
    attributes(source, target)
}

/// The extended attributes of `source` on `target`; a file system without them has none to carry.
fn attributes(source: &Path, target: &Path) -> Result<()> {
    use rustix::fs::{XattrFlags, getxattr, listxattr, setxattr};
    let mut names = vec![0_u8; 1 << 16];
    let Ok(length) = listxattr(source, &mut names[..]) else { return Ok(()) };
    let mut value = vec![0_u8; 1 << 16];
    for name in names.get(..length).unwrap_or_default().split(|byte| *byte == 0).filter(|name| !name.is_empty()) {
        let name = OsString::from_vec(name.to_vec());
        let Ok(size) = getxattr(source, &name, &mut value[..]) else { continue };
        let Some(held) = value.get(..size) else { continue };
        match setxattr(target, &name, held, XattrFlags::empty()) {
            Ok(()) | Err(rustix::io::Errno::NOTSUP | rustix::io::Errno::PERM | rustix::io::Errno::ACCESS) => {}
            Err(why) => return Err(why.into()),
        }
    }
    Ok(())
}

pub(super) fn do_place(places: &Places, act: &Value, folder: &Path, before: &Path) -> Result<Done> {
    let files = list_field(act, "files")?;
    // all of them are looked at before the first is touched
    for file in files {
        let target = self::place(places, Some(field(file, "to")?))?;
        let there = if is_file_itself(&target) { json!({"size": fs::metadata(&target)?.len(), "sha": sha(&target)?}) } else { Value::Null };
        let lost = there.is_null() && target.symlink_metadata().is_ok();
        if &there != field(file, "over")? || lost || written(&target) != *field(file, "to")? {
            return Err(changed(&target, places));
        }
        frozen(file, folder)?;
    }
    let id = text_field(act, "id")?;
    let mut placed = Vec::new();
    for file in files {
        let target = PathBuf::from(text_field(file, "to")?);
        let parent = target.parent().ok_or_else(type_error)?;
        fs::create_dir_all(parent)?;
        // not after the name of the file, which may leave no room for more
        let fresh = parent.join(format!(".velody-{id}"));
        let put = (|| -> Result<()> {
            // not `fs::copy`, which would hand on that nobody may write the frozen file
            io::copy(&mut File::open(folder.join(text_field(file, "file")?))?, &mut File::create(&fresh)?)?;
            if value::truthy(field(file, "over")?) {
                let below = target.strip_prefix(&places.home).map_err(|_outside| Error::Failed("ValueError"))?;
                // by the act (its number in the job) and by its own path: an act before may have replaced the same file, and a path
                // put into one name can be another file's, or too long
                let kept = before.join(folder.file_name().ok_or_else(type_error)?).join(below);
                fs::DirBuilder::new().recursive(true).mode(0o700).create(before)?;
                fs::create_dir_all(kept.parent().ok_or_else(type_error)?)?;
                copy_kept(&target, &kept)?;
                fs::set_permissions(&fresh, fs::metadata(&target)?.permissions())?;
                sys::rename_file(&fresh, &target)?;
            } else {
                rename_new(&fresh, &target)?;
            }
            Ok(())
        })();
        if let Err(why) = fs::remove_file(&fresh)
            && why.kind() != io::ErrorKind::NotFound
        {
            return Err(why.into());
        }
        put?;
        placed.push(told(&target, places)?);
    }
    Ok(Done { text: format!("놓았다: {}", placed.join(", ")), short: None })
}

pub(super) fn do_move(places: &Places, act: &Value) -> Result<Done> {
    let mut done = Vec::new();
    for one in list_field(act, "moves")? {
        let source = self::place(places, Some(field(one, "from")?))?;
        let target = self::place(places, Some(field(one, "to")?))?;
        let moved = (|| -> Result<()> {
            let as_frozen = written(&source) == *field(one, "from")? && written(&target) == *field(one, "to")?;
            if !as_frozen || state(&source)?.get("sha") != Some(field(one, "sha")?) {
                return Err(Fault::Os(io::Error::other("그 사이 달라졌다")));
            }
            fs::create_dir_all(target.parent().ok_or_else(type_error)?)?;
            Ok(rename_new(&source, &target)?)
        })();
        match moved {
            Ok(()) => done.push(format!("{} -> {}", told(&source, places)?, told(&target, places)?)),
            Err(Fault::Os(why)) => {
                let text = format!("{}개를 옮기고 멈췄다. {}: {}", done.len(), told(&source, places)?, strerror(&why));
                let short = if done.is_empty() { Short::NotDone } else { Short::Partly };
                return Ok(Done { text, short: Some(short) });
            }
            Err(why) => return Err(why),
        }
    }
    let first: Vec<&str> = done.iter().take(100).map(String::as_str).collect();
    Ok(Done { text: format!("{}개를 옮겼다:\n{}", done.len(), first.join("\n")), short: None })
}

/// What is to be thrown away, when all of it still is as it was frozen.
pub(super) fn check_delete(places: &Places, act: &Value) -> Result<(Vec<OsString>, Done)> {
    let paths = list_field(act, "paths")?;
    for item in paths {
        let target = self::place(places, Some(field(item, "path")?))?;
        let same = written(&target) == *field(item, "path")? && target.symlink_metadata().is_ok() && {
            let now = state(&target)?;
            let mut frozen = Map::new();
            for key in ["folder", "files", "size", "sha"] {
                frozen.insert(key.to_owned(), field(item, key)?.clone());
            }
            now == frozen
        };
        if !same {
            return Err(changed(&target, places));
        }
    }
    let mut thrown = Vec::new();
    let mut said = Vec::new();
    for item in paths {
        let path = text_field(item, "path")?;
        thrown.push(OsString::from(path));
        said.push(told(Path::new(path), places)?);
    }
    Ok((thrown, Done { text: format!("휴지통으로 옮겼다: {}", said.join(", ")), short: None }))
}

#[cfg(test)]
mod tests {

    use super::*;

    /// What a job puts into a proposal comes out of its box, whatever it writes as the path: a file of his that got in here would
    /// be on its way to somebody.
    #[test]
    fn no_path_leads_out_of_the_box() {
        let room = std::env::temp_dir().join(format!("velody-box-{}", std::process::id()));
        let work = room.join("work");
        std::fs::create_dir_all(&work).unwrap();
        for file in [work.join("mine"), room.join("his")] {
            File::create(file).unwrap().write_all(b"x").unwrap();
        }
        let boxes = HashMap::from([("work".to_owned(), work)]);
        let opens = |path: &str| open_in(&boxes, Some(&Value::from(path))).is_ok();
        let inside = ["/work/mine", "mine", "/work//mine"].map(opens);
        let his = room.join("his").to_str().unwrap().to_owned();
        let outside = [his.clone(), format!("/{his}"), format!("//{his}"), "/work/../his".to_owned()].map(|path| opens(&path));
        std::fs::remove_dir_all(&room).unwrap();
        assert_eq!((inside, outside), ([true; 3], [false; 4]));
    }
}
