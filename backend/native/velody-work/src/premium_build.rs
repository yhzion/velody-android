//! `backend/stage/premium_build.py`: from videos that somebody was allowed to hand over to a premium stage that can be
//! rehearsed, and a list of what is missing on the way there. It works in one private folder and opens nothing outside of
//! it. Started as `tools/dance/premium.py` asks for it:
//!
//! ```text
//! velody-work premium-build prepare FOLDER [--request request.json] [--archive ID=FILE]...
//! velody-work premium-build review FOLDER RENDERED.json
//! ```
//!
//! The answer is JSON on standard output, also when something is refused. Exit status: 0 nothing is in the way of the next
//! step, 1 something is missing or did not pass, 2 refused. Nothing here approves anything. What a request may say is
//! `velody_logic::premium_build`; the ledger is `velody_store::editions`.

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use velody_logic::dance_review::RULESET;
use velody_logic::editions::{self, Manifest};
use velody_logic::formation::{self, Calibration, Recovered, Source, clip::Footage};
use velody_logic::premium_build::{self as rules, Requested, STAGES, WAITING};
use velody_logic::py::{json as py_json, num, os, text, value};
use velody_logic::skeleton::POINTS;
use velody_logic::{scorebook, stage_shots, sys};
use velody_out::reach::realpath;
use velody_store::editions::{Ledger, compare};
use velody_store::npz::{self, Array, Unread};
use velody_store::shots::Shots;

use crate::say;

const USAGE: &str = "premium-build prepare FOLDER [--request FILE] [--archive ID=FILE]... | premium-build review FOLDER RENDERED.json";
/// The arrays of an archive, as `formation.SHAPES` names them.
const SHAPES: [&str; 11] = ["t", "shot", "flow", "camera_score", "frame", "track", "xy", "z", "score", "box", "size"];

/// Why there is no answer: `Refused` is what Python's `OSError`, `ValueError` or `sqlite3.Error` says of the storage or of
/// the request, told in the answer; a `Fault` is one of the program.
#[derive(Debug)]
enum Wrong {
    Refused(String),
    Fault(String),
}

impl From<velody_store::Error> for Wrong {
    fn from(wrong: velody_store::Error) -> Self {
        let (class, words) = wrong.as_python();
        let told = [
            "ValueError",
            "OSError",
            "JSONDecodeError",
            "Error",
            "OperationalError",
            "IntegrityError",
            "DatabaseError",
            "InternalError",
            "DataError",
            "InterfaceError",
        ];
        if told.contains(&class) { Self::Refused(words) } else { Self::Fault(format!("{class}: {words}")) }
    }
}

impl From<editions::Error> for Wrong {
    fn from(wrong: editions::Error) -> Self {
        match wrong {
            editions::Error::Refused(words) | editions::Error::Base64(words) => Self::Refused(words),
            editions::Error::Value => Self::Refused("ValueError".to_owned()),
            editions::Error::Key => Self::Fault("KeyError".to_owned()),
            editions::Error::Type => Self::Fault("TypeError".to_owned()),
        }
    }
}

fn refused(words: impl Into<String>) -> Wrong {
    Wrong::Refused(words.into())
}

fn lost(path: &Path) -> impl FnOnce(io::Error) -> Wrong + '_ {
    move |wrong| refused(os::error(&wrong, path))
}

// ----------------------------------------------------------------- files of the private folder

/// `Path.resolve()`.
fn resolved(path: &Path) -> Result<PathBuf, Wrong> {
    let full = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().map_err(lost(path))?.join(path) };
    let full: PathBuf = full.components().filter(|part| !matches!(part, Component::CurDir)).collect();
    Ok(realpath(&full))
}

/// The file that `name` means, when it lies in `folder`.
fn inside(folder: &Path, name: &str) -> Result<PathBuf, editions::Error> {
    if name.contains("://") {
        return Err(editions::refused(format_args!("{name}: a link is no file")));
    }
    if name.contains('\0') {
        return Err(editions::refused(format_args!("embedded null byte")));
    }
    let file = realpath(&folder.join(name));
    if !file.starts_with(folder) {
        return Err(editions::refused(format_args!("{name}: outside of the private folder")));
    }
    Ok(file)
}

/// `json.loads` with a `parse_constant` that takes no number that is none.
fn loads(said: &str) -> Result<Value, Wrong> {
    serde_json::from_str(said).map_err(|wrong| {
        if let Some(words) = py_json::loads_error(said) {
            return refused(words);
        }
        match constant(said) {
            Some(constant) => refused(format!("{constant} is no measurement")),
            None => refused(wrong.to_string()),
        }
    })
}

