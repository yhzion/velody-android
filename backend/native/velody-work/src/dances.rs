//! Nightly solo lessons, then one operator-supplied recording.

mod effects;
mod listen;

use serde::Deserialize;
use serde_json::{Map, Value};
use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use velody_logic::catalog::Wanted;
use velody_logic::director::Object;
use velody_logic::music::lyrics::{Check, Line, Lyrics};
use velody_logic::music::search::{self, Track};
use velody_logic::point_dance::{self, Video};
use velody_logic::py::date::DateTime;
use velody_logic::py::re::{Flags, Re, ReError};
use velody_logic::py::{num, text, value};
use velody_logic::{skeleton, sys};
use velody_out::music::fetch::{Config, MusicError, Songs};
use velody_out::net::{self, Headers, HttpReq};
use velody_out::{catalog, run::DetachedChild};

const REFUSED_S: f64 = 7200.0;
const SONG_S: f64 = 1200.0;
const AGAIN_S: f64 = 14.0 * 86400.0;
const BROKEN_S: f64 = 86400.0;
const BREAKS: usize = 6;
const ROOM: u64 = 50_000_000_000;
const BUSY: &str = "he needs the machine";
const REFUSED: &str = "YouTube asks him to sign in";
const MORNING: &str = "YouTube is left in peace before his morning";
const APPLE: &str = "https://rss.marketingtools.apple.com/api/v2/kr/music/most-played/100/songs.json";
const MELON: &str = "https://www.melon.com/chart/index.htm";
const BROWSER: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36";
const USAGE: &str = "usage: velody-work dances [-h] [--catalog] [--chart] [--played] [--most MOST] [--until HH:MM] [songs ...]";

/// What crossed the per-song exception boundary. `Broken` carries the exception's repr, not a retry note.
#[derive(Debug)]
pub enum Halt {
    Unlearned { why: String, again_s: f64 },
    Broken(String),
}

impl Halt {
    fn unlearned(why: &str, again_s: f64) -> Self {
        Self::Unlearned { why: why.into(), again_s }
    }
}

