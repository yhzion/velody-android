//! Loopback checks for connection limits, shutdown, HTTP refusals and service startup.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener as StdListener, TcpStream as StdStream};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use velody_queue::auth::{
    NONCE_CAPACITY, NonceCache, compute_signature, derive_key, hex_encode, proof_hex, signed_text,
};
use velody_queue::config::{Settings, Times, UnitPrefix};
use velody_queue::db::{open_database, prepare_storage};
use velody_queue::sched::Runner;
use velody_queue::server::{AppState, DRAIN_BOUND, PRE_AUTH_WAIT, serve};

mod support;
use support::TestDir;

const TOKEN: &[u8] = b"made-up-test-token-0123456789";
const PREFIX: &str = "vqt";
const NONCE: &str = "abcdef0123456789abcdef0123456789";
/// 9.1: 2 s for a non-stream call.
const CALL_BOUND: Duration = Duration::from_secs(2);
/// 9.6: the service exits within 10 s of the signal.
const STOP_BOUND: Duration = Duration::from_secs(10);
/// How long a test waits for a started service to answer its first call.
const WAIT: Duration = Duration::from_secs(8);
/// The connection bound of the accept loop: how many sockets the service holds at once.
const CAP: usize = 100;

fn nonce(n: usize) -> String {
    format!("{n:032x}")
}

fn stop(stopping: &Arc<AtomicBool>, shutdown: &Arc<Notify>) {
    stopping.store(true, Ordering::SeqCst);
    shutdown.notify_one();
}

/// A listener with the `serve` task behind it: the port, the task and the stop switch.
async fn start_serve(
    pre_auth_wait: Duration,
    drain_bound: Duration,
) -> (
    u16,
    tokio::task::JoinHandle<()>,
    Arc<AtomicBool>,
    Arc<Notify>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("local addr").port();
    let dir = TestDir::new("velody-queue-guard-serving");
    let storage = prepare_storage(&dir).expect("test storage");
    let db = open_database(&storage.db_path, &storage.backups_dir).expect("db connection");
    let stopping = Arc::new(AtomicBool::new(false));
    let shutdown = Arc::new(Notify::new());
    let db = Arc::new(Mutex::new(db));
    let settings = Settings {
        home: dir.to_path_buf(),
        runtime: dir.to_path_buf(),
        xdg_runtime: dir.to_path_buf(),
        prefix: UnitPrefix::parse("test-queue").expect("prefix"),
        workers: None,
        memory_max: "1G".into(),
        episodes: dir.to_path_buf(),
        helper: dir.join("velody-queue"),
        times: Times {
            settle_every: Duration::from_secs(5),
            launch_limit: Duration::from_secs(20),
            stop_escalate: 30,
            runtime_max: 1800,
            timeout_stop: 10,
            stray_every: Duration::from_secs(300),
            disk_recheck: Duration::from_secs(60),
            sweep_every: Duration::from_secs(300),
            backup_check: Duration::from_secs(3600),
        },
        prepare_full: false,
        test_config: None,
    };
    let runner = Runner::new(settings, &storage, db, Arc::clone(&stopping)).expect("runner");
    let state = AppState {
        key: derive_key(TOKEN),
        port,
        nonces: Arc::new(Mutex::new(NonceCache::new(NONCE_CAPACITY))),
        runner,
    };
    let notify = Arc::clone(&shutdown);
    let handle = velody_queue::sys::task(async move {
        let _dir = dir;
        let _storage = storage;
        serve(listener, state, notify, pre_auth_wait, drain_bound).await;
    });
    (port, handle, stopping, shutdown)
}

async fn connect(port: u16) -> TcpStream {
    TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect")
}

/// Everything the service writes until it closes the connection; `None` when it has not
/// closed within `wait`.
async fn answer(socket: &mut TcpStream, wait: Duration) -> Option<String> {
    let mut text = String::new();
    match tokio::time::timeout(wait, socket.read_to_string(&mut text)).await {
        Ok(_) => Some(text),
        Err(_) => None,
    }
}

/// The first two lines of a head without its end: the service waits for the rest.
fn partial_head(port: u16) -> Vec<u8> {
    format!("GET /v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n").into_bytes()
}

