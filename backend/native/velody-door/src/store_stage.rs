//! The calls of the song library and of the premium ledger in a store script. Beside the methods: `file` lays a file beside the
//! database (without `b64` it takes it away) with the time of its last change, as the judge does for Python.

use crate::args::{NotAsked, base64, unbase64, value};
use crate::store::{Said, each};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime};
use velody_logic::song_library::{self as rules, About, Track};
use velody_pil::decode::decode;
use velody_store::Error;
use velody_store::editions::{Compared, Ledger};
use velody_store::songs::{Library, NoRelease, Unfetched, find_release, is_cover, webp};

#[derive(Deserialize)]
pub(crate) struct Laid {
    path: String,
    #[serde(default)]
    b64: Option<String>,
    /// Nanoseconds since 1970.
    #[serde(default)]
    mtime: u64,
}

/// What the judge lays beside the database.
fn lay(folder: &Path, file: &Laid) -> Said {
    let done = || -> std::io::Result<()> {
        let at = folder.join(&file.path);
        let Some(content) = &file.b64 else { return fs::remove_file(at) };
        if let Some(parent) = at.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut laid = fs::File::create(at)?;
        laid.write_all(&unbase64(content).ok_or_else(|| std::io::Error::other("not base64"))?)?;
        laid.set_modified(SystemTime::UNIX_EPOCH + Duration::from_nanos(file.mtime))
    };
    done().map_err(Error::from).map(|()| Value::Null).into()
}

fn bytes(text: &str) -> Result<Vec<u8>, NotAsked> {
    unbase64(text).ok_or_else(|| NotAsked("not base64".to_owned()))
}

/// What the shop answers to one request.
#[derive(Deserialize)]
struct Answered {
    #[serde(default)]
    b64: Option<String>,
    #[serde(default)]
    code: Option<u16>,
    #[serde(default)]
    again: bool,
}

#[derive(Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
enum Songs {
    File(Laid),
    Recording { track_id: String },
    Remember { track: Value, lines: Value, verified: bool, source: String, now: f64 },
    Offered { track: Value },
    Lines { track: Value },
    Dance { track: Value },
    Release { track: Value },
    IndexDance { file: String },
    KeepRelease { track: Value, about: About, image: String },
    WithoutAlbum {},
    Entry { row: Value },
    Webp { image: String },
    IsCover { image: String },
    FindRelease { track: Value, shop: VecDeque<Answered> },
}

/// `find_release` with a shop that answers from the script: what was found, what was asked and how long was waited.
fn found_release(track: &Track, mut shop: VecDeque<Answered>) -> Said {
    let (mut asked, mut slept) = (Vec::new(), Vec::new());
    let found = find_release(
        track,
        |url, timeout, limit| {
            asked.push(json!([url, timeout.as_secs(), limit]));
            let answered = shop.pop_front();
            let refused = |code, again| Unfetched { code, why: "nobody answers".to_owned(), again };
            match answered {
                Some(Answered { b64: Some(body), .. }) => unbase64(&body).ok_or_else(|| refused(None, false)),
                Some(Answered { code, again, .. }) => Err(refused(code, again)),
                None => Err(refused(None, true)),
            }
        },
        |pause| slept.push(pause.as_secs()),
    );
    let found = match found {
        Ok(found) => found.map(|(about, image)| (about, base64(&image))),
        Err(NoRelease::Unfetched(why)) => return Said::Refused(if why.again { "OSError" } else { "ValueError" }, why.why),
        Err(NoRelease::Picture(why)) => return Said::Refused("OSError", why.to_string()),
        Err(NoRelease::Answer(Error::Json(why))) => return Said::Refused("ValueError", why.to_string()),
        Err(NoRelease::Answer(why)) => return Said::Failed(why),
    };
    Said::Got(value(json!({"found": found, "asked": asked, "slept": slept})))
}