impl fmt::Display for Halt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unlearned { why, .. } | Self::Broken(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Halt {}

impl From<ReError> for Halt {
    fn from(why: ReError) -> Self {
        Self::Broken(why.to_string())
    }
}

impl From<MusicError> for Halt {
    fn from(why: MusicError) -> Self {
        let class = if matches!(why, MusicError::SignIn { .. }) { "SignInRequired" } else { "MusicError" };
        Self::Broken(format!("{class}({})", text::repr_str(&why.to_string())))
    }
}

pub type Attempt<T> = Result<T, Halt>;
pub type Videos = Arc<Mutex<Vec<Video>>>;

/// The three inputs to `study::Song::new`. Audio remains in scope through `study::learn`.
pub struct Measured {
    pub audio: PathBuf,
    pub beats: Value,
    pub lines: Vec<Value>,
}

pub trait Broom {
    fn close(self) -> impl Future<Output = Attempt<()>>;
}

impl Broom for DetachedChild {
    async fn close(self) -> Attempt<()> {
        self.close().await.map(|_exit| ()).map_err(|why| Halt::Broken(why.to_string()))
    }
}

/// One process's `point::Places`, `Scouts`, hearing helpers and premium queue. Futures run on the caller's local set.
pub trait Effects {
    type Sweep: Broom;

    fn known(&self, track: &Object) -> Attempt<Option<PathBuf>>;
    fn head_of(&self, file: &Path) -> Option<Object>;
    fn not_yet(&self, track: &Object) -> Attempt<Option<String>>;
    fn failed(&self, track: &Object, why: &str, again_s: f64) -> Attempt<()>;
    fn scout(&self, track: &Object, learning: bool, patience: Duration) -> impl Future<Output = Attempt<Videos>>;
    fn broom(&self, folder: &Path) -> impl Future<Output = Attempt<Self::Sweep>>;
    /// `music.lyrics(..., read=lambda *_: [])`: never pass a page to a cloud model.
    fn lyrics_without_reader(&self, title: &str, artist: &str, duration_ms: f64) -> impl Future<Output = Attempt<Option<Lyrics>>>;
    /// `songs._hear`, not playback's `songs.hear`. Stop at the first error from `give`.
    fn hear(
        &self,
        track: &Object,
        words: &[Line],
        check: Option<&Check>,
        give: &mut dyn FnMut(Object) -> Attempt<()>,
    ) -> impl Future<Output = Attempt<()>>;
    /// The last yield of `taste.of`, given the already measured beats.
    fn taste(&self, track: &Object, beats: &Value) -> impl Future<Output = Attempt<Option<Object>>>;
    /// Kill, await and clear both the ear and the palate, also after failed measurements.
    fn stop_listeners(&self) -> impl Future<Output = Attempt<()>>;
    fn learn(&self, track: &Object, heard: Measured, wanted: &dyn Fn() -> bool, whole: bool) -> impl Future<Output = Attempt<()>>;
    fn discover(&self, quiet: &dyn Fn() -> bool, end: f64) -> impl Future<Output = io::Result<()>>;
    fn night(&self, quiet: &dyn Fn() -> bool, end: f64) -> impl Future<Output = io::Result<Value>>;
}

/// The wall clock, the last gateway observation, and the sources shared by all the songs of a run.
pub trait Sources {
    fn now(&self) -> f64;
    fn quiet(&self) -> bool;
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()>;
    fn catalog(&self, file: &Path) -> impl Future<Output = io::Result<Vec<Wanted>>>;
    fn page(&self, url: &str) -> impl Future<Output = io::Result<Vec<u8>>>;
    fn refused(&self) -> bool;
    fn search(&self, query: &str, limit: usize) -> impl Future<Output = Attempt<Vec<Track>>>;
    fn here(&self, id: &str) -> bool;
    fn prepare(&self, id: &str, cache_dir: Option<&Path>, sign_in: bool) -> impl Future<Output = Attempt<PathBuf>>;
}

#[derive(Debug, Default)]
struct Song {
    title: String,
    artist: String,
    id: Option<String>,
    members: Option<i64>,
}

impl Song {
    fn named(&self, mut track: Object) -> Object {
        track.insert("artist".into(), self.artist.clone().into());
        track.insert("title".into(), self.title.clone().into());
        if let Some(members) = self.members {
            track.insert("members".into(), members.into());
        }
        track
    }

    fn apart(&self, (title, artist): &(String, String)) -> Object {
        let id = self.id.clone().unwrap_or_else(|| format!("{title}-{artist}").chars().take(60).collect());
        let mut track = self.named(Map::new());
        track.insert("id".into(), id.into());
        track
    }

    async fn recording(&self, sources: &impl Sources, apart: &Object) -> Attempt<Object> {
        if self.id.is_some() {
            return Ok(apart.clone());
        }
        let found = sources.search(&format!("{} {}", self.artist, self.title), 6).await?;
        let videos = found.iter().map(|v| (v.title.as_str(), v.artist.as_str()));
        let at = search::fitting(videos, &self.title, &self.artist, false, false)?.unwrap_or_default();
        let Some(track) = found.get(at) else { return Err(Halt::unlearned("no recording was found", AGAIN_S)) };
        let Value::Object(track) = serde_json::to_value(track).map_err(|why| Halt::Broken(why.to_string()))? else {
            return Err(Halt::Broken("TypeError".into()));
        };
        Ok(self.named(track))
    }
}

#[derive(Debug)]
pub struct Request {
    songs: Vec<Song>,
    played: bool,
    catalog: bool,
    chart: bool,
    most: i128,
    until: Option<String>,
}

/// `None` requests help. Only command line errors exit 2; a bad wall time is an error from `deadline`.
pub fn parse(args: &[OsString]) -> Result<Option<Request>, String> {
    let mut given = Request { songs: Vec::new(), played: false, catalog: false, chart: false, most: 6, until: None };
    let mut words = args.iter().map(|arg| arg.to_string_lossy());
    let mut positional = false;
    let mut bad = None;
    while let Some(arg) = words.next() {
        let (key, inline) = arg.split_once('=').map_or((arg.as_ref(), None), |(k, v)| (k, Some(v)));
        if !positional && key.starts_with('-') && key != "-" {
            match key {
                "--" if inline.is_none() => positional = true,
                "-h" | "--help" if inline.is_none() => return Ok(None),
                "--catalog" if inline.is_none() => given.catalog = true,
                "--played" if inline.is_none() => given.played = true,
                "--chart" if inline.is_none() => given.chart = true,
                "--most" | "--until" => {
                    let value = match inline {
                        Some(s) => s.to_owned(),
                        None => words
                            .next()
                            .filter(|s| !s.starts_with("--"))
                            .ok_or_else(|| format!("argument {key}: expected one argument"))?
                            .into_owned(),
                    };
                    if key == "--most" {
                        given.most = num::int_of(&value)
                            .map_err(|_number| format!("argument --most: invalid int value: {}", text::repr_str(&value)))?;
                    } else {
                        given.until = (!value.is_empty()).then_some(value);
                    }
                }
                _ => return Err(format!("unrecognized arguments: {arg}")),
            }
        } else {
            let (artist, title) = arg.split_once(" - ").unwrap_or((&arg, ""));
            let title = text::strip(title);
            if title.is_empty() {
                bad.get_or_insert_with(|| format!("\"artist - title\", please: {arg}"));
            }
            given.songs.push(Song { artist: text::strip(artist).into(), title: title.into(), ..Song::default() });
        }
    }
    match bad {
        Some(why) => Err(why),
        None => Ok(Some(given)),
    }
}

/// The next occurrence on the local clock, not 24 hours of elapsed time on a clock-change day.
pub fn deadline(until: &str, now: f64) -> io::Result<f64> {
    let invalid = |why: String| io::Error::new(io::ErrorKind::InvalidInput, format!("ValueError: {why}"));
    let mut parts = until
        .split(':')
        .map(|s| num::int_of(s).map_err(|_bad| invalid(format!("invalid literal for int() with base 10: {}", text::repr_str(s)))));
    let hour = parts.next().transpose()?.ok_or_else(|| invalid("missing hour".into()))?;
    let minute = parts.next().transpose()?.ok_or_else(|| invalid("not enough values to unpack (expected 2, got 1)".into()))?;
    if parts.next().transpose()?.is_some() {
        return Err(invalid("too many values to unpack (expected 2)".into()));
    }
    let hour = i8::try_from(hour).ok().filter(|n| (0..24).contains(n)).ok_or_else(|| invalid("hour must be in 0..23".into()))?;
    let minute = i8::try_from(minute).ok().filter(|n| (0..60).contains(n)).ok_or_else(|| invalid("minute must be in 0..59".into()))?;
    let now = DateTime::from_timestamp(now).map_err(io::Error::other)?;
    let minutes = i64::from(hour).saturating_mul(60).saturating_add(i64::from(minute));
    let end = DateTime::midnight(now.date()).add_minutes(minutes).map_err(io::Error::other)?.with_fold(now.fold());
    let end = if (hour, minute) > (now.hour(), now.minute()) { end } else { end.add_days(1).map_err(io::Error::other)? };
    end.timestamp().map_err(io::Error::other)
}

fn cutoff(end: Option<f64>) -> f64 {
    end.map_or(f64::INFINITY, |morning| morning - REFUSED_S)
}

async fn wait(sources: &impl Sources, end: Option<f64>) -> bool {
    while !sources.quiet() {
        if end.is_none_or(|end| sources.now() + 10.0 >= end) {
            return false;
        }
        sources.sleep(Duration::from_secs(10)).await;
    }
    true
}

fn played(file: &Path) -> Vec<Song> {
    #[derive(Deserialize)]
    struct State {
        #[serde(default)]
        played: Vec<Row>,
    }
    #[derive(Deserialize)]
    struct Row {
        id: Option<String>,
        title: Option<String>,
        artist: Option<String>,
    }
    let Some(state) = fs::read(file).ok().and_then(|bytes| serde_json::from_slice::<State>(&bytes).ok()) else { return Vec::new() };
    state
        .played
        .into_iter()
        .rev()
        .filter_map(|row| {
            let id = row.id.filter(|id| !id.is_empty())?;
            Some(Song { title: row.title.unwrap_or_default(), artist: row.artist.unwrap_or_default(), id: Some(id), members: None })
        })
        .collect()
}

fn apple(body: &str) -> io::Result<Vec<Song>> {
    #[derive(Deserialize)]
    struct Page {
        feed: Feed,
    }
    #[derive(Deserialize)]
    struct Feed {
        results: Vec<Row>,
    }
    #[derive(Deserialize)]
    struct Row {
        name: String,
        #[serde(rename = "artistName")]
        artist: String,
        #[serde(default)]
        genres: Vec<Genre>,
    }
    #[derive(Deserialize)]
    struct Genre {
        name: String,
    }
    let page: Page = serde_json::from_str(body)?;
    let slow = Re::new(r"발라드|클래식|재즈|CCM|동요|ballad|classical|jazz", Flags::IGNORECASE).map_err(io::Error::other)?;
    let mut songs = Vec::new();
    'rows: for row in page.feed.results {
        for genre in row.genres {
            if slow.search(&genre.name).map_err(io::Error::other)?.is_some() {
                continue 'rows;
            }
        }
        songs.push(Song { title: row.name, artist: row.artist, ..Song::default() });
    }
    Ok(songs)
}

