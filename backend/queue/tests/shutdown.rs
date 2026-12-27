use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use velody_queue::auth::{
    NONCE_CAPACITY, NonceCache, compute_signature, derive_key, hex_encode, proof_hex, signed_text,
};
use velody_queue::config::{Settings, Times, UnitPrefix};
use velody_queue::db::{open_database, prepare_storage};
use velody_queue::sched::Runner;
use velody_queue::server::{AppState, PRE_AUTH_WAIT, serve};

mod support;
use support::TestDir;

const TOKEN: &[u8] = b"made-up-test-token-0123456789";

/// A listener with the `serve` task behind it and one connected client.
async fn start_serve(
    pre_auth_wait: Duration,
    drain_bound: Duration,
) -> (
    TcpStream,
    u16,
    tokio::task::JoinHandle<()>,
    Arc<AtomicBool>,
    Arc<Notify>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("local addr").port();
    let dir = TestDir::new("velody-queue-shutdown");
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
    let runner = Runner::new(settings, &storage, db, Arc::clone(&stopping)).expect("runner");
    let state = AppState {
        key: derive_key(TOKEN),
        port,
        nonces: Arc::new(Mutex::new(NonceCache::new(NONCE_CAPACITY))),
        runner,
    };
    let notify = Arc::clone(&shutdown);
    let handle = tokio::spawn(async move {
        let _dir = dir;
        let _storage = storage;
        serve(listener, state, notify, pre_auth_wait, drain_bound).await;
    });
    let client = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    (client, port, handle, stopping, shutdown)
}

fn stop(stopping: &Arc<AtomicBool>, shutdown: &Arc<Notify>) {
    stopping.store(true, Ordering::SeqCst);
    shutdown.notify_one();
}

fn partial_head(port: u16) -> Vec<u8> {
    format!("GET /v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n").into_bytes()
}

#[tokio::test]
async fn request_running_at_shutdown_gets_stopping_answer() {
    let (mut client, port, handle, stopping, shutdown) =
        start_serve(Duration::from_secs(5), Duration::from_secs(10)).await;
    let body = b"z".repeat(100);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("time")
        .as_secs()
        .to_string();
    let nonce = "abcdef0123456789abcdef0123456789";
    let key = derive_key(TOKEN);
    let sig = hex_encode(&compute_signature(
        &key,
        &signed_text("POST", "/v1/health", &t, nonce, &body),
    ));
    let headers = format!(
        "POST /v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Velody-Time: {t}\r\n\
         X-Velody-Nonce: {nonce}\r\nAuthorization: Velody-Queue {sig}\r\nContent-Length: 100\r\n\
         Connection: close\r\n\r\n"
    );
    client.write_all(headers.as_bytes()).await.expect("headers");
    client.write_all(&body[..50]).await.expect("first half");
    tokio::time::sleep(Duration::from_millis(150)).await;
    stop(&stopping, &shutdown);
    tokio::time::sleep(Duration::from_millis(100)).await;
    client.write_all(&body[50..]).await.expect("second half");
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), client.read_to_end(&mut response))
        .await
        .expect("response within bound")
        .expect("read response");
    let text = String::from_utf8_lossy(&response);
    assert!(
        text.starts_with("HTTP/1.1 503"),
        "expected 503, got {text:?}"
    );
    assert!(
        text.contains(r#""error":"stopping""#),
        "expected stopping body, got {text:?}"
    );
    assert!(
        text.to_lowercase().contains(&proof_hex(&key, nonce)),
        "expected proof, got {text:?}"
    );
    tokio::time::timeout(Duration::from_secs(3), handle)
        .await
        .expect("serve drains")
        .expect("serve task");
}

#[tokio::test]
async fn drain_bound_ends_serving_while_a_connection_is_open() {
    // The unfinished head is cut by the drain bound, not its read budget.
    let (mut client, port, handle, stopping, shutdown) =
        start_serve(Duration::from_secs(60), Duration::from_millis(500)).await;
    client
        .write_all(&partial_head(port))
        .await
        .expect("partial head");
    tokio::time::sleep(Duration::from_millis(100)).await;
    stop(&stopping, &shutdown);
    tokio::time::timeout(Duration::from_secs(3), handle)
        .await
        .expect("the drain bound ends serving")
        .expect("serve task");
    drop(client);
}

