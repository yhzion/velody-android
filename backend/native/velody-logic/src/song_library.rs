//! Song identification, timed words, albums and dance views, without storage or file I/O.

#[path = "song_library/music.rs"]
pub mod music;

use crate::py::{
    re::{Flags, Re, ReError},
    text,
};
use music::{SAME_LENGTH_S, bare, called, clean_title, findall};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const SAME_S: f64 = 2.0;
const SUPPLIED: &str = "supplied";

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
    pub duration_ms: f64,
}

pub fn recording(track_id: &str, row: Option<&RecordingRow>) -> Option<Recording> {
    let row = row.filter(|row| row.id == track_id)?;
    Some(Recording {
        id: row.id.clone(),
        title: row.title.clone(),
        artist: row.artist.clone(),
        duration_ms: (row.seconds.unwrap_or(0.0) * 1000.0).round_ties_even(),
    })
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

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct WholeLine {
    pub n: LineIndex,
    pub t: f64,
    pub end: f64,
    pub text: String,
    pub chars: Vec<f64>,
}

pub fn whole(timed: Vec<WholeLine>, seconds: Option<f64>) -> Vec<WholeLine> {
    if timed.len() > 1000 {
        return Vec::new();
    }
    let mut previous: Option<&WholeLine> = None;
    for line in &timed {
        if text::strip(&line.text).is_empty()
            || line.text.chars().count() > 500
            || line.text.contains("://")
            || !number(Some(line.t))
            || !number(Some(line.end))
            || line.t < 0.0
            || line.t > line.end
            || line.chars.is_empty()
            || line.chars.iter().any(|&c| !number(Some(c)) || c < 0.0)
            || line.chars.iter().zip(line.chars.iter().skip(1)).any(|(&a, &b)| b < a - 0.05)
            || seconds.is_some_and(|s| s != 0.0 && line.t > s + SAME_S)
            || previous.is_some_and(|prev| line.n.integer() <= prev.n.integer() || line.t < prev.t)
        {
            return Vec::new();
        }
        previous = Some(line);
    }
    timed
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Offer {
    pub lines: Vec<WholeLine>,
    pub source: String,
    pub verified: bool,
}

#[derive(Debug, Clone)]
pub struct LyricRow {
    pub source: String,
    pub verified: bool,
    pub lines: Vec<WholeLine>,
    pub kept: f64,
}

pub struct Remembered {
    pub recording: RecordingRow,
    pub lyrics: Option<LyricWrite>,
}

pub struct LyricWrite {
    pub row: LyricRow,
}

impl LyricWrite {
    pub fn replaces(&self, old: &LyricRow) -> bool {
        old.source == self.row.source || (self.row.verified && old.verified)
    }
}

pub fn remember(
    track: &Track,
    timed: Vec<WholeLine>,
    verified: bool,
    source: &str,
    kept: f64,
    row: Option<&RecordingRow>,
    prior_lyrics: &[LyricRow],
) -> Result<Option<Remembered>, ReError> {
    let said = said(track);
    if !recognised(&said, track.sung)? {
        return Ok(None);
    }
    let lines = whole(timed, said.seconds);
    if lines.is_empty() {
        return Ok(None);
    }
    let mut recording = if let Some(row) = row {
        if !found(&said, track.sung, Some(row))? {
            return Ok(None);
        }
        row.clone()
    } else {
        RecordingRow {
            song: song(&said.title, &said.artist)?,
            id: said.id,
            title: said.title,
            artist: said.artist,
            upload: String::new(),
            seconds: None,
        }
    };
    if recording.upload.is_empty() {
        recording.upload = said.upload;
    }
    recording.seconds = recording.seconds.or(said.seconds);
    let source = source.chars().take(80).collect::<String>();
    let lyrics = LyricRow { source, verified, lines, kept };
    // The recording's missing metadata is filled even when the lyric conflict refuses the write.
    let lyrics = (!prior_lyrics.iter().any(|r| !verified && r.verified && r.source == lyrics.source)).then_some(lyrics);
    let lyrics = lyrics.map(|row| LyricWrite { row });
    Ok(Some(Remembered { recording, lyrics }))
}

pub fn offered(track: &Track, row: Option<&RecordingRow>, lyrics: &[LyricRow]) -> Result<Option<Offer>, ReError> {
    let said = said(track);
    if !found(&said, track.sung, row)? {
        return Ok(None);
    }
    let mut rows: Vec<_> = lyrics.iter().collect();
    rows.sort_by(|a, b| {
        (b.verified, b.source == SUPPLIED).cmp(&(a.verified, a.source == SUPPLIED)).then_with(|| b.kept.total_cmp(&a.kept))
    });
    for row in rows {
        let lines = whole(row.lines.clone(), said.seconds);
        if !lines.is_empty() {
            return Ok(Some(Offer { lines, source: row.source.clone(), verified: row.verified }));
        }
    }
    Ok(None)
}

pub fn lines(offer: Option<Offer>) -> Vec<WholeLine> {
    offer.filter(|offer| offer.verified).map_or_else(Vec::new, |offer| offer.lines)
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct About {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub seconds: f64,
    pub released: String,
    pub link: String,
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
    short >= 100 && long <= 400 && f64::from(long) <= 1.1 * f64::from(short)
}

#[derive(Debug, Clone)]
pub struct ReleaseRow {
    pub song: String,
    pub about: About,
    pub image: Vec<u8>,
    pub digest: String,
}

fn digest(image: &[u8]) -> String {
    Sha256::digest(image).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn keep_release(
    said: &Said,
    about: About,
    image: Vec<u8>,
    cover: impl FnOnce(&[u8]) -> bool,
    previous: impl FnOnce(&str) -> Option<f64>,
) -> Result<Option<ReleaseRow>, ReError> {
    if said.title.is_empty() || said.artist.is_empty() || !is_of(&about, said)? || !cover(&image) {
        return Ok(None);
    }
    let song = song(&said.title, &said.artist)?;
    if previous(&song).is_some_and(|seconds| {
        let difference = (seconds - about.seconds).abs();
        difference.is_nan() || difference > SAME_LENGTH_S
    }) {
        return Ok(None);
    }
    let digest = digest(&image);
    Ok(Some(ReleaseRow { song, about, image, digest }))
}

pub fn release<'a>(said: &Said, row: Option<&'a ReleaseRow>) -> Result<Option<&'a ReleaseRow>, ReError> {
    let Some(row) = row else { return Ok(None) };
    Ok((is_of(&row.about, said)? && digest(&row.image) == row.digest).then_some(row))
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