fn melon(body: &str) -> io::Result<Vec<Song>> {
    let rows = Re::new(r#"rank01">.*?<a [^>]*>(.*?)</a>.*?rank02">\s*<a [^>]*>(.*?)</a>"#, Flags::DOTALL).map_err(io::Error::other)?;
    let read = |s: Option<&str>| text::strip(&text::html_unescape(s.unwrap_or_default())).to_owned();
    Ok(rows
        .finditer(body)
        .map_err(io::Error::other)?
        .into_iter()
        .map(|row| Song { title: read(row.group(1)), artist: read(row.group(2)), ..Song::default() })
        .collect())
}

async fn chart(sources: &impl Sources) -> Vec<Song> {
    for (name, url) in [("apple", APPLE), ("melon", MELON)] {
        let answer = sources.page(url).await.and_then(|bytes| {
            let body = text::utf8_ignore(&bytes);
            if url == APPLE { apple(&body) } else { melon(&body) }
        });
        match answer {
            Ok(rows) if !rows.is_empty() => return rows,
            Ok(_) => {}
            Err(why) => sys::report(format_args!("{name} does not answer: {}", why.to_string().chars().take(120).collect::<String>())),
        }
    }
    Vec::new()
}

async fn gather(given: &mut Request, data: &Path, state: &Path, sources: &impl Sources) -> io::Result<()> {
    let played = if given.played { played(state) } else { Vec::new() };
    let mut catalog = Vec::new();
    if given.catalog {
        for row in sources.catalog(&data.join("catalog.json")).await? {
            let Value::String(title) = row.title else { return Err(io::Error::other("TypeError: song title is not text")) };
            catalog.push(Song { title, artist: row.artist.into(), members: Some(row.members), id: None });
        }
    }
    let chart = if given.chart { chart(sources).await } else { Vec::new() };
    let mut lists = [played, catalog, chart].map(Vec::into_iter);
    while lists.iter().any(|list| list.len() > 0) {
        given.songs.extend(lists.iter_mut().filter_map(Iterator::next));
    }
    Ok(())
}

/// The recording to use for an old skeleton without keypoints. A complete dance needs no new lesson.
enum At {
    Known,
    Old(String),
    New,
}

fn at(work: &impl Effects, track: &Object) -> Attempt<At> {
    let Some(file) = work.known(track)? else { return Ok(At::New) };
    let sidecar = file.file_name().and_then(|name| name.to_str()).and_then(skeleton::keypoints);
    if sidecar.is_some_and(|name| file.with_file_name(name).exists()) {
        return Ok(At::Known);
    }
    let Some(head) = work.head_of(&file).filter(|head| !head.is_empty()) else { return Ok(At::New) };
    let id =
        head.get("song").and_then(|song| song.get("id")).and_then(Value::as_str).ok_or_else(|| Halt::Broken("KeyError('id')".into()))?;
    Ok(At::Old(id.into()))
}

async fn measure(work: &impl Effects, song: &Song, track: &mut Object, audio: PathBuf, going: &dyn Fn() -> bool) -> Attempt<Measured> {
    track.insert("path".into(), audio.to_string_lossy().into_owned().into());
    track.insert("url".into(), "".into());
    let duration = track.get("duration_ms").and_then(Value::as_f64).unwrap_or_default();
    let words = work.lyrics_without_reader(&song.title, &song.artist, duration).await?.filter(|words| !words.lines.is_empty());
    let (lines, check) = words.as_ref().map_or((&[][..], None), |words| (words.lines.as_slice(), Some(&words.check)));
    let mut found = Map::new();
    work.hear(track, lines, check, &mut |part| {
        found.extend(part);
        if going() { Ok(()) } else { Err(Halt::unlearned(BUSY, 0.0)) }
    })
    .await?;
    let Some(beats) = found.remove("beats").filter(|b| b.get("beats").is_some_and(value::truthy)) else {
        return Err(Halt::unlearned("the song could not be heard", BROKEN_S));
    };
    if let Some(told) = work.taste(track, &beats).await? {
        let told = Value::Object(told);
        let taste = point_dance::Taste::deserialize(&told).map_err(|why| Halt::Broken(why.to_string()))?;
        if !point_dance::is_danced(&taste, "", false) {
            return Err(Halt::unlearned("it is no dance song", 365.0 * 86400.0));
        }
        track.insert("taste".into(), told);
    }
    let lines = match found.remove("lines") {
        Some(Value::Array(lines)) => lines,
        _ => Vec::new(),
    };
    Ok(Measured { audio, beats, lines })
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(why) = fs::remove_dir_all(&self.0)
            && why.kind() != io::ErrorKind::NotFound
        {
            sys::report(format_args!("cannot remove temporary audio: {why}"));
        }
    }
}