/// The first `NaN` or `Infinity` that stands outside of a text.
fn constant(said: &str) -> Option<&'static str> {
    let mut rest = said;
    let mut quoted = false;
    let mut escaped = false;
    while let Some(c) = rest.chars().next() {
        if quoted {
            (quoted, escaped) = (escaped || c != '"', !escaped && c == '\\');
        } else if c == '"' {
            quoted = true;
        } else if let Some(found) = ["NaN", "Infinity", "-Infinity"].into_iter().find(|word| rest.starts_with(word)) {
            return Some(found);
        }
        rest = rest.get(c.len_utf8()..)?;
    }
    None
}

/// A JSON object out of a file of the folder, which is resolved.
fn read(folder: &Path, name: &str) -> Result<(Value, String), Wrong> {
    let file = inside(folder, name)?;
    let bytes = fs::read(&file).map_err(lost(&file))?;
    let said = String::from_utf8(bytes).map_err(|wrong| refused(os::not_utf8(wrong.as_bytes())))?;
    let source = os::newlines(said);
    let object = loads(&source)?;
    if !object.is_object() {
        return Err(refused(format!("{name}: not an object")));
    }
    Ok((object, source))
}

/// As the ledger writes it, so that the digest of a file is that of its content.
fn written(value: &Value) -> Result<String, Wrong> {
    Ok(editions::json(value, false)?)
}

/// Whole or not at all, and for nobody else's eyes.
fn write(file: &Path, content: &str) -> Result<(), Wrong> {
    let parent = file.parent().ok_or_else(|| Wrong::Fault("a file without a folder".to_owned()))?;
    for place in [parent.parent().unwrap_or(parent), parent] {
        if place.is_symlink() {
            return Err(refused(format!("{} leads elsewhere", place.display())));
        }
        if let Err(wrong) = fs::DirBuilder::new().mode(0o700).create(place)
            && !(wrong.kind() == io::ErrorKind::AlreadyExists && place.is_dir())
        {
            return Err(lost(place)(wrong));
        }
        fs::set_permissions(place, fs::Permissions::from_mode(0o700)).map_err(lost(place))?;
    }
    sys::replace_file(file, 0o600, content.as_bytes()).map_err(lost(file))
}

fn keep(home: &Path, kind: &str, value: &Value) -> Result<String, Wrong> {
    let content = written(value)?;
    let mark = editions::sha(content.as_bytes());
    write(&home.join(format!("{kind}-{mark}.json")), &content)?;
    Ok(mark)
}

fn kept(folder: &Path, home: &Path, kind: &str, mark: &str) -> Result<Value, Wrong> {
    let file = inside(folder, &home.join(format!("{kind}-{mark}.json")).to_string_lossy())?;
    let raw = fs::read(&file).map_err(lost(&file))?;
    if editions::sha(&raw) != mark {
        return Err(refused(format!("the {kind} was changed after it was made")));
    }
    serde_json::from_slice(&raw).map_err(|wrong| refused(wrong.to_string()))
}

fn ledger() -> Result<(Ledger, PathBuf), Wrong> {
    let data = std::env::var_os("CUE_DATA").map_or_else(|| sys::home_dir().join(".local/share/velody/stage"), PathBuf::from);
    let mut name = data.file_name().map(OsString::from).unwrap_or_default();
    name.push("-library.sqlite3");
    let database = data.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new(".")).join(name);
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).ok_or_else(|| Wrong::Fault("no code".to_owned()))?;
    Ok((Ledger::new(&database, &repo.join("backend/stage/web"), RULESET), database))
}

// ----------------------------------------------------------------- the measurements

/// What stands in the way, and where in the recording.
struct Blocker {
    stage: &'static str,
    rule: String,
    what: String,
    time: Option<(i64, i64)>,
}

#[derive(Default)]
struct Blockers(Vec<Blocker>);

impl Blockers {
    fn add(&mut self, stage: &'static str, rule: impl Into<String>, what: impl Into<String>) {
        self.0.push(Blocker { stage, rule: rule.into(), what: what.into(), time: None });
    }

    fn within(&mut self, rule: impl Into<String>, what: impl Into<String>, from: usize, till: usize) {
        let time = |frame: usize| i64::try_from(frame).unwrap_or(i64::MAX);
        self.0.push(Blocker { stage: "recovery", rule: rule.into(), what: what.into(), time: Some((time(from), time(till))) });
    }