/// A signed head of the test token up to the signature line. `host` is the whole `Host`
/// value and `extra` holds further header lines, each ending in CRLF.
fn signed_head(
    _port: u16,
    host: &str,
    method: &str,
    target: &str,
    nonce: &str,
    body: &[u8],
    extra: &str,
) -> String {
    let time = velody_queue::auth::now_secs().to_string();
    let sig = hex_encode(&compute_signature(
        &derive_key(TOKEN),
        &signed_text(method, target, &time, nonce, body),
    ));
    format!(
        "{method} {target} HTTP/1.1\r\nHost: {host}\r\nX-Velody-Time: {time}\r\n\
         X-Velody-Nonce: {nonce}\r\nAuthorization: Velody-Queue {sig}\r\n{extra}"
    )
}

/// A signed `GET /v1/health` that ends the head; with `close` the service closes after it.
fn health_head(port: u16, nonce: &str, close: bool) -> String {
    let host = format!("127.0.0.1:{port}");
    let extra = if close { "Connection: close\r\n" } else { "" };
    format!(
        "{}\r\n",
        signed_head(port, &host, "GET", "/v1/health", nonce, b"", extra)
    )
}

/// Count this listener's accepted IPv4 connections. Linux lists queued connections too,
/// but they have no socket inode until accepted.
fn held_sockets(port: u16) -> usize {
    fs::read_to_string("/proc/self/net/tcp")
        .expect("local TCP table")
        .lines()
        .skip(1)
        .filter(|line| {
            let fields: Vec<_> = line.split_ascii_whitespace().collect();
            let local_port = fields
                .get(1)
                .and_then(|addr| addr.rsplit_once(':'))
                .and_then(|(_, number)| u16::from_str_radix(number, 16).ok());
            local_port == Some(port)
                && fields.get(3) == Some(&"01")
                && fields.get(9).is_some_and(|inode| *inode != "0")
        })
        .count()
}

/// The accept loop takes a permit before every `accept`, so however many unauthenticated
/// sockets are open the service itself holds at most 100 of them. The signed call arrives
/// behind the flood; when it is answered the first wave has given its places back, and
/// every socket the service still holds is counted.
#[tokio::test]
async fn unauthenticated_sockets_never_exceed_the_connection_bound() {
    let flood = CAP + 20;
    let (port, serving, stopping, shutdown) =
        start_serve(Duration::from_millis(500), Duration::from_millis(500)).await;
    let mut open = Vec::new();
    for _ in 0..flood {
        let mut socket = connect(port).await;
        socket
            .write_all(&partial_head(port))
            .await
            .expect("partial head");
        open.push(socket);
    }
    let mut probe = connect(port).await;
    probe
        .write_all(health_head(port, &nonce(0), true).as_bytes())
        .await
        .expect("signed head");
    let reply = answer(&mut probe, Duration::from_secs(8)).await;
    let held = held_sockets(port);
    drop(probe);
    drop(open);
    stop(&stopping, &shutdown);
    let _ended = tokio::time::timeout(Duration::from_secs(3), serving).await;
    assert!(
        reply.is_some_and(|text| text.starts_with("HTTP/1.1 200")),
        "the signed call behind the flood is answered"
    );
    assert!(held <= CAP, "the service holds at most 100 sockets");
}

/// The first request of a connection has one budget before any signature can be checked: a
/// socket that sends an unfinished head gives its place back within `PRE_AUTH_WAIT`, so a
/// signed call that arrives behind a full set of them is still answered within the bound
/// of 9.1.
#[tokio::test]
async fn a_signed_call_is_answered_while_unauthenticated_sockets_fill_the_bound() {
    let (port, serving, stopping, shutdown) =
        start_serve(PRE_AUTH_WAIT, Duration::from_millis(500)).await;
    let mut open = Vec::new();
    for _ in 0..CAP {
        let mut socket = connect(port).await;
        socket
            .write_all(&partial_head(port))
            .await
            .expect("partial head");
        open.push(socket);
    }
    let mut probe = connect(port).await;
    probe
        .write_all(health_head(port, &nonce(0), true).as_bytes())
        .await
        .expect("signed head");
    let reply = answer(&mut probe, CALL_BOUND).await;
    drop(probe);
    drop(open);
    stop(&stopping, &shutdown);
    let _ended = tokio::time::timeout(Duration::from_secs(3), serving).await;
    assert!(
        reply.is_some_and(|text| text.starts_with("HTTP/1.1 200")),
        "a signed call is answered within the bound while unauthenticated sockets fill the connection bound"
    );
}

