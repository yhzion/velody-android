//! The service while it runs and while it ends: health answers while a write holds the
//! database (9.1, 9.2 operation 11), and a stop cuts the daily copy and leaves no `.part`
//! behind (9.6, 10).

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use velody_queue::auth::{
    NONCE_CAPACITY, NonceCache, compute_signature, derive_key, hex_encode, now_secs, proof_hex,
    signed_text,
};
use velody_queue::config::{Settings, Times, UnitPrefix};
use velody_queue::db::{self, open_database, prepare_storage};
use velody_queue::sched::{self, Runner};
use velody_queue::server::{AppState, serve, serve_until};

mod support;
use support::TestDir;

const TOKEN: &[u8] = b"made-up-running-guard-token";
const HEALTH: &str = "/v1/health";
/// 9.1: two seconds for a non-stream call, a blocked write or not.
const ANSWER_BOUND: Duration = Duration::from_secs(2);
const DRAIN_BOUND: Duration = Duration::from_secs(1);
const JOB: &str = "q-00000000000000000000000000000000";
const AT: &str = "2026-01-01T00:00:00Z";
const NONCE: &str = "0123456789abcdef0123456789abcdef";
const LATER_NONCE: &str = "fedcba9876543210fedcba9876543210";

fn settings(dir: &TestDir, tag: &str) -> Settings {
    Settings {
        home: dir.to_path_buf(),
        runtime: dir.to_path_buf(),
        xdg_runtime: dir.to_path_buf(),
        prefix: UnitPrefix::parse(&format!("vqt-{tag}")).unwrap(),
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
    }
}

/// A runner over a fresh file in `dir`.
fn runner(dir: &TestDir, tag: &str, stopping: &Arc<AtomicBool>) -> (Arc<Runner>, db::Storage) {
    let storage = prepare_storage(dir).unwrap();
    let db = open_database(&storage.db_path, &storage.backups_dir).unwrap();
    let runner = Runner::new(
        settings(dir, tag),
        &storage,
        Arc::new(Mutex::new(db)),
        Arc::clone(stopping),
    )
    .unwrap();
    (runner, storage)
}

/// A `serve` task behind a loopback listener, with the switches that end it.
struct Served {
    port: u16,
    key: [u8; 32],
    runner: Arc<Runner>,
    stopping: Arc<AtomicBool>,
    shutdown: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl Served {
    async fn open(tag: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let dir = TestDir::new(&format!("velody-queue-{tag}"));
        let stopping = Arc::new(AtomicBool::new(false));
        let (runner, storage) = runner(&dir, tag, &stopping);
        let key = derive_key(TOKEN);
        let state = AppState {
            key,
            port,
            nonces: Arc::new(Mutex::new(NonceCache::new(NONCE_CAPACITY))),
            runner: Arc::clone(&runner),
        };
        let shutdown = Arc::new(Notify::new());
        let task = velody_queue::sys::task({
            let notify = Arc::clone(&shutdown);
            async move {
                let _dir = dir;
                let _storage = storage;
                serve(listener, state, notify, ANSWER_BOUND, DRAIN_BOUND).await;
            }
        });
        Self {
            port,
            key,
            runner,
            stopping,
            shutdown,
            task,
        }
    }

    /// 9.6 as the service sees it: the signal, then the end of serving.
    async fn end(self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.shutdown.notify_one();
        tokio::time::timeout(Duration::from_secs(5), self.task)
            .await
            .expect("serving ends")
            .expect("the serve task");
    }
}

/// The answer to one signed `GET /v1/health` (9.1) within `ANSWER_BOUND`: its status, its
/// body and whether the proof is there; `None` when no whole answer came in time.
async fn health_within(
    port: u16,
    key: &[u8; 32],
    nonce: &str,
) -> Option<(u16, serde_json::Value, bool)> {
    let time = now_secs().to_string();
    let signature = hex_encode(&compute_signature(
        key,
        &signed_text("GET", HEALTH, &time, nonce, b""),
    ));
    let request = format!(
        "GET {HEALTH} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Velody-Time: {time}\r\n\
         X-Velody-Nonce: {nonce}\r\nAuthorization: Velody-Queue {signature}\r\n\
         Connection: close\r\n\r\n"
    );
    let exchange = async {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        socket.write_all(request.as_bytes()).await.ok()?;
        let mut raw = Vec::new();
        socket.read_to_end(&mut raw).await.ok()?;
        Some(raw)
    };
    let raw = tokio::time::timeout(ANSWER_BOUND, exchange).await.ok()??;
    let text = String::from_utf8_lossy(&raw);
    let status = text.split(' ').nth(1)?.parse().ok()?;
    let (head, body) = text.split_once("\r\n\r\n")?;
    let proof = head.to_lowercase().contains(&proof_hex(key, nonce));
    Some((status, serde_json::from_str(body).ok()?, proof))
}

/// 9.2 operation 11 of a well database: the two counters as they are committed.
fn ok(latest_seq: i64, unfinished: i64) -> serde_json::Value {
    serde_json::json!({
        "status": "ok",
        "schema": 1,
        "latest_seq": latest_seq,
        "unfinished": unfinished
    })
}

#[tokio::test]
async fn health_answers_while_a_write_holds_the_database() {
    let served = Served::open("running-health").await;
    // One job and one news row are committed: the file says `latest_seq` 1, `unfinished` 1.
    served
        .runner
        .with(|conn| {
            conn.execute(
                "INSERT INTO jobs (id, seq, order_no, kind, strict, request, title, device, gpu,
                 match_key, replaces, state, version, revision, admitted_at, result_state)
                 VALUES (?1, 1, 1, 'podcast', 0, '{}', 'Made up',
                 'velody-pod-00000000000000000000000000000000', NULL, 'm-guard', '[]', 'queued',
                 0, 0, ?2, 'ordinary')",
                [JOB, AT],
            )?;
            conn.execute(
                "INSERT INTO news (job, state, at, applied) VALUES (?1, 'queued', ?2, 'x')",
                [JOB, AT],
            )?;
            Ok(())
        })
        .unwrap();
    // A second news row, its transaction held open by a thread through the runner until
    // the test says on: nothing of it is committed while health is asked.
    let (begun, begun_rx) = mpsc::sync_channel::<()>(1);
    let (release, released) = mpsc::sync_channel::<()>(0);
    let holder = {
        let runner = Arc::clone(&served.runner);
        velody_queue::sys::thread("guard-held-write", move || {
            runner.with(|conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO news (job, state, at, applied) VALUES (?1, 'queued', ?2, 'y')",
                    [JOB, AT],
                )?;
                begun.send(()).unwrap();
                released.recv().unwrap();
                Ok(tx.commit()?)
            })
        })
        .unwrap()
    };
    begun_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the write is open");
    let blocked = health_within(served.port, &served.key, NONCE).await;
    // Whatever came, the write ends, and the same call then shows what it committed.
    release.send(()).unwrap();
    holder.join().unwrap().unwrap();
    let after = health_within(served.port, &served.key, LATER_NONCE).await;
    served.end().await;
    assert_eq!(
        (blocked, after),
        (Some((200, ok(1, 1), true)), Some((200, ok(2, 1), true)),),
        "health answers within two seconds while a write is open"
    );
}

