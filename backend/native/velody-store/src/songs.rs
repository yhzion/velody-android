//! What is known for good of the recordings that are played, from `backend/stage/song_library.py`: their words with the times at which
//! the voice was heard to sing them, their dance and the videos it was read from, the album they are on and its cover.
//!
//! One private SQLite file beside the stage's folder, never in it, for what lies in there goes out under /media/. Whoever has come
//! first under a recording's id stays. Nothing here is taken on trust again: words are heard anew before they are shown, a dance counts
//! only while its files are those that were read, a cover only while it is whole.

use crate::{Error, Result, db, npz};
use rusqlite::types::Value as Stored;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, named_params, params};
use serde::Serialize;
use serde_json::Value;
use std::fmt::Display;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use velody_logic::editions::sha;
use velody_logic::py::{num, value};
use velody_logic::song_library::{
    self as rules, About, Dance, DanceRow, Offer, Points, Recording, RecordingRow, Said, SpanRow, Spanned, Track, Unspanned, WholeLine,
};
use velody_pil::open::{self, Source};
use velody_pil::{Picture, PilError};

/// The source of words that somebody has handed in; of what nobody has heard yet they are tried first.
const SUPPLIED: &str = "supplied";
/// A picture of more pixels than this is not unpacked.
const MOST_PIXELS: u64 = 50_000_000;

const SCHEMA: &str = r"
CREATE TABLE IF NOT EXISTS recordings(
    id TEXT PRIMARY KEY, song TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, upload TEXT NOT NULL, seconds REAL);
CREATE TABLE IF NOT EXISTS lyrics(
    recording TEXT NOT NULL REFERENCES recordings(id), source TEXT NOT NULL, verified INTEGER NOT NULL, lines TEXT NOT NULL, kept REAL NOT NULL,
    PRIMARY KEY(recording, source));
CREATE TABLE IF NOT EXISTS dances(
    recording TEXT PRIMARY KEY REFERENCES recordings(id), file TEXT NOT NULL, stamp TEXT NOT NULL, points INTEGER NOT NULL,
    start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS spans(
    recording TEXT NOT NULL REFERENCES recordings(id), first INTEGER NOT NULL, pictures INTEGER NOT NULL, start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL,
    video TEXT NOT NULL, begins REAL NOT NULL, mirrored INTEGER NOT NULL, who INTEGER NOT NULL, PRIMARY KEY(recording, first));
CREATE TABLE IF NOT EXISTS releases(
    song TEXT PRIMARY KEY, title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT NOT NULL, released TEXT NOT NULL, seconds REAL NOT NULL,
    link TEXT NOT NULL, image BLOB NOT NULL, digest TEXT NOT NULL);
";

/// What became of a dance that was to be entered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Indexed {
    #[serde(rename = "indexed")]
    Indexed,
    #[serde(rename = "unchanged")]
    Unchanged,
    /// The dance is entered without its points.
    #[serde(rename = "malformed points")]
    MalformedPoints,
    #[serde(rename = "malformed")]
    Malformed,
    /// Its id belongs to another recording.
    #[serde(rename = "collision")]
    Collision,
    #[serde(rename = "unsaved")]
    Unsaved,
}

/// The album of a song and its cover, a WebP file.
#[derive(Debug, Serialize)]
pub struct Release {
    #[serde(flatten)]
    pub about: About,
    pub image: Vec<u8>,
}

/// A song goes on without its library: what cannot be read or written is told in the log.
pub(crate) fn safely<T>(name: &str, otherwise: T, done: Result<T>) -> Result<T> {
    match done {
        Err(why @ (Error::Sql(_) | Error::Files(_))) => {
            tracing::warn!("{name}: {}", short(&why, 200));
            Ok(otherwise)
        }
        done => done,
    }
}

fn short(why: &impl Display, most: usize) -> String {
    why.to_string().chars().take(most).collect()
}

fn recording_row(row: &Row<'_>) -> rusqlite::Result<RecordingRow> {
    Ok(RecordingRow {
        id: row.get("id")?,
        song: row.get("song")?,
        title: row.get("title")?,
        artist: row.get("artist")?,
        upload: row.get("upload")?,
        seconds: row.get("seconds")?,
    })
}

