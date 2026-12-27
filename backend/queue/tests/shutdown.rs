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
use velody_queue::server::{AppState, serve};

const TOKEN: &[u8] = b"made-up-test-token-0123456789";

/// A listener with the `serve` task behind it and one connected client.
async fn start_serve(
    header_timeout: Duration,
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
    let dir = std::env::temp_dir().join(format!(
        "velody-queue-shutdown-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    let storage = prepare_storage(&dir).expect("test storage");
    let db = open_database(&storage.db_path, &storage.backups_dir).expect("db connection");
    let stopping = Arc::new(AtomicBool::new(false));
    let shutdown = Arc::new(Notify::new());
    let db = Arc::new(Mutex::new(db));
    let settings = Settings {
        home: dir.clone(),
        runtime: dir.clone(),
        xdg_runtime: dir.clone(),
        prefix: UnitPrefix::parse("test-queue").expect("prefix"),
        worker_dir: None,
        python: "python3".into(),
        memory_max: "1G".into(),
        episodes: dir.clone(),
        helper: dir.join("velody-queue"),
        times: Times {
            settle_every: Duration::from_secs(5),
            launch_limit: Duration::from_secs(20),
            stop_escalate: 30,
            runtime_max: 1800,
            timeout_stop: 10,
            stray_every: Duration::from_secs(300),
            disk_recheck: Duration::from_secs(60),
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
    let handle = tokio::spawn(serve(
        listener,
        state,
        Arc::clone(&shutdown),
        header_timeout,
        drain_bound,
    ));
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
async fn idle_connection_does_not_block_shutdown() {
    // The client sends half a head and keeps its connection open until `serve` has ended.
    let (mut client, port, handle, stopping, shutdown) =
        start_serve(Duration::from_secs(2), Duration::from_secs(10)).await;
    client
        .write_all(&partial_head(port))
        .await
        .expect("partial head");
    tokio::time::sleep(Duration::from_millis(100)).await;
    stop(&stopping, &shutdown);
    tokio::time::timeout(Duration::from_secs(4), handle)
        .await
        .expect("serve ends although the idle connection stays open")
        .expect("serve task");
    drop(client);
}

#[tokio::test]
async fn drain_bound_ends_serving_while_a_connection_is_open() {
    // A head that would take 60 s is cut by the drain bound alone.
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

#[tokio::test]
async fn ambiguous_framing_does_not_consume_the_nonce() {
    let (mut client, port, handle, stopping, shutdown) =
        start_serve(Duration::from_secs(2), Duration::from_secs(3)).await;
    let t = velody_queue::auth::now_secs().to_string();
    let key = derive_key(TOKEN);
    let nonce = "ab".repeat(16);
    let sig = hex_encode(&compute_signature(
        &key,
        &signed_text("GET", "/v1/health", &t, &nonce, b""),
    ));
    let head = format!(
        "GET /v1/health HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\nX-Velody-Time: {t}\r\nX-Velody-Nonce: {nonce}\r\nAuthorization: Velody-Queue {sig}\r\nContent-Length: 0\r\n"
    );
    for extra in [
        "Content-Length: 0\r\n\r\n",
        "Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        "\r\n",
    ] {
        client
            .write_all(format!("{head}{extra}").as_bytes())
            .await
            .expect("request");
        let mut answer = String::new();
        tokio::time::timeout(Duration::from_secs(2), client.read_to_string(&mut answer))
            .await
            .expect("not stalled")
            .expect("answer");
        if extra == "\r\n" {
            assert!(answer.starts_with("HTTP/1.1 200"));
            assert!(answer.contains(&proof_hex(&key, &nonce)));
        } else {
            assert!(answer.starts_with("HTTP/1.1 400"));
            assert!(answer.contains(r#""error":"bad_request""#));
            assert!(!answer.contains("x-velody-proof"));
            client = TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connect");
        }
    }
    stop(&stopping, &shutdown);
    handle.await.expect("serve drains");
}
