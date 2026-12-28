//! The raw HTTP boundary of the queue, over loopback without a gateway: every malformed
//! spelling of a signed request is refused by status and error code.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, oneshot};
use velody_queue::auth::{
    NONCE_CAPACITY, NonceCache, compute_signature, derive_key, hex_encode, now_secs, signed_text,
};
use velody_queue::config::{Settings, Times, UnitPrefix};
use velody_queue::db::{Database, open_database, prepare_storage};
use velody_queue::sched::Runner;
use velody_queue::server::{AppState, serve};

mod support;
use support::TestDir;

const HEALTH: &str = "/v1/health";
const CLOSE: &str = "Connection: close\r\n\r\n";
const WAIT: Duration = Duration::from_secs(2);
const BAD_TOKEN: (u16, &str) = (401, "bad_token");

/// How a request writes one signed value.
type Spell = fn(&str) -> String;

/// A `serve` task behind a loopback listener, with the key used by its test client.
struct Door {
    port: u16,
    key: [u8; 32],
    db: Arc<Mutex<Database>>,
    stopping: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Door {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Door {
    async fn open() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let dir = TestDir::new("velody-queue-requests");
        let storage = prepare_storage(&dir).unwrap();
        let db = Arc::new(Mutex::new(
            open_database(&storage.db_path, &storage.backups_dir).unwrap(),
        ));

        let settings = Settings {
            home: dir.to_path_buf(),
            runtime: dir.to_path_buf(),
            xdg_runtime: dir.to_path_buf(),
            prefix: UnitPrefix::parse("vqt-requests").unwrap(),
            worker_dir: None,
            python: "python3".into(),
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
        let stopping = Arc::new(AtomicBool::new(false));
        let runner =
            Runner::new(settings, &storage, Arc::clone(&db), Arc::clone(&stopping)).unwrap();
        let key = derive_key(b"made-up-request-guard-token");
        let state = AppState {
            key,
            port,
            nonces: Arc::new(Mutex::new(NonceCache::new(NONCE_CAPACITY))),
            runner,
        };
        let task = velody_queue::sys::task(async move {
            let _dir = dir;
            let _storage = storage;
            serve(listener, state, Arc::new(Notify::new()), WAIT, WAIT).await;
        });
        Self {
            port,
            key,
            db,
            stopping,
            task,
        }
    }

    /// A signed `GET` head for `sent`, signed as `signed`, without the final CRLF.
    fn head_as(&self, sent: &str, signed: &str, time: &str, number: usize) -> String {
        let nonce = format!("{number:032x}");
        self.head_with_nonce(sent, signed, time, &nonce)
    }

    /// A signed `GET` head with `nonce` as written, without the final CRLF.
    fn head_with_nonce(&self, sent: &str, signed: &str, time: &str, nonce: &str) -> String {
        let signature = hex_encode(&compute_signature(
            &self.key,
            &signed_text("GET", signed, time, nonce, b""),
        ));
        format!(
            "GET {sent} HTTP/1.1\r\nHost: localhost:{}\r\nX-Velody-Time: {time}\r\n\
             X-Velody-Nonce: {nonce}\r\nAuthorization: Velody-Queue {signature}\r\n",
            self.port
        )
    }

    fn head(&self, target: &str, time: &str, number: usize) -> String {
        self.head_as(target, target, time, number)
    }

    /// A signed `GET {HEALTH}` request for `time` and `nonce` as written, up to its final
    /// CRLF, with the signature rewritten by `spell`.
    fn head_spelled(&self, time: &str, nonce: &str, spell: Spell) -> String {
        let head = self.head_with_nonce(HEALTH, HEALTH, time, nonce);
        let (before, signature) = head.split_once("Velody-Queue ").unwrap();
        let signature = signature.strip_suffix("\r\n").unwrap();
        format!("{before}Velody-Queue {}\r\n{CLOSE}", spell(signature))
    }

    /// Sends `request`, optionally ending the write side, and reads one answer.
    async fn exchange(&self, request: &str, end_write: bool) -> Option<Answer> {
        exchange(self.port, request.to_owned(), end_write).await
    }

    /// The rows of `cases` whose answer is not the expected status and error code, with
    /// no interim response before it.
    async fn mismatches(&self, cases: Vec<Case>) -> Vec<String> {
        let mut wrong = Vec::new();
        for case in cases {
            let answer = self.exchange(&case.request, case.end_write).await;
            let observed = answer.as_ref().map(Answer::outcome);
            if observed != Some((case.expected.0, case.expected.1, false)) {
                wrong.push(format!(
                    "{}: {:?}, wanted {:?}",
                    case.label, answer, case.expected
                ));
            }
        }
        wrong
    }
}

struct Case {
    label: &'static str,
    request: String,
    end_write: bool,
    expected: (u16, &'static str),
}

impl Case {
    fn new(label: &'static str, request: String, expected: (u16, &'static str)) -> Self {
        Self {
            label,
            request,
            end_write: false,
            expected,
        }
    }
}

/// One final answer: its status, its `error` code, whether a 100 came before it, and
/// whether it says the connection ends.
#[derive(Debug)]
struct Answer {
    status: u16,
    error: Option<String>,
    continued: bool,
    close: bool,
}

impl Answer {
    fn outcome(&self) -> (u16, &str, bool) {
        (
            self.status,
            self.error.as_deref().unwrap_or(""),
            self.continued,
        )
    }
}

async fn connect(port: u16) -> BufReader<TcpStream> {
    BufReader::new(TcpStream::connect(("127.0.0.1", port)).await.unwrap())
}

/// Reads the informational responses and then the final one with its JSON body.
async fn response(socket: &mut BufReader<TcpStream>) -> Option<Answer> {
    let mut continued = false;
    let mut line = String::new();
    loop {
        line.clear();
        if socket.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        let status = line.split_ascii_whitespace().nth(1)?.parse().ok()?;
        let (mut length, mut close) = (0usize, false);
        loop {
            line.clear();
            if socket.read_line(&mut line).await.ok()? == 0 {
                return None;
            }
            if line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().ok()?;
                } else if name.eq_ignore_ascii_case("connection") {
                    close = value.trim().eq_ignore_ascii_case("close");
                }
            }
        }
        if status == 100 {
            continued = true;
            continue;
        }
        let mut body = vec![0; length];
        socket.read_exact(&mut body).await.ok()?;
        let error = serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .and_then(|body| body.get("error")?.as_str().map(str::to_owned));
        return Some(Answer {
            status,
            error,
            continued,
            close,
        });
    }
}

