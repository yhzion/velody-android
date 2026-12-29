//! Moments worth looking at in how a performance was filmed (`backend/stage/stage_shots.py`), kept in the private library of songs:
//! what a real camera did (`shot_camera`) and how the dancer stands in the picture of a video (`shot_framing`), each in a table of
//! its own. The rules are `velody_logic::stage_shots`. Nothing here opens a video or goes to the internet.

use std::fs;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::{Map, Value};
use velody_logic::editions::Manifest;
use velody_logic::py::{json, num::json_dumps, raised::Raised, value};
use velody_logic::song_library::{self as songs_rules, Track};
use velody_logic::stage_shots::{
    self as rules, CameraWindow, FramingRow, KeptCamera, KeptFraming, Points, Recovered, Refused, SubjectWindow,
};

use crate::songs::{self, Indexed, Library};
use crate::{Result, db, npz};

const SCHEMA: &str = r"
CREATE TABLE IF NOT EXISTS shot_camera(
    recording TEXT NOT NULL, edition TEXT NOT NULL, first INTEGER NOT NULL, till INTEGER NOT NULL, kind TEXT NOT NULL, source TEXT NOT NULL, type TEXT NOT NULL,
    begins REAL, before TEXT NOT NULL, after TEXT NOT NULL, confidence REAL NOT NULL, active INTEGER NOT NULL, why TEXT, PRIMARY KEY(recording, edition, first, kind));
CREATE TABLE IF NOT EXISTS shot_sampled(recording TEXT PRIMARY KEY, stamp TEXT NOT NULL, refused TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS shot_framing(
    recording TEXT NOT NULL, basis TEXT NOT NULL CHECK(basis = 'subject-framing'), start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL, kind TEXT NOT NULL, video TEXT NOT NULL,
    begins REAL NOT NULL, mirrored INTEGER NOT NULL, before TEXT NOT NULL, after TEXT NOT NULL, confidence REAL NOT NULL, PRIMARY KEY(recording, start_ms, kind));
";

/// What `framing` has come to: `state` is "sampled", "unchanged", "no points" or why the dance is not entered.
#[derive(Debug, Serialize)]
pub struct Framing {
    pub state: &'static str,
    pub windows: Vec<SubjectWindow>,
    /// Why phrases were not looked at, and how many.
    pub refused: Value,
}

impl Framing {
    fn without(state: &'static str) -> Self {
        Self { state, windows: Vec::new(), refused: Value::Object(Map::new()) }
    }
}

fn kept(text: &str) -> Result<Value> {
    serde_json::from_str(text).map_err(|why| db::Error::Json(json::loads_error(text).map_or(why, serde::de::Error::custom)))
}

fn picture(row: &Row<'_>, column: &str) -> Result<Value> {
    kept(row.get_ref(column)?.as_str().map_err(rusqlite::Error::from)?)
}

/// What `subject` tells of the recording.
fn windows(db: &Connection, recording: &rusqlite::types::Value) -> Result<Vec<SubjectWindow>> {
    let mut select = db.prepare("SELECT * FROM shot_framing WHERE recording = ? ORDER BY start_ms, kind")?;
    select
        .query_and_then([recording], |row| {
            let framing = KeptFraming {
                basis: row.get("basis")?,
                kind: row.get("kind")?,
                start_ms: row.get("start_ms")?,
                end_ms: row.get("end_ms")?,
                video: row.get("video")?,
                begins: row.get("begins")?,
                mirrored: row.get::<_, i64>("mirrored")? != 0,
                before: picture(row, "before")?,
                after: picture(row, "after")?,
                confidence: row.get("confidence")?,
            };
            Ok(rules::subject_window(framing)?)
        })?
        .collect()
}

/// `{RULES} {stamp}`: tells the files and the rules by which they were sampled from any later ones.
fn mark(file: &Path) -> Result<String> {
    Ok(format!("{} {}", rules::RULES, songs::stamp(file)?))
}

/// The recording that a dance says it is of, as `song_library` asks for it, and its id as it stands in the file.
fn track(file: &Path) -> Result<(Track, rusqlite::types::Value)> {
    let head = songs::head_of(file).ok_or(Raised::Python("TypeError"))?;
    let song = head.get("song").ok_or(Raised::Python("KeyError"))?;
    let song = song.as_object().ok_or(Raised::Python("AttributeError"))?;
    // `(seconds or 0) * 1000` repeats a string or list (still no numeric duration), but cannot multiply a dict.
    let duration = match song.get("seconds").filter(|seconds| value::truthy(seconds)) {
        None => Some(0.0),
        Some(Value::Object(_)) => {
            return Err(Raised::Ours("TypeError", "unsupported operand type(s) for *: 'dict' and 'int'".to_owned()).into());
        }
        Some(seconds) => value::number(seconds),
    };
    let track = Track {
        id: value::said(song, "id"),
        title: value::said(song, "title"),
        artist: value::said(song, "artist"),
        duration_ms: duration.map(|seconds| seconds * 1000.0),
        ..Track::default()
    };
    let id = songs::bound(song.get("id").unwrap_or(&Value::Null))?;
    Ok((track, id))
}

/// The arrays of the file of points, scaled as `skeleton.points()` does.
struct Loaded {
    t: Vec<f64>,
    xyz: Vec<f64>,
    score: Vec<f64>,
    boxes: Vec<f64>,
    video: Vec<i64>,
    who: Vec<i64>,
    size: Vec<f64>,
}

impl Loaded {
    fn points(&self) -> Points<'_> {
        Points { t: &self.t, xyz: &self.xyz, score: &self.score, boxes: &self.boxes, video: &self.video, who: &self.who, size: &self.size }
    }
}

