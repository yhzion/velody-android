//! Song identification, timed words, albums and dance views, without storage or file I/O.

use crate::music::names::{self as music, SAME_LENGTH_S, bare, called, clean_title, findall, without_edition};
use crate::py::{
    num,
    raised::Raised,
    re::{Flags, Re, ReError},
    text, url, value,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use sha1::{Digest, Sha1};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// One upload is told to be so much longer or shorter at the most.
const SAME_S: f64 = 2.0;
/// A cover's longer side, in pixels.
pub const COVER: u32 = 400;
/// Without a picture for so long, a span of a dance ends.
const GAP_MS: i64 = 200;
/// Before the shop is asked again, in seconds.
const RETRY_S: [u64; 2] = [1, 3];
/// The shops that are asked for an album.
pub const SHOPS: [&str; 3] = ["us", "kr", "jp"];

struct Patterns {
    other: Re,
    the_one: Re,
    bracket: Re,
    parted: Re,
    version_split: Re,
}

static PATTERNS: LazyLock<Result<Patterns, ReError>> = LazyLock::new(|| {
    Ok(Patterns {
        other: Re::new(
            r"remix|리믹스|\blive\b|라이브|first take|acoustic|어쿠스틱|\binst\b|instrumental|karaoke|노래방|\bmr\b|\bcover(?:ed)?\b|커버|\bsped\b|\bslowed\b|nightcore|\b8d\b|mash ?up|매시업|medley|메들리|\bdemo\b|remaster|리마스터|\bver\b|version|버전|\bedit\b",
            Flags::IGNORECASE,
        )?,
        the_one: Re::new(r"\b(?:album|original|official|full)\s+(?:version\b|ver\b\.?)", Flags::IGNORECASE)?,
        bracket: Re::new(r"[(\[]([^)\]]*)[)\]]", Flags::EMPTY)?,
        parted: Re::new(r#"(.+?)\s+(?:[-–—|]\s+(.+)|['‘"“](.+)['’"”])"#, Flags::EMPTY)?,
        version_split: Re::new(r"\s+[-–—|:]\s+|[|ㅣ]", Flags::EMPTY)?,
    })
});

fn patterns() -> Result<&'static Patterns, ReError> {
    PATTERNS.as_ref().map_err(Clone::clone)
}

pub fn version(title: &str) -> Result<BTreeSet<String>, ReError> {
    let p = patterns()?;
    let title = p.the_one.sub(" ", title)?;
    let mut parts = findall(&p.bracket, &title, 1)?;
    let debracketed = p.bracket.sub(" ", &title)?;
    parts.extend(p.version_split.split(&debracketed)?.into_iter().flatten());
    let mut out = BTreeSet::new();
    for part in parts {
        if p.other.search(&part)?.is_some() {
            out.insert(bare(&music::without_noise(&part)?)?);
        }
    }
    Ok(out)
}

pub type Name = (String, String, BTreeSet<String>);

pub fn names(title: &str, artist: &str) -> Result<BTreeSet<Name>, ReError> {
    let p = patterns()?;
    let clean = clean_title(&p.bracket.sub_with(title, |m, _| {
        if p.other.search(m.group(1).unwrap_or_default())?.is_some() {
            Ok(" ".to_owned())
        } else {
            Ok(m.group(0).unwrap_or_default().to_owned())
        }
    })?)?;
    let parted = p.parted.fullmatch(&clean)?;
    let alternate = parted.as_ref().and_then(|m| Some((m.group(2).or_else(|| m.group(3))?, m.group(1)?)));
    let mut out = BTreeSet::new();
    for (song, by) in std::iter::once((clean.as_str(), artist)).chain(alternate) {
        let outer = bare(&p.bracket.sub(" ", song)?)?;
        let first = if outer.is_empty() { bare(song)? } else { outer };
        if first.is_empty() {
            continue;
        }
        let mut brackets = BTreeSet::new();
        for part in findall(&p.bracket, song, 1)? {
            let b = bare(&part)?;
            if !b.is_empty() {
                brackets.insert(b);
            }
        }
        for name in called(by)? {
            out.insert((first.clone(), name, brackets.clone()));
        }
    }
    Ok(out)
}

pub fn alike(title: &str, artist: &str, other: &str, by: &str) -> Result<bool, ReError> {
    if version(title)? != version(other)? {
        return Ok(false);
    }
    let a = names(title, artist)?;
    let b = names(other, by)?;
    Ok(a.iter().any(|x| b.iter().any(|y| x.0 == y.0 && x.1 == y.1 && (x.2.is_empty() || y.2.is_empty() || !x.2.is_disjoint(&y.2)))))
}

pub fn song(title: &str, artist: &str) -> Result<String, ReError> {
    let mut parts = vec![bare(&clean_title(title)?)?, bare(artist)?];
    parts.extend(version(title)?);
    Ok(Sha1::digest(parts.join("|")).iter().map(|b| format!("{b:02x}")).collect())
}

pub fn number(value: Option<f64>) -> bool {
    value.is_some_and(f64::is_finite)
}

#[derive(Debug, Default)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub upload: String,
    pub channel: String,
    pub duration_ms: Option<f64>,
    pub sung: bool,
}

