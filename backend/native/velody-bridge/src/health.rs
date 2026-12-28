//! `/health` asks rex and the five HTTP dependencies in today's order and reads the current model between LLM and voice.
//! A failed probe is false; where today's handler raises instead, `None` closes the line without an answer.

use nix::sys::signal::{Signal, killpg};
use nix::unistd::{AccessFlags, Pid, access};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::{
    process::{Child, Command},
    sync::Semaphore,
    time::timeout,
};
use velody_logic::py::json;
use velody_out::net::{Decode, HttpReq, HttpValue, ReadMode, Redirects, http};

use crate::blocking;

const BUNKER: &str = "datamaker/bunker-flash";
const PROBE_SECONDS: f64 = 2.0;
const VOICE_LIMIT: usize = 1024 * 1024;
const REX_LIMIT: Duration = Duration::from_secs(8);
static MODEL_IO: Semaphore = Semaphore::const_new(32);
static REX_START: Semaphore = Semaphore::const_new(32);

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
        let home = home_of(std::env::var_os("HOME").as_deref());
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

/// Python's `Path.home()`: `HOME` as it stands, so an empty value names the root folder; without it, the password entry.
fn home_of(home: Option<&OsStr>) -> PathBuf {
    match home {
        Some(home) if home.is_empty() => PathBuf::from("/"),
        Some(home) => PathBuf::from(home),
        None => std::env::home_dir().unwrap_or_default(),
    }
}

