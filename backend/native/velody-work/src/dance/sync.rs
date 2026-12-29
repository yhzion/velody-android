//! What `backend/stage/dance_sync.py` does with ffmpeg, files and the ear. The reckoning is `velody_logic::dance_sync`.
//!
//! `velody-work dance-sync [folder of dances]` learns anew how dancers move with music, each song judged by what the others
//! taught, shows how well it tells a dance that was shifted on purpose, and keeps it (`dance_sync.npz`).

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;
use velody_logic::dance_sync::{Beats, Danced, Judged, Song, Table, Unlearned, bands, judged, learn};
use velody_logic::series::V3;
use velody_logic::skeleton::{self, Body, Lengths, ROW, Turns};
use velody_logic::sys;
use velody_out::run::{
    CollectSpec, Collected, CommandSpec, EnvSpec, HelperAsk, HelperSpec, JsonHelper, OnTimeout, OutError, OutputData, ReplyFraming, collect,
};
use velody_store::npz;

/// Samples a second of the sound that is laid.
const RATE: &str = "11025";
/// The listener's own interpreter and models, under his home; `align.py` says how they get there.
const EAR: &str = ".local/share/velody/ear";
const RECORDINGS: &str = ".local/share/velody/music";
const EAR_PATIENCE: Duration = Duration::from_secs(90);

/// What the Python raises: its class and its words.
#[derive(Debug)]
pub struct Failed {
    pub name: &'static str,
    pub words: String,
}

impl Failed {
    fn new(name: &'static str, words: impl fmt::Display) -> Self {
        Self { name, words: words.to_string() }
    }
}

impl fmt::Display for Failed {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{}: {}", self.name, self.words)
    }
}

impl std::error::Error for Failed {}

impl From<io::Error> for Failed {
    fn from(wrong: io::Error) -> Self {
        Failed::new("OSError", wrong)
    }
}

async fn run(argv: Vec<OsString>, seconds: u64) -> Result<Collected, Failed> {
    let spec = CollectSpec {
        command: CommandSpec { argv, ..CommandSpec::default() },
        timeout: Some(Duration::from_secs(seconds)),
        ..CollectSpec::default()
    };
    collect(&spec).await.map_err(|wrong| {
        let slow = matches!(wrong.kind(), velody_out::run::OutError::Timeout { .. });
        Failed::new(if slow { "TimeoutExpired" } else { "OSError" }, &wrong)
    })
}

fn bytes(data: Option<OutputData>) -> Vec<u8> {
    match data {
        Some(OutputData::Bytes(bytes) | OutputData::OsBytes(bytes)) => bytes,
        Some(OutputData::Text(text)) => text.into_bytes(),
        None => Vec::new(),
    }
}

fn words<const N: usize>(words: [&str; N]) -> Vec<OsString> {
    words.iter().map(OsString::from).collect()
}

/// The sound of a file, one channel, 11025 a second.
///
/// # Errors
/// When `ffmpeg` cannot read it.
pub async fn wave(path: &Path) -> Result<Vec<f32>, Failed> {
    let mut argv = words(["ffmpeg", "-v", "error", "-i"]);
    argv.push(path.into());
    argv.extend(words(["-ac", "1", "-ar", RATE, "-f", "f32le", "-"]));
    let done = run(argv, 300).await?;
    if !done.exit.ok() {
        let status = done.exit.python_rc();
        return Err(Failed::new("CalledProcessError", format_args!("ffmpeg returned non-zero exit status {status}.")));
    }
    let raw = bytes(done.stdout);
    let (samples, rest) = raw.as_chunks::<4>();
    if !rest.is_empty() {
        return Err(Failed::new("ValueError", "buffer size must be a multiple of element size"));
    }
    Ok(samples.iter().map(|&b| f32::from_le_bytes(b)).collect())
}