/// Sends `request`, optionally ending the write side, and reads one answer.
async fn exchange(port: u16, request: String, end_write: bool) -> Option<Answer> {
    let mut socket = connect(port).await;
    socket.get_mut().write_all(request.as_bytes()).await.ok()?;
    if end_write {
        socket.get_mut().shutdown().await.ok()?;
    }
    tokio::time::timeout(WAIT.saturating_mul(2), response(&mut socket))
        .await
        .ok()?
}

/// The status, error code and `continued` of each answer, in status order.
fn seen(answers: &[Option<Answer>]) -> Vec<(u16, &str, bool)> {
    let mut seen: Vec<_> = answers.iter().flatten().map(Answer::outcome).collect();
    seen.sort_unstable();
    seen
}

/// Two copies of `request`, each on a connection of its own; their answers in the order
/// they came. `between` runs after the first answer, while the other may still wait.
async fn twins(port: u16, request: &str, between: impl FnOnce()) -> [Option<Answer>; 2] {
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..2 {
        set.spawn(exchange(port, request.to_owned(), false));
    }
    let first = set.join_next().await.unwrap().unwrap();
    between();
    let second = set.join_next().await.unwrap().unwrap();
    [first, second]
}

/// Holds the database from a blocking thread, so that a request admitted meanwhile waits
/// inside dispatch, until the sender is used; the task is returned to be awaited.
async fn hold_database(
    db: &Arc<Mutex<Database>>,
) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let db = Arc::clone(db);
    let (held, is_held) = oneshot::channel();
    let (release, is_released) = oneshot::channel();
    let holder = velody_queue::sys::blocking(move || {
        let _guard = db.lock().unwrap();
        held.send(()).unwrap();
        drop(is_released.blocking_recv());
    });
    is_held.await.unwrap();
    (release, holder)
}

#[tokio::test]
async fn duplicate_signed_headers_and_hosts_are_refused() {
    let door = Door::open().await;
    let time = now_secs().to_string();
    let cases = [
        (
            "authorization",
            "Authorization: Velody-Queue invalid",
            BAD_TOKEN,
        ),
        ("nonce", "X-Velody-Nonce: invalid", BAD_TOKEN),
        ("time", "X-Velody-Time: invalid", BAD_TOKEN),
        ("host", "Host: other.invalid", (403, "bad_host")),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, (label, duplicate, expected))| {
        let request = format!("{}{duplicate}\r\n{CLOSE}", door.head(HEALTH, &time, n));
        Case::new(label, request, expected)
    })
    .collect();
    assert_eq!(
        door.mismatches(cases).await,
        Vec::<String>::new(),
        "duplicate request headers are refused"
    );
}