fn signed_health(port: u16, target: &str, n: usize, body: &[u8]) -> String {
    let time = velody_queue::auth::now_secs().to_string();
    let nonce = format!("{n:032x}");
    let sig = hex_encode(&compute_signature(
        &derive_key(TOKEN),
        &signed_text("GET", target, &time, &nonce, body),
    ));
    format!(
        "GET {target} HTTP/1.1\r\nHost: localhost:{port}\r\nX-Velody-Time: {time}\r\nX-Velody-Nonce: {nonce}\r\nAuthorization: Velody-Queue {sig}\r\n"
    )
}

async fn answer(client: &mut TcpStream, wait: Duration) -> String {
    let mut response = String::new();
    tokio::time::timeout(wait, client.read_to_string(&mut response))
        .await
        .expect("connection should close")
        .unwrap();
    response
}

#[tokio::test]
async fn first_head_and_body_share_one_budget() {
    let budget = PRE_AUTH_WAIT;
    let (mut client, port, handle, stopping, shutdown) = start_serve(budget, budget).await;
    client.write_all(&partial_head(port)).await.unwrap();
    assert!(answer(&mut client, budget * 2).await.is_empty());
    let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let head = signed_health(port, "/v1/health", 1, b"abc");
    let (first, rest) = head.split_at(10);
    client.write_all(first.as_bytes()).await.unwrap();
    tokio::time::sleep(budget / 2).await;
    client
        .write_all(format!("{rest}Content-Length: 3\r\n\r\na").as_bytes())
        .await
        .unwrap();
    let reply = answer(&mut client, budget).await;
    assert!(
        reply.starts_with("HTTP/1.1 408") && !reply.contains("x-velody-proof"),
        "{reply:?}"
    );
    stop(&stopping, &shutdown);
    handle.await.unwrap();
}

#[tokio::test]
async fn hyper_frames_each_request_on_a_signed_connection() {
    let budget = Duration::from_secs(1);
    let (mut client, port, handle, stopping, shutdown) = start_serve(budget, budget).await;
    let head = signed_health(port, "/v1/health", 4, b"");
    client
        .write_all(format!("{head}\r\n").as_bytes())
        .await
        .unwrap();
    let mut status = [0; 12];
    tokio::time::timeout(budget, client.read_exact(&mut status))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&status, b"HTTP/1.1 200");
    // The next request starts after the original accept deadline.
    tokio::time::sleep(budget * 2).await;
    let cases = [
        "Content-Length: 3\r\nContent-Length: 3\r\n\r\nabc".to_owned(),
        "Transfer-Encoding: gzip, chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n".to_owned(),
        format!(
            "Transfer-Encoding: chunked\r\n\r\n{}3\r\nabc\r\n0\r\n\r\n",
            "0".repeat(33_000)
        ),
        "Content-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n".to_owned(),
    ];
    let mut pipeline = String::new();
    for (n, frame) in cases.into_iter().enumerate() {
        let head = signed_health(port, "/v1/health", n, b"abc");
        pipeline += &head;
        pipeline += &frame;
    }
    client.write_all(pipeline.as_bytes()).await.unwrap();
    let response = answer(&mut client, Duration::from_secs(2)).await;
    assert_eq!(
        response.matches("HTTP/1.1 200 OK").count(),
        4,
        "{response:?}"
    );
    assert!(response.contains("connection: close\r\n"));
    for n in 0..4 {
        let proof = proof_hex(&derive_key(TOKEN), &format!("{n:032x}"));
        assert!(response.contains(&proof));
    }
    stop(&stopping, &shutdown);
    handle.await.unwrap();
}

#[tokio::test]
async fn request_line_counts_toward_the_head_limit() {
    let wait = Duration::from_secs(2);
    let (mut client, port, handle, stopping, shutdown) = start_serve(wait, wait).await;
    let base = "/v1/health?x=";
    let close = "Connection: close\r\n\r\n";
    let pad = 8192 - signed_health(port, base, 0, b"").len() - close.len();
    for (n, status) in ["200", "413"].into_iter().enumerate() {
        let target = format!("{base}{}", "x".repeat(pad + n));
        let head = signed_health(port, &target, n, b"");
        client
            .write_all(format!("{head}{close}").as_bytes())
            .await
            .unwrap();
        assert!(
            answer(&mut client, wait)
                .await
                .starts_with(&format!("HTTP/1.1 {status}"))
        );
        client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    }
    drop(client);
    stop(&stopping, &shutdown);
    handle.await.unwrap();
}
