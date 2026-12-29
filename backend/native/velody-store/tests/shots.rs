//! Python and Rust share the shot rows. Only file and SQLite failures have a fallback.

use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::time::SystemTime;
use velody_logic::stage_shots::RULES;
use velody_store::shots::Shots;
use velody_store::songs::{Indexed, Library};
use velody_store::{Error, db};

const ID: &str = "paperboat_1";
const OBJECT: &str = "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)";
const ARRAY: &str = "Expecting value: line 1 column 2 (char 1)";

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn dance(path: &Path, seconds: Value) -> Result {
    let mut file = File::create(path)?;
    let head = json!({"version": 1, "song": {"id": ID, "title": "Paper Boats", "artist": "Test Choir", "seconds": seconds}});
    writeln!(file, "{head}\n{{}}")?;
    serde_json::to_writer(&file, [0; 68].as_slice())?;
    file.set_modified(SystemTime::UNIX_EPOCH)?;
    Ok(())
}

/// Index a real dance file, then supply the current sample as another writer would.
fn sampled(path: &Path, file: &Path) -> Result<(Shots, Connection)> {
    dance(file, json!(30))?;
    let shots = Shots::new(path);
    assert_eq!(shots.framing(file)?.state, "no points");
    let db = db::connect(path)?;
    db.execute(r#"INSERT INTO shot_sampled SELECT recording, ? || ' ' || stamp, '{"gap": 1}' FROM dances"#, [RULES])?;
    db.execute(
        r#"INSERT INTO shot_framing VALUES (?, 'subject-framing', 100, 250, 'size', 'hall', 0.5, 1, '{"size":1}', '{"size":2}', 0.9)"#,
        [ID],
    )?;
    Ok((shots, db))
}

fn json_error(error: Error, message: &str) {
    assert!(matches!(error, Error::Json(_)), "{error:?}");
    assert_eq!(error.as_python(), ("JSONDecodeError", message.to_owned()));
}

#[test]
fn unreadable_refusals_are_not_an_unsaved_sample() -> Result {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("paperboat_1.jsonl");
    let (shots, db) = sampled(&dir.path().join("library.db"), &file)?;
    let current = shots.framing(&file)?;
    assert_eq!(current.state, "unchanged");
    assert_eq!(current.refused, json!({"gap": 1}));
    db.execute("UPDATE shot_sampled SET refused = '{'", [])?;
    json_error(shots.framing(&file).unwrap_err(), OBJECT);
    Ok(())
}

#[test]
fn a_broken_window_is_reported_by_subject_and_framing() -> Result {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("paperboat_1.jsonl");
    let path = dir.path().join("library.db");
    let (shots, db) = sampled(&path, &file)?;
    let track = Library::new(&path).recording(ID)?.ok_or("no recording")?.track();
    let windows = shots.subject(&track)?;
    assert_eq!(windows[0].before, json!({"size": 1}));
    assert_eq!(windows[0].after, json!({"size": 2}));
    for (before, after, why) in [("{", "{}", OBJECT), ("{}", "[", ARRAY)] {
        db.execute("UPDATE shot_framing SET before = ?, after = ?", [before, after])?;
        json_error(shots.subject(&track).unwrap_err(), why);
        json_error(shots.framing(&file).unwrap_err(), why);
    }
    // On a cache hit Python reads the windows before it decodes the refusals.
    db.execute("UPDATE shot_sampled SET refused = '{'", [])?;
    json_error(shots.framing(&file).unwrap_err(), ARRAY);
    Ok(())
}

#[test]
fn camera_reports_bad_json_only_for_the_rows_requested() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("library.db");
    let db = db::connect(&path)?;
    let shots = Shots::new(&path);
    assert!(shots.camera(ID, "first", true)?.is_empty());
    db.execute("INSERT INTO shot_camera VALUES (?, 'first', 0, 1, 'cut', 'hall', 'wide', 0, 'null', '[1]', 1, 0, 'conflict')", [ID])?;
    let windows = shots.camera(ID, "first", true)?;
    assert_eq!(windows[0].before, Value::Null);
    assert_eq!(windows[0].after, json!([1]));
    for (before, after, why) in [("{", "null", OBJECT), ("null", "[", ARRAY)] {
        db.execute("UPDATE shot_camera SET before = ?, after = ?", [before, after])?;
        assert!(shots.camera(ID, "first", false)?.is_empty());
        json_error(shots.camera(ID, "first", true).unwrap_err(), why);
    }
    Ok(())
}