fn songs(library: &mut Library, folder: &Path, call: Songs) -> Said {
    let track_of = |track: &Value| Track::of(track).ok_or_else(|| Said::Refused("AttributeError", String::new()));
    macro_rules! track {
        ($track:expr) => {
            match track_of(&$track) {
                Ok(track) => track,
                Err(refused) => return refused,
            }
        };
    }
    match call {
        Songs::File(file) => lay(folder, &file),
        Songs::Recording { track_id } => library.recording(&track_id).into(),
        Songs::Remember { track, lines, verified, source, now } => library.remember(&track!(track), &lines, verified, &source, now).into(),
        Songs::Offered { track } => library.offered(&track!(track)).into(),
        Songs::Lines { track } => library.lines(&track!(track)).into(),
        Songs::Dance { track } => library.dance(&track!(track)).into(),
        Songs::Release { track } => library
            .release(&track!(track))
            .map(|kept| {
                kept.map(|kept| {
                    let a = &kept.about;
                    json!({"title": a.title, "artist": a.artist, "album": a.album, "released": a.released, "seconds": a.seconds,
                        "link": a.link, "image": base64(&kept.image)})
                })
            })
            .into(),
        Songs::IndexDance { file } => library.index_dance(&folder.join(file)).into(),
        Songs::KeepRelease { track, about, image } => match bytes(&image) {
            Ok(image) => library.keep_release(&track!(track), &about, &image).into(),
            Err(no) => Said::Got(Err(no)),
        },
        Songs::WithoutAlbum {} => library.without_album().into(),
        Songs::Entry { row } => rules::entry(&row).map_err(Error::from).into(),
        Songs::Webp { image } => match bytes(&image).map(|image| decode(&image).and_then(|picture| webp(&picture))) {
            Ok(Ok(small)) => Said::Got(value(base64(&small))),
            Ok(Err(why)) => Said::Refused("OSError", why.to_string()),
            Err(no) => Said::Got(Err(no)),
        },
        Songs::IsCover { image } => Said::Got(bytes(&image).and_then(|image| value(is_cover(&image)))),
        Songs::FindRelease { track, shop } => found_release(&track!(track), shop),
    }
}

#[derive(Deserialize)]
struct Judged {
    verdict: String,
    issues: Vec<Value>,
    measures: Vec<Value>,
}

#[derive(Deserialize)]
struct Reviewed {
    recording: String,
    edition: String,
    reference: Value,
    rendered: Value,
    package: Value,
    judged: Judged,
    now: f64,
}

#[derive(Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
enum Editions {
    File(Laid),
    Renderer {},
    Save {
        manifest: Value,
        now: f64,
    },
    Load {
        recording: String,
        edition: String,
    },
    Missing {
        recording: String,
        edition: String,
    },
    Review(Box<Reviewed>),
    /// `nth`: the review of this place among all that were kept.
    Approve {
        recording: String,
        edition: String,
        nth: i64,
        now: f64,
    },
    Playable {
        track: Map<String, Value>,
    },
}

/// The digest of a kept review, as the judge takes it from Python's file; `no-such` when there is none.
fn review_digest(path: &Path, nth: i64) -> String {
    velody_store::db::connect(path)
        .ok()
        .and_then(|db| {
            db.query_row(
                "SELECT digest FROM premium_reviews ORDER BY id LIMIT 1 OFFSET ?1 % max(1, (SELECT COUNT(*) FROM premium_reviews))",
                [nth],
                |row| row.get(0),
            )
            .ok()
        })
        .unwrap_or_else(|| "no-such".to_owned())
}

fn editions(ledger: &mut Ledger, folder: &Path, path: &Path, call: Editions) -> Said {
    match call {
        Editions::File(file) => lay(folder, &file),
        Editions::Renderer {} => ledger.renderer().into(),
        Editions::Save { manifest, now } => ledger.save(&manifest, now).into(),
        Editions::Load { recording, edition } => ledger.load(&recording, &edition).into(),
        Editions::Missing { recording, edition } => ledger.missing(&recording, &edition).into(),
        Editions::Review(call) => {
            let Reviewed { recording, edition, reference, rendered, package, judged, now } = *call;
            let compared = Compared { verdict: judged.verdict, issues: judged.issues, measures: judged.measures };
            ledger.review(&recording, &edition, &reference, &rendered, &package, |_, _| compared, || now).into()
        }
        Editions::Approve { recording, edition, nth, now } => {
            // A database that is not there yet is not made by the look for a digest.
            let digest = if path.is_file() { review_digest(path, nth) } else { "no-such".to_owned() };
            ledger.approve(&recording, &edition, &digest, now).into()
        }
        Editions::Playable { track } => Said::Got(value(ledger.playable(&track))),
    }
}

/// A script of one of the two stores, on the files in `folder`.
pub(crate) fn script(store: &str, folder: &Path, calls: &[Value]) -> Option<Result<Value, NotAsked>> {
    match store {
        "song_library" => {
            Some(each(calls, &folder.join("library.db"), |path| Ok(Library::new(path)), |library, call| songs(library, folder, call)))
        }
        "editions" => {
            let path = folder.join("editions.db");
            Some(each(
                calls,
                &path,
                |path| Ok(Ledger::new(path, &folder.join("web"), 2)),
                |ledger, call| editions(ledger, folder, &path, call),
            ))
        }
        _ => None,
    }
}