    /// In the order in which they are to be settled.
    fn told(mut self) -> Vec<Value> {
        let place = |blocker: &Blocker| {
            let stage = STAGES.iter().position(|stage| *stage == blocker.stage).unwrap_or(STAGES.len());
            (stage, blocker.time.map_or(-1, |(from, _)| from))
        };
        self.0.sort_by_key(place);
        self.0
            .into_iter()
            .map(|Blocker { stage, rule, what, time }| {
                let mut told = json!({"stage": stage, "rule": rule, "what": what});
                if let (Some((from, till)), Value::Object(told)) = (time, &mut told) {
                    told.insert("from".to_owned(), json!(from));
                    told.insert("till".to_owned(), json!(till));
                }
                told
            })
            .collect()
    }
}

/// Why `numpy.load` gives nothing of the archive: Python's words for it.
fn unreadable(wrong: Unread, name: &str) -> String {
    match wrong {
        Unread::NotZip => "File is not a zip file".to_owned(),
        Unread::Missing => format!("'{name} is not a file in the archive'"),
        Unread::Damaged => format!("Bad CRC-32 for file '{name}.npy'"),
        Unread::Objects => "Object arrays cannot be loaded when allow_pickle=False".to_owned(),
        // an array of no numbers is loaded, and refused as footage
        Unread::Strange => String::new(),
    }
}

/// The digest of an archive and its arrays, one that holds no numbers as `None`; or why it cannot be read.
fn loaded(file: &Path) -> Result<(String, Vec<Option<Array>>), String> {
    let bytes = fs::read(file).map_err(|wrong| os::error(&wrong, file))?;
    if bytes.is_empty() {
        return Err("No data left in file".to_owned());
    }
    if bytes.starts_with(b"\x93NUMPY") {
        return Err("'numpy.ndarray' object does not support the context manager protocol (missed __exit__ method)".to_owned());
    }
    if !bytes.starts_with(b"PK\x03\x04") && !bytes.starts_with(b"PK\x05\x06") {
        return Err("This file contains pickled (object) data. If you trust the file you can load it unsafely using the \
                    `allow_pickle=` keyword argument or `pickle.load()`."
            .to_owned());
    }
    let arrays = SHAPES
        .iter()
        .map(|name| match npz::read(&bytes, name) {
            Ok(array) => Ok(Some(array)),
            Err(Unread::Strange) => Ok(None),
            Err(wrong) => Err(unreadable(wrong, name)),
        })
        .collect::<Result<_, _>>()?;
    Ok((editions::sha(&bytes), arrays))
}

/// The arrays as `formation._checked` takes them: all numbers, and of the shapes that go together.
fn footage(arrays: Vec<Option<Array>>) -> Option<Footage> {
    let arrays: Vec<Array> = arrays.into_iter().collect::<Option<_>>()?;
    let [t, shot, flow, camera_score, frame, track, xy, z, score, boxes, size]: [Array; 11] = arrays.try_into().ok()?;
    let long = |array: &Array| array.shape.first().copied().unwrap_or(0);
    let (n, m) = (long(&t), long(&frame));
    let shapes: [(&Array, &[usize]); 11] = [
        (&t, &[n]),
        (&shot, &[n]),
        (&flow, &[n, 4]),
        (&camera_score, &[n]),
        (&frame, &[m]),
        (&track, &[m]),
        (&xy, &[m, POINTS, 2]),
        (&z, &[m, POINTS]),
        (&score, &[m, POINTS]),
        (&boxes, &[m, 4]),
        (&size, &[2]),
    ];
    if shapes.iter().any(|(array, shape)| array.shape != *shape) {
        return None;
    }
    let fours = |array: &Array| array.floats().as_chunks::<4>().0.to_vec();
    let each = |array: &Array| array.floats().as_chunks::<POINTS>().0.to_vec();
    let [high, wide] = size.floats().try_into().ok()?;
    Some(Footage {
        t: t.floats(),
        size: [high, wide],
        shot: shot.floats(),
        flow: fours(&flow),
        camera_score: camera_score.floats(),
        frame: frame.floats(),
        track: track.floats(),
        xy: xy.floats().as_chunks::<2>().0.as_chunks::<POINTS>().0.to_vec(),
        z: each(&z),
        score: each(&score),
        boxes: fours(&boxes),
    })
}

/// The numbers of the tracks of an archive, each once, in order; and how Python writes one.
struct Tracks {
    kind: char,
    numbers: Vec<f64>,
}