/// Keep today's field order and JSON text. `None` is today's exception: close this line and keep serving.
pub(crate) async fn body(config: &Config) -> Option<String> {
    let rex = rex(&config.rex).await;
    let llm = probe(dependency(&config.llm)).await;
    let models = config.models.clone();
    let model = blocking(&MODEL_IO, move || model(&models)).ok()?.await.ok()??;
    let voice = voice(dependency(&config.voice)).await?;
    let tts = probe(dependency(&config.tts)).await;
    let haru = probe(dependency(&config.haru)).await;
    let gateway = probe(dependency(&config.gateway)).await;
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

/// Python's `text=True` pipes: output that is not UTF-8 raises there, so the probe fails here.
async fn drain(pipe: Option<impl AsyncRead + Unpin>) -> io::Result<()> {
    let mut pipe = pipe.ok_or_else(|| io::Error::other("missing rex pipe"))?;
    let (mut buffer, mut pending) = (vec![0; 8192], Vec::with_capacity(4));
    loop {
        let count = pipe.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        pending.extend_from_slice(buffer.get(..count).ok_or_else(|| io::Error::other("rex read is too long"))?);
        match std::str::from_utf8(&pending) {
            Ok(_) => pending.clear(),
            // A character cut by the read boundary waits for the rest.
            Err(error) if error.error_len().is_none() => drop(pending.drain(..error.valid_up_to())),
            Err(error) => return Err(io::Error::other(error)),
        }
    }
    std::str::from_utf8(&pending).map(|_| ()).map_err(io::Error::other)
}

fn dependency(address: &str) -> HttpReq {
    HttpReq { url: address.into(), timeout_s: PROBE_SECONDS, redirects: Redirects::Urllib, use_proxy: true, ..HttpReq::default() }
}

/// Probe just the response head; `http` succeeds only for 2xx.
async fn probe(req: HttpReq) -> bool {
    http(HttpReq { read_mode: ReadMode::Head, ..req }).await.is_ok()
}

/// Invalid JSON is down. Valid JSON other than an object closes the line.
async fn voice(req: HttpReq) -> Option<bool> {
    // As with urllib's HTTPError, do not consume a failed response's body.
    let request = HttpReq { decode: Decode::Raw, max_bytes: Some(VOICE_LIMIT), error_body: false, ..req };
    let Ok(answer) = http(request).await else { return Some(false) };
    let HttpValue::Raw(bytes) = answer.value else { return Some(false) };
    let Some(value) = std::str::from_utf8(&bytes).ok().and_then(json::parse) else { return Some(false) };
    value.is_object().then(|| value.get("ok").is_some_and(json::Json::truthy))
}

/// `models.json` read for every request, as today's `current()` does: what cannot be read closes the line; a missing file or key is the default.
fn model(path: &Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => render_model(&text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(format!("\"{BUNKER}\"")),
        Err(_) => None,
    }
}

/// Only the chosen value is written back, as Python's `json.dumps(..., ensure_ascii=False)` writes it.
fn render_model(text: &str) -> Option<String> {
    let value = json::parse(text)?;
    if !value.is_object() {
        return None;
    }
    match value.get("mind") {
        Some(mind) => mind.render(),
        None => Some(format!("\"{BUNKER}\"")),
    }
}

/// `shutil.which`: the first entry of `PATH` the user may execute and that is not a directory.
fn which(name: &str) -> Option<PathBuf> {
    which_in(name, std::env::var_os("PATH").as_deref().unwrap_or(OsStr::new("/usr/bin:/bin")))
}

/// An empty `PATH` finds nothing; an empty entry is the working folder.
fn which_in(name: &str, path: &OsStr) -> Option<PathBuf> {
    if path.is_empty() {
        return None;
    }
    let mut seen = HashSet::new();
    std::env::split_paths(path)
        .filter(|folder| seen.insert(folder.clone()))
        .map(|folder| folder.join(name))
        .find(|at| access(at, AccessFlags::F_OK | AccessFlags::X_OK).is_ok() && !at.is_dir())
}

#[cfg(test)]
mod guard_disk {
    use super::*;

    #[tokio::test]
    async fn saturated_disk_io_does_not_fall_back_to_the_request_worker() {
        // No executable, dependency addresses or model file are needed for this response.
        let config = Config {
            rex: PathBuf::new(),
            music: PathBuf::new(),
            models: PathBuf::new(),
            llm: String::new(),
            voice: String::new(),
            tts: String::new(),
            haru: String::new(),
            gateway: String::new(),
        };
        let free = body(&config).await.is_some();
        let slots = u32::try_from(MODEL_IO.available_permits()).expect("disk slot count fits in u32");
        let occupied = MODEL_IO.try_acquire_many(slots).expect("take all model disk slots");
        let saturated = body(&config).await.is_some();
        drop(occupied);
        let media = crate::media::disk_fixture::missing_media_with_free_and_saturated_slots().await;
        assert_eq!(
            ((free, saturated), media),
            ((true, false), (Some(hyper::StatusCode::NOT_FOUND), None)),
            "health and media must close the request when no disk slot is available"
        );
    }
}

#[cfg(test)]
mod guard_health {
    use super::*;
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    /// A dependency on loopback: every request is answered by `rule`, and its target remembered.
    struct Stub {
        port: u16,
        seen: Arc<Mutex<Vec<String>>>,
        task: JoinHandle<()>,
    }

    struct Reply {
        code: u16,
        location: Option<String>,
        wait: Duration,
    }

    impl Reply {
        fn ok() -> Self {
            Self { code: 200, location: None, wait: Duration::ZERO }
        }

        fn moved(location: &str) -> Self {
            Self { code: 302, location: Some(location.to_owned()), wait: Duration::ZERO }
        }

        fn missing() -> Self {
            Self { code: 404, location: None, wait: Duration::ZERO }
        }

        fn after(wait: Duration, reply: Self) -> Self {
            Self { wait, ..reply }
        }
    }

    impl Stub {
        async fn start(rule: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Self {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind a dependency stub");
            let port = listener.local_addr().expect("stub address").port();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let log = Arc::clone(&seen);
            let task = velody_logic::sys::task(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let (mut head, mut byte) = (Vec::new(), [0]);
                    while matches!(stream.read(&mut byte).await, Ok(1..)) {
                        head.push(byte[0]);
                        if head.ends_with(b"\r\n\r\n") {
                            break;
                        }
                    }
                    let target = String::from_utf8_lossy(&head).split_whitespace().nth(1).unwrap_or_default().to_owned();
                    log.lock().unwrap_or_else(|poison| poison.into_inner()).push(target.clone());
                    let reply = rule(&target);
                    tokio::time::sleep(reply.wait).await;
                    let status = match reply.code {
                        200 => "200 OK",
                        404 => "404 Not Found",
                        _ => "302 Found",
                    };
                    let mut answer = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n");
                    if let Some(place) = &reply.location {
                        answer.push_str(&format!("Location: {place}\r\n"));
                    }
                    answer.push_str("\r\n");
                    drop(stream.write_all(answer.as_bytes()).await);
                }
            });
            Self { port, seen, task }
        }

        fn url(&self, path: &str) -> String {
            format!("http://127.0.0.1:{}{path}", self.port)
        }

        fn direct(&self, path: &str) -> HttpReq {
            HttpReq { use_proxy: false, ..dependency(&self.url(path)) }
        }

        fn asked(&self) -> Vec<String> {
            self.seen.lock().unwrap_or_else(|poison| poison.into_inner()).clone()
        }
    }

    impl Drop for Stub {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    /// A temporary folder, removed with its files.
    struct Folder(PathBuf);

    impl Folder {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "velody-bridge-health-{tag}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).expect("make a temporary folder");
            Self(path)
        }

        fn file(&self, name: &str, bytes: &[u8], mode: u32) -> PathBuf {
            let at = self.0.join(name);
            std::fs::create_dir_all(at.parent().expect("a parent folder")).expect("make the fixture folder");
            let mut file =
                std::fs::OpenOptions::new().write(true).create_new(true).truncate(true).open(&at).expect("create a fixture file");
            file.write_all(bytes).expect("write a fixture file");
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode(mode)).expect("set the fixture mode");
            at
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            drop(std::fs::remove_dir_all(&self.0));
        }
    }

    #[tokio::test]
    async fn redirect_targets_are_resolved_as_urllib_resolves_them() {
        let stub = Stub::start(|target| match target {
            "/a/b" => Reply::moved("../up"),
            "/a/q" => Reply::moved("?ok=1"),
            "/a/q?ok=1" => Reply::ok(),
            "/loop" => Reply::moved("/loop"),
            "/up" => Reply::ok(),
            _ => Reply::missing(),
        })
        .await;
        let mut wrong = Vec::new();
        for (path, want) in [("/a/b", true), ("/a/q", true), ("/loop", false), ("/missing", false)] {
            let got = timeout(Duration::from_secs(6), probe(stub.direct(path))).await.ok();
            if got != Some(want) {
                wrong.push(format!("{path}: {got:?}, wanted {want}"));
            }
        }
        let repeats = stub.asked().iter().filter(|target| target.as_str() == "/loop").count();
        if !(2..=11).contains(&repeats) {
            wrong.push(format!("redirect loop made {repeats} requests"));
        }
        assert_eq!(wrong, Vec::<String>::new(), "a redirect is resolved as urljoin resolves it, and a loop ends in false");
    }

    #[tokio::test]
    async fn a_silent_dependency_is_given_up_after_two_seconds() {
        let stub = Stub::start(|_| Reply::after(Duration::from_secs(10), Reply::ok())).await;
        let started = Instant::now();
        let got = timeout(Duration::from_secs(4), probe(stub.direct("/silent"))).await.ok();
        assert_eq!(
            (got, started.elapsed() >= Duration::from_millis(1500)),
            (Some(false), true),
            "a server that says nothing is down after two seconds"
        );
    }

    #[tokio::test]
    async fn each_read_gets_its_own_two_seconds() {
        let hop = Duration::from_millis(800);
        let stub = Stub::start(move |target| match target {
            "/slow" => Reply::after(hop, Reply::moved("/slow2")),
            "/slow2" => Reply::after(hop, Reply::moved("/slow3")),
            _ => Reply::after(hop, Reply::ok()),
        })
        .await;
        let got = timeout(Duration::from_secs(5), probe(stub.direct("/slow"))).await.ok();
        assert_eq!(got, Some(true), "each read of a probe has its own two seconds, so three 0.8 s hops are up");
    }

    #[tokio::test]
    async fn rex_output_that_is_not_utf8_is_a_failed_probe() {
        let folder = Folder::new("rex");
        let good = folder.file("good", b"#!/bin/sh\nprintf 'sessions: none\\n'\n", 0o755);
        let bad = folder.file("bad", b"#!/bin/sh\nprintf '\\377\\376\\n'\n", 0o755);
        let results = (rex(&good).await, rex(&bad).await);
        assert_eq!(results, (true, false), "rex output that is not text is a failed probe");
    }

    #[test]
    fn which_follows_the_path_as_shutil_does() {
        let folder = Folder::new("which");
        let folders = ["first", "second", "third", "fourth"].map(|name| folder.0.join(name));
        for at in &folders {
            std::fs::create_dir(at).expect("make a PATH folder");
        }
        let [first, second, third, fourth] = &folders;
        let socket = first.join("rex");
        let _held = UnixListener::bind(&socket).expect("a socket named rex");
        std::fs::create_dir(second.join("rex")).expect("a directory named rex");
        let plain = folder.file("third/rex", b"#!/bin/sh\n", 0o755);
        let entries = |folders: &[&PathBuf]| folders.iter().map(|at| at.display().to_string()).collect::<Vec<_>>().join(":");
        let rows = [
            (entries(&[first, third]), Some(socket.clone())),
            (entries(&[second, third]), Some(plain.clone())),
            (entries(&[fourth, third]), Some(plain.clone())),
            (entries(&[third, third]), Some(plain.clone())),
            (entries(&[fourth]), None),
            (String::new(), None),
        ];
        let mut wrong = Vec::new();
        for (path, want) in rows {
            let got = which_in("rex", OsStr::new(&path));
            if got != want {
                wrong.push(format!("{path}: {got:?}, wanted {want:?}"));
            }
        }
        assert_eq!(
            wrong,
            Vec::<String>::new(),
            "the first PATH entry the user may execute and that is not a directory is chosen, as shutil.which chooses it"
        );
    }

    #[test]
    fn models_json_is_read_and_written_as_python_does() {
        let folder = Folder::new("models");
        let at = folder.0.join("models.json");
        let missing = model(&at);
        folder.file("models.json", br#"{"mind": "old", "mind": 1e-05}"#, 0o644);
        assert_eq!(
            (missing.as_deref(), model(&at).as_deref()),
            (Some("\"datamaker/bunker-flash\""), Some("1e-05")),
            "models.json is read and written as Python's json does"
        );
    }

    #[tokio::test]
    async fn an_empty_home_is_the_root_folder() {
        const CHILD: &str = "VELODY_TEST_EMPTY_HOME_CHILD";
        const TEST: &str = "health::guard_health::an_empty_home_is_the_root_folder";
        if std::env::var_os(CHILD).is_some() {
            let config = Config::from_env();
            writeln!(io::stdout(), "\nhome paths: {}, {}", config.models.display(), config.music.display())
                .expect("report configured paths");
            return;
        }
        let mut command = Command::new(std::env::current_exe().expect("test executable"));
        command
            .args(["--exact", TEST, "--nocapture"])
            .env(CHILD, "1")
            .env("HOME", "")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let child = velody_logic::sys::tokio_spawn(&mut command).expect("start isolated HOME test");
        let got = timeout(Duration::from_secs(3), child.wait_with_output()).await.ok().and_then(Result::ok).is_some_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .any(|line| line == "home paths: /.config/velody/models.json, /.local/share/velody/music")
        });
        assert!(got, "HOME is taken as it stands, so an empty HOME is the root folder");
    }

    #[tokio::test]
    async fn http_proxy_and_no_proxy_decide_the_route() {
        const CHILD: &str = "VELODY_TEST_PROXY_TARGET";
        const TEST: &str = "health::guard_health::http_proxy_and_no_proxy_decide_the_route";
        if let Ok(target) = velody_logic::sys::env_var(CHILD) {
            let got = probe(dependency(&target)).await;
            writeln!(io::stdout(), "\nprobe: {got}").expect("report the child probe result");
            return;
        }
        let proxy = Stub::start(|target| if target.starts_with("http://") { Reply::ok() } else { Reply::missing() }).await;
        let target = proxy.url("/llm");
        let via = proxy.url("");
        type Row<'a> = (&'a [(&'a str, &'a str)], bool, Option<&'a str>);
        let rows: &[Row<'_>] = &[
            (&[("HTTP_PROXY", &via)], true, Some(&target)),
            (&[("HTTP_PROXY", &via), ("no_proxy", "127.0.0.1")], false, Some("/llm")),
            (&[("HTTP_PROXY", &via), ("REQUEST_METHOD", "GET")], false, Some("/llm")),
            (&[("HTTP_PROXY", "ftp://127.0.0.1:1")], false, None),
        ];
        let mut wrong = Vec::new();
        for &(environment, up, asked) in rows {
            proxy.seen.lock().unwrap_or_else(|poison| poison.into_inner()).clear();
            let mut command = Command::new(std::env::current_exe().expect("test executable"));
            command
                .args(["--exact", TEST, "--nocapture"])
                .env_clear()
                .env(CHILD, &target)
                .envs(environment.iter().copied())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let child = velody_logic::sys::tokio_spawn(&mut command).expect("start isolated proxy test");
            let expected = format!("probe: {up}");
            let got = timeout(Duration::from_secs(4), child.wait_with_output()).await.ok().and_then(Result::ok).is_some_and(|output| {
                output.status.success() && String::from_utf8_lossy(&output.stdout).lines().any(|line| line == expected)
            });
            let seen = proxy.asked();
            if !got || !seen.iter().map(String::as_str).eq(asked) {
                wrong.push(format!("{environment:?}: probe matched: {got}, requests {seen:?}, wanted {asked:?}"));
            }
        }
        assert_eq!(wrong, Vec::<String>::new(), "the probes go through HTTP_PROXY unless no_proxy or the CGI rule sends them direct");
    }
}
