//! Real HTTP/1 exchanges through Hyper and the serial worker, on in-memory streams only.

use super::*;
use crate::local::{self, Job, WAITING, serve};
use http_body_util::Full;
use hyper::Request;
use hyper::header::CONTENT_LENGTH;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use velody_logic::sys;

fn one<T>(queued: T) -> Arc<Mutex<T>> {
    Arc::new(Mutex::new(queued))
}

fn run(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    runtime.block_on(async { tokio::time::timeout(Duration::from_secs(10), test).await.unwrap() });
}

async fn exchange(jobs: &mpsc::Sender<Job<Task>>, target: &str, headers: &str, body: &[u8]) -> (u16, Value) {
    let (mut client, socket) = tokio::io::duplex(4096);
    let caller = async {
        let head = format!("{target} HTTP/1.1\r\nHost: localhost\r\n{headers}\r\n");
        client.write_all(head.as_bytes()).await.unwrap();
        client.write_all(body).await.unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();
        response
    };
    let (raw, ()) = tokio::join!(caller, local::connection::<Both<Synthetic>>(socket, jobs.clone()));
    let (head, data) = raw.split_once("\r\n\r\n").unwrap();
    let head = head.to_ascii_lowercase();
    let length = format!("content-length: {}", data.len());
    for header in ["content-type: application/json", "connection: close", &length] {
        assert!(head.lines().any(|line| line == header), "missing {header} in {head}");
    }
    let status = head.split_ascii_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(data).unwrap())
}

async fn post(jobs: &mpsc::Sender<Job<Task>>, target: &str, body: &[u8]) -> (u16, Value) {
    exchange(jobs, target, &format!("Content-Length: {}\r\n", body.len()), body).await
}

struct Synthetic;

impl Models for Synthetic {
    fn sound(&mut self, pcm: &[u8]) -> Result<[f64; 9], Error> {
        match pcm {
            b"short" => Err(Error::Bad("too short".into())),
            b"private" => Err(Error::Bad("private model detail".into())),
            b"oom" => Err(Error::NoMemory),
            b"nan" => Ok([f64::NAN; 9]),
            _ => {
                assert_eq!(pcm, [0x00, 0x80, 0xff, 0x7f].repeat(6000));
                Ok([0.5, 0.25, 0.75, 0.0, 1.0, 0.1, 0.2, 0.3, 0.4])
            }
        }
    }

    fn mean(&mut self, texts: &[String], question: bool) -> Result<Vec<f32>, Error> {
        assert!(!texts.is_empty(), "empty lists should not run inference");
        match texts[0].as_str() {
            "first" => {
                assert!(question);
                assert_eq!(texts, ["first", "둘"]);
                Ok([[1.0; 768], [-2.5; 768]].concat())
            }
            "" => {
                assert!(!question);
                Ok(vec![-0.0; 768])
            }
            "bad width" => Ok(vec![0.0; 767]),
            "infinite" => Ok(vec![f32::INFINITY; 768]),
            "failure" => Err(Error::Model),
            _ if texts.len() == 1024 || texts[0].len() == 65_536 => Err(Error::NoMemory),
            _ => panic!("invalid input reached the model"),
        }
    }
}

