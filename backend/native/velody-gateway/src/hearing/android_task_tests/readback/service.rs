//! Exercise the real startup probe and private HTTP client against a loopback-only service on an OS-selected port.

use std::convert::Infallible;

use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming as Body};
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use velody_logic::protocol::{FEATURES, SAMPLE_RATE, server_version};

use super::*;

const YES: &str = r#"{"private_synthesis":true,"other":0}"#;

struct Service {
    health: Cell<&'static str>,
    status: Cell<u16>,
    cache: Cell<&'static str>,
    calls: RefCell<Vec<(String, String, Value)>>,
}

impl Service {
    async fn respond(&self, request: Request<Body>) -> Result<Response<Full<Bytes>>, Infallible> {
        let (parts, body) = request.into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        let path = parts.uri.path();
        let data = if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).unwrap() };
        self.calls.borrow_mut().push((parts.method.to_string(), path.to_owned(), data));
        let response = Response::builder().header("Connection", "close").header("Location", "/forbidden");
        let response = match path {
            "/health" => {
                response.header("Content-Type", "application/json").body(Full::new(Bytes::from_static(self.health.get().as_bytes())))
            }
            "/synth-private" => {
                assert_eq!(parts.headers.get("Content-Type").unwrap(), "application/json");
                let body = if self.status.get() == 200 {
                    wav_bytes(&[0.5; FRAME_SAMPLES], SAMPLE_RATE).unwrap()
                } else {
                    MARKER.as_bytes().to_vec()
                };
                response
                    .status(self.status.get())
                    .header("Content-Type", "audio/wav")
                    .header("Cache-Control", self.cache.get())
                    .body(Full::new(Bytes::from(body)))
            }
            _ => response.status(404).body(Full::new(Bytes::new())),
        };
        Ok(response.unwrap())
    }

    async fn serve(&self, listener: &TcpListener) {
        while let Ok((stream, _)) = listener.accept().await {
            let service = service_fn(|request| self.respond(request));
            // A refusal's body is deliberately not read by the gateway.
            drop(hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), service).await);
        }
    }
}

fn probe() -> (String, String, Value) {
    ("GET".to_owned(), "/health".to_owned(), Value::Null)
}

fn post() -> (String, String, Value) {
    ("POST".to_owned(), "/synth-private".to_owned(), json!({"text":MARKER}))
}

#[tokio::test(flavor = "current_thread")]
async fn only_positive_local_health_enables_readback_and_private_refusals_never_fall_back() {
    LocalSet::new()
        .run_until(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let room = Room::new();
            let mut config = Config::read().unwrap();
            config.memory_db = room.0.join("memory.db");
            config.tts_url = format!("http://{}/", listener.local_addr().unwrap());
            let service =
                Service { health: Cell::new(YES), status: Cell::new(200), cache: Cell::new("no-store"), calls: RefCell::default() };
            let log = Arc::new(Mutex::new(Vec::new()));
            let _capture = tracing::subscriber::set_default(Log(Arc::clone(&log)));
            tracing::info!("capture-control");
            let run = async {
                for health in [
                    "{}",
                    "[true]",
                    "not json",
                    r#"{"private_synthesis":"true"}"#,
                    r#"{"private_synthesis":false,"private_synthesis":true}"#,
                    r#"{"private_synthesis":false}"#,
                ] {
                    service.health.set(health);
                    let deps = crate::server::make_deps(&config).await;
                    assert!(deps.synthesize_private.is_none());
                    assert_eq!(service.calls.take(), [probe()]);
                }
                let mut welcome = json!({"type":"welcome", "session":"owner", "server_version":server_version(), "features":FEATURES, "android_tools":true});
                let rig = Rig::with(crate::server::make_deps(&config).await);
                let mut old = rig.open("owner", Some(json!(true))).await;
                line::welcome(&old.phone).await.unwrap();
                old.expect(welcome.clone()).await;
                old.reply(MANUAL).await;
                old.submit(MANUAL, MARKER).await;
                assert!(old.messages().await.is_empty());
                assert_eq!(service.calls.take(), [probe()]);

                service.health.set(YES);
                let rig = Rig::with(crate::server::make_deps(&config).await);
                let mut caller = rig.open("owner", Some(json!(true))).await;
                line::welcome(&caller.phone).await.unwrap();
                welcome["android_task_speech"] = json!(true);
                caller.expect(welcome).await;
                assert_eq!(service.calls.take(), [probe()]);
                // A service downgrade after greeting must be detected without sending the words.
                service.health.set("{}");
                caller.reply("downgrade").await;
                caller.submit("downgrade", MARKER).await;
                caller.end("downgrade").await;
                assert_eq!(service.calls.take(), [probe()]);
                service.health.set(YES);
                for (id, status, cache) in [
                    ("missing", 404, "no-store"),
                    ("failed", 500, "no-store"),
                    ("redirect", 302, "no-store"),
                    ("cacheable", 200, "public"),
                    (MANUAL, 200, "no-store"),
                    (OTHER, 200, "no-store"),
                ] {
                    service.status.set(status);
                    service.cache.set(cache);
                    caller.reply(id).await;
                    caller.submit(id, MARKER).await;
                    if status == 200 && cache == "no-store" {
                        caller.expect(json!({"type":"state", "state":"speaking"})).await;
                        let Message::Binary(audio) = caller.next().await else { panic!("missing private audio") };
                        assert_eq!(audio.len(), 2 * FRAME_SAMPLES);
                        caller.expect(json!({"type":"state", "state":"listening"})).await;
                    }
                    caller.end(id).await;
                    assert_eq!(service.calls.take(), [probe(), post()], "redirect, retry, ordinary synthesis or cache hit");
                    caller.submit(id, MARKER).await;
                    assert!(caller.messages().await.is_empty());
                }
                assert_eq!(rig.core.deps.memory.as_ref().unwrap().recent_transcript(4096).unwrap(), "");
                let captured = log.lock().unwrap().join("\n");
                assert!(captured.contains("capture-control") && !captured.contains("private-canary"));
            };
            tokio::select! {
                () = service.serve(&listener) => panic!("the private service stopped"),
                () = Box::pin(run) => {}
            }
        })
        .await;
}