fn scratch(dances: &Path) -> PathBuf {
    dances.join(format!(".song-{}", std::process::id()))
}

async fn lesson(
    work: &impl Effects,
    sources: &impl Sources,
    dances: &Path,
    song: &Song,
    track: &mut Object,
    going: &dyn Fn() -> bool,
) -> Attempt<()> {
    let id = track.get("id").and_then(Value::as_str).ok_or_else(|| Halt::Broken("KeyError('id')".into()))?;
    let temporary = if sources.here(id) {
        None
    } else {
        let path = scratch(dances);
        fs::create_dir_all(dances).and_then(|()| fs::create_dir(&path)).map_err(|why| Halt::Broken(why.to_string()))?;
        let folder = Scratch(path);
        let broom = work.broom(&folder.0).await?;
        Some((folder, broom))
    };
    let prepared = sources.prepare(id, temporary.as_ref().map(|(folder, _)| folder.0.as_path()), false).await;
    let result = async {
        let audio = prepared?;
        let heard = measure(work, song, track, audio, going).await;
        work.stop_listeners().await?;
        work.learn(track, heard?, going, true).await
    }
    .await;
    if let Some((folder, broom)) = temporary {
        drop(folder);
        broom.close().await?;
    }
    result
}

enum Tried {
    Known,
    NoTitle,
    Learned,
}