/// The second at which the sound ("a") or the pictures ("v") of a file begin; players keep to that, and who only decodes it does
/// not hear of it. 0 where `ffprobe` tells none.
///
/// # Errors
/// When `ffprobe` does not run, or writes what is no text.
pub async fn begins(path: &Path, kind: &str) -> Result<f64, Failed> {
    let mut argv = words(["ffprobe", "-v", "error", "-select_streams"]);
    argv.push(format!("{kind}:0").into());
    argv.extend(words(["-show_entries", "stream=start_time", "-of", "csv=p=0"]));
    argv.push(path.into());
    let said = String::from_utf8(bytes(run(argv, 60).await?.stdout)).map_err(|wrong| Failed::new("UnicodeDecodeError", wrong))?;
    let first = velody_logic::py::text::split(&said).first().copied().and_then(|word| word.parse().ok());
    Ok(first.unwrap_or(0.0))
}

/// The way of moving that was learned, from `dance_sync.npz`.
///
/// # Errors
/// When the file is not there or holds no `way` of rows and columns.
pub fn learned(path: &Path) -> Result<Table<f64>, Failed> {
    let file = fs::read(path)?;
    let way = npz::read(&file, "way").map_err(|why| match why {
        npz::Unread::Missing => Failed::new("KeyError", "'way is not a file in the archive'"),
        npz::Unread::Damaged => Failed::new("BadZipFile", "Bad CRC-32 for file 'way.npy'"),
        npz::Unread::NotZip if file.is_empty() => Failed::new("EOFError", "No data left in file"),
        npz::Unread::NotZip => Failed::new("BadZipFile", "File is not a zip file"),
        npz::Unread::Objects => Failed::new("ValueError", "Object arrays cannot be loaded when allow_pickle=False"),
        npz::Unread::Strange => Failed::new("ValueError", "way is no table"),
    })?;
    let &[_, width] = way.shape.as_slice() else { return Err(Failed::new("ValueError", "way is no table")) };
    Ok(Table { width, data: way.floats() })
}

/// `np.savez_compressed(path, way=(way / np.abs(way).max()).astype(np.float16))`
fn keep(path: &Path, way: &Table<f64>) -> Result<(), Failed> {
    let most = way.data.iter().fold(0.0, |most, v| velody_logic::series::maximum(most, v.abs()));
    let halves = way.data.iter().map(|v| npz::Half(npz::half(v / most)));
    let array = npz::Named::new("way", &[way.rows(), way.width], halves)?;
    let mut file = io::BufWriter::new(fs::File::create(path)?);
    npz::save(&mut file, &[array])?;
    file.flush()?;
    Ok(())
}

fn ragged() -> Failed {
    Failed::new("ValueError", "setting an array element with a sequence")
}

/// NumPy converts the cells before deciding whether the result is a table of the expected width.
fn numeric(row: &Value, shape: &mut Vec<usize>, cells: &mut Vec<f64>) -> Result<(), Failed> {
    match row {
        Value::Array(items) => {
            shape.push(items.len());
            let depth = shape.len();
            let mut dimensions: Option<Vec<usize>> = None;
            for item in items {
                shape.truncate(depth);
                numeric(item, shape, cells)?;
                let inner = shape.get(depth..).ok_or_else(ragged)?;
                if dimensions.get_or_insert_with(|| inner.to_vec()) != inner {
                    return Err(ragged());
                }
            }
        }
        Value::Object(_) => return Err(Failed::new("TypeError", "float() argument must be a string or a real number, not 'dict'")),
        Value::String(text) => cells.push(velody_logic::py::num::float_of(text).map_err(|why| Failed::new("ValueError", why))?),
        Value::Null => cells.push(f64::NAN),
        Value::Number(_) | Value::Bool(_) => cells.push(velody_logic::py::value::number(row).ok_or_else(ragged)?),
    }
    Ok(())
}