impl Track {
    /// A track as it comes, a dict: `None` where Python raises `AttributeError`, for the track or its video is none.
    pub fn of(track: &Value) -> Option<Self> {
        let map = track.as_object()?;
        let none = Map::new();
        let video = match map.get("video") {
            Some(video) if value::truthy(video) => video.as_object()?,
            _ => &none,
        };
        Some(Self {
            id: value::said(map, "id"),
            title: value::said(map, "title"),
            artist: value::said(map, "artist"),
            upload: value::said(video, "title"),
            channel: value::said(video, "channel"),
            duration_ms: map.get("duration_ms").and_then(Value::as_f64),
            sung: map.contains_key("_sung"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Said {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub upload: String,
    pub channel: String,
    pub seconds: Option<f64>,
}

pub fn said(track: &Track) -> Said {
    let cleaned = |value: &str| text::strip(value).chars().take(300).collect();
    Said {
        id: cleaned(&track.id),
        title: cleaned(&track.title),
        artist: cleaned(&track.artist),
        upload: cleaned(&track.upload),
        channel: cleaned(&track.channel),
        seconds: track.duration_ms.filter(|v| number(Some(*v)) && *v > 0.0).map(|v| v / 1000.0),
    }
}

pub fn recognised(said: &Said, sung: bool) -> Result<bool, ReError> {
    Ok(said.id.len() == 11
        && !said.id.starts_with("velody-")
        && said.id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        && !names(&said.title, &said.artist)?.is_empty()
        && !sung)
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordingRow {
    pub id: String,
    pub song: String,
    pub title: String,
    pub artist: String,
    pub upload: String,
    pub seconds: Option<f64>,
}

pub fn found(said: &Said, sung: bool, row: Option<&RecordingRow>) -> Result<bool, ReError> {
    let Some(row) = row else { return Ok(false) };
    if row.id != said.id || !recognised(said, sung)? {
        return Ok(false);
    }
    if let (Some(a), Some(b)) = (row.seconds, said.seconds)
        && a != 0.0
        && b != 0.0
        && (a - b).abs() > SAME_S
    {
        return Ok(false);
    }
    let upload = bare(&row.upload)?;
    if !upload.is_empty() && upload == bare(&said.upload)? {
        return Ok(true);
    }
    for (title, artist) in [(&said.title, &said.artist), (&said.upload, &said.channel)] {
        if !title.is_empty() && !artist.is_empty() && alike(&row.title, &row.artist, title, artist)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Recording {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub duration_ms: i64,
}

impl Recording {
    /// The track of a kept recording, as `said` reads it again.
    pub fn track(&self) -> Track {
        Track {
            id: self.id.clone(),
            title: self.title.clone(),
            artist: self.artist.clone(),
            duration_ms: Some(self.duration_ms as f64),
            ..Track::default()
        }
    }
}

/// The track that is kept in a row; `Err` for a length that no whole number holds.
pub fn recording(track_id: &str, row: Option<&RecordingRow>) -> Result<Option<Recording>, num::NumError> {
    let Some(row) = row.filter(|row| row.id == track_id) else { return Ok(None) };
    let ms = num::round(row.seconds.unwrap_or(0.0) * 1000.0)?;
    Ok(Some(Recording {
        id: row.id.clone(),
        title: row.title.clone(),
        artist: row.artist.clone(),
        duration_ms: i64::try_from(ms).map_err(|_too_long| num::NumError::Overflow)?,
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum LineIndex {
    Integer(i128),
    Flag(bool),
}

impl LineIndex {
    fn integer(self) -> i128 {
        match self {
            Self::Integer(n) => n,
            Self::Flag(b) => i128::from(b),
        }
    }
}

/// A line as it is kept: every number as it was given, a whole one stays whole.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WholeLine {
    pub n: LineIndex,
    pub t: Number,
    pub end: Number,
    pub text: String,
    pub chars: Vec<Number>,
}

/// A number that Python takes for one: finite, and no truth value.
fn real(value: Option<&Value>) -> Option<(Number, f64)> {
    let Value::Number(n) = value? else { return None };
    n.as_f64().filter(|v| v.is_finite()).map(|v| (n.clone(), v))
}

/// The lines with nothing but what belongs to them, or none when one of them is not as the ear gives them.
pub fn whole(timed: &Value, seconds: Option<f64>) -> Vec<WholeLine> {
    let Some(rows) = timed.as_array().filter(|rows| rows.len() <= 1000) else { return Vec::new() };
    let mut out = Vec::with_capacity(rows.len());
    let mut before = None;
    for row in rows {
        let Some((line, at)) = line(row, seconds, before) else { return Vec::new() };
        before = Some(at);
        out.push(line);
    }
    out
}

/// One line, and its number and start for the one that follows.
fn line(row: &Value, seconds: Option<f64>, before: Option<(i128, f64)>) -> Option<(WholeLine, (i128, f64))> {
    let n = match row.get("n")? {
        Value::Bool(is) => LineIndex::Flag(*is),
        other => LineIndex::Integer(value::int(other)?),
    };
    let said = row.get("text")?.as_str()?;
    let (t, at) = real(row.get("t"))?;
    let (end, till) = real(row.get("end"))?;
    let chars = row.get("chars")?.as_array().filter(|chars| !chars.is_empty())?;
    let chars: Vec<_> = chars.iter().map(|c| real(Some(c))).collect::<Option<_>>()?;
    if text::strip(said).is_empty()
        || said.chars().count() > 500
        || said.contains("://")
        || at < 0.0
        || at > till
        || chars.iter().any(|&(_, c)| c < 0.0)
        || chars.iter().zip(chars.iter().skip(1)).any(|(&(_, a), &(_, b))| b < a - 0.05)
        || seconds.is_some_and(|s| s != 0.0 && at > s + SAME_S)
        || before.is_some_and(|(number, start)| n.integer() <= number || at < start)
    {
        return None;
    }
    let number = n.integer();
    Some((WholeLine { n, t, end, text: said.to_owned(), chars: chars.into_iter().map(|(c, _)| c).collect() }, (number, at)))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Offer {
    pub lines: Vec<WholeLine>,
    pub source: String,
    pub verified: bool,
}

/// A song as Apple's shop lists it, in the words of the library.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct About {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub released: String,
    pub seconds: f64,
    pub link: String,
}

/// `row.get(key) or ""` of an entry of the shop, which has to be a text.
fn told<'a>(row: &'a Map<String, Value>, key: &str) -> Result<&'a str, Raised> {
    match row.get(key).filter(|v| value::truthy(v)) {
        None => Ok(""),
        Some(value) => value.as_str().ok_or(Raised::Python("TypeError")),
    }
}

/// `urllib.parse.parse_qs(query).get(name, [""])[0]`: the first value of the name that is not empty.
fn first_of(query: &str, name: &str) -> String {
    let pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    let mut found = pairs.filter(|(key, value)| !value.is_empty() && url::unquote_plus(key) == name);
    found.next().map(|(_, value)| url::unquote_plus(value)).unwrap_or_default()
}

/// An entry of the shop's answer. The link stays only when it leads to the shop.
pub fn entry(row: &Value) -> Result<About, Raised> {
    let row = row.as_object().ok_or(Raised::Python("AttributeError"))?;
    // `urlsplit` takes anything for bytes, and fails with its own words.
    let link = url::urlsplit(told(row, "trackViewUrl").map_err(|_no_text| Raised::Python("AttributeError"))?)?;
    let netloc = link.netloc.unwrap_or_default();
    let safe = link.scheme.as_deref() == Some("https") && matches!(netloc.as_str(), "music.apple.com" | "itunes.apple.com");
    let song = first_of(link.query.as_deref().unwrap_or_default(), "i");
    let milliseconds = match row.get("trackTimeMillis").filter(|v| value::truthy(v)) {
        None => 0.0,
        Some(v) => value::number(v).ok_or(Raised::Python("TypeError"))?,
    };
    Ok(About {
        title: told(row, "trackName")?.to_owned(),
        artist: told(row, "artistName")?.to_owned(),
        album: text::strip(&without_edition(told(row, "collectionName")?)?).to_owned(),
        released: told(row, "releaseDate")?.chars().take(10).collect(),
        seconds: milliseconds / 1000.0,
        link: match safe {
            false => String::new(),
            true if text::isdecimal(&song) => format!("https://{netloc}{}?i={song}", link.path),
            true => format!("https://{netloc}{}", link.path),
        },
    })
}

/// An album that only gathers old songs.
pub fn gathered(album: &str) -> Result<bool, ReError> {
    static RE: LazyLock<Result<Re, ReError>> = LazyLock::new(|| {
        Re::new(r"best|hits?\b|collection|greatest|remix|first take|scream|live|베스트|골든|히트|모음|ベスト", Flags::IGNORECASE)
    });
    Ok(RE.as_ref().map_err(Clone::clone)?.search(album)?.is_some())
}

/// What the shop is asked for a recording: the address of its search in one country.
pub fn search_url(said: &Said, country: &str) -> Result<String, ReError> {
    let clean = clean_title(&said.title)?;
    let parted = patterns()?.parted.fullmatch(&clean)?;
    let term = match parted.as_ref().and_then(|m| Some((m.group(1)?, m.group(2).or_else(|| m.group(3))?))) {
        Some((by, song)) => format!("{by} {song}"),
        None => format!("{} {clean}", said.artist),
    };
    Ok(format!("{}search?term={}&entity=song&limit=50&country={country}", music::SHOP, text::quote_plus(&term)))
}

/// The entries of an answer that are this recording, the likeliest first, each with what it says its cover's address is.
pub fn fits(answer: &Value, said: &Said) -> Result<Vec<(About, String)>, Raised> {
    let results = answer.as_object().ok_or(Raised::Python("TypeError"))?.get("results").ok_or(Raised::Python("KeyError"))?;
    let mut fits = Vec::new();
    for row in results.as_array().ok_or(Raised::Python("TypeError"))? {
        let about = entry(row)?;
        if is_of(&about, said)? {
            let collection = row.get("collectionName").map_or_else(|| "None".to_owned(), value::str);
            let art = row.get("artworkUrl100").filter(|v| value::truthy(v)).map(value::str).unwrap_or_default();
            fits.push((gathered(&about.album)?, collection.ends_with("- Single"), about, art));
        }
    }
    let seconds = said.seconds.ok_or(Raised::Python("TypeError"))?;
    let off = |about: &About| (about.seconds - seconds).abs();
    fits.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then_with(|| off(&a.2).total_cmp(&off(&b.2))));
    Ok(fits.into_iter().map(|(_, _, about, art)| (about, art)).collect())
}

/// The address of the large cover, when what an entry says is one of the shop's pictures.
pub fn cover_url(art: &str) -> Result<Option<String>, Raised> {
    let at = url::urlsplit(art)?;
    let netloc = at.netloc.unwrap_or_default();
    let host = netloc.rsplit_once('@').map_or(netloc.as_str(), |(_, host)| host);
    let host = host.split_once(':').map_or(host, |(host, _)| host).to_ascii_lowercase();
    let ours = at.scheme.as_deref() == Some("https") && host.ends_with(".mzstatic.com");
    Ok(ours.then(|| art.replace("100x100", "600x600")))
}

/// How long to wait before the shop is asked again, the `tried`th time; `None`: it has refused for good or often enough.
pub fn pause(tried: usize, code: Option<u16>) -> Option<u64> {
    let pause = RETRY_S.get(tried).copied();
    // The shop says 403 when it is asked too often.
    pause.filter(|_| !code.is_some_and(|code| code != 0 && code < 500 && code != 403 && code != 429))
}

pub fn is_of(about: &About, said: &Said) -> Result<bool, ReError> {
    Ok(!about.album.is_empty()
        && about.seconds > 0.0
        && alike(&said.title, &said.artist, &about.title, &about.artist)?
        && said.seconds.is_none_or(|s| (s - about.seconds).abs() <= SAME_LENGTH_S))
}

pub fn is_cover(width: u32, height: u32) -> bool {
    let short = width.min(height);
    let long = width.max(height);
    short >= 100 && long <= COVER && f64::from(long) <= 1.1 * f64::from(short)
}

#[derive(Debug, Clone, Deserialize)]
pub struct DanceRow {
    pub file: PathBuf,
    pub stamp: String,
    pub points: bool,
    pub start_ms: f64,
    pub end_ms: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SpanRow {
    pub first: i64,
    pub pictures: i64,
    pub start_ms: f64,
    pub end_ms: f64,
    pub video: String,
    pub begins: f64,
    pub mirrored: bool,
    pub who: i64,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Dance {
    pub file: PathBuf,
    pub points: Option<PathBuf>,
    pub start: f64,
    pub end: f64,
    pub spans: Vec<Span>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Span {
    pub first: i64,
    pub pictures: i64,
    pub start: f64,
    pub end: f64,
    pub video: String,
    pub from: f64,
    pub mirrored: bool,
    pub who: i64,
}

pub fn keypoints(file: &Path) -> PathBuf {
    let mut name = file.file_stem().unwrap_or_default().to_os_string();
    name.push(".keypoints.npz");
    file.with_file_name(name)
}

pub fn dance(row: &DanceRow, stamp: &str, spans: &[SpanRow]) -> Option<Dance> {
    if row.stamp != stamp {
        return None;
    }
    let mut spans: Vec<_> = spans
        .iter()
        .map(|s| {
            let start = s.start_ms / 1000.0;
            Span {
                first: s.first,
                pictures: s.pictures,
                start,
                end: s.end_ms / 1000.0,
                video: format!("https://www.youtube.com/watch?v={}", s.video),
                from: start + s.begins,
                mirrored: s.mirrored,
                who: s.who,
            }
        })
        .collect();
    spans.sort_by_key(|s| s.first);
    Some(Dance {
        file: row.file.clone(),
        points: row.points.then(|| keypoints(&row.file)),
        start: row.start_ms / 1000.0,
        end: row.end_ms / 1000.0,
        spans,
    })
}

/// Where `skeleton.py` keeps one dance: 17 joints, so 68 numbers a picture.
const ROW: usize = 68;

/// The first line of a dance file; `None` for what is no such file, or one of another version.
pub fn dance_head(line: &str) -> Option<Map<String, Value>> {
    let head: Value = serde_json::from_str(line).ok()?;
    let Value::Object(head) = head else { return None };
    (head.get("version").and_then(value::number) == Some(1.0)).then_some(head)
}

/// The recording that a dance says it is of, and its file's name as that song's id has it.
pub fn dance_track(head: &Map<String, Value>) -> Option<(Track, String)> {
    let song = head.get("song")?.as_object()?;
    let text = |key| value::said(song, key);
    let seconds = real(song.get("seconds")).map(|(_, seconds)| seconds);
    let track = Track {
        id: text("id"),
        title: text("title"),
        artist: text("artist"),
        duration_ms: seconds.map(|seconds| seconds * 1000.0),
        ..Track::default()
    };
    Some((track, format!("{}.jsonl", song.get("id").map_or_else(|| "None".to_owned(), value::str))))
}

/// The rows of a dance: when it starts and ends, in seconds, and the videos it was read from.
#[derive(Debug, PartialEq)]
pub struct DanceBody {
    pub first: f64,
    pub last: f64,
    pub videos: Vec<Value>,
}

/// The whole of a dance file after its first line was taken for one; `None` for one that breaks off or is something else.
pub fn dance_body(head: Map<String, Value>, file: &str) -> Option<DanceBody> {
    let lines = text::splitlines(file);
    let mut lines = lines.iter();
    lines.next()?;
    let Value::Object(sound) = serde_json::from_str(lines.next()?).ok()? else { return None };
    let mut head = head;
    head.extend(sound);
    let (mut first, mut last) = (None, 0.0);
    for line in lines {
        let Value::Array(row) = serde_json::from_str(line).ok()? else { return None };
        let mut times = 0.0;
        if row.len() != ROW {
            return None;
        }
        // As `numpy.array(rows, float)` takes them; what is no finite number is refused.
        for (column, cell) in row.iter().enumerate() {
            let number = match cell {
                Value::Number(n) => n.as_f64(),
                Value::Bool(is) => Some(f64::from(*is)),
                Value::String(text) => num::float_of(text).ok(),
                Value::Null | Value::Array(_) | Value::Object(_) => None,
            }
            .filter(|number| number.is_finite())?;
            if column == 0 {
                times = number / 1000.0;
            }
        }
        if first.is_some() && times <= last {
            return None;
        }
        first.get_or_insert(times);
        last = times;
    }
    let videos = match head.remove("videos") {
        Some(Value::Array(videos)) => videos,
        _ => Vec::new(),
    };
    Some(DanceBody { first: first?, last, videos })
}

/// The arrays beside a dance that say which picture is of whom: milliseconds, video and dancer of every row, and how many videos have a size.
pub struct Points<'a> {
    pub t: &'a [i64],
    pub video: &'a [i64],
    pub who: &'a [i64],
    pub sizes: usize,
}

/// A span as it is entered; `video` is what stands under the source's `id`.
#[derive(Debug, PartialEq)]
pub struct Spanned {
    pub first: usize,
    pub pictures: usize,
    pub start_ms: i64,
    pub end_ms: i64,
    pub video: Value,
    pub begins: f64,
    pub mirrored: bool,
    pub who: i64,
}

/// Why the points tell no spans.
#[derive(Debug)]
pub enum Unspanned {
    /// The points are not as `skeleton.py` writes them; the words are for the log.
    Broken(&'static str),
    /// A source without an `id`: Python's `KeyError`, which nobody catches.
    NoId,
    Pattern(ReError),
}

/// One span for every stretch of the points in which video and dancer stay the same. The arrays are of one length, and not empty.
pub fn spans(points: &Points<'_>, videos: &[Value]) -> Result<Vec<Spanned>, Unspanned> {
    let &Points { t, video, who, sizes } = points;
    let late = |a: &[i64], b: &[i64]| a.iter().zip(b).any(|(&a, &b)| b.wrapping_sub(a) <= 0);
    let known = videos.len().min(sizes);
    if late(t, t.get(1..).unwrap_or_default()) || video.iter().any(|&v| usize::try_from(v).map_or(true, |v| v >= known)) {
        return Err(Unspanned::Broken("points out of order, or of no known video"));
    }
    let mut out = Vec::new();
    let mut a = 0;
    let parted = |z: usize| {
        let before = z.checked_sub(1)?;
        Some(video.get(z)? != video.get(before)? || who.get(z)? != who.get(before)? || t.get(z)?.wrapping_sub(*t.get(before)?) > GAP_MS)
    };
    for z in (1..t.len()).filter(|&z| parted(z) == Some(true)).chain(std::iter::once(t.len())) {
        let row = |of: &[i64], at: usize| of.get(at).copied().ok_or(Unspanned::Broken("not the points of a dance"));
        let at = usize::try_from(row(video, a)?).ok().and_then(|v| videos.get(v));
        let unnamed = Unspanned::Broken("a video without a name or a beginning");
        let Some(source) = at.and_then(Value::as_object) else { return Err(unnamed) };
        let id = source.get("id");
        let written = id.map_or_else(|| "None".to_owned(), value::str);
        let named = named().map_err(Unspanned::Pattern)?.fullmatch(&written).map_err(Unspanned::Pattern)?.is_some();
        let Some((_, begins)) = real(source.get("offset")).filter(|_| named) else { return Err(unnamed) };
        out.push(Spanned {
            first: a,
            pictures: z.saturating_sub(a),
            start_ms: row(t, a)?,
            end_ms: row(t, z.saturating_sub(1))?,
            video: id.ok_or(Unspanned::NoId)?.clone(),
            begins,
            mirrored: source.get("mirrored").is_some_and(value::truthy),
            who: row(who, a)?,
        });
        a = z;
    }
    Ok(out)
}

fn named() -> Result<&'static Re, ReError> {
    static RE: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"[\w-]{1,64}", Flags::EMPTY));
    RE.as_ref().map_err(Clone::clone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dance_must_match_both_file_stamps_and_keeps_indexed_span_timing() {
        let row = DanceRow {
            file: PathBuf::from("/dance/sample.jsonl"),
            stamp: "10:1 20:2".to_owned(),
            points: true,
            start_ms: 500.0,
            end_ms: 2000.0,
        };
        let span = SpanRow {
            first: 3,
            pictures: 10,
            start_ms: 750.0,
            end_ms: 1500.0,
            video: "clip".to_owned(),
            begins: 2.0,
            mirrored: true,
            who: 1,
        };
        assert_eq!(dance(&row, "10:1 -", std::slice::from_ref(&span)), None);
        assert_eq!(
            dance(&row, &row.stamp, &[span]),
            Some(Dance {
                file: row.file.clone(),
                points: Some(PathBuf::from("/dance/sample.keypoints.npz")),
                start: 0.5,
                end: 2.0,
                spans: vec![Span {
                    first: 3,
                    pictures: 10,
                    start: 0.75,
                    end: 1.5,
                    video: "https://www.youtube.com/watch?v=clip".to_owned(),
                    from: 2.75,
                    mirrored: true,
                    who: 1
                }],
            })
        );
    }
}