#[tokio::test]
async fn the_request_line_spends_the_head_budget() {
    let door = Door::open().await;
    let time = now_secs().to_string();
    let prefix = "/v1/health?pad=";
    let bare = door
        .head(prefix, &time, 0)
        .len()
        .saturating_add(CLOSE.len());
    // Above 8 KiB the application answers; below Hyper's own 32 KiB it gets to.
    let cases = [
        ("at the limit", 8192usize, (200, "")),
        ("one over", 8193, (413, "headers_too_large")),
        ("far over", 20 * 1024, (413, "headers_too_large")),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, (label, size, expected))| {
        let target = format!("{prefix}{}", "x".repeat(size.saturating_sub(bare)));
        let request = format!("{}{CLOSE}", door.head(&target, &time, n));
        Case::new(label, request, expected)
    })
    .collect();
    assert_eq!(
        door.mismatches(cases).await,
        Vec::<String>::new(),
        "the head budget includes the request line"
    );
}

/// A request line above Hyper's 32 KiB buffer, which the first draft did not bound, never
/// gets an answer of the service; Hyper's own refusal may be lost with the connection.
#[tokio::test]
async fn a_request_line_above_the_read_buffer_is_never_served() {
    let door = Door::open().await;
    let time = now_secs().to_string();
    let mut served = Vec::new();
    for (n, size) in [40 * 1024usize, 60 * 1024].into_iter().enumerate() {
        let target = format!("/v1/health?pad={}", "x".repeat(size));
        let request = format!("{}{CLOSE}", door.head(&target, &time, n));
        let answer = door.exchange(&request, false).await;
        if answer.is_some_and(|answer| answer.status == 200) {
            served.push(size);
        }
    }
    assert_eq!(
        served,
        Vec::<usize>::new(),
        "a request line above the read buffer is not served"
    );
}

#[tokio::test]
async fn a_broken_body_is_not_an_oversized_body() {
    let door = Door::open().await;
    let time = now_secs().to_string();
    let cases = [
        (
            "invalid chunk size",
            "Transfer-Encoding: chunked\r\n\r\nq\r\n",
            false,
            (400, "bad_request"),
        ),
        (
            "short chunk",
            "Transfer-Encoding: chunked\r\n\r\n5\r\nabc",
            true,
            (400, "bad_request"),
        ),
        (
            "oversized length",
            "Content-Length: 16385\r\n\r\n",
            false,
            (413, "body_too_large"),
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, (label, framing, end_write, expected))| Case {
        label,
        request: format!(
            "{}Connection: close\r\n{framing}",
            door.head(HEALTH, &time, n)
        ),
        end_write,
        expected,
    })
    .collect();
    assert_eq!(
        door.mismatches(cases).await,
        Vec::<String>::new(),
        "malformed framing and an oversized body have different refusals"
    );
}

#[tokio::test]
async fn no_continue_is_sent_before_the_signature_and_length_checks() {
    let door = Door::open().await;
    let unsigned = format!(
        "GET {HEALTH} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\nExpect: 100-continue\r\nContent-Length: 3\r\n\r\n",
        door.port
    );
    let oversized = format!(
        "{}Connection: close\r\nExpect: 100-continue\r\nContent-Length: 16385\r\n\r\n",
        door.head(HEALTH, &now_secs().to_string(), 0)
    );
    let cases = vec![
        Case::new("unsigned", unsigned, BAD_TOKEN),
        Case::new("oversized", oversized, (413, "body_too_large")),
    ];
    assert_eq!(
        door.mismatches(cases).await,
        Vec::<String>::new(),
        "a refusal does not invite the body"
    );
}