#[test]
fn a_bad_duration_cannot_erase_a_previous_sample() -> Result {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("paperboat_1.jsonl");
    let (shots, _db) = sampled(&dir.path().join("library.db"), &file)?;
    dance(&file, json!({"value": 30}))?;
    let why = shots.framing(&file).unwrap_err();
    assert_eq!(why.as_python(), ("TypeError", "unsupported operand type(s) for *: 'dict' and 'int'".to_owned()));
    dance(&file, json!(30))?;
    let restored = shots.framing(&file)?;
    assert_eq!(restored.state, "unchanged");
    assert_eq!(restored.refused, json!({"gap": 1}));
    assert_eq!(restored.windows[0].after, json!({"size": 2}));
    Ok(())
}

#[test]
fn missing_or_repeatable_seconds_still_allow_framing() -> Result {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("paperboat_1.jsonl");
    let shots = Shots::new(&dir.path().join("library.db"));
    for seconds in [json!(null), json!({}), json!([]), json!("unknown"), json!([1]), json!(true), json!(12.5)] {
        dance(&file, seconds)?;
        assert_eq!(serde_json::to_value(shots.framing(&file)?)?, json!({"state": "no points", "windows": [], "refused": {}}));
    }
    Ok(())
}

#[test]
fn sqlite_failure_still_falls_back_for_framing_and_subject() -> Result {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("paperboat_1.jsonl");
    let path = dir.path().join("library.db");
    let (shots, db) = sampled(&path, &file)?;
    let track = Library::new(&path).recording(ID)?.ok_or("no recording")?.track();
    drop(db);
    File::create(&path)?.write_all(b"not a database")?;
    assert!(matches!(shots.camera(ID, "first", true), Err(Error::Sql(_))));
    assert_eq!(shots.framing(&file)?.state, "unsaved");
    assert!(shots.subject(&track)?.is_empty());
    Ok(())
}

#[test]
fn sampling_needs_every_member_but_the_index_needs_only_the_points() -> Result {
    // NumPy wrote eleven frames at 50 ms intervals. Only the two shoulders score 100, stored column first.
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("paperboat_1.jsonl");
    let points = file.with_extension("keypoints.npz");
    let path = dir.path().join("library.db");
    let library = Library::new(&path);
    let shots = Shots::new(&path);
    let head = json!({"version":1, "song":{"id":ID,"title":"Paper Boats","artist":"Test Choir","seconds":30},
        "videos":[{"id":"hall","offset":0}], "parts":[{"counts":1,"places":[{"at":0,"why":"seen"}]}]});
    let mut dance = File::create(&file)?;
    writeln!(dance, "{head}\n{{}}")?;
    serde_json::to_writer(&dance, [0; 68].as_slice())?;
    drop(dance);
    let good = include_bytes!("points/column.npz");
    let sample = json!({"state":"sampled", "windows":[], "refused":{}});
    let empty = json!({"state":"no points", "windows":[], "refused":{}});
    File::create(&points)?.write_all(good)?;
    assert_eq!(library.index_dance(&file)?, Indexed::Indexed);
    assert_eq!(serde_json::to_value(shots.framing(&file)?)?, sample);
    assert_eq!(shots.framing(&file)?.state, "unchanged");
    let db = db::connect(&path)?;
    let stamp = || db.query_row("SELECT COUNT(*) FROM shot_sampled WHERE recording = ?", [ID], |row| row.get::<_, i64>(0));
    assert_eq!(stamp()?, 1);
    // The extra member holds a Python object, which NumPy refuses without loading its pickle.
    File::create(&points)?.write_all(include_bytes!("points/unreadable.npz"))?;
    assert_eq!(library.index_dance(&file)?, Indexed::Indexed);
    assert_eq!(serde_json::to_value(shots.framing(&file)?)?, empty);
    assert_eq!(stamp()?, 0);
    for bad in [include_bytes!("points/missing.npz").as_slice(), good.split_at(good.len().saturating_sub(22)).0] {
        File::create(&points)?.write_all(bad)?;
        assert_eq!(library.index_dance(&file)?, Indexed::MalformedPoints);
        assert_eq!(serde_json::to_value(shots.framing(&file)?)?, empty);
    }
    Ok(())
}