fn kept_recording(db: &Connection, id: &str) -> rusqlite::Result<Option<RecordingRow>> {
    db.query_row("SELECT * FROM recordings WHERE id = ?", [id], recording_row).optional()
}

/// The id of a track that is the recording kept under it.
fn found(db: &Connection, said: &Said, sung: bool) -> Result<Option<String>> {
    let row = kept_recording(db, &said.id)?;
    Ok(rules::found(said, sung, row.as_ref())?.then(|| said.id.clone()))
}

/// The same for one that is to be kept, inside the writer's transaction; nothing when another recording has the id.
fn entered(db: &Connection, track: &Track) -> Result<Option<String>> {
    let said = rules::said(track);
    let song = rules::song(&said.title, &said.artist)?;
    db.execute(
        "INSERT OR IGNORE INTO recordings VALUES(:id, :song, :title, :artist, :upload, :seconds)",
        named_params! {":id": said.id, ":song": song, ":title": said.title, ":artist": said.artist, ":upload": said.upload, ":seconds": said.seconds},
    )?;
    if found(db, &said, track.sung)?.is_none() {
        tracing::warn!("{} is kept as another recording than {} by {}", said.id, said.title, said.artist);
        return Ok(None);
    }
    db.execute(
        "UPDATE recordings SET upload = CASE upload WHEN '' THEN :upload ELSE upload END, seconds = coalesce(seconds, :seconds) WHERE id = :id",
        named_params! {":upload": said.upload, ":seconds": said.seconds, ":id": said.id},
    )?;
    Ok(Some(said.id))
}