impl Tracks {
    fn of(array: Option<&Array>) -> Self {
        let Some(array) = array else { return Self { kind: 'f', numbers: Vec::new() } };
        let mut numbers = array.floats();
        numbers.sort_by(f64::total_cmp);
        numbers.dedup_by(|a, b| a == b || a.is_nan() && b.is_nan());
        Self { kind: array.kind(), numbers }
    }

    fn holds(&self, track: &str) -> bool {
        track.parse::<f64>().is_ok_and(|track| self.numbers.contains(&track))
    }

    fn told(&self) -> String {
        let one = |x: &f64| match self.kind {
            'b' => if *x == 0.0 { "False" } else { "True" }.to_owned(),
            'f' => num::float_str(*x),
            _ => format!("{x:.0}"),
        };
        self.numbers.iter().map(one).collect::<Vec<_>>().join(", ")
    }
}

/// A calibration as the request writes it, one or a list; it has been checked.
fn calibrations(told: Option<&Value>) -> Vec<Calibration> {
    let one = |of: &Value| Calibration {
        t: of.get("t").and_then(Value::as_f64),
        points: of.get("points").cloned(),
        homography: of.get("homography").cloned(),
    };
    match told {
        Some(Value::Array(list)) => list.iter().map(one).collect(),
        Some(told) => vec![one(told)],
        None => Vec::new(),
    }
}

/// By source which files it came from.
struct Files {
    archive: String,
    video: Option<String>,
}

fn items<'a>(of: &'a Value, key: &str) -> &'a [Value] {
    of.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn word<'a>(of: &'a Value, key: &str) -> &'a str {
    of.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// What `formation::recover` is given, and the files it came from.
fn sources(m: &Value, asked: &[Requested<'_>], blockers: &mut Blockers) -> (Vec<Source>, BTreeMap<String, Files>) {
    let members = m.get("roster").map_or(&[][..], |roster| items(roster, "members"));
    let sure = |who: &str, name: &str| {
        members
            .iter()
            .filter(|p| word(p, "id") == who)
            .flat_map(|p| items(p, "seen"))
            .any(|look| word(look, "source") == name && word(look, "certainty") == "confirmed")
    };
    let edition = word(m, "edition");
    let (mut out, mut files, mut seen) = (Vec::new(), BTreeMap::new(), Vec::<(String, &str)>::new());
    for s in asked {
        let name = s.id;
        let Some(own) = items(m, "sources").iter().find(|source| word(source, "id") == name) else { continue };
        let there = s.video.as_ref().is_some_and(|video| video.is_file());
        if s.video.is_some() && !there {
            blockers.add("source", "missing_video", name);
        }
        let performance = own.get("performance").filter(|p| !p.is_null());
        if word(own, "status") != "analysed" {
            blockers.add("source", "not_analysed", format!("{name}: {}", word(own, "status")));
            continue;
        }
        if performance.and_then(Value::as_str) != Some(edition) {
            let told = performance.filter(|p| value::truthy(p)).map_or_else(|| "not known which".to_owned(), value::str);
            blockers.add("source", "other_performance", format!("{name}: {told}"));
            continue;
        }
        let Some(offset) = own.get("offset").and_then(Value::as_f64) else {
            blockers.add("source", "not_laid_over", name);
            continue;
        };
        let Some(archive) = s.archive.as_ref().filter(|archive| archive.is_file()) else {
            let video = if there { "has still to be read" } else { "is missing, too" };
            blockers.add("source", "missing_archive", format!("{name}: the video {video}"));
            continue;
        };
        let (mark, arrays) = match loaded(archive) {
            Ok(loaded) => loaded,
            Err(why) => {
                blockers.add("source", "unreadable_archive", format!("{name}: {why}"));
                continue;
            }
        };
        if let Some((_, other)) = seen.iter().find(|(seen, _)| *seen == mark) {
            blockers.add("source", "same_archive", format!("{name} is {other}"));
            continue;
        }
        seen.push((mark.clone(), name));
        let video = s.video.as_ref().filter(|_| there).and_then(|video| video.file_name());
        files.insert(name.to_owned(), Files { archive: mark, video: video.map(|video| video.to_string_lossy().into_owned()) });
        let numbers = Tracks::of(arrays.get(5).and_then(Option::as_ref));
        let mut tracks = Vec::new();
        for (track, who) in &s.tracks {
            if !numbers.holds(track) {
                blockers.add("source", "unknown_track", format!("{name}: {track}, said to be {who}"));
            } else if !sure(who, name) {
                blockers.add("source", "unconfirmed_identity", format!("{name}: {track}, said to be {who}"));
            } else if let Ok(track) = track.parse() {
                tracks.push((track, (*who).to_owned()));
            }
        }
        if s.tracks.is_empty() {
            let told = numbers.told();
            let told = if told.is_empty() { "they, for nobody was found" } else { &told };
            blockers.add("source", "no_names", format!("{name}: who are {told}"));
        }
        out.push(Source {
            id: name.to_owned(),
            edition: Some(edition.to_owned()),
            kind: Some(word(own, "type").to_owned()),
            offset: Some(offset),
            tracks: Some(tracks),
            mirrored: s.mirrored,
            data: footage(arrays),
            calibration: calibrations(s.calibration),
        });
    }
    (out, files)
}

// ----------------------------------------------------------------- the candidate

/// What `stage_shots` keeps of what was recovered.
fn shown(recovered: &Recovered) -> stage_shots::Recovered<'_> {
    stage_shots::Recovered {
        fps: velody_logic::skeleton::FPS,
        frames: recovered.frames,
        edition: recovered.edition.as_deref(),
        camera: recovered.camera.as_ref().map(|camera| stage_shots::Rail {
            source: &camera.source,
            rail: &camera.rail,
            aim: &camera.aim,
            observed: &camera.observed,
        }),
        sources: recovered
            .sources
            .iter()
            .map(|s| stage_shots::Read {
                id: &s.id,
                kind: s.kind.as_deref(),
                geometry: s
                    .geometry
                    .iter()
                    .map(|g| stage_shots::Link { from: g.from, till: g.till, shot: g.shot, how: g.how, rms: g.rms, contacts: g.contacts })
                    .collect(),
            })
            .collect(),
        conflicts: recovered
            .conflicts
            .iter()
            .map(|c| stage_shots::Conflict {
                kind: &c.kind,
                source: &c.source,
                against: c.against.as_deref(),
                from: c.from,
                till: c.till,
                settled: c.settled,
            })
            .collect(),
        blockers: recovered
            .blockers
            .iter()
            .map(|b| stage_shots::Blocker { scope: b.scope, id: b.id.as_deref(), from: b.from, till: b.till, why: b.why })
            .collect(),
    }
}