#[tokio::test]
async fn the_http_drain_uses_the_signal_deadline_not_a_fresh_budget() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let dir = TestDir::new("velody-queue-drain-deadline");
    let stopping = Arc::new(AtomicBool::new(false));
    let (runner, _storage) = runner(&dir, "drain-deadline", &stopping);
    let key = derive_key(TOKEN);
    let state = AppState {
        key,
        port,
        nonces: Arc::new(Mutex::new(NonceCache::new(NONCE_CAPACITY))),
        runner,
    };
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let serving = velody_queue::sys::task(serve_until(
        listener,
        state,
        async { stopped.await.unwrap() },
        ANSWER_BOUND,
        Duration::from_secs(30),
    ));
    let time = now_secs().to_string();
    let signature = hex_encode(&compute_signature(
        &key,
        &signed_text("GET", HEALTH, &time, NONCE, b""),
    ));
    let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!(
        "GET {HEALTH} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Velody-Time: {time}\r\n\
         X-Velody-Nonce: {NONCE}\r\nAuthorization: Velody-Queue {signature}\r\n\r\n"
    );
    client.write_all(request.as_bytes()).await.unwrap();
    let mut status = [0; 12];
    tokio::time::timeout(ANSWER_BOUND, client.read_exact(&mut status))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&status, b"HTTP/1.1 200", "a live keep-alive connection");

    let deadline = Instant::now();
    stop.send(deadline).unwrap();
    let ended = tokio::time::timeout(ANSWER_BOUND, serving).await;
    assert_eq!(
        ended.ok().map(Result::unwrap),
        Some(deadline),
        "an already spent budget must not start a fresh drain"
    );
    assert!(stopping.load(Ordering::SeqCst));
    drop(client);
}

#[tokio::test]
async fn a_stop_cuts_the_daily_copy_and_leaves_no_part() {
    let dir = TestDir::new("velody-queue-running-copy");
    let stopping = Arc::new(AtomicBool::new(false));
    let (runner, storage) = runner(&dir, "running-copy", &stopping);
    let backups = &storage.backups_dir;
    let previous = "queue-20200101-000000.db";
    velody_queue::sys::write_file(backups.join(previous), "the copy of an earlier day").unwrap();
    // A file long enough that the copy is still being made when the stop comes.
    runner
        .with(|conn| {
            let tx = conn.transaction()?;
            tx.execute_batch("CREATE TABLE bulk (b BLOB)")?;
            let page = vec![0u8; 1 << 20];
            let mut insert = tx.prepare("INSERT INTO bulk VALUES (?1)")?;
            for _ in 0..48 {
                insert.execute([&page[..]])?;
            }
            drop(insert);
            Ok(tx.commit()?)
        })
        .unwrap();
    // The upkeep thread copies at once: the newest copy is from another day.
    sched::serve(Arc::clone(&runner));
    let making = async {
        loop {
            let growing = fs::read_dir(backups).unwrap().flatten().any(|entry| {
                entry.file_name().to_string_lossy().ends_with(".part")
                    && entry.metadata().map_or(0, |meta| meta.len()) > 0
            });
            if growing {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), making)
        .await
        .expect("the daily copy is being made");
    runner.close();
    let mut left: Vec<String> = fs::read_dir(backups)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort_unstable();
    assert_eq!(
        left,
        [previous],
        "a stop cuts the daily copy and leaves no .part in backups"
    );
}