#[test]
fn health_pcm_and_little_endian_rows() {
    run(async {
        let (jobs, queued) = mpsc::channel(WAITING);
        let worker = sys::blocking(move || local::work(Both(Synthetic), &one(queued)));
        let sounds = ["speech", "singing", "music", "hymn", "sermon", "meeting", "chat", "crowd", "car"];
        assert_eq!(exchange(&jobs, "GET /health", "", b"").await, (200, json!({"ok":true,"sounds":sounds})));
        let pcm = [0x00, 0x80, 0xff, 0x7f].repeat(6000);
        let scores =
            json!({"speech":0.5,"singing":0.25,"music":0.75,"hymn":0.0,"sermon":1.0,"meeting":0.1,"chat":0.2,"crowd":0.3,"car":0.4});
        assert_eq!(post(&jobs, "POST /sound", &pcm).await, (200, scores));
        let asked = br#"{"texts":["first","\ub458"],"question":true}"#;
        let rows = [[0, 0, 128, 63].repeat(768), [0, 0, 32, 192].repeat(768)].concat();
        assert_eq!(post(&jobs, "POST /mean", asked).await, (200, json!({"vectors":STANDARD.encode(rows)})));
        let negative_zero = STANDARD.encode([0, 0, 0, 128].repeat(768));
        assert_eq!(post(&jobs, "POST /mean", br#"{"texts":[""]}"#).await, (200, json!({"vectors":negative_zero})));
        assert_eq!(post(&jobs, "POST /mean", br#"{"texts":[]}"#).await, (200, json!({"vectors":""})));
        drop(jobs);
        worker.await.unwrap();
    });
}

#[test]
fn invalid_requests_and_model_errors_do_not_disclose_input() {
    run(async {
        let (jobs, queued) = mpsc::channel(WAITING);
        let worker = sys::blocking(move || local::work(Both(Synthetic), &one(queued)));
        for target in ["GET /mean", "POST /health", "GET /health?private", "POST /private", "GET http://example.invalid/health"] {
            assert_eq!(exchange(&jobs, target, "", b"").await, (404, json!({})));
        }
        assert_eq!(exchange(&jobs, "PUT /sound", "", b"").await, (501, json!({"error":"not implemented"})));
        for body in [
            "private",
            "{}",
            r#"[["private"],true]"#,
            r#"{"texts":"private"}"#,
            r#"{"texts":[null]}"#,
            r#"{"texts":["private"],"question":1}"#,
            r#"{"texts":[],"texts":[]}"#,
        ] {
            assert_eq!(post(&jobs, "POST /mean", body.as_bytes()).await, (400, json!({"error":"invalid mean request"})));
        }
        // Serde may skip an unrecognized value without decoding the bytes of its string.
        let invalid = b"{\"texts\":[],\"extra\":\"\xff\"}";
        assert_eq!(post(&jobs, "POST /mean", invalid).await, (400, json!({"error":"invalid mean request"})));
        for (input, status, reason) in [
            ("private", 400, "invalid input"),
            ("short", 400, "too short"),
            ("oom", 503, "no room on the card"),
            ("nan", 500, "model failed"),
        ] {
            assert_eq!(post(&jobs, "POST /sound", input.as_bytes()).await, (status, json!({"error":reason})));
        }
        for input in ["bad width", "infinite", "failure"] {
            let body = json!({"texts":[input]}).to_string();
            assert_eq!(post(&jobs, "POST /mean", body.as_bytes()).await, (500, json!({"error":"model failed"})));
        }
        drop(jobs);
        worker.await.unwrap();
    });
}

#[test]
fn text_limits_are_inclusive_and_apply_before_inference() {
    run(async {
        let (jobs, queued) = mpsc::channel(WAITING);
        let worker = sys::blocking(move || local::work(Both(Synthetic), &one(queued)));
        // The synthetic model reports OOM at the exact boundaries, independently of transport admission.
        for texts in [vec!["x".to_owned(); 1024], vec!["x".repeat(65_536)]] {
            let body = json!({"texts":texts}).to_string();
            assert_eq!(post(&jobs, "POST /mean", body.as_bytes()).await, (503, json!({"error":"no room on the card"})));
        }
        for texts in [vec!["x".to_owned(); 1025], vec!["x".repeat(65_537)]] {
            let body = json!({"texts":texts}).to_string();
            assert_eq!(post(&jobs, "POST /mean", body.as_bytes()).await, (400, json!({"error":"invalid mean request"})));
        }
        drop(jobs);
        worker.await.unwrap();
    });
}

#[test]
fn recall_receives_the_ordered_rows_and_handles_a_failed_model() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let client = velody_out::voice::Senses::at(format!("http://{}", listener.local_addr().unwrap()));
        let (stop, stopped) = oneshot::channel();
        let service = sys::task(serve(vec![Both(Synthetic)], listener, async move { stopped.await.unwrap() }));
        let rows = client.mean(&["first", "둘"], true, 3.0).await.unwrap();
        assert_eq!(rows, [[1.0; WIDTH], [-2.5; WIDTH]]);
        assert!(client.mean(&["failure"], false, 3.0).await.unwrap_err().letters_must_do());
        assert_eq!(client.mean(&[], false, 3.0).await.unwrap(), Vec::<[f32; WIDTH]>::new());
        client.settle().await;
        stop.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(3), service).await.unwrap().unwrap().unwrap();
    });
}