/// `repr()` of an exception with these words, `str(KeyError)` being the key in quotes already.
fn exception(name: &str, words: &str) -> String {
    match name {
        "KeyError" => format!("KeyError({words})"),
        _ if words.is_empty() => format!("{name}()"),
        _ => format!("{name}({})", text::repr_str(words)),
    }
}

struct Candidate<'a> {
    home: &'a Path,
    database: &'a Path,
    manifest: &'a Manifest,
    told: &'a Value,
}

impl Candidate<'_> {
    /// The package, the independent reference and the moments of the camera.
    fn build(&self, request: &Value, recovered: &Recovered, report: &mut Map<String, Value>, blockers: &mut Blockers) -> Result<(), Wrong> {
        match scorebook::compose(self.told, recovered) {
            Ok(package) => match keep(self.home, "package", &package) {
                Ok(mark) => drop(report.insert("package".to_owned(), Value::String(mark))),
                Err(Wrong::Refused(why)) if why == "ValueError" => blockers.add("package", "not_composed", why),
                Err(wrong) => return Err(wrong),
            },
            Err(scorebook::Refused { name: "ValueError", words }) => blockers.add("package", "not_composed", words),
            Err(scorebook::Refused { name, words }) => return Err(Wrong::Fault(exception(name, &words))),
        }
        let marked = |key: &str| request.get(key).filter(|marked| value::truthy(marked));
        for key in ["sections", "views"] {
            if marked(key).is_none() {
                blockers.add("reference", format!("no_{key}"), "the operator has to mark them");
            }
        }
        // sections and views were written by hand
        if let (Some(sections), Some(views)) = (marked("sections"), marked("views")) {
            match scorebook::reference(self.told, recovered, sections, views) {
                Ok(reference) => {
                    let mark = keep(self.home, "reference", &reference)?;
                    report.insert("reference".to_owned(), Value::String(mark));
                }
                Err(scorebook::Refused {
                    name: name @ ("ValueError" | "Unusable" | "KeyError" | "TypeError" | "IndexError" | "AttributeError"),
                    words,
                }) => {
                    blockers.add("reference", "not_measured", exception(name, &words));
                }
                Err(scorebook::Refused { name, words }) => return Err(Wrong::Fault(exception(name, &words))),
            }
        }
        match Shots::new(self.database).record(self.manifest, &shown(recovered)) {
            Ok(shots) => {
                let shots = serde_json::to_value(shots).map_err(|wrong| Wrong::Fault(wrong.to_string()))?;
                report.insert("shots".to_owned(), shots);
            }
            Err(wrong) => {
                let (class, words) = wrong.as_python();
                if class != "ValueError" {
                    return Err(wrong.into());
                }
                blockers.add("camera", "not_recorded", exception(class, &words));
            }
        }
        Ok(())
    }
}