async fn attempt(
    work: &impl Effects,
    sources: &impl Sources,
    dances: &Path,
    song: &Song,
    apart: &Object,
    going: &dyn Fn() -> bool,
) -> Attempt<Tried> {
    let mut track = song.recording(sources, apart).await?;
    match at(work, &track)? {
        At::Known => return Ok(Tried::Known),
        At::Old(id) => {
            track.insert("id".into(), id.into());
        }
        At::New => {}
    }
    let videos = work.scout(&track, false, Duration::from_secs(30)).await?;
    if !point_dance::danced(&videos.lock().unwrap_or_else(PoisonError::into_inner))? {
        return Ok(Tried::NoTitle);
    }
    lesson(work, sources, dances, song, &mut track, going).await?;
    Ok(Tried::Learned)
}

fn full(dances: &Path) -> io::Result<bool> {
    let mut size = 0_u64;
    if dances.is_dir() {
        for entry in fs::read_dir(dances)? {
            let path = entry?.path();
            if path.is_file() {
                size = size.saturating_add(path.metadata()?.len());
            }
        }
    }
    Ok(size > ROOM)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub asked: usize,
    pub known: usize,
    pub later: usize,
    pub learned: Vec<String>,
    pub failed: Vec<(String, String)>,
    pub stopped: String,
}