struct Gated {
    started: mpsc::Sender<&'static str>,
    release: std::sync::mpsc::Receiver<()>,
}

impl Models for Gated {
    fn sound(&mut self, _: &[u8]) -> Result<[f64; 9], Error> {
        self.started.try_send("sound").unwrap();
        self.release.recv_timeout(Duration::from_secs(5)).unwrap();
        Ok([0.0; 9])
    }

    fn mean(&mut self, _: &[String], _: bool) -> Result<Vec<f32>, Error> {
        self.started.try_send("mean").unwrap();
        Ok(vec![0.5; 768])
    }
}

#[test]
fn blocked_inference_leaves_health_and_admission_live_and_shutdown_joins_the_worker() {
    run(async {
        let (started, mut calls) = mpsc::channel(2);
        let (release, gate) = std::sync::mpsc::sync_channel(1);
        let (jobs, queued) = mpsc::channel(1);
        let worker = sys::blocking(move || local::work(Both(Gated { started, release: gate }), &one(queued)));
        let active = jobs.clone();
        let sound = sys::task(async move { post(&active, "POST /sound", b"pcm").await });
        assert_eq!(calls.recv().await, Some("sound"));
        {
            let body = Bytes::from_static(br#"{"texts":["queued"]}"#);
            let request = Request::post("/mean").header(CONTENT_LENGTH, body.len()).body(Full::new(body)).unwrap();
            let mut next = std::pin::pin!(local::handle::<Both<Synthetic>>(&jobs, request));
            tokio::select! {
                biased;
                _reply = &mut next => panic!("second inference finished before the first"),
                () = std::future::ready(()) => {}
            }
            assert_eq!(exchange(&jobs, "GET /health", "", b"").await, (200, json!({"ok":true,"sounds":SOUNDS})));
            // No upload bytes are sent. Oversize and missing sizes must fail even before the full queue is checked.
            for (headers, status, message) in [
                ("", 400, "invalid body size"),
                ("Content-Length: 0\r\n", 400, "too short"),
                ("Transfer-Encoding: chunked\r\n", 400, "invalid body size"),
                ("Content-Length: 16000001\r\n", 413, "body too large"),
                ("Content-Length: 16000000\r\n", 503, "service busy"),
            ] {
                assert_eq!(exchange(&jobs, "POST /sound", headers, b"").await, (status, json!({"error":message})));
            }
            assert!(calls.is_empty());
            release.send(()).unwrap();
            assert_eq!(sound.await.unwrap().0, 200);
            assert_eq!(next.await.unwrap().status(), 200);
            assert_eq!(calls.recv().await, Some("mean"));
        }
        drop(jobs);
        worker.await.unwrap();
        assert_eq!(calls.recv().await, None);
    });
}

#[test]
fn cancelled_work_stays_bounded_and_is_skipped_on_shutdown() {
    run(async {
        let (jobs, queued) = mpsc::channel(1);
        let body = Bytes::from_static(br#"{"texts":["abandoned"]}"#);
        let request = Request::post("/mean").header(CONTENT_LENGTH, body.len()).body(Full::new(body)).unwrap();
        tokio::select! {
            biased;
            _reply = local::handle::<Both<Synthetic>>(&jobs, request) => panic!("reply before worker started"),
            () = std::future::ready(()) => {}
        }
        // The first caller is gone, but its body still occupies the only slot until the worker takes it.
        assert_eq!(post(&jobs, "POST /mean", br#"{"texts":[]}"#).await, (503, json!({"error":"service busy"})));
        drop(jobs);
        // Synthetic rejects the abandoned input if the worker tries to run inference after cancellation.
        sys::blocking(move || local::work(Both(Synthetic), &one(queued))).await.unwrap();
    });
}