/// 9.6 with the budget of the first request: a slow body whose signature has not been
/// checked yet is cut at `PRE_AUTH_WAIT`, so one such body cannot hold the stop until the
/// drain bound.
#[tokio::test]
async fn a_slow_unauthenticated_body_does_not_hold_the_stop() {
    let (port, serving, stopping, shutdown) = start_serve(PRE_AUTH_WAIT, DRAIN_BOUND).await;
    // Wait for 100 Continue: the connection is accepted and has begun reading the body.
    let time = velody_queue::auth::now_secs();
    let head = format!(
        "POST /v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Velody-Time: {time}\r\n\
         X-Velody-Nonce: {NONCE}\r\nAuthorization: Velody-Queue {}\r\n\
         Expect: 100-continue\r\nContent-Length: 100\r\n\r\n",
        "0".repeat(64)
    );
    let mut slow = connect(port).await;
    slow.write_all(head.as_bytes())
        .await
        .expect("slow body head");
    let mut interim = [0; b"HTTP/1.1 100 Continue\r\n\r\n".len()];
    tokio::time::timeout(CALL_BOUND, slow.read_exact(&mut interim))
        .await
        .expect("the body read begins")
        .expect("read the interim answer");
    assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
    slow.write_all(b"x").await.expect("first body byte");
    stop(&stopping, &shutdown);
    let ended = tokio::time::timeout(PRE_AUTH_WAIT + Duration::from_secs(1), serving).await;
    assert!(
        matches!(ended, Ok(Ok(()))),
        "the stop does not wait for a slow unauthenticated body"
    );
}

/// 9.6: after the signal an open connection may hold the stop only until the drain bound,
/// never until its own read budget, which here is far longer.
#[tokio::test]
async fn serving_ends_at_the_drain_bound_not_the_connection_budget() {
    let drain = Duration::from_millis(300);
    let (port, serving, stopping, shutdown) = start_serve(Duration::from_secs(60), drain).await;
    // An answered call stays open and so is the connection that is open at the signal.
    let mut open = connect(port).await;
    open.write_all(health_head(port, &nonce(0), false).as_bytes())
        .await
        .expect("signed head");
    let mut status = [0; 12];
    tokio::time::timeout(CALL_BOUND, open.read_exact(&mut status))
        .await
        .expect("the call is answered")
        .expect("read the status");
    assert_eq!(&status, b"HTTP/1.1 200", "the call is answered");
    stop(&stopping, &shutdown);
    let ended = tokio::time::timeout(drain + Duration::from_secs(1), serving).await;
    drop(open);
    assert!(
        ended.is_ok(),
        "serving ends at the drain bound while a connection is open"
    );
}

