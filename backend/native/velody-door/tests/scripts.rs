//! The kept scripts of the stores (`scripts/STORE.jsonl`): the door answers each as Python did and leaves the same rows.
//! They are written by the judge (`store.py keep`), with the clock of Seoul.
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, io};

struct Folder(PathBuf);

impl Folder {
    fn new(nth: usize) -> io::Result<Self> {
        let path = env::temp_dir().join(format!("velody-door-scripts-{}-{nth}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

#[expect(clippy::disallowed_methods, reason = "a test that waits for its own program")]
fn door(line: &Path) -> io::Result<Value> {
    let done = Command::new(env!("CARGO_BIN_EXE_velody-door")).env("TZ", "Asia/Seoul").stdin(fs::File::open(line)?).output()?;
    if !done.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&done.stderr).into_owned()));
    }
    Ok(serde_json::from_slice(&done.stdout)?)
}

/// Every table of a database: the names of its columns, then its rows. What was never made has none.
fn tables(path: &Path, order: &str) -> Result<Value, Box<dyn std::error::Error>> {
    if !path.exists() {
        return Ok(json!({}));
    }
    let db = velody_store::db::connect(path)?;
    let mut names = db.prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?;
    let names: Vec<String> = names.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?;
    let mut all = Map::new();
    for name in names {
        let mut select = db.prepare(&format!("SELECT * FROM {name} ORDER BY {order}"))?;
        let columns: Vec<Value> = select.column_names().map(Value::from).collect();
        let width = columns.len();
        let mut rows = vec![Value::Array(columns)];
        let mut found = select.query([])?;
        while let Some(row) = found.next()? {
            let mut cells = Vec::with_capacity(width);
            for at in 0..width {
                cells.push(match row.get_ref(at)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(number) => number.into(),
                    ValueRef::Real(number) => number.into(),
                    text @ ValueRef::Text(_) => text.as_str()?.into(),
                    // As the judge writes them down, in hexadecimal.
                    ValueRef::Blob(bytes) => bytes.iter().map(|b| format!("{b:02x}")).collect::<String>().into(),
                });
            }
            rows.push(Value::Array(cells));
        }
        all.insert(name, Value::Array(rows));
    }
    Ok(Value::Object(all))
}

/// The files of a folder and their bytes, as the judge writes down what the files of access are left as.
fn files(folder: &Path) -> io::Result<String> {
    let mut all = std::collections::BTreeMap::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.path().is_file() && !entry.path().is_symlink() {
            let bytes: String = fs::read(entry.path())?.iter().map(|b| format!("{b:02x}")).collect();
            all.insert(entry.file_name().to_string_lossy().into_owned(), Value::from(bytes));
        }
    }
    Ok(velody_logic::py::num::json_dumps(&Value::Object(all.into_iter().collect()), false, false, false))
}

#[test]
fn guard_every_kept_script_is_answered_and_left_as_before() -> Result<(), Box<dyn std::error::Error>> {
    let mut nth = 0_usize;
    for entry in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts"))? {
        let file = entry?.path();
        for (number, line) in fs::read_to_string(&file)?.lines().enumerate() {
            nth = nth.saturating_add(1);
            let here = format!("{}:{}", file.display(), number.saturating_add(1));
            let kept: Value = serde_json::from_str(line)?;
            let folder = Folder::new(nth)?;
            let asked = folder.0.join("line");
            fs::File::create(&asked).and_then(|out| {
                Ok(serde_json::to_writer(out, &json!({"store": kept["store"], "folder": folder.0, "calls": kept["calls"]}))?)
            })?;
            let said = door(&asked)?;
            // Each run has a folder of another name.
            let own = folder.0.to_str().ok_or("a folder with no name")?;
            let said: Value = serde_json::from_str(&said.to_string().replace(own, "$F"))?;
            // As text, for the order of the keys is part of an answer.
            let (is, was) =
                (said["got"].as_array().ok_or_else(|| format!("{here}: {said}"))?, kept["answers"].as_array().ok_or("no answers")?);
            assert_eq!(is.len(), was.len(), "{here}");
            for (call, (is, was)) in is.iter().zip(was).enumerate() {
                // Python's own exceptions are told apart by their names, its words for them are not ours to say.
                let pythons = ["ValueError", "TypeError", "KeyError", "AttributeError", "OSError"];
                let of_the_files = ["PermissionError", "IsADirectoryError", "FileNotFoundError", "UnicodeDecodeError"];
                if pythons.iter().chain(&of_the_files).any(|own| is["raises"] == *own) {
                    assert_eq!(is["raises"], was["raises"], "{here}, call {call}");
                } else {
                    assert_eq!(is.to_string(), was.to_string(), "{here}, call {call}: {}", kept["calls"][call]);
                }
            }
            let database = match kept["store"].as_str() {
                Some("support_store") => "velody/support.db",
                Some("context_monitor" | "rex_observer") => "velody/context.db",
                Some("memory") => "velody/memory.db",
                Some("song_library") => "velody/library.db",
                Some("editions") => "velody/editions.db",
                Some("tile_index") => "velody/index.db",
                Some("recall") => "velody/recall.db",
                Some("growth") => "velody/growth.json",
                Some("means") => "velody/means.json",
                Some("stage_shots") => "velody/library.db",
                Some("dances") => "velody/catalog.json",
                Some("access") => "velody/gateway.token",
                _ => return Err(format!("{here}: unknown store").into()),
            };
            let file = folder.0.join(database);
            // tiles are written down in the order their folder lists them, which is the file system's
            let (order, mut wanted) = (if kept["store"] == "tile_index" { "name" } else { "rowid" }, kept["tables"].clone());
            if let Some([_names, rows @ ..]) = wanted.get_mut("tiles").and_then(Value::as_array_mut).map(Vec::as_mut_slice) {
                rows.sort_by_key(|row| row[0].as_str().map(str::to_owned));
            }
            // a store that is one JSON file is left as its words
            // the judge writes down the files of access only where there is a token
            let left = if database.ends_with(".token") {
                if file.is_file() { json!({"file": [files(&folder.0.join("velody"))?]}) } else { json!({}) }
            } else if database.ends_with(".json") {
                json!({"file": [if file.is_file() { fs::read_to_string(&file)? } else { String::new() }]})
            } else {
                tables(&file, order)?
            };
            assert_eq!(left.to_string().replace(own, "$F"), wanted.to_string(), "{here}");
        }
    }
    assert!(nth > 0, "no script is kept");
    Ok(())
}