#[tokio::test]
async fn only_the_origin_form_reaches_the_router() {
    let door = Door::open().await;
    let time = now_secs().to_string();
    let local = format!("http://localhost:{}{HEALTH}", door.port);
    let cases = [
        ("origin form", HEALTH, (200, "")),
        (
            "foreign authority",
            "http://other.invalid/v1/health",
            BAD_TOKEN,
        ),
        ("own authority", local.as_str(), BAD_TOKEN),
    ]
    .into_iter()
    .map(|(label, target, expected)| (label, target, target, expected))
    .chain([(
        "foreign authority signed as its path",
        "http://other.invalid/v1/health",
        HEALTH,
        BAD_TOKEN,
    )])
    .enumerate()
    .map(|(n, (label, sent, signed, expected))| {
        let request = format!("{}{CLOSE}", door.head_as(sent, signed, &time, n));
        Case::new(label, request, expected)
    })
    .collect();
    assert_eq!(
        door.mismatches(cases).await,
        Vec::<String>::new(),
        "an absolute-form target is refused rather than routed by its path"
    );
}

#[tokio::test]
async fn a_time_header_is_plain_decimal_seconds() {
    let door = Door::open().await;
    let now = now_secs();
    let cases = [
        ("decimal", now.to_string(), (200, "")),
        ("plus sign", format!("+{now}"), BAD_TOKEN),
        ("fraction", format!("{now}.0"), BAD_TOKEN),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, (label, time, expected))| {
        let request = format!("{}{CLOSE}", door.head(HEALTH, &time, n));
        Case::new(label, request, expected)
    })
    .collect();
    assert_eq!(
        door.mismatches(cases).await,
        Vec::<String>::new(),
        "a time header is plain decimal seconds"
    );
}

#[tokio::test]
async fn every_credential_failure_has_the_same_refusal() {
    let door = Door::open().await;
    let now = now_secs();
    let signed = door.head(HEALTH, &now.to_string(), 0);
    let (unsigned, _) = signed.split_once("Authorization:").unwrap();
    let forged = door.head_as(HEALTH, "/v1/healtx", &now.to_string(), 1);
    // A forged signature learns nothing about the clock either when its body is malformed.
    let malformed = |label, time: i64, number| {
        let head = door.head_as(HEALTH, "/v1/healtx", &time.to_string(), number);
        let request = format!("{head}Transfer-Encoding: chunked\r\n{CLOSE}zz\r\n");
        Case::new(label, request, (400, "bad_request"))
    };
    let cases = vec![
        malformed("bad body in the window", now, 5),
        malformed("bad body past the window", now.saturating_sub(120), 6),
        malformed("bad body ahead of the window", now.saturating_add(120), 7),
        Case::new("unsigned", format!("{unsigned}{CLOSE}"), BAD_TOKEN),
        Case::new("wrong signature", format!("{forged}{CLOSE}"), BAD_TOKEN),
        Case::new(
            "not a number",
            format!("{}{CLOSE}", door.head(HEALTH, "not-a-time", 2)),
            BAD_TOKEN,
        ),
        Case::new(
            "past window",
            format!(
                "{}{CLOSE}",
                door.head(HEALTH, &now.saturating_sub(120).to_string(), 3)
            ),
            BAD_TOKEN,
        ),
        Case::new(
            "future window",
            format!(
                "{}{CLOSE}",
                door.head(HEALTH, &now.saturating_add(120).to_string(), 4)
            ),
            BAD_TOKEN,
        ),
    ];
    assert_eq!(
        door.mismatches(cases).await,
        Vec::<String>::new(),
        "credential refusals do not tell the clock window apart"
    );
}

#[tokio::test]
async fn an_unsigned_refusal_does_not_keep_its_connection() {
    let door = Door::open().await;
    let mut socket = connect(door.port).await;
    let keep_alive = format!(
        "GET {HEALTH} HTTP/1.1\r\nHost: localhost:{}\r\n\r\n",
        door.port
    );
    socket
        .get_mut()
        .write_all(keep_alive.as_bytes())
        .await
        .unwrap();
    let refusal = tokio::time::timeout(WAIT, response(&mut socket))
        .await
        .ok()
        .flatten();
    let signed = format!("{}{CLOSE}", door.head(HEALTH, &now_secs().to_string(), 0));
    let answered = door
        .exchange(&signed, false)
        .await
        .map(|answer| answer.status);
    assert_eq!(
        (
            refusal.map(|answer| (answer.status, answer.error, answer.close)),
            answered
        ),
        (Some((401, Some("bad_token".into()), true)), Some(200)),
        "an unsigned refusal closes its connection"
    );
}

/// What a row is about, how it writes the time, the nonce and the signature, and the answer.
type SpelledRow = (&'static str, Spell, Spell, Spell, (u16, &'static str));

