//! `/health`: rex and the five dependencies asked one after the other, in today's order and within today's time, and the model of the moment. What today's handler cannot take closes the line (`None`) and the service goes on.

use http_body_util::{BodyExt, Empty};
use hyper::body::{Bytes, Incoming};
use hyper::client::conn::http1;
use hyper::header::{HOST, LOCATION};
use hyper::http::{Request, Response, Uri};
use hyper_util::rt::TokioIo;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use serde_json::Value;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncRead;
use tokio::{net::TcpStream, process::Command, time::timeout};

const BUNKER: &str = "datamaker/bunker-flash";
const PROBE_LIMIT: Duration = Duration::from_secs(2);
const REX_LIMIT: Duration = Duration::from_secs(8);
const REDIRECTS: [u16; 5] = [301, 302, 303, 307, 308];

pub struct Config {
    pub rex: PathBuf,
    pub music: PathBuf,
    pub models: PathBuf,
    pub llm: String,
    pub voice: String,
    pub tts: String,
    pub haru: String,
    pub gateway: String,
}

impl Config {
    /// Read once at start, as today's module does when it is imported.
    pub fn from_env() -> Self {
        let setting = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.to_owned());
        let home = std::env::home_dir().unwrap_or_default();
        let tts = setting("VELODY_TTS_URL", "http://127.0.0.1:18765").trim_end_matches('/').to_owned();
        Config {
            rex: which("rex").unwrap_or_else(|| "/home/feel_so_good/.local/bin/rex".into()),
            music: home.join(".local/share/velody/music"),
            models: home.join(".config/velody/models.json"),
            llm: setting("VELODY_LLM_HEALTH", "http://127.0.0.1:10100/healthz"),
            voice: setting("VELODY_VOICE_HEALTH", "http://127.0.0.1:8130/health"),
            tts: format!("{tts}/health"),
            haru: setting("VELODY_HARU_HEALTH", "http://127.0.0.1:8110/health"),
            gateway: setting("VELODY_GATEWAY_HEALTH", "http://127.0.0.1:8121/health"),
        }
    }
}

/// The answer of `/health`, in today's order; `None` is today's exception: the line closes and the service goes on.
pub async fn body(config: &Config) -> Option<String> {
    let rex = rex(&config.rex).await;
    let llm = probe(&config.llm).await;
    let model = model(&config.models)?;
    let voice = voice(&config.voice).await?;
    let tts = probe(&config.tts).await;
    let haru = probe(&config.haru).await;
    let gateway = probe(&config.gateway).await;
    Some(format!(
        "{{\"ok\": true, \"rex\": {rex}, \"llm\": {llm}, \"llm_model\": {}, \"voice\": {voice}, \"tts\": {tts}, \"haru\": {haru}, \"gateway\": {gateway}}}",
        python(&model)
    ))
}

/// `rex ls --json` with `NO_COLOR=1`, both pipes read at once: false unless it ends well within 8 s. A group still running then is killed whole, and rex itself is waited for, so that no zombie of it stays.
async fn rex(path: &Path) -> bool {
    let Ok(mut child) = Command::new(path)
        .args(["ls", "--json"])
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
    else {
        return false;
    };
    // Both pipes are read until they close, apart from the wait: a full one never holds rex.
    child.stdout.take().map(drain);
    child.stderr.take().map(drain);
    match timeout(REX_LIMIT, child.wait()).await {
        Ok(Ok(status)) => status.success(),
        _ => {
            if let Some(group) = child.id().map(|pid| Pid::from_raw(pid as i32)) {
                killpg(group, Signal::SIGKILL).ok();
                child.wait().await.ok();
            }
            false
        }
    }
}

fn drain(mut pipe: impl AsyncRead + Unpin + Send + 'static) -> tokio::task::JoinHandle<Option<u64>> {
    tokio::spawn(async move { tokio::io::copy(&mut pipe, &mut tokio::io::sink()).await.ok() })
}

