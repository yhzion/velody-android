//! The queue's worker of a podcast (docs/job-queue.md 4.1, 8.3), `velody-work podcast
//! <attempt folder>`. It reads `order.json`, keeps what it has made in the job's folder, and leaves `result.json` or
//! `failure.json`. It writes nothing anywhere else, and nothing to stdout or stderr: what he has said stays out of logs.
//! A step is done again only when what it has made is not there whole, so an attempt after a kill goes on where the last
//! one stopped. The steps themselves are `velody_out::podcast`.

use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use velody_logic::podcast::Archive;
use velody_logic::py::date::{Date, DateTime};
use velody_logic::py::{num, os, text, value};
use velody_logic::{mac, sys};
use velody_out::model_choice::{BASE_URL, Models};
use velody_out::podcast::{self as steps, Failed, HOSTS, Voices};
use velody_out::roles::Roles;
use velody_out::temp;
use velody_store::memory::Memory;

const DISK_FULL: &str = "disk_full";
const RETRYABLE: [&str; 3] = ["voices_failed", "ffmpeg_failed", DISK_FULL];
/// With less than this nothing can be written any more.
const LEAST_FREE: u64 = 64 * 1024;

/// How an attempt ends without a result.
enum End {
    /// Told to the queue by its code.
    Failed(&'static str),
    Os(io::Error),
    /// Anything else. The queue reads the code of the end, and the words could hold what he has said.
    Other,
}

impl From<io::Error> for End {
    fn from(wrong: io::Error) -> Self {
        Self::Os(wrong)
    }
}

impl From<velody_store::Error> for End {
    fn from(wrong: velody_store::Error) -> Self {
        if let velody_store::Error::Files(wrong) = wrong { Self::Os(wrong) } else { Self::Other }
    }
}

/// A file that is there whole or not at all, and on the disk.
fn write(path: &Path, data: &str) -> io::Result<()> {
    let mut name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_owned();
    name.push(".part");
    let part = path.with_file_name(name);
    let mut file = fs::File::create(&part)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(data.as_bytes())?;
    file.sync_all()?;
    drop(file);
    sys::rename_file(&part, path)
}

/// What an earlier attempt has kept, if it is there and can be read.
fn read(path: &Path) -> Option<Value> {
    let kept = os::newlines(fs::read_to_string(path).ok()?);
    serde_json::from_str(&kept).ok()
}

fn dumps(value: &Value) -> String {
    num::json_dumps(value, false, false, false)
}

fn is_script(script: &Value) -> bool {
    let line = |line: &Value| {
        line.as_array().is_some_and(|line| {
            let [voice, said] = line.as_slice() else { return false };
            voice.as_str().is_some_and(|voice| HOSTS.iter().any(|(_, host)| *host == voice))
                && said.as_str().is_some_and(|said| !said.is_empty())
        })
    };
    script.get("title").is_some_and(Value::is_string)
        && script.get("topics").is_some_and(Value::is_array)
        && script.get("lines").and_then(Value::as_array).is_some_and(|lines| !lines.is_empty() && lines.iter().all(line))
}

fn midnight(day: Date) -> Result<f64, End> {
    DateTime::midnight(day).timestamp().map_err(|_unfit| End::Other)
}

/// What the archive holds of the days and the subject he named, and what that is called.
fn material(request: &Value, database: &Path) -> Result<(String, Archive), End> {
    let request = request.as_object().ok_or(End::Other)?;
    let day = |key: &str| request.get(key).and_then(Value::as_str).and_then(|day| Date::fromisoformat(day).ok()).ok_or(End::Other);
    let since = midnight(day("since")?)?;
    let until = midnight(day("until")?.add_days(1).map_err(|_unfit| End::Other)?)?;
    // what was said after he asked is not in it
    let asked = match request.get("asked") {
        None => until,
        Some(asked) => value::number(asked).ok_or(End::Other)?,
    };
    let until = until.min(asked + 1.0);
    let about = match request.get("about") {
        None => "",
        Some(about) => about.as_str().ok_or(End::Other)?,
    };
    let label = request.get("label").map(value::str).unwrap_or_default();
    let found = Memory::new(database)?.archive(since, until, about)?;
    let found: Archive = serde_json::from_value(found).map_err(|_unfit| End::Other)?;
    Ok((text::strip(&format!("{label} {about}")).to_owned(), found))
}

fn disk_full(folders: &[&Path]) -> io::Result<bool> {
    for folder in folders {
        let stat = rustix::fs::statvfs(*folder)?;
        if stat.f_bavail.saturating_mul(stat.f_frsize) < LEAST_FREE {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn write_script<E>(
    script_at: &Path,
    request: &Value,
    database: &Path,
    writer: impl AsyncFnOnce(Vec<Value>, u32, bool) -> Result<String, E>,
) -> Result<Value, End> {
    if let Some(script) = read(script_at).filter(is_script) {
        return Ok(script);
    }
    let (label, found) = material(request, database)?;
    if found.talks.is_empty() && found.tasks.is_empty() {
        return Err(End::Failed("nothing_to_tell"));
    }
    let written = steps::script(writer, &label, &found).await.map_err(|wrong| match wrong {
        Failed::NoLines => End::Failed("no_lines"),
        Failed::Writer(_) | Failed::Said(_) => End::Failed("writer_failed"),
    })?;
    let script = json!({"title": written.title, "topics": written.topics, "lines": written.lines});
    write(script_at, &dumps(&script))?;
    Ok(script)
}

async fn script(script_at: &Path, request: &Value) -> Result<Value, End> {
    let backend = sys::backend()?;
    let database = std::env::var_os("VELODY_MEMORY_DB")
        .filter(|path| !path.is_empty())
        .map_or_else(|| sys::home_dir().join(".local/share/velody/memory.db"), PathBuf::from);
    let choice = sys::home_dir().join(".config/velody/models.json");
    let roles = Roles::new(Arc::new(Models::new(BASE_URL, choice)), backend.join("model_roles.json"));
    let writer = async |messages: Vec<Value>, most: u32, json_mode: bool| {
        roles.call("deep", &messages, i64::from(most), json_mode).await.map(|reply| reply.text)
    };
    write_script(script_at, request, &database, writer).await
}

/// Speaks the script and makes the file of the episode; returns how long it lasts.
async fn record(script: &Value, job_folder: &Path, made_at: &Path, out: &Path) -> Result<Value, End> {
    let episodes = out.parent().ok_or(End::Other)?;
    if let Some(parent) = episodes.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Err(wrong) = fs::DirBuilder::new().mode(0o700).create(episodes)
        && !(wrong.kind() == io::ErrorKind::AlreadyExists && episodes.is_dir())
    {
        return Err(wrong.into());
    }
    let lines: Vec<(&str, String)> = script
        .get("lines")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|line| Some((line.get(0)?.as_str()?, line.get(1)?.as_str()?.to_owned())))
        .collect();
    let home = sys::home_dir();
    let gpu = std::env::var_os("VELODY_PODCAST_GPU").map_or_else(|| "0".to_owned(), |gpu| gpu.to_string_lossy().into_owned());
    // Only `VELODY_NATIVE_VOICES=1` selects the sibling `velody-eyes voices`.
    let (program, first) = if std::env::var_os("VELODY_NATIVE_VOICES").is_some_and(|flag| flag == "1") {
        (std::env::current_exe()?.with_file_name("velody-eyes"), PathBuf::from("voices"))
    } else {
        let python =
            std::env::var_os("VELODY_PODCAST_PYTHON").map_or_else(|| home.join("yhzion/tts-serve/.venv/bin/python"), PathBuf::from);
        (python, sys::backend()?.parent().ok_or(End::Other)?.join("tools/podcast/voices.py"))
    };
    let voices = Voices { program: &program, first: &first, gpu: &gpu };
    let folder = temp::Scoped::new(&std::env::temp_dir(), "tmp")?;
    let spoken = folder.path().join("episode.wav");
    let Ok(duration) = voices.speak(&lines, &spoken, &job_folder.join("voice")).await else {
        let full = disk_full(&[job_folder, folder.path()])?;
        return Err(End::Failed(if full { DISK_FULL } else { "voices_failed" }));
    };
    let made = json!({"duration_ms": duration});
    write(made_at, &dumps(&made))?;
    if let Err(wrong) = steps::encode(&spoken, out).await {
        let lacks = disk_full(&[episodes])? || wrong.no_space;
        return Err(End::Failed(if lacks { DISK_FULL } else { "ffmpeg_failed" }));
    }
    Ok(made)
}

async fn make(attempt: &Path, order: &Value) -> Result<Value, End> {
    let job_folder = attempt.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let field = |name: &str| order.get(name).ok_or(End::Other);
    let revision = value::str(field("revision")?);
    let job = value::str(field("job")?);
    let digest = mac::sha256_hex(format!("{job}\n{revision}").as_bytes());
    let episode = format!("velody-pod-{}", digest.get(..32).ok_or(End::Other)?);
    let episodes = field("episode_dir")?.as_str().ok_or(End::Other)?;
    let out = Path::new(episodes).join(format!("{episode}.m4a"));
    let script = script(&job_folder.join(format!("script-{revision}.json")), field("request")?).await?;
    let made_at = job_folder.join(format!("made-{revision}.json"));
    let kept = read(&made_at)
        .filter(|made| out.is_file() && made.get("duration_ms").is_some_and(|long| long.is_i64() || long.is_u64() || long.is_boolean()));
    let made = match kept {
        Some(made) => made,
        None => record(&script, job_folder, &made_at, &out).await?,
    };
    let told = |holder: &Value, name: &str| holder.get(name).cloned().ok_or(End::Other);
    Ok(json!({"id": episode, "title": told(&script, "title")?, "artist": "벨로디", "duration_ms": told(&made, "duration_ms")?,
        "topics": told(&script, "topics")?}))
}

async fn attempted(attempt: &Path) -> Result<(), End> {
    let order = fs::read_to_string(attempt.join("order.json"))?;
    let order: Value = serde_json::from_str(&order).map_err(|_unfit| End::Other)?;
    let result = make(attempt, &order).await?;
    Ok(write(&attempt.join("result.json"), &dumps(&result))?)
}

/// Design 4.6: the queue hears of a full disk by a datagram.
fn tell_disk_full() {
    let Some(runtime) = std::env::var_os("VELODY_QUEUE_RUNTIME_DIR").filter(|runtime| !runtime.is_empty()) else { return };
    let told = UnixDatagram::unbound().and_then(|line| {
        line.set_nonblocking(true)?;
        line.send_to(b"disk_full", Path::new(&runtime).join("disk-full.sock"))
    });
    // a queue that cannot be told learns it from the failure
    drop(told);
}

pub(crate) async fn main(args: &[OsString]) -> ExitCode {
    let Some(attempt) = args.first() else {
        sys::report(format_args!("velody-work podcast ATTEMPT"));
        return ExitCode::FAILURE;
    };
    let attempt = Path::new(attempt);
    let code = match attempted(attempt).await {
        Ok(()) => return ExitCode::SUCCESS,
        Err(End::Failed(code)) => code,
        Err(End::Os(wrong)) if wrong.raw_os_error() == Some(rustix::io::Errno::NOSPC.raw_os_error()) => DISK_FULL,
        Err(End::Os(_) | End::Other) => return ExitCode::FAILURE,
    };
    if code == DISK_FULL {
        tell_disk_full();
    }
    // a disk that takes nothing leaves no word; the code of the end is heard all the same
    drop(write(&attempt.join("failure.json"), &dumps(&json!({"code": code}))));
    if RETRYABLE.contains(&code) { ExitCode::from(75) } else { ExitCode::FAILURE }
}

#[cfg(test)]
mod tests;