/// 9.1: whatever the service refuses, the caller gets its JSON error (`error` and
/// `message`), never the bare status line of the HTTP library; a refusal that comes after
/// an accepted signature carries the proof like any other answer.
#[tokio::test]
async fn every_refusal_the_service_sends_is_its_json_error() {
    let (port, serving, stopping, shutdown) =
        start_serve(PRE_AUTH_WAIT, Duration::from_millis(500)).await;
    let host = format!("127.0.0.1:{port}");
    let close = "Connection: close\r\n";
    let end = "\r\n";
    let time = velody_queue::auth::now_secs();
    let too_long = format!("/v1/health?x={}", "x".repeat(8192));
    let cases = [
        (
            "no signature",
            None,
            format!("GET /v1/health HTTP/1.1\r\nHost: {host}\r\n{close}{end}"),
        ),
        (
            "a wrong signature",
            None,
            format!(
                "GET /v1/health HTTP/1.1\r\nHost: {host}\r\nX-Velody-Time: {time}\r\n\
                 X-Velody-Nonce: {NONCE}\r\nAuthorization: Velody-Queue {}\r\n{close}{end}",
                "0".repeat(64)
            ),
        ),
        (
            "a request line of 8 KiB",
            None,
            format!(
                "{}{close}{end}",
                signed_head(port, &host, "GET", &too_long, &nonce(1), b"", "")
            ),
        ),
        (
            "a body over 16 KiB",
            None,
            format!(
                "{}Content-Length: 16385\r\n{close}{end}",
                signed_head(port, &host, "POST", "/v1/jobs", &nonce(2), b"", "")
            ),
        ),
        (
            "a malformed chunk size",
            None,
            format!(
                "{}Transfer-Encoding: chunked\r\n{close}{end}zz\r\n",
                signed_head(port, &host, "GET", "/v1/health", &nonce(3), b"", "")
            ),
        ),
        (
            "a wrong host",
            Some(nonce(4)),
            format!(
                "{}{close}{end}",
                signed_head(port, "localhost:1", "GET", "/v1/health", &nonce(4), b"", "")
            ),
        ),
        (
            "an origin",
            Some(nonce(5)),
            format!(
                "{}Origin: https://example.invalid\r\n{close}{end}",
                signed_head(port, &host, "GET", "/v1/health", &nonce(5), b"", "")
            ),
        ),
        (
            "an unknown path",
            Some(nonce(6)),
            format!(
                "{}{close}{end}",
                signed_head(port, &host, "GET", "/v1/nothing", &nonce(6), b"", "")
            ),
        ),
        (
            "a wrong method",
            Some(nonce(7)),
            format!(
                "{}{close}{end}",
                signed_head(port, &host, "POST", "/v1/health", &nonce(7), b"", "")
            ),
        ),
    ];
    let mut wrong = Vec::new();
    for (name, proof_of, request) in cases {
        let mut socket = connect(port).await;
        socket
            .write_all(request.as_bytes())
            .await
            .expect("write the request");
        let Some(reply) = answer(&mut socket, CALL_BOUND).await else {
            wrong.push(format!("{name}: no answer within the bound"));
            continue;
        };
        let (head, body) = reply.split_once("\r\n\r\n").unwrap_or((reply.as_str(), ""));
        let status = head
            .split(' ')
            .nth(1)
            .and_then(|word| word.parse::<u16>().ok());
        if status.is_none() {
            wrong.push(format!("{name}: missing HTTP status"));
        }
        if status.is_none_or(|code| code < 400) {
            // Not a refusal: other guards say what this answer should have been.
            continue;
        }
        let shape = serde_json::from_str::<Value>(body)
            .ok()
            .filter(Value::is_object);
        let told = shape.as_ref().is_some_and(|value| {
            value
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|error| !error.is_empty())
                && value
                    .get("message")
                    .and_then(Value::as_str)
                    .is_some_and(|message| !message.is_empty())
        });
        if !told {
            wrong.push(format!(
                "{name}: the refusal is not the service's JSON error: {reply:?}"
            ));
        }
        if let Some(nonce) = &proof_of
            && !reply
                .to_lowercase()
                .contains(&proof_hex(&derive_key(TOKEN), nonce))
        {
            wrong.push(format!(
                "{name}: the refusal to an accepted signature has no proof"
            ));
        }
    }
    stop(&stopping, &shutdown);
    let _ended = tokio::time::timeout(Duration::from_secs(3), serving).await;
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "every refusal is the service's JSON error"
    );
}

/// A chunk size that is no hexadecimal number is a malformed frame: the service answers
/// 400 and closes, and nothing that follows on the connection is read as a new request.
#[tokio::test]
async fn malformed_chunk_sizes_are_refused_and_the_connection_ends() {
    let (port, serving, stopping, shutdown) =
        start_serve(PRE_AUTH_WAIT, Duration::from_millis(500)).await;
    let host = format!("127.0.0.1:{port}");
    let mut wrong = Vec::new();
    for (n, spelling) in ["zz", "-1", "0x10"].into_iter().enumerate() {
        let nonce = nonce(n);
        let request = format!(
            "{}Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n{spelling}\r\n\
             GET /v1/health HTTP/1.1\r\nHost: {host}\r\n\r\n",
            signed_head(port, &host, "GET", "/v1/health", &nonce, b"", "")
        );
        let mut socket = connect(port).await;
        socket
            .write_all(request.as_bytes())
            .await
            .expect("write the request");
        let reply = answer(&mut socket, CALL_BOUND).await.unwrap_or_default();
        if !reply.starts_with("HTTP/1.1 400") || reply.matches("HTTP/1.1 ").count() != 1 {
            wrong.push(format!("{spelling:?}: {reply:?}"));
        }
    }
    stop(&stopping, &shutdown);
    let _ended = tokio::time::timeout(Duration::from_secs(3), serving).await;
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "a malformed chunk size is refused and the connection ends"
    );
}