/// 2xx within 2 s, redirects followed, as `urlopen` decides it; any error is false.
async fn probe(address: &str) -> bool {
    timeout(PROBE_LIMIT, fetch(address)).await.ok().flatten().is_some_and(|answer| answer.status().is_success())
}

/// The voice service answers JSON whose `ok` is true; anything else is false, and anything but a JSON object raises today, so the line closes.
async fn voice(address: &str) -> Option<bool> {
    let Some(answer) = timeout(PROBE_LIMIT, fetch(address)).await.ok().flatten() else {
        return Some(false);
    };
    if !answer.status().is_success() {
        return Some(false);
    }
    let text = timeout(PROBE_LIMIT, answer.into_body().collect()).await.ok().and_then(Result::ok);
    match text.map(|collected| serde_json::from_slice::<Value>(&collected.to_bytes())) {
        Some(Ok(Value::Object(fields))) => Some(truthy(fields.get("ok"))),
        Some(Ok(_)) => None,
        _ => Some(false),
    }
}

/// One GET, with up to ten redirects followed as `urlopen` follows them; `None` when nobody answers.
async fn fetch(address: &str) -> Option<Response<Incoming>> {
    let mut url = address.parse::<Uri>().ok()?;
    for _ in 0..=10 {
        let stream = TcpStream::connect((url.host()?, url.port_u16().unwrap_or(80))).await.ok()?;
        let (mut ask, line) = http1::Builder::new().handshake(TokioIo::new(stream)).await.ok()?;
        tokio::spawn(line);
        let request = Request::builder()
            .uri(url.path_and_query().map_or("/", |target| target.as_str()))
            .header(HOST, url.authority()?.as_str())
            .body(Empty::<Bytes>::new())
            .ok()?;
        let answer = ask.send_request(request).await.ok()?;
        let moved = answer
            .headers()
            .get(LOCATION)
            .and_then(|place| place.to_str().ok())
            .filter(|_| REDIRECTS.contains(&answer.status().as_u16()))
            .and_then(|place| joined(&url, place));
        match moved {
            Some(next) => url = next,
            None => return Some(answer),
        }
    }
    None
}

/// Where a redirect points: an address of its own, a path from the root, or a path next to the one asked.
fn joined(base: &Uri, place: &str) -> Option<Uri> {
    if place.contains("://") {
        return place.parse().ok().filter(|url: &Uri| url.scheme().is_some_and(|scheme| scheme == "http"));
    }
    let folder = base.path().get(..=base.path().rfind('/')?).unwrap_or("");
    let path = if place.starts_with('/') { place.to_owned() } else { format!("{folder}{place}") };
    Uri::builder().scheme("http").authority(base.authority()?.as_str()).path_and_query(path).build().ok()
}

/// `models.json` read for every request, as today's `current()` does: what cannot be taken closes the line; a file or a key that is not there leaves the default.
fn model(path: &Path) -> Option<Value> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(Value::String(BUNKER.to_owned())),
        Err(_) => return None,
    };
    let Value::Object(fields) = serde_json::from_slice(&bytes).ok()? else { return None };
    Some(fields.get("mind").cloned().unwrap_or_else(|| Value::String(BUNKER.to_owned())))
}

/// Python's `bool()` of a JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(found)) => *found,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(fields)) => !fields.is_empty(),
        _ => false,
    }
}

/// Python's `json.dumps(..., ensure_ascii=False)`: a space after every `,` and `:` outside text.
fn python(value: &Value) -> String {
    let mut out = String::new();
    let (mut text, mut escaped) = (false, false);
    for c in serde_json::to_string(value).unwrap_or_default().chars() {
        if text {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                text = false;
            }
        } else if c == '"' {
            text = true;
        } else if c == ',' || c == ':' {
            out.push(c);
            out.push(' ');
            continue;
        }
        out.push(c);
    }
    out
}

/// The first executable of that name on `PATH`, as `shutil.which` takes it.
fn which(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|folder| folder.join(name))
        .find(|at| std::fs::metadata(at).is_ok_and(|kind| kind.is_file() && kind.permissions().mode() & 0o111 != 0))
}