impl fmt::Display for Report {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "asked {}, known {}, not yet again {}, learned {}", self.asked, self.known, self.later, self.learned.len())?;
        if !self.learned.is_empty() {
            write!(out, " ({})", self.learned.join("; "))?;
        }
        write!(out, ", failed {}", self.failed.len())?;
        if !self.failed.is_empty() {
            write!(out, " (")?;
            for (i, (name, why)) in self.failed.iter().enumerate() {
                if i > 0 {
                    write!(out, "; ")?;
                }
                write!(out, "{name}: {why}")?;
            }
            write!(out, ")")?;
        }
        if !self.stopped.is_empty() {
            write!(out, ", stopped: {}", self.stopped)?;
        }
        Ok(())
    }
}

async fn run(given: Request, dances: &Path, sources: &impl Sources, work: &impl Effects, end: Option<f64>) -> io::Result<Report> {
    let mut told = Report { asked: given.songs.len(), ..Report::default() };
    let mut queue = VecDeque::from(given.songs);
    let mut seen = HashSet::new();
    let (mut tries, mut breaks) = (0_i128, 0_usize);
    let last = cutoff(end);
    while let Some(song) = queue.pop_front() {
        let key = point_dance::name(&song.title, &song.artist).map_err(io::Error::other)?;
        if !seen.insert(key.clone()) {
            continue;
        }
        let apart = song.apart(&key);
        if matches!(at(work, &apart).map_err(io::Error::other)?, At::Known) {
            told.known = told.known.saturating_add(1);
            continue;
        }
        if work.not_yet(&apart).map_err(io::Error::other)?.is_some_and(|why| !why.is_empty()) {
            told.later = told.later.saturating_add(1);
            continue;
        }
        if tries >= given.most {
            told.stopped = format!("{} songs are enough for one run", given.most);
            break;
        }
        if !wait(sources, end).await {
            told.stopped = BUSY.into();
            break;
        }
        if sources.refused() {
            told.stopped = REFUSED.into();
            break;
        }
        if sources.now() >= last {
            told.stopped = MORNING.into();
            break;
        }
        if full(dances)? {
            told.stopped = "no room for more dances".into();
            break;
        }
        tries = tries.saturating_add(1);
        let interrupted = Cell::new(false);
        let limit = (sources.now() + SONG_S).min(last);
        let going = || {
            if !sources.quiet() {
                interrupted.set(true);
            }
            !interrupted.get() && sources.now() < limit
        };
        let name = format!("{} - {}", song.artist, song.title);
        let result = attempt(work, sources, dances, &song, &apart, &going).await;
        let failure = match result {
            Ok(Tried::Known) => {
                told.known = told.known.saturating_add(1);
                tries = tries.saturating_sub(1);
                continue;
            }
            Ok(Tried::Learned) => None,
            Ok(Tried::NoTitle) => {
                tries = tries.saturating_sub(1);
                Some(Halt::unlearned("no title of a video names a dance of it", AGAIN_S))
            }
            Err(why) => Some(why),
        };
        if let Some(why) = failure {
            if interrupted.get() || !sources.quiet() {
                seen.remove(&key);
                queue.push_back(song);
                tries = tries.saturating_sub(1);
                continue;
            }
            let (why, again) = if sources.now() >= limit {
                if sources.now() >= last {
                    told.stopped = MORNING.into();
                    break;
                }
                ("it took too long".into(), BROKEN_S)
            } else {
                match why {
                    Halt::Unlearned { why, again_s } => (why, again_s),
                    Halt::Broken(repr) => (format!("it broke: {repr}").chars().take(200).collect(), BROKEN_S),
                }
            };
            if sources.refused() {
                told.stopped = REFUSED.into();
                break;
            }
            if again != 0.0 {
                work.failed(&apart, &why, again).map_err(io::Error::other)?;
            }
            told.failed.push((name, why));
            breaks = if again <= BROKEN_S { breaks.saturating_add(1) } else { 0 };
            if breaks >= BREAKS {
                told.stopped = format!("{BREAKS} songs in a row broke");
                break;
            }
        } else {
            told.learned.push(name);
            breaks = 0;
        }
        if end.is_some() {
            sources.sleep(Duration::from_secs(20)).await;
        }
    }
    Ok(told)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Premium {
    recording: String,
    state: String,
    did: Vec<String>,
    failed: Vec<String>,
    missing: Vec<String>,
    refused: Object,
    stopped: String,
}

impl Premium {
    fn write(self, out: &mut impl Write) -> io::Result<()> {
        let lists = [("did", self.did), ("failed", self.failed), ("missing", self.missing)];
        if self.recording.is_empty()
            && self.state.is_empty()
            && self.refused.is_empty()
            && self.stopped.is_empty()
            && lists.iter().all(|(_, rows)| rows.is_empty())
        {
            return Ok(());
        }
        let recording = if self.recording.is_empty() { "none" } else { &self.recording };
        let state = if self.state.is_empty() { "nothing done" } else { &self.state };
        write!(out, "premium {recording}: {state}")?;
        for (name, rows) in lists {
            if !rows.is_empty() {
                let sample = rows.get(..5).unwrap_or(&rows);
                write!(out, ", {name} {} ({})", rows.len(), sample.join("; "))?;
            }
        }
        for (name, why) in self.refused {
            write!(out, ", refused {name}: {}", value::str(&why))?;
        }
        if !self.stopped.is_empty() {
            write!(out, ", stopped: {}", self.stopped)?;
        }
        writeln!(out)?;
        out.flush()
    }
}

/// `data` is `CUE_DATA`; `state` is `VELODY_STATE`. Report solo outcomes even when premium work fails.
pub async fn schedule(
    mut given: Request,
    data: &Path,
    state: &Path,
    sources: &impl Sources,
    work: &impl Effects,
    out: &mut impl Write,
) -> io::Result<Report> {
    let end = given.until.as_deref().map(|until| deadline(until, sources.now())).transpose()?;
    let quiet = || sources.quiet();
    let report = if wait(sources, end).await {
        gather(&mut given, data, state, sources).await?;
        if end.is_some()
            && sources.now() < cutoff(end)
            && let Err(why) = work.discover(&quiet, cutoff(end)).await
        {
            sys::report(format_args!("premium broke: {why:?}"));
        }
        run(given, &data.join("dances"), sources, work, end).await?
    } else {
        Report { asked: given.songs.len(), stopped: BUSY.into(), ..Report::default() }
    };
    writeln!(out, "{report}")?;
    out.flush()?;
    if let Some(end) = end {
        match work.night(&quiet, end).await {
            Ok(more) if value::truthy(&more) => serde_json::from_value::<Premium>(more)?.write(out)?,
            Ok(_) => {}
            Err(why) => sys::report(format_args!("premium broke: {why:?}")),
        }
    }
    Ok(report)
}

struct Live<'a> {
    quiet: Arc<AtomicBool>,
    songs: &'a Arc<Songs>,
    temporary: Arc<Songs>,
}