/// A dance as it is kept (`skeleton.read`): its head with what its second line says, the seconds and the body. `None` for what is
/// no such file, or one of another version.
///
/// # Errors
/// Where the Python raises: rows that are no rows of numbers.
pub fn read_dance(path: &Path) -> Result<Option<(Value, Vec<f64>, Body)>, Failed> {
    let Ok(text) = fs::read_to_string(path) else { return Ok(None) };
    let lines = velody_logic::py::text::splitlines(&text);
    let Some(mut head) = lines.first().and_then(|line| velody_logic::song_library::dance_head(line)) else { return Ok(None) };
    let wrong = |why: serde_json::Error| Failed::new("ValueError", why);
    let second = lines.get(1).ok_or_else(|| Failed::new("IndexError", "list index out of range"))?;
    let Value::Object(more) = serde_json::from_str(second).map_err(wrong)? else {
        return Err(Failed::new("TypeError", "'list' object is not a mapping"));
    };
    head.extend(more);
    let mut rows: Vec<[f64; ROW]> = Vec::new();
    let mut expected = None;
    let mut cells = Vec::with_capacity(ROW);
    let mut shape = Vec::new();
    for line in lines.iter().skip(2) {
        cells.clear();
        shape.clear();
        numeric(&serde_json::from_str(line).map_err(wrong)?, &mut shape, &mut cells)?;
        if expected.get_or_insert_with(|| shape.clone()) != &shape {
            return Err(ragged());
        }
        if let Ok(row) = <[f64; ROW]>::try_from(cells.as_slice()) {
            rows.push(row);
        }
    }
    if shape.as_slice() != [ROW] {
        return Ok(None);
    }
    let (t, body) = skeleton::read_rows(&rows);
    Ok(Some((Value::Object(head), t, body)))
}

/// What one song gives to learn from.
struct Kept {
    title: String,
    t: Vec<f64>,
    way: Vec<V3>,
    turns: Vec<Turns>,
    lengths: Lengths,
    sound: Table<f32>,
    duration: f64,
    beats: Vec<f64>,
    downbeats: Vec<i64>,
}

fn lengths(head: &Value) -> Result<Lengths, Failed> {
    let told = head.get("lengths");
    let of = |name: &str| {
        told.and_then(|told| told.get(name))
            .map(|v| velody_logic::py::value::number(v).ok_or_else(|| Failed::new("TypeError", "a length that is no number")))
            .transpose()
    };
    Ok(Lengths {
        thigh: of("thigh")?,
        shin: of("shin")?,
        upper: of("upper")?,
        fore: of("fore")?,
        trunk: of("trunk")?,
        shoulders: of("shoulders")?,
        hips: of("hips")?,
    })
}

fn numbers<T>(told: &Value, of: impl Fn(&Value) -> Option<T>) -> Result<Vec<T>, Failed> {
    told.as_array()
        .and_then(|items| items.iter().map(of).collect())
        .ok_or_else(|| Failed::new("TypeError", "the beats are no list of numbers"))
}

fn listener_error(wrong: OutError) -> Failed {
    match wrong.kind() {
        OutError::Timeout { .. } => Failed::new("TimeoutError", ""),
        OutError::HelperError(words) => Failed::new("RuntimeError", words),
        OutError::HelperEnded => Failed::new("RuntimeError", "the listener is gone"),
        OutError::InvalidArg
        | OutError::NotFound
        | OutError::NotExecutable
        | OutError::Cancelled
        | OutError::Decode
        | OutError::Spawn(_)
        | OutError::Context { .. } => Failed::new("RuntimeError", wrong),
    }
}