/// The service binary once, in a room of its own: a home, a token, a runtime folder and
/// stand-ins for systemd that list no units and launch nothing.
struct Room {
    dir: TestDir,
    port: u16,
}

impl Room {
    fn new() -> Self {
        // Short names: the socket path has to stay below 108 bytes in a deep temp folder too.
        let dir = TestDir::new("room");
        fs::create_dir(dir.join("home")).expect("home");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(dir.join("run"))
            .expect("runtime folder");
        velody_queue::sys::write_file(dir.join("token"), TOKEN).expect("token");
        Self::stand_in(
            &dir,
            "systemctl",
            "#!/bin/sh\ncase \" $* \" in *' list-units '*) echo '[]';; *) exit 1;; esac\n",
        );
        Self::stand_in(&dir, "systemd-run", "#!/bin/sh\nexit 1\n");
        let port = StdListener::bind("127.0.0.1:0")
            .expect("a free port")
            .local_addr()
            .expect("address")
            .port();
        Self { dir, port }
    }

    fn stand_in(dir: &Path, name: &str, text: &str) {
        let path = dir.join(name);
        velody_queue::sys::write_file(&path, text).expect("stand-in");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("executable");
    }

    /// What the service reads from the environment; the program is the caller's choice.
    fn environment(&self, command: &mut Command) {
        command
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.dir.display()))
            .env("HOME", self.dir.join("home"))
            .env("VELODY_QUEUE_HOME", self.dir.join("queue"))
            .env("VELODY_GATEWAY_TOKEN_FILE", self.dir.join("token"))
            .env("VELODY_QUEUE_PORT", self.port.to_string())
            .env("VELODY_QUEUE_UNIT_PREFIX", PREFIX)
            .env("XDG_RUNTIME_DIR", self.dir.join("run"));
    }

    /// One signed health call; `None` when nobody takes the connection.
    fn health(&self) -> Option<String> {
        let address: SocketAddr = format!("127.0.0.1:{}", self.port).parse().expect("address");
        let mut stream = StdStream::connect_timeout(&address, Duration::from_secs(1)).ok()?;
        // A service that dies after it took the call gives no answer, as one that is not there.
        stream
            .write_all(health_head(self.port, &nonce(0), true).as_bytes())
            .ok()?;
        stream
            .set_read_timeout(Some(Duration::from_millis(500)))
            .expect("read timeout");
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).ok()?;
        Some(String::from_utf8_lossy(&reply).into_owned())
    }

    /// The first 200 of the service, or `None` after `wait`.
    fn wait_healthy(&self, wait: Duration) -> Option<String> {
        let start = Instant::now();
        loop {
            if let Some(reply) = self.health()
                && reply.starts_with("HTTP/1.1 200")
            {
                return Some(reply);
            }
            if start.elapsed() >= wait {
                return None;
            }
            velody_queue::sys::sleep(Duration::from_millis(20));
        }
    }

    /// `SIGTERM`, then the exit within the bound of 9.6; `None` when it does not exit.
    fn terminate(&self, child: &mut Child) -> Option<ExitStatus> {
        let mut signal = Command::new("/usr/bin/kill");
        signal.args(["-TERM", &child.id().to_string()]);
        let sent = velody_queue::sys::status(&mut signal).expect("signal the service");
        assert!(sent.success(), "the service took the signal");
        let start = Instant::now();
        while start.elapsed() < STOP_BOUND {
            if let Some(status) = child.try_wait().expect("ask the service") {
                return Some(status);
            }
            velody_queue::sys::sleep(Duration::from_millis(20));
        }
        let _killed = child.kill();
        let _reaped = child.wait();
        None
    }
}