impl Sources for Live<'_> {
    fn now(&self) -> f64 {
        sys::wall_secs()
    }
    fn quiet(&self) -> bool {
        self.quiet.load(Ordering::Relaxed)
    }
    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
    async fn catalog(&self, file: &Path) -> io::Result<Vec<Wanted>> {
        velody_store::dances::wanted(file, sys::wall_secs, catalog::page, async || tokio::time::sleep(catalog::PACE).await)
            .await
            .map_err(io::Error::other)
    }
    async fn page(&self, url: &str) -> io::Result<Vec<u8>> {
        let mut headers = Headers::default();
        headers.set("User-Agent", BROWSER);
        net::http_bytes(HttpReq { url: url.into(), headers, timeout_s: 15.0, error_body: false, ..HttpReq::default() })
            .await
            .map_err(io::Error::other)
    }
    fn refused(&self) -> bool {
        self.songs.refused() || self.temporary.refused()
    }
    async fn search(&self, query: &str, limit: usize) -> Attempt<Vec<Track>> {
        Ok(self.songs.search(query, limit).await?)
    }
    fn here(&self, id: &str) -> bool {
        self.songs.here(id)
    }
    async fn prepare(&self, id: &str, cache_dir: Option<&Path>, sign_in: bool) -> Attempt<PathBuf> {
        let songs = if cache_dir.is_some() { &self.temporary } else { self.songs };
        Ok(songs.prepare(id, sign_in).await?)
    }
}