/// Every kept dance that still has its recording, in the order of the names, heard anew.
async fn kept(folder: &Path, ear: &mut JsonHelper) -> Result<Vec<Kept>, Failed> {
    let mut files: Vec<PathBuf> = match fs::read_dir(folder) {
        Ok(entries) => entries.map(|entry| entry.map(|entry| entry.path())).collect::<Result<_, _>>()?,
        Err(_) => Vec::new(),
    };
    files.retain(|file| file.file_name().is_some_and(|name| name.as_encoded_bytes().ends_with(b".jsonl")));
    files.sort_unstable();
    let mut out = Vec::new();
    for file in files {
        let read = read_dance(&file)?;
        let mut name = file.file_stem().unwrap_or_default().to_os_string();
        name.push(".m4a");
        let audio = sys::home_dir().join(RECORDINGS).join(name);
        let Some((head, t, body)) = read else { continue };
        if !audio.is_file() {
            continue;
        }
        let ask = HelperAsk {
            payload: json!({"audio": audio.to_string_lossy(), "lines": null, "partial": false, "transcribe": false,
                "agreed": false, "settle": false}),
            timeout: EAR_PATIENCE,
            until_key: Some("lines".to_owned()),
            answer_key: None,
            item_key: None,
            done_key: None,
        };
        let parts = ear.ask(&ask).await.map_err(listener_error)?;
        let title = head.get("song").and_then(|song| song.get("title")).and_then(Value::as_str);
        let title = title.ok_or_else(|| Failed::new("KeyError", "'title'"))?.to_owned();
        let sound = bands(&wave(&audio).await?).map_err(|wrong| Failed::new(wrong.name(), "a recording without sound"))?;
        let beats = parts.get(0).and_then(|first| first.get("beats")).ok_or_else(|| Failed::new("KeyError", "'beats'"))?;
        let told = |key: &str| beats.get(key).ok_or_else(|| Failed::new("KeyError", format_args!("'{key}'")));
        let duration = velody_logic::py::value::number(told("duration")?).ok_or_else(|| Failed::new("TypeError", "duration"))?;
        let downbeats = match beats.get("downbeats").filter(|d| velody_logic::py::value::truthy(d)) {
            Some(downbeats) => numbers(downbeats, Value::as_i64)?,
            None => Vec::new(),
        };
        out.push(Kept {
            title,
            t,
            way: body.way,
            turns: body.turns,
            lengths: lengths(&head)?,
            sound,
            duration,
            beats: numbers(told("beats")?, velody_logic::py::value::number)?,
            downbeats,
        });
    }
    Ok(out)
}

/// `_judged` as `print` shows the dict.
fn shown(judged: &Judged) -> String {
    let clear = velody_logic::py::num::float_str(judged.clear);
    format!("{{'late_ms': {}, 'clear': {clear}, 'says': '{}'}}", judged.late_ms, judged.says.words())
}

fn judge(places: &[f64], shifted: i64) -> Result<Judged, Failed> {
    judged(places, shifted).map_err(|wrong| Failed::new(wrong.name(), "a fit that cannot be judged"))
}

/// The table of `__main__`, a line for every song and for every shift.
fn report(fits: &[(String, Vec<f64>)], out: &mut impl Write) -> Result<(), Failed> {
    for (name, places) in fits {
        let name: String = name.chars().take(32).collect();
        writeln!(out, "{name:34} {}", shown(&judge(places, 0)?))?;
    }
    for ms in [0_i64, -200, -300, 200, 300] {
        // `ms * FPS // 1000`
        let shifted = (ms.saturating_mul(velody_logic::dance_sync::FPS)).div_euclid(1000);
        let mut said = BTreeMap::new();
        for (_, places) in fits {
            let count: &mut usize = said.entry(judge(places, shifted)?.says.words()).or_default();
            *count = count.saturating_add(1);
        }
        let told: Vec<String> =
            ["in time", "unclear", "out of time"].iter().map(|s| format!("{} {s}", said.get(s).copied().unwrap_or(0))).collect();
        writeln!(out, "shifted by {ms:4} ms: {} of {}", told.join(", "), fits.len())?;
    }
    Ok(())
}

async fn learn_anew(folder: &Path) -> Result<(), Failed> {
    // `Path(__file__).parent`: the stage of the backend this program was built from
    let stage = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap_or(Path::new("..")).join("stage");
    let ear_home = sys::home_dir().join(EAR);
    let mut env = BTreeMap::new();
    env.insert(OsString::from("CUDA_VISIBLE_DEVICES"), OsString::from("0"));
    env.insert(OsString::from("TORCH_HOME"), ear_home.join("weights").into_os_string());
    let mut ear = JsonHelper::new(HelperSpec {
        command: CommandSpec {
            argv: vec![ear_home.join("venv/bin/python").into_os_string(), stage.join("align.py").into_os_string()],
            env: EnvSpec::Overlay { set: env, unset: Vec::new() },
            ..CommandSpec::default()
        },
        inherit_stderr: true,
        framing: ReplyFraming::ObjectUntil,
        on_timeout: OnTimeout::Kill,
        max_line_bytes: HelperSpec::DEFAULT_MAX_LINE_BYTES,
    });
    let songs = kept(folder, &mut ear).await;
    ear.close().await.map_err(|wrong| Failed::new("OSError", wrong))?;
    let songs = songs?;
    let lessons: Vec<Song<'_>> = songs
        .iter()
        .map(|song| Song {
            name: &song.title,
            body: Danced { t: &song.t, way: &song.way, turns: &song.turns, lengths: song.lengths },
            sound: &song.sound,
            beats: Beats { duration: song.duration, beats: &song.beats, downbeats: &song.downbeats },
        })
        .collect();
    let (way, fits) = learn(&lessons).map_err(|wrong| match wrong {
        Unlearned::Python(fault) => Failed::new(fault.name(), "nothing to learn from"),
        Unlearned::Singular => Failed::new("LinAlgError", "Singular matrix"),
    })?;
    report(&fits, &mut io::stdout().lock())?;
    keep(&stage.join("dance_sync.npz"), &way)
}

