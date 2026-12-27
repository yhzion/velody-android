//! `/health` asks rex and the five HTTP dependencies in today's order and reads the current model between LLM and voice.
//! A failed probe is false; where today's handler raises instead, `None` closes the line without an answer.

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
use std::net::{IpAddr, ToSocketAddrs};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncRead;
use tokio::{
    net::TcpStream,
    process::{Child, Command},
    sync::Semaphore,
    time::timeout,
};

use crate::blocking;

const BUNKER: &str = "datamaker/bunker-flash";
const PROBE_LIMIT: Duration = Duration::from_secs(2);
const REX_LIMIT: Duration = Duration::from_secs(8);
const REDIRECTS: [u16; 5] = [301, 302, 303, 307, 308];
static MODEL_IO: Semaphore = Semaphore::const_new(32);
static REX_START: Semaphore = Semaphore::const_new(32);
static DNS: Semaphore = Semaphore::const_new(32);

pub(crate) struct Config {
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
    /// Read startup settings once, as today's module does at import. Read the model file separately on each request.
    pub(crate) fn from_env() -> Self {
        let setting = |name: &str, default: &str| velody_logic::sys::env_var(name).unwrap_or_else(|_| default.to_owned());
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

/// Keep today's field order and JSON text. `None` is today's exception: close this line and keep serving.
pub(crate) async fn body(config: &Config) -> Option<String> {
    let rex = rex(&config.rex).await;
    let llm = probe(&config.llm).await;
    let models = config.models.clone();
    let model = blocking(&MODEL_IO, move || model(&models).map(|value| python(&value))).ok()?.await.ok()??;
    let voice = voice(&config.voice).await?;
    let tts = probe(&config.tts).await;
    let haru = probe(&config.haru).await;
    let gateway = probe(&config.gateway).await;
    Some(format!(
        "{{\"ok\": true, \"rex\": {rex}, \"llm\": {llm}, \"llm_model\": {model}, \"voice\": {voice}, \"tts\": {tts}, \"haru\": {haru}, \"gateway\": {gateway}}}"
    ))
}

/// Run `rex ls --json` with `NO_COLOR=1`: both pipes must close and rex must exit successfully within the same 8 s.
async fn rex(path: &Path) -> bool {
    let path = path.to_owned();
    timeout(REX_LIMIT, async {
        let mut child = blocking(&REX_START, move || {
            let mut call = Command::new(path);
            call.args(["ls", "--json"])
                .env("NO_COLOR", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .process_group(0)
                .kill_on_drop(true);
            velody_logic::sys::tokio_spawn(&mut call).map(Rex)
        })?
        .await
        .map_err(io::Error::other)??;
        // Leave the leader unreaped until both pipes close so its group ID cannot be reused before cleanup.
        tokio::try_join!(drain(child.0.stdout.take()), drain(child.0.stderr.take()))?;
        child.0.wait().await
    })
    .await
    .is_ok_and(|status| status.is_ok_and(|status| status.success()))
}

struct Rex(Child);
impl Drop for Rex {
    fn drop(&mut self) {
        if let Some(pid) = self.0.id()
            && let Err(_error) = killpg(Pid::from_raw(i32::try_from(pid).unwrap_or(i32::MAX)), Signal::SIGKILL)
        {}
        // Tokio's Child kills on drop and reaps; the two pipes belonged only to the timed future.
    }
}

async fn drain(pipe: Option<impl AsyncRead + Unpin>) -> io::Result<u64> {
    let mut pipe = pipe.ok_or_else(|| io::Error::other("missing rex pipe"))?;
    tokio::io::copy(&mut pipe, &mut tokio::io::sink()).await
}

/// A final 2xx within 2 s is success; errors and timeouts are false.
async fn probe(address: &str) -> bool {
    timeout(PROBE_LIMIT, fetch(address))
        .await
        .ok()
        .flatten()
        .is_some_and(|answer| answer.response.as_ref().is_some_and(|response| response.status().is_success()))
}

/// The voice service answers JSON whose `ok` is true; anything else is false, and anything but a JSON object raises today, so the line closes.
async fn voice(address: &str) -> Option<bool> {
    let Some(mut answer) = timeout(PROBE_LIMIT, fetch(address)).await.ok().flatten() else {
        return Some(false);
    };
    if !answer.response.as_ref().is_some_and(|response| response.status().is_success()) {
        return Some(false);
    }
    let Some(response) = answer.response.take() else {
        return Some(false);
    };
    let body = response.into_body();
    let text = timeout(PROBE_LIMIT, body.collect()).await.ok().and_then(Result::ok);
    match text.map(|collected| serde_json::from_slice::<Value>(&collected.to_bytes())) {
        Some(Ok(Value::Object(fields))) => Some(truthy(fields.get("ok"))),
        Some(Ok(_)) => None,
        _ => Some(false),
    }
}

struct Fetched {
    response: Option<Response<Incoming>>,
    task: tokio::task::JoinHandle<Result<(), hyper::Error>>,
}

impl Drop for Fetched {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Follow up to ten redirects on a GET. `None` means there was no usable answer.
async fn fetch(address: &str) -> Option<Fetched> {
    let mut url = address.parse::<Uri>().ok()?;
    for _ in 0..=10 {
        let stream = connect(url.host()?, url.port_u16().unwrap_or(80)).await?;
        let (mut ask, line) = http1::Builder::new().handshake(TokioIo::new(stream)).await.ok()?;
        let task = velody_logic::sys::task(line);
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
            None => {
                return Some(Fetched { response: Some(answer), task });
            }
        }
    }
    None
}

async fn connect(host: &str, port: u16) -> Option<TcpStream> {
    let host = host.trim_matches(['[', ']']);
    if let Ok(ip) = host.parse::<IpAddr>() {
        return TcpStream::connect((ip, port)).await.ok();
    }
    let host = host.to_owned();
    let addrs =
        blocking(&DNS, move || (host.as_str(), port).to_socket_addrs().map(|addrs| addrs.collect::<Vec<_>>())).ok()?.await.ok()?.ok()?;
    TcpStream::connect(addrs.as_slice()).await.ok()
}

/// Resolve the redirect forms we handle: an absolute HTTP URL, a root path, or a sibling path.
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
    for c in value.to_string().chars() {
        out.push(c);
        if !text && matches!(c, ',' | ':') {
            out.push(' ');
        }
        if c == '"' && !escaped {
            text = !text;
        }
        escaped = text && c == '\\' && !escaped;
    }
    out
}

/// Find the first regular file with an execute bit on `PATH`, as a stand-in for today's `shutil.which` lookup.
fn which(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|folder| folder.join(name))
        .find(|at| std::fs::metadata(at).is_ok_and(|kind| kind.is_file() && kind.permissions().mode() & 0o111 != 0))
}