async fn busy(gateway: &str) -> bool {
    let request = HttpReq { url: gateway.into(), timeout_s: 3.0, error_body: false, ..HttpReq::default() };
    let Ok(bytes) = net::http_bytes(request).await else { return false };
    serde_json::from_slice::<Object>(&bytes).ok().and_then(|mut status| status.remove("busy")).is_some_and(|v| value::truthy(&v))
}

async fn live(given: Request, songs: &Arc<Songs>, mut config: Config, work: &impl Effects) -> io::Result<()> {
    let share = config.home.join(".local/share/velody");
    let data = std::env::var_os("CUE_DATA").map_or_else(|| share.join("stage"), PathBuf::from);
    let state = std::env::var_os("VELODY_STATE").map_or_else(|| share.join("state.json"), PathBuf::from);
    let gateway = match sys::env_var("VELODY_GATEWAY_HEALTH") {
        Ok(url) => url,
        Err(std::env::VarError::NotPresent) => "http://127.0.0.1:8121/health".into(),
        Err(why) => return Err(io::Error::other(why)),
    };
    fs::create_dir_all(&data)?;
    config.cache = scratch(&data.join("dances"));
    let quiet = Arc::new(AtomicBool::new(!busy(&gateway).await));
    let sources = Live { songs, temporary: Arc::new(Songs::new(config)), quiet: Arc::clone(&quiet) };
    let watch = sys::task(async move {
        while Arc::strong_count(&quiet) > 1 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            quiet.store(!busy(&gateway).await, Ordering::Relaxed);
        }
    });
    let result = schedule(given, &data, &state, &sources, work, &mut io::stdout()).await;
    watch.abort();
    if let Err(why) = watch.await
        && !why.is_cancelled()
    {
        sys::report(format_args!("gateway watch: {why}"));
    }
    sources.temporary.settle().await;
    songs.settle().await;
    result.map(|_report| ())
}

/// The installed timer and manual command run on the same local task set as the learner.
pub async fn installed(args: &[OsString]) -> ExitCode {
    match effects::Lessons::new() {
        Ok((lessons, config)) => lessons.run(args, config).await,
        Err(why) => {
            sys::report(format_args!("velody-work dances: {why}"));
            ExitCode::FAILURE
        }
    }
}

/// Pass the same `Songs` used by the dancer and its configuration. A separate, anonymous cache holds only this lesson's audio.
pub async fn main(args: &[OsString], songs: &Arc<Songs>, config: Config, work: &impl Effects) -> ExitCode {
    let result = match parse(args) {
        Err(why) => {
            sys::report(format_args!("{USAGE}\nvelody-work dances: error: {why}"));
            return ExitCode::from(2);
        }
        Ok(None) => writeln!(
            io::stdout().lock(),
            "{USAGE}\n\nLearn point choreographies ahead of time.\n\n\
            songs           \"artist - title\"\n\
            --catalog       the songs of the K-pop groups\n\
            --chart         songs by rank\n\
            --played        what he has played, newest first\n\
            --most MOST     songs that are tried in one run\n\
            --until HH:MM   until then he is waited for while he needs the machine"
        ),
        Ok(Some(given)) => live(given, songs, config, work).await,
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            sys::report(format_args!("velody-work dances: {why}"));
            ExitCode::FAILURE
        }
    }
}