/// The program; without a folder, the dances of the stage (`CUE_DATA`).
pub fn main(folder: Option<PathBuf>) -> ExitCode {
    let folder = folder.unwrap_or_else(|| {
        let data = sys::env_var("CUE_DATA").map(PathBuf::from);
        data.unwrap_or_else(|_unset| sys::home_dir().join(".local/share/velody/stage")).join("dances")
    });
    let done = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Failed::from)
        .and_then(|runtime| runtime.block_on(learn_anew(&folder)));
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(failed) => {
            sys::report(format_args!("{failed}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguish_a_dead_listener_from_timeout_and_reply() {
        let timed = listener_error(OutError::Timeout { stdout: Vec::new(), stderr: Vec::new() });
        assert_eq!((timed.name, timed.words.as_str()), ("TimeoutError", ""));
        let supplied = listener_error(OutError::HelperError("no recording".to_owned()));
        assert_eq!((supplied.name, supplied.words.as_str()), ("RuntimeError", "no recording"));
        assert_eq!(listener_error(OutError::HelperEnded).words, "the listener is gone");
    }

    #[test]
    fn a_valid_array_with_the_wrong_dimension_skips_only_that_dance() -> io::Result<()> {
        let room = tempfile::tempdir()?;
        let path = room.path().join("dance.jsonl");
        let read = |rows| {
            sys::replace_file_unsynced(&path, 0o600, format!("{{\"version\":1}}\n{{}}\n{rows}\n").as_bytes())?;
            Ok::<_, io::Error>(read_dance(&path))
        };
        for data in ["0", "1\n2", "[[1,2]]", "[1,2]\n[3,4]"] {
            assert!(matches!(read(data)?, Ok(None)), "{data}");
        }
        for data in ["[0]\n0", "[1,2]\n[3]", "[[1],[2,3]]", "\"not a number\""] {
            assert!(matches!(read(data)?, Err(Failed { name: "ValueError", .. })), "{data}");
        }
        Ok(())
    }

    #[test]
    fn a_column_first_weight_still_connects_the_same_features() -> Result<(), Failed> {
        let table = learned(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/column.npz"))?;
        assert_eq!((table.rows(), table.width), (549, 22));
        let nonzero = table.data.into_iter().enumerate().filter(|(_, weight)| *weight != 0.0).collect::<Vec<_>>();
        assert_eq!(nonzero, [(1, 1.0)]);
        Ok(())
    }

    #[test]
    fn an_interrupted_save_is_not_a_missing_weight() -> io::Result<()> {
        let room = tempfile::tempdir()?;
        let path = room.path().join("way.npz");
        let mut file = Vec::new();
        npz::save(&mut file, &[npz::Named::new("other", &[1, 1], [0_u8])?])?;
        sys::replace_file_unsynced(&path, 0o600, &file)?;
        assert!(matches!(learned(&path), Err(Failed { name: "KeyError", .. })));
        file.truncate(file.len().saturating_sub(22));
        sys::replace_file_unsynced(&path, 0o600, &file)?;
        assert!(matches!(learned(&path), Err(Failed { name: "BadZipFile", .. })));
        Ok(())
    }
}