/// Tells a dance and its points from any that are written later.
pub(crate) fn stamp(file: &Path) -> io::Result<String> {
    let mark = |one: &Path| match fs::metadata(one) {
        Ok(about) => {
            let nanoseconds = i128::from(about.mtime()).saturating_mul(1_000_000_000).saturating_add(i128::from(about.mtime_nsec()));
            Ok(format!("{}:{nanoseconds}", about.len()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok("-".to_owned()),
        Err(error) => Err(error),
    };
    Ok(format!("{} {}", mark(file)?, mark(&rules::keypoints(file))?))
}

/// The first line of a dance file. As Python reads a text file, a chunk at a time: what is read with the line must be UTF-8, too.
pub(crate) fn head_of(file: &Path) -> Option<serde_json::Map<String, Value>> {
    const CHUNK: u64 = 8192;
    let mut file = fs::File::open(file).ok()?;
    let mut read = Vec::new();
    loop {
        let before = read.len();
        let more = (&mut file).take(CHUNK).read_to_end(&mut read).ok()? > 0;
        match std::str::from_utf8(&read) {
            Ok(_) => {}
            // A letter that the chunk has cut in two goes on in the next one.
            Err(error) if more && error.error_len().is_none() => {}
            Err(_) => return None,
        }
        if !more || read.iter().skip(before).any(|&b| b == b'\n' || b == b'\r') {
            break;
        }
    }
    let line = read.split(|&b| b == b'\n' || b == b'\r').next().unwrap_or_default();
    rules::dance_head(std::str::from_utf8(line).ok()?)
}

/// The spans of the points beside a dance, one for every stretch in which video and dancer stay the same.
fn spans_of(file: &Path, videos: &[Value]) -> std::result::Result<Vec<Spanned>, Unspanned> {
    let unreadable = Unspanned::Broken("the file cannot be read");
    let Ok(zip) = fs::read(rules::keypoints(file)) else { return Err(unreadable) };
    // All of them: a file that breaks off tells so only when it is read.
    let [Some(t), Some(xyz), Some(score), Some(boxes), Some(video), Some(who), Some(size)] =
        ["t", "xyz", "score", "box", "video", "who", "size"].map(|name| npz::load(&zip, name))
    else {
        return Err(unreadable);
    };
    let n = t.shape.first().copied().unwrap_or(0);
    let sizes = size.shape.first().copied().unwrap_or(0);
    let wanted: [(&npz::Array, &[usize]); 7] =
        [(&t, &[n]), (&xyz, &[n, 133, 3]), (&score, &[n, 133]), (&boxes, &[n, 4]), (&video, &[n]), (&who, &[n]), (&size, &[sizes, 2])];
    if n == 0 || wanted.iter().any(|(array, shape)| array.shape != *shape || !array.is_whole()) {
        return Err(Unspanned::Broken("not the points of a dance"));
    }
    let (t, video, who) = (t.int64(), video.int64(), who.int64());
    rules::spans(&Points { t: &t, video: &video, who: &who, sizes }, videos)
}

/// What `sqlite3` binds for the id of a video.
pub(crate) fn bound(id: &Value) -> Result<Stored> {
    Ok(match id {
        Value::Null => Stored::Null,
        Value::Bool(is) => Stored::Integer(i64::from(*is)),
        Value::Number(n) if n.is_f64() => Stored::Real(n.as_f64().unwrap_or_default()),
        Value::Number(n) => Stored::Integer(n.as_i64().ok_or(Error::Number(num::NumError::Overflow))?),
        Value::String(text) => Stored::Text(text.clone()),
        Value::Array(_) | Value::Object(_) => Stored::Text(value::str(id)),
    })
}

fn milliseconds(seconds: f64) -> Result<i64> {
    let whole = num::round(seconds * 1000.0)?;
    Ok(i64::try_from(whole).map_err(|_too_long| num::NumError::Overflow)?)
}

/// A small copy of a cover, to be shown.
pub fn webp(picture: Source) -> std::result::Result<Vec<u8>, PilError> {
    webp_of(&picture.into_rgb()?)
}

/// `webp` of a picture that is unpacked, `RGB`.
pub fn webp_of(picture: &Picture) -> std::result::Result<Vec<u8>, PilError> {
    let side = f64::from(rules::COVER);
    let small = velody_pil::thumbnail(picture, (side, side), "LANCZOS", Some(2.0))?;
    velody_pil::encode::encode_webp(&small, 86.0)
}

/// Whether these bytes are a whole cover as `webp` makes them: a WebP file, square enough, neither too small nor too large.
pub fn is_cover(image: &[u8]) -> bool {
    let riff = image.starts_with(b"RIFF") && image.get(8..12) == Some(b"WEBP");
    // By the head first: what is too large is not unpacked.
    let fits =
        |read: fn(&[u8]) -> velody_pil::Result<Source>| read(image).is_ok_and(|picture| rules::is_cover(picture.width, picture.height));
    riff && fits(open::header) && fits(open::open)
}

/// A request to the shop that has not brought its bytes.
#[derive(Debug, Clone)]
pub struct Unfetched {
    /// The status, when the shop has answered with one.
    pub code: Option<u16>,
    pub why: String,
    /// Python's `OSError`, which is tried again; what else goes wrong is not.
    pub again: bool,
}

/// Why the shop told no album.
#[derive(Debug)]
pub enum NoRelease {
    Unfetched(Unfetched),
    /// Its answer is not what it says it is.
    Answer(Error),
    /// The picture it pointed to is none.
    Picture(PilError),
}

impl<T: Into<Error>> From<T> for NoRelease {
    fn from(error: T) -> Self {
        Self::Answer(error.into())
    }
}

/// `fetch(address, timeout, most bytes)`; `pause` sleeps.
fn patiently(
    fetch: &mut impl FnMut(&str, Duration, usize) -> std::result::Result<Vec<u8>, Unfetched>,
    pause: &mut impl FnMut(Duration),
    url: &str,
    limit: usize,
) -> std::result::Result<Vec<u8>, NoRelease> {
    let mut tried = 0;
    loop {
        match fetch(url, Duration::from_secs(6), limit) {
            Ok(bytes) => return Ok(bytes),
            Err(why) => match rules::pause(tried, why.code).filter(|_| why.again) {
                Some(seconds) => pause(Duration::from_secs(seconds)),
                None => return Err(NoRelease::Unfetched(why)),
            },
        }
        tried = tried.saturating_add(1);
    }
}

/// Asks Apple's shop for the album of a recording whose length is known: the entry and the cover. This goes to the internet, and nothing
/// of the stage calls it.
pub fn find_release(
    track: &Track,
    mut fetch: impl FnMut(&str, Duration, usize) -> std::result::Result<Vec<u8>, Unfetched>,
    mut pause: impl FnMut(Duration),
) -> std::result::Result<Option<(About, Vec<u8>)>, NoRelease> {
    let said = rules::said(track);
    if said.title.is_empty() || said.artist.is_empty() || said.seconds.is_none() {
        return Ok(None);
    }
    for country in rules::SHOPS {
        let url = rules::search_url(&said, country)?;
        let answer: Value = serde_json::from_slice(&patiently(&mut fetch, &mut pause, &url, 4_000_000)?)?;
        for (about, art) in rules::fits(&answer, &said)? {
            if let Some(url) = rules::cover_url(&art)? {
                let picture = open::open(&patiently(&mut fetch, &mut pause, &url, 8_000_000)?).map_err(NoRelease::Picture)?;
                if u64::from(picture.width).saturating_mul(u64::from(picture.height)) > MOST_PIXELS {
                    return Err(NoRelease::Answer(Error::Value("too many pixels".to_owned())));
                }
                return Ok(Some((about, webp(picture).map_err(NoRelease::Picture)?)));
            }
        }
    }
    Ok(None)
}

/// The library file.
pub struct Library {
    path: PathBuf,
}

impl Library {
    /// The library at `path`, which is made when something is first kept in it.
    pub fn new(path: &Path) -> Self {
        Self { path: path.to_owned() }
    }

    pub(crate) fn open(&self) -> Result<Connection> {
        let db = db::private(&self.path)?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch(SCHEMA)?;
        Ok(db)
    }

    /// The track that is kept under an id.
    pub fn recording(&self, track_id: &str) -> Result<Option<Recording>> {
        let kept = || {
            if !self.path.is_file() {
                return Ok(None);
            }
            let row = kept_recording(&self.open()?, track_id)?;
            Ok(rules::recording(track_id, row.as_ref())?)
        };
        safely("recording", None, kept())
    }

    /// Keeps timed lines of a recording, `{"n", "t", "end", "text", "chars"}`. `verified`: the voice of this very recording was heard
    /// to sing them. What is not never takes the place of what is. False when nothing was kept.
    pub fn remember(&self, track: &Track, lines: &Value, verified: bool, source: &str, now: f64) -> Result<bool> {
        safely("remember", false, self.try_remember(track, lines, verified, source, now))
    }

    fn try_remember(&self, track: &Track, lines: &Value, verified: bool, source: &str, now: f64) -> Result<bool> {
        let said = rules::said(track);
        if !rules::recognised(&said, track.sung)? {
            return Ok(false);
        }
        let whole = rules::whole(lines, said.seconds);
        if whole.is_empty() {
            return Ok(false);
        }
        let mut db = self.open()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(name) = entered(&write, track)? else {
            write.commit()?;
            return Ok(false);
        };
        if verified {
            write.execute("DELETE FROM lyrics WHERE recording = ? AND verified = 1", [&name])?;
        }
        let source: String = source.chars().take(80).collect();
        let lines = num::json_dumps(&serde_json::to_value(&whole)?, false, false, false);
        let done = write.execute(
            "INSERT INTO lyrics VALUES(?, ?, ?, ?, ?) ON CONFLICT(recording, source) DO UPDATE SET verified = excluded.verified, lines = excluded.lines, kept = excluded.kept
                             WHERE excluded.verified >= lyrics.verified",
            params![name, source, i64::from(verified), lines, now],
        )?;
        write.commit()?;
        Ok(done > 0)
    }

    /// The best words that are kept for a recording. Verified or not, the ear has to find them again before anybody sees them.
    pub fn offered(&self, track: &Track) -> Result<Option<Offer>> {
        safely("offered", None, self.try_offered(track))
    }

    fn try_offered(&self, track: &Track) -> Result<Option<Offer>> {
        if !self.path.is_file() {
            return Ok(None);
        }
        let said = rules::said(track);
        let db = self.open()?;
        let Some(name) = found(&db, &said, track.sung)? else { return Ok(None) };
        let rows = db::rows(
            &db,
            "SELECT * FROM lyrics WHERE recording = ? ORDER BY verified DESC, source = ? DESC, kept DESC",
            params![name, SUPPLIED],
            |row| Ok((row.get::<_, String>("lines")?, row.get::<_, String>("source")?, row.get::<_, i64>("verified")?)),
        )?;
        drop(db);
        for (lines, source, verified) in rows {
            let Ok(lines) = serde_json::from_str(&lines) else { continue };
            let lines = rules::whole(&lines, said.seconds);
            if !lines.is_empty() {
                return Ok(Some(Offer { lines, source, verified: verified != 0 }));
            }
        }
        Ok(None)
    }

    /// The lines that the voice of this recording was heard to sing, in seconds; none when there are none.
    pub fn lines(&self, track: &Track) -> Result<Vec<WholeLine>> {
        Ok(self.offered(track)?.filter(|offer| offer.verified).map_or_else(Vec::new, |offer| offer.lines))
    }

    /// Enters a dance of `skeleton.py` and the points beside it.
    pub fn index_dance(&self, file: &Path) -> Result<Indexed> {
        safely("index_dance", Indexed::Unsaved, self.try_index_dance(file))
    }

    fn try_index_dance(&self, file: &Path) -> Result<Indexed> {
        let file = std::path::absolute(file)?;
        let points = rules::keypoints(&file);
        if file.is_symlink() || !file.is_file() || points.is_symlink() {
            return Ok(Indexed::Malformed);
        }
        let stamp = stamp(&file)?; // before it is read: what is written meanwhile is another one
        let Some((track, name)) = head_of(&file).as_ref().and_then(rules::dance_track) else { return Ok(Indexed::Malformed) };
        let said = rules::said(&track);
        if !rules::recognised(&said, track.sung)? || file.file_name().and_then(|n| n.to_str()) != Some(&name) {
            return Ok(Indexed::Malformed);
        }
        let written = file.to_str().ok_or_else(|| Error::Value("surrogates not allowed".to_owned()))?;
        let db = self.open()?;
        let kept = match found(&db, &said, track.sung)? {
            // Asked by the id as the file writes it, not as `said` has tidied it.
            Some(_) => db
                .query_row("SELECT file, stamp FROM dances WHERE recording = ?", [&track.id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .optional()?,
            None => None,
        };
        drop(db);
        if kept.is_some_and(|(file, was)| file == written && was == stamp) {
            return Ok(Indexed::Unchanged);
        }
        let Some(head) = head_of(&file) else { return Ok(Indexed::Malformed) };
        let text = match fs::read_to_string(&file) {
            Ok(text) => text,
            // Python's `UnicodeDecodeError`: it is something else.
            Err(error) if error.kind() == io::ErrorKind::InvalidData => return Ok(Indexed::Malformed),
            Err(error) => return Err(error.into()),
        };
        let Some(body) = rules::dance_body(head, &text) else { return Ok(Indexed::Malformed) };
        let mut broken = false;
        let spans = if points.exists() {
            match spans_of(&file, &body.videos) {
                Ok(spans) => spans,
                Err(Unspanned::Broken(why)) => {
                    tracing::warn!("the points of {name}: {why}");
                    broken = true;
                    Vec::new()
                }
                Err(Unspanned::NoId) => return Err(Error::Key("id")),
                Err(Unspanned::Pattern(error)) => return Err(error.into()),
            }
        } else {
            Vec::new()
        };
        let mut db = self.open()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(id) = entered(&write, &track)? else {
            write.commit()?;
            return Ok(Indexed::Collision);
        };
        write.execute(
            "INSERT OR REPLACE INTO dances VALUES(?, ?, ?, ?, ?, ?)",
            params![id, written, stamp, !spans.is_empty(), milliseconds(body.first)?, milliseconds(body.last)?],
        )?;
        write.execute("DELETE FROM spans WHERE recording = ?", [&id])?;
        let mut insert = write.prepare("INSERT INTO spans VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?)")?;
        for span in &spans {
            insert.execute(params![
                id,
                i64::try_from(span.first).unwrap_or(i64::MAX),
                i64::try_from(span.pictures).unwrap_or(i64::MAX),
                span.start_ms,
                span.end_ms,
                bound(&span.video)?,
                span.begins,
                i64::from(span.mirrored),
                span.who,
            ])?;
        }
        drop(insert);
        write.commit()?;
        Ok(if broken { Indexed::MalformedPoints } else { Indexed::Indexed })
    }

    /// The dance of a recording, as long as its files are those that were indexed.
    pub fn dance(&self, track: &Track) -> Result<Option<Dance>> {
        safely("dance", None, self.try_dance(track))
    }

    fn try_dance(&self, track: &Track) -> Result<Option<Dance>> {
        if !self.path.is_file() {
            return Ok(None);
        }
        let db = self.open()?;
        let Some(id) = found(&db, &rules::said(track), track.sung)? else { return Ok(None) };
        let row = db
            .query_row("SELECT * FROM dances WHERE recording = ?", [&id], |row| {
                Ok(DanceRow {
                    file: PathBuf::from(row.get::<_, String>("file")?),
                    stamp: row.get("stamp")?,
                    points: row.get::<_, i64>("points")? != 0,
                    start_ms: row.get("start_ms")?,
                    end_ms: row.get("end_ms")?,
                })
            })
            .optional()?;
        let Some(row) = row else { return Ok(None) };
        let spans = db::rows(&db, "SELECT * FROM spans WHERE recording = ? ORDER BY first", [&id], |row| {
            Ok(SpanRow {
                first: row.get("first")?,
                pictures: row.get("pictures")?,
                start_ms: row.get("start_ms")?,
                end_ms: row.get("end_ms")?,
                video: row.get("video")?,
                begins: row.get("begins")?,
                mirrored: row.get::<_, i64>("mirrored")? != 0,
                who: row.get("who")?,
            })
        })?;
        drop(db);
        Ok(rules::dance(&row, &stamp(&row.file)?, &spans))
    }

    /// Keeps the album of a song, an entry of the shop, and its cover, a `webp`. Only of the shop, and only when it is strictly this
    /// song; another length of it that is kept already stays.
    pub fn keep_release(&self, track: &Track, about: &About, image: &[u8]) -> Result<bool> {
        safely("keep_release", false, self.try_keep_release(track, about, image))
    }

    fn try_keep_release(&self, track: &Track, about: &About, image: &[u8]) -> Result<bool> {
        let said = rules::said(track);
        if said.title.is_empty() || said.artist.is_empty() || !rules::is_of(about, &said)? || !is_cover(image) {
            return Ok(false);
        }
        let done = self.open()?.execute(
            "INSERT INTO releases VALUES(:song, :title, :artist, :album, :released, :seconds, :link, :image, :digest) ON CONFLICT(song) DO UPDATE SET
                             title = excluded.title, artist = excluded.artist, album = excluded.album, released = excluded.released, seconds = excluded.seconds, link = excluded.link,
                             image = excluded.image, digest = excluded.digest WHERE abs(releases.seconds - excluded.seconds) <= :near",
            named_params! {
                ":song": rules::song(&said.title, &said.artist)?, ":title": about.title, ":artist": about.artist, ":album": about.album,
                ":released": about.released, ":seconds": about.seconds, ":link": about.link, ":image": image, ":digest": sha(image),
                ":near": velody_logic::music::names::SAME_LENGTH_S,
            },
        )?;
        Ok(done > 0)
    }

    /// The album of a song; nothing when it is not known or its cover is damaged.
    pub fn release(&self, track: &Track) -> Result<Option<Release>> {
        safely("release", None, self.try_release(track))
    }

    fn try_release(&self, track: &Track) -> Result<Option<Release>> {
        if !self.path.is_file() {
            return Ok(None);
        }
        let said = rules::said(track);
        let song = rules::song(&said.title, &said.artist)?;
        let row = self
            .open()?
            .query_row("SELECT * FROM releases WHERE song = ?", [song], |row| {
                let about = About {
                    title: row.get("title")?,
                    artist: row.get("artist")?,
                    album: row.get("album")?,
                    released: row.get("released")?,
                    seconds: row.get("seconds")?,
                    link: row.get("link")?,
                };
                Ok((Release { about, image: row.get("image")? }, row.get::<_, String>("digest")?))
            })
            .optional()?;
        let Some((release, digest)) = row else { return Ok(None) };
        Ok((rules::is_of(&release.about, &said)? && sha(&release.image) == digest).then_some(release))
    }

    /// The recordings whose album or cover is not known.
    pub fn without_album(&self) -> Result<Vec<Recording>> {
        safely("without_album", Vec::new(), self.try_without_album())
    }

    fn try_without_album(&self) -> Result<Vec<Recording>> {
        if !self.path.is_file() {
            return Ok(Vec::new());
        }
        let rows = db::rows(&self.open()?, "SELECT * FROM recordings ORDER BY id", [], recording_row)?;
        let mut unknown = Vec::new();
        for row in rows {
            if let Some(recording) = rules::recording(&row.id, Some(&row))?
                && self.release(&recording.track())?.is_none()
            {
                unknown.push(recording);
            }
        }
        Ok(unknown)
    }
}