fn not_asked(why: String) -> Value {
    json!({"state": "refused", "blockers": [{"stage": "request", "rule": "refused", "what": why}]})
}

/// From a request to a candidate, or to the list of what is in its way; the answer is also written beside the candidate.
fn prepare(folder: &Path, request: &Value, source: &str, archives: &[(String, String)]) -> Result<Value, Wrong> {
    let folder = resolved(folder)?;
    if !folder.is_dir() {
        return Ok(not_asked(format!("{}: no folder", folder.display())));
    }
    let (manifest, asked) = match rules::asked(request, source, archives, |name| inside(&folder, name)) {
        Ok(asked) => asked,
        Err(wrong) => {
            return match Wrong::from(wrong) {
                Wrong::Refused(why) => Ok(not_asked(why)),
                fault @ Wrong::Fault(_) => Err(fault),
            };
        }
    };
    let m = request.get("manifest").ok_or_else(|| Wrong::Fault("KeyError: 'manifest'".to_owned()))?;
    let song = m.get("recording").ok_or_else(|| Wrong::Fault("KeyError: 'recording'".to_owned()))?;
    let (recording, edition) = manifest.key();
    let frames = song.get("frames").and_then(Value::as_i64).unwrap_or(0);
    let home = rules::home(&folder, recording, edition);
    let (ledger, database) = ledger()?;
    let kept = ledger.save(m, sys::wall_secs())?;
    let links: Vec<Value> = items(m, "sources")
        .iter()
        .map(|s| {
            let link = |key: &str| s.get(key).cloned().unwrap_or_default();
            json!({"id": link("id"), "type": link("type"), "status": link("status"), "where": link("where"), "origin": link("origin")})
        })
        .collect();
    let Value::Object(mut report) = json!({"recording": recording, "edition": edition, "revision": kept.revision,
        "manifest": kept.digest, "package": null, "reference": null, "gaps": [], "conflicts": [], "sources": [], "shots": null,
        "links": links})
    else {
        return Err(Wrong::Fault("no report".to_owned()));
    };
    let mut blockers = Blockers::default();
    let (given, files) = sources(m, &asked, &mut blockers);
    let cast: Vec<String> =
        m.get("roster").map_or(&[][..], |roster| items(roster, "members")).iter().map(|p| word(p, "id").to_owned()).collect();
    if given.is_empty() {
        blockers.add("source", "no_sources", "there is nothing to measure");
    } else if frames != 0 && !cast.is_empty() {
        // without them the ledger says so
        let recovered = formation::recover(given, &cast, frames).map_err(refused)?;
        let told = |value: Result<Value, serde_json::Error>| value.map_err(|wrong| Wrong::Fault(wrong.to_string()));
        report.insert("gaps".to_owned(), told(serde_json::to_value(&recovered.gaps))?);
        report.insert("conflicts".to_owned(), told(serde_json::to_value(&recovered.conflicts))?);
        let mut read_sources = told(serde_json::to_value(&recovered.sources))?;
        for source in read_sources.as_array_mut().into_iter().flatten() {
            let Value::Object(source) = source else { continue };
            let came = source.get("id").and_then(Value::as_str).and_then(|id| files.get(id));
            let came = came.ok_or_else(|| Wrong::Fault("KeyError".to_owned()))?;
            source.insert("archive".to_owned(), json!(came.archive));
            source.insert("video".to_owned(), json!(came.video));
        }
        report.insert("sources".to_owned(), read_sources);
        for b in &recovered.blockers {
            let what = match b.id.as_deref().filter(|id| !id.is_empty()) {
                Some(id) => format!("{} {id}", b.scope),
                None => b.scope.to_owned(),
            };
            blockers.within(b.why, what, b.from, b.till);
        }
        for c in recovered.conflicts.iter().filter(|c| c.settled == Some(false)) {
            let what = format!("{}: {}", c.source, c.members.join(", "));
            blockers.within(format!("conflict_{}", c.kind), what, c.from, c.till);
        }
        let candidate = Candidate { home: &home, database: &database, manifest: &manifest, told: m };
        candidate.build(request, &recovered, &mut report, &mut blockers)?;
    }
    for missing in ledger.missing(recording, edition)? {
        let time = missing.time.map(|time| (time.from, time.till));
        blockers.0.push(Blocker { stage: missing.stage, rule: missing.rule, what: missing.what, time });
    }
    let mut state = if blockers.0.iter().all(|b| WAITING.contains(&b.stage)) { "candidate" } else { "incomplete" };
    let mut track = Map::new();
    track.insert("id".to_owned(), json!(recording));
    track.insert("edition".to_owned(), json!(edition));
    track.insert("duration_ms".to_owned(), song.get("duration_ms").cloned().unwrap_or_default());
    if let Some(played) = ledger.playable(&track)
        && state == "candidate"
    {
        if report.get("package").and_then(Value::as_str) == Some(editions::digest(&played)?.as_str()) {
            state = "approved";
        } else {
            blockers.add("review", "not_reviewed", "another package of this edition is approved, not this one");
        }
    }
    report.insert("state".to_owned(), json!(state));
    report.insert("blockers".to_owned(), Value::Array(blockers.told()));
    let content = written(&Value::Object(report))?;
    write(&home.join("report.json"), &content)?; // last: it alone says which files belong together
    serde_json::from_str(&content).map_err(|wrong| Wrong::Fault(wrong.to_string()))
}