#[tokio::test]
async fn signed_credentials_have_one_spelling() {
    let door = Door::open().await;
    let time = now_secs().to_string();
    // Each row writes its own nonce, so that a refusal is about its spelling alone.
    let cases: [SpelledRow; 6] = [
        (
            "canonical",
            str::to_owned,
            str::to_owned,
            str::to_owned,
            (200, ""),
        ),
        (
            "uppercase nonce",
            str::to_owned,
            str::to_ascii_uppercase,
            str::to_owned,
            (200, ""),
        ),
        (
            "short nonce",
            str::to_owned,
            |text| text.chars().skip(1).collect(),
            str::to_owned,
            BAD_TOKEN,
        ),
        (
            "leading zero in time",
            |text| format!("0{text}"),
            str::to_owned,
            str::to_owned,
            BAD_TOKEN,
        ),
        (
            "uppercase signature",
            str::to_owned,
            str::to_owned,
            str::to_ascii_uppercase,
            BAD_TOKEN,
        ),
        (
            "short signature",
            str::to_owned,
            str::to_owned,
            |text| text.chars().skip(1).collect(),
            BAD_TOKEN,
        ),
    ];
    let cases = cases
        .into_iter()
        .enumerate()
        .map(
            |(n, (label, write_time, write_nonce, write_signature, expected))| {
                // The last digit is a letter: an uppercase nonce is another text of the same bytes.
                let nonce = write_nonce(&format!("{n:031x}a"));
                let request = door.head_spelled(&write_time(&time), &nonce, write_signature);
                Case::new(label, request, expected)
            },
        )
        .chain([Case::new(
            "the uppercase nonce again in lowercase",
            door.head_spelled(&time, &format!("{:031x}a", 1), str::to_owned),
            BAD_TOKEN,
        )])
        .collect();
    assert_eq!(
        door.mismatches(cases).await,
        Vec::<String>::new(),
        "signed credentials have one spelling"
    );
}

#[tokio::test]
async fn stopping_does_not_spend_a_nonce() {
    let door = Door::open().await;
    let time = now_secs().to_string();
    const HANDLED: (u16, &str, bool) = (200, "", false);
    const SPENT: (u16, &str, bool) = (BAD_TOKEN.0, BAD_TOKEN.1, false);
    const STOPPING: (u16, &str, bool) = (503, "stopping", false);
    let mut wrong = Vec::new();

    // Two callers with one nonce: at most one is handled.
    let handled = door.head(HEALTH, &time, 0);
    let both = twins(door.port, &format!("{handled}{CLOSE}"), || {}).await;
    if seen(&both) != [HANDLED, SPENT] {
        wrong.push(format!("two callers, one nonce: {both:?}"));
    }

    // The service stops after admission, while the request waits for the database.
    let (release, holder) = hold_database(&door.db).await;
    let waiting = door.head(HEALTH, &time, 1);
    let both = twins(door.port, &format!("{waiting}{CLOSE}"), || {
        door.stopping.store(true, Ordering::SeqCst);
        release.send(()).unwrap();
    })
    .await;
    tokio::time::timeout(WAIT, holder).await.unwrap().unwrap();
    if seen(&both) != [SPENT, STOPPING] {
        wrong.push(format!("stopping during dispatch: {both:?}"));
    }

    // Before the database: the signature first, so that an unsigned caller learns
    // nothing, then stopping; a refused request leaves its nonce for the retry.
    let (unsigned, _) = waiting.split_once("Authorization:").unwrap();
    let forged = door.head_as(HEALTH, "/v1/healtx", &time, 2);
    let fresh = door.head(HEALTH, &time, 3);
    let cases = vec![
        Case::new(
            "unsigned while stopping",
            format!("{unsigned}{CLOSE}"),
            BAD_TOKEN,
        ),
        Case::new(
            "wrong signature while stopping",
            format!("{forged}{CLOSE}"),
            BAD_TOKEN,
        ),
        Case::new(
            "retry of the request refused while stopping",
            format!("{waiting}{CLOSE}"),
            (503, "stopping"),
        ),
        Case::new(
            "valid while stopping",
            format!("{fresh}{CLOSE}"),
            (503, "stopping"),
        ),
        Case::new(
            "same request again while stopping",
            format!("{fresh}{CLOSE}"),
            (503, "stopping"),
        ),
    ];
    wrong.extend(door.mismatches(cases).await);
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "stopping does not spend a nonce"
    );
}