/// A log line that cannot be written is dropped, never a reason to die: with a stderr that
/// takes no byte the service still answers and still exits cleanly on the signal.
#[test]
fn a_failed_log_write_does_not_end_the_service() {
    let room = Room::new();
    let full = OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .expect("a full device");
    let mut command = Command::new(env!("CARGO_BIN_EXE_velody-queue"));
    room.environment(&mut command);
    command.stdout(Stdio::null()).stderr(Stdio::from(full));
    let mut child = velody_queue::sys::spawn(&mut command).expect("start the service");
    let answered = room.wait_healthy(WAIT);
    let exit = room.terminate(&mut child);
    assert!(
        answered.is_some() && exit.is_some_and(|status| status.code() == Some(0)),
        "a failed log write does not end the service"
    );
}

/// The limit is the size of the head, not the number of its headers: the answer is the
/// service's own, never the bare 431 of the HTTP library.
#[tokio::test]
async fn many_short_headers_reach_the_service() {
    let (port, server, stopping, shutdown) = start_serve(PRE_AUTH_WAIT, DRAIN_BOUND).await;
    let host = format!("127.0.0.1:{port}");
    let signed = |number: usize, count: usize| {
        let extra = format!("Connection: close\r\n{}", "h: v\r\n".repeat(count));
        let head = signed_head(
            port,
            &host,
            "GET",
            "/v1/health",
            &nonce(number),
            b"",
            &extra,
        );
        format!("{head}\r\n")
    };
    let unsigned = format!(
        "GET /v1/health HTTP/1.1\r\nHost: {host}\r\n{}\r\n",
        "h: v\r\n".repeat(110)
    );
    let mut wrong = Vec::new();
    for (head, status, said) in [
        (unsigned, "HTTP/1.1 401 ", "\"bad_token\""),
        (signed(1, 110), "HTTP/1.1 200 ", "x-velody-proof: "),
        (signed(2, 1500), "HTTP/1.1 413 ", "\"headers_too_large\""),
    ] {
        let mut socket = connect(port).await;
        socket
            .write_all(head.as_bytes())
            .await
            .expect("send the head");
        let text = answer(&mut socket, CALL_BOUND).await.unwrap_or_default();
        if !text.starts_with(status) || !text.contains(said) {
            wrong.push((status, text));
        }
    }
    stop(&stopping, &shutdown);
    drop(tokio::time::timeout(STOP_BOUND, server).await);
    assert_eq!(
        wrong,
        Vec::new(),
        "a head of many short headers gets the service's own answer"
    );
}

/// 9.7: the service relies on no umask. Started under umask 000, everything it makes is
/// still a 0700 folder or a 0600 file.
#[test]
fn every_file_the_service_makes_is_private_whatever_the_umask() {
    let room = Room::new();
    let mut command = Command::new("sh");
    command.args([
        "-c",
        "umask 000; exec \"$0\"",
        env!("CARGO_BIN_EXE_velody-queue"),
    ]);
    room.environment(&mut command);
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let mut child =
        velody_queue::sys::spawn(&mut command).expect("start the service under umask 000");
    let answered = room.wait_healthy(WAIT);
    let exit = room.terminate(&mut child);
    assert!(
        answered.is_some() && exit.is_some(),
        "the service ran and stopped"
    );
    let mut wrong = Vec::new();
    private_modes(&room.dir.join("queue"), &mut wrong);
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "every file is 0600 and every folder 0700 whatever the umask"
    );
}

/// Every entry under `path`: a folder is 0700, a file 0600, and nothing else is there.
fn private_modes(path: &Path, wrong: &mut Vec<String>) {
    let meta = fs::symlink_metadata(path).expect("look at the entry");
    let mode = meta.permissions().mode() & 0o777;
    if meta.is_dir() {
        if mode != 0o700 {
            wrong.push(format!("folder {mode:04o} {}", path.display()));
        }
        let mut entries = fs::read_dir(path)
            .expect("read the folder")
            .map(|entry| entry.expect("entry").path())
            .collect::<Vec<_>>();
        entries.sort();
        for entry in entries {
            private_modes(&entry, wrong);
        }
    } else if meta.is_file() {
        if mode != 0o600 {
            wrong.push(format!("file {mode:04o} {}", path.display()));
        }
    } else {
        wrong.push(format!(
            "neither a folder nor a file: {mode:04o} {}",
            path.display()
        ));
    }
}