/// Has the candidate judged by what a rehearsal of it has measured. A pass is no approval.
fn review(folder: &Path, rendered: &str) -> Result<Value, Wrong> {
    let folder = resolved(folder)?;
    let shown = read(&folder, rendered)?.0;
    let named = |what: &str| {
        let value = shown.get(what).unwrap_or(&Value::Null);
        editions::nonempty(value, format_args!("{rendered}: {what}"))
    };
    let (recording, edition) = (named("recording")?, named("edition")?);
    let home = rules::home(&folder, recording, edition);
    let file = home.join("report.json");
    if matches!(&fs::metadata(&file), Err(wrong) if wrong.kind() == io::ErrorKind::NotFound) {
        return Err(refused(format!("nothing was prepared for {recording} {edition}")));
    }
    let report = read(&folder, &file.to_string_lossy())?.0;
    let held = |key: &str| report.get(key).ok_or_else(|| Wrong::Fault(format!("KeyError: '{key}'")));
    if !matches!(held("state")?.as_str(), Some("candidate" | "approved")) {
        let many = held("blockers")?.as_array().map_or(0, Vec::len);
        return Err(refused(format!("no candidate yet: {many} blockers")));
    }
    let (ledger, _) = ledger()?;
    let manifest = ledger.load(recording, edition)?.unwrap_or_default();
    if held("manifest")?.as_str() != Some(editions::digest(&manifest)?.as_str()) {
        return Err(refused("the manifest has changed since: prepare it again"));
    }
    if shown.get("package").unwrap_or(&Value::Null) != held("package")? {
        return Err(refused("the rehearsal was one of another package"));
    }
    let mark = |key: &str| held(key).map(value::str);
    let reference = kept(&folder, &home, "reference", &mark("reference")?)?;
    let package = kept(&folder, &home, "package", &mark("package")?)?;
    Ok(ledger.review(recording, edition, &reference, &shown, &package, compare, sys::wall_secs)?)
}

// ----------------------------------------------------------------- the command line

enum Asked {
    Prepare { folder: PathBuf, request: String, archive: Vec<String> },
    Review { folder: PathBuf, rendered: String },
}

fn parsed(args: &[OsString]) -> Option<Asked> {
    let (does, rest) = args.split_first()?;
    let text = |word: &OsString| word.to_str().map(str::to_owned);
    match does.to_str()? {
        "prepare" => {
            let (mut folder, mut request, mut archive) = (None, "request.json".to_owned(), Vec::new());
            let mut words = rest.iter();
            while let Some(word) = words.next() {
                match word.to_str() {
                    Some("--request") => request = text(words.next()?)?,
                    Some("--archive") => archive.push(text(words.next()?)?),
                    Some(word) if word.starts_with("--request=") => request = word.strip_prefix("--request=")?.to_owned(),
                    Some(word) if word.starts_with("--archive=") => archive.push(word.strip_prefix("--archive=")?.to_owned()),
                    Some(word) if word.starts_with('-') => return None,
                    _ if folder.is_none() => folder = Some(PathBuf::from(word)),
                    _ => return None,
                }
            }
            Some(Asked::Prepare { folder: folder?, request, archive })
        }
        "review" => match rest {
            [folder, rendered] => Some(Asked::Review { folder: folder.into(), rendered: text(rendered)? }),
            _ => None,
        },
        _ => None,
    }
}