/// `skeleton.points()`: what is kept beside a dance, `None` when it cannot be read.
fn load(file: &Path) -> Option<Loaded> {
    let zip = fs::read(songs_rules::keypoints(file)).ok()?;
    npz::read_extras(&zip, &["t", "xyz", "score", "box", "video", "who", "size"])?;
    let array = |name| npz::load(&zip, name).filter(npz::Array::is_whole).map(|array| array.int64());
    let scaled = |name, scale: [f64; 3]| {
        array(name).map(|whole| whole.iter().zip(scale.iter().cycle()).map(|(&x, scale)| x as f64 * scale).collect::<Vec<_>>())
    };
    let over = |name, by: f64| array(name).map(|whole| whole.iter().map(|&x| x as f64 / by).collect::<Vec<_>>());
    Some(Loaded {
        t: over("t", 1000.0)?,
        xyz: scaled("xyz", [0.25, 0.25, 0.001])?,
        score: over("score", 100.0)?,
        boxes: over("box", 1.0)?,
        video: array("video")?,
        who: array("who")?,
        size: over("size", 1.0)?,
    })
}

fn refusals(refused: &Refused) -> Value {
    Value::Object(refused.iter().map(|&(why, count)| (why.to_owned(), count.into())).collect())
}

/// The library file, with the tables of the shots in it.
pub struct Shots {
    path: std::path::PathBuf,
    library: Library,
}

impl Shots {
    pub fn new(path: &Path) -> Self {
        Self { path: path.to_owned(), library: Library::new(path) }
    }

    fn open(&self) -> Result<Connection> {
        let db = self.library.open()?;
        db.execute_batch(SCHEMA)?;
        Ok(db)
    }

    /// Keeps the movements and the cuts of the camera of an edition, instead of those kept before, and tells them as `camera` does
    /// with `every`.
    ///
    /// # Errors
    ///
    /// When the manifest and what was recovered are not of the same performance, clock or sources, or the library cannot be written.
    pub fn record(&self, manifest: &Manifest, recovered: &Recovered<'_>) -> Result<Vec<CameraWindow>> {
        let camera = rules::camera_rows(manifest, recovered)?;
        let mut db = self.open()?;
        let write = db.transaction()?;
        write.execute("DELETE FROM shot_camera WHERE recording = ? AND edition = ?", [camera.recording, camera.edition])?;
        {
            let mut insert = write.prepare("INSERT INTO shot_camera VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")?;
            for row in &camera.rows {
                insert.execute(params![
                    camera.recording,
                    camera.edition,
                    row.first,
                    row.till,
                    row.kind,
                    row.source,
                    row.kind_of_source,
                    row.begins,
                    row.before,
                    row.after,
                    row.confidence,
                    row.why.is_none(),
                    row.why,
                ])?;
            }
        }
        write.commit()?;
        drop(db);
        self.camera(camera.recording, camera.edition, true)
    }

    /// What the camera of an edition did, in the order of time; with `every` also what is not active, and in `why` the reason.
    ///
    /// # Errors
    ///
    /// When the library cannot be read.
    pub fn camera(&self, recording: &str, edition: &str, every: bool) -> Result<Vec<CameraWindow>> {
        if !self.path.is_file() {
            return Ok(Vec::new());
        }
        let db = self.open()?;
        let mut select =
            db.prepare("SELECT * FROM shot_camera WHERE recording = ? AND edition = ? AND active >= ? ORDER BY first, kind")?;
        select
            .query_and_then(params![recording, edition, i64::from(!every)], |row| {
                let camera = KeptCamera {
                    kind: row.get("kind")?,
                    first: row.get("first")?,
                    till: row.get("till")?,
                    source: row.get("source")?,
                    kind_of_source: row.get("type")?,
                    begins: row.get("begins")?,
                    before: picture(row, "before")?,
                    after: picture(row, "after")?,
                    confidence: row.get("confidence")?,
                    active: row.get::<_, i64>("active")? != 0,
                    why: row.get("why")?,
                };
                Ok(rules::camera_window(camera)?)
            })?
            .collect()
    }