/// The status and the answer.
fn run(asked: Asked) -> Result<(u8, Value), Wrong> {
    match asked {
        Asked::Prepare { folder, request, archive } => {
            let mut archives: Vec<(String, String)> = Vec::new();
            for one in &archive {
                let (name, file) = one.split_once('=').unwrap_or((one, ""));
                if file.is_empty() || archives.iter().any(|(known, _)| known == name) {
                    return Err(refused(format!("--archive {one}: not ID=FILE, or there twice")));
                }
                archives.push((name.to_owned(), file.to_owned()));
            }
            let (request, source) = read(&resolved(&folder)?, &request)?;
            let report = prepare(&folder, &request, &source, &archives)?;
            let status = match report.get("state").and_then(Value::as_str) {
                Some("refused") => 2,
                Some("incomplete") => 1,
                _ => 0,
            };
            Ok((status, report))
        }
        Asked::Review { folder, rendered } => {
            let mut result = review(&folder, &rendered)?;
            let passed = result.get("verdict").and_then(Value::as_str) == Some("pass");
            if let Value::Object(result) = &mut result {
                result.shift_remove("measures");
            }
            Ok((u8::from(!passed), result))
        }
    }
}

/// What importing `stage/common.py` does before anything is asked: the stage's folders are made.
fn stage_folders() -> Result<(), io::Error> {
    let data = std::env::var_os("CUE_DATA").map_or_else(|| sys::home_dir().join(".local/share/velody/stage"), PathBuf::from);
    for folder in ["materials", "tiles", "recordings"] {
        fs::create_dir_all(data.join(folder))?;
    }
    fs::create_dir_all(sys::home_dir().join(".local/share/velody/songs/stage"))
}

pub(crate) async fn main(args: &[OsString]) -> ExitCode {
    if let Err(wrong) = stage_folders() {
        sys::report(format_args!("premium-build: {wrong}"));
        return ExitCode::FAILURE;
    }
    let Some(asked) = parsed(args) else {
        sys::report(format_args!("{USAGE}"));
        return ExitCode::from(2);
    };
    let (status, told) = match run(asked) {
        Ok(done) => done,
        Err(Wrong::Refused(why)) => (2, not_asked(why)),
        Err(Wrong::Fault(why)) => {
            sys::report(format_args!("premium-build: {why}"));
            return ExitCode::FAILURE;
        }
    };
    match say(format_args!("{}", num::json_dumps_indented(&told, 1))) {
        Ok(()) => ExitCode::from(status),
        Err(wrong) => {
            sys::report(format_args!("premium-build: {wrong}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_distinguish_wide_integers_from_equal_floats_and_quoted_digits() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path().to_owned();
        let whole = "10000000000000000000000001";
        let manifest = r#"{"version":1,"edition":"one","recording":{"id":"one","title":"t","artist":"a","frames":30,"duration_ms":1000},"sources":[],"roster":{"version":1,"sources":[],"members":[]},"roles":[],"instrumental":[],"coverage":{"voice":[],"dance":[],"camera":[],"centre":[]},"facts":[]}"#;
        for (old, new, why) in [
            ("\"version\":1", format!("\"version\":{whole}"), format!("manifest: version {whole}")),
            ("\"frames\":30", format!("\"frames\":-{whole}"), format!("recording: 1000 ms are not -{whole} frames")),
            (
                "\"instrumental\":[]",
                format!(r#""instrumental":[{{"from":1e25,"till":{whole},"sources":[]}}]"#),
                format!("instrumental: 1e+25 to {whole} is no time of the recording"),
            ),
            (
                "\"facts\":[]",
                format!(r#""facts":[{{"text":"a","sources":["{whole}",1e25,{whole}]}}]"#),
                format!("fact: ['{whole}', 1e+25, {whole}] is unknown or there twice"),
            ),
        ] {
            let m = manifest.replacen(old, &new, 1);
            let body = format!(r#"{{"discover":1e25,"manifest":{m},"sources":[]}}"#);
            sys::replace_file_unsynced(&folder.join("request.json"), 0o600, body.as_bytes())?;
            let result = run(Asked::Prepare { folder: folder.clone(), request: "request.json".into(), archive: vec![] });
            assert_eq!(result.unwrap(), (2, json!({"state":"refused","blockers":[{"stage":"request","rule":"refused","what":why}]})));
        }
        Ok(())
    }
}