    /// Samples the points beside a dance of `skeleton.py` around the phrases that were seen, and keeps where the framing of the
    /// DANCER changes. No camera is told by it. A library that cannot be read or written says "unsaved".
    ///
    /// # Errors
    ///
    /// When the dance or its points are not as they are written.
    pub fn framing(&self, file: &Path) -> Result<Framing> {
        songs::safely("framing", Framing::without("unsaved"), self.try_framing(file))
    }

    fn try_framing(&self, file: &Path) -> Result<Framing> {
        let file = std::path::absolute(file)?;
        let refused = match self.library.index_dance(&file)? {
            Indexed::Indexed | Indexed::Unchanged | Indexed::MalformedPoints => None,
            Indexed::Malformed => Some("malformed"),
            Indexed::Collision => Some("collision"),
            Indexed::Unsaved => Some("unsaved"),
        };
        if let Some(state) = refused {
            return Ok(Framing::without(state));
        }
        let mark = mark(&file)?;
        let (track, id) = track(&file)?;
        let db = self.open()?;
        let before = db
            .query_row("SELECT refused FROM shot_sampled WHERE recording = ? AND stamp = ?", params![id, mark], |row| {
                row.get::<_, String>(0)
            })
            .optional()?;
        if let Some(refused) = before {
            return Ok(Framing { state: "unchanged", windows: windows(&db, &id)?, refused: kept(&refused)? });
        }
        drop(db);
        let dance = self.library.dance(&track)?;
        let points = dance.filter(|dance| dance.points.is_some()).and_then(|_dance| load(&file));
        let (rows, refused) = match &points {
            None => (Vec::<FramingRow>::new(), Refused::new()),
            Some(points) => {
                let head = songs::head_of(&file).ok_or(Raised::Python("AttributeError"))?;
                let phrases = rules::phrases(&head)?;
                let videos = head.get("videos").ok_or(Raised::Python("KeyError"))?;
                let videos = videos.as_array().ok_or(Raised::Python("TypeError"))?;
                rules::changes(&points.points(), &phrases, videos)?
            }
        };
        let mut db = self.open()?;
        let write = db.transaction()?;
        write.execute("DELETE FROM shot_framing WHERE recording = ?", [&id])?;
        {
            let mut insert = write.prepare("INSERT INTO shot_framing VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")?;
            for row in &rows {
                insert.execute(params![
                    id,
                    rules::SUBJECT,
                    row.start_ms,
                    row.end_ms,
                    row.kind,
                    songs::bound(&row.video)?,
                    row.begins,
                    row.mirrored,
                    row.before,
                    row.after,
                    row.confidence,
                ])?;
            }
        }
        let refused = refusals(&refused);
        if points.is_some() {
            let words = json_dumps(&refused, false, false, false);
            write.execute("INSERT OR REPLACE INTO shot_sampled VALUES(?, ?, ?)", params![id, mark, words])?;
        } else {
            write.execute("DELETE FROM shot_sampled WHERE recording = ?", [&id])?;
        }
        let framing = Framing { state: if points.is_some() { "sampled" } else { "no points" }, windows: windows(&write, &id)?, refused };
        write.commit()?;
        Ok(framing)
    }

    /// How the framing of the dancer changes around the phrases of a recording's dance, as long as the dance is the one that was
    /// sampled. A library that cannot be read tells nothing.
    ///
    /// # Errors
    ///
    /// When what is kept is not as it is written.
    pub fn subject(&self, track: &Track) -> Result<Vec<SubjectWindow>> {
        songs::safely("subject", Vec::new(), self.try_subject(track))
    }

    fn try_subject(&self, track: &Track) -> Result<Vec<SubjectWindow>> {
        let Some(dance) = self.library.dance(track)? else { return Ok(Vec::new()) };
        let db = self.open()?;
        let id = rusqlite::types::Value::Text(track.id.clone());
        let current = db
            .query_row("SELECT 1 FROM shot_sampled WHERE recording = ? AND stamp = ?", params![id, mark(&dance.file)?], |_row| Ok(()))
            .optional()?;
        match current {
            Some(()) => windows(&db, &id),
            None => Ok(Vec::new()),
        }
    }
}
