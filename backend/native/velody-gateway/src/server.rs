//! The server of the gateway (`Gateway.serve`, `process_request`, `handler`): the routes beside the socket, the opening
//! as the `websockets` library under the Python answers it, and one task for each connection.
//!
//! `/v1/operator` takes typed words from the workstation and hands them to the newest phone as if he had said them.
//! `make_deps` stands here too.

use std::cell::RefCell;
use std::io;
use std::net::IpAddr;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt as _;
use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::{self, HeaderValue};
use hyper::service::service_fn;
use hyper::upgrade::OnUpgrade;
use hyper::{Method, Request, Response, StatusCode, Version};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use tokio::net::{TcpListener, TcpStream};
use velody_logic::access::trusted;
use velody_logic::line as transport;
use velody_logic::py::num::json_dumps;
use velody_logic::py::{text, value};
use velody_out::voice::Voice;
use velody_serve::socket::{self, Data, Limits, Sender};
use velody_serve::{Cancel, Stop, handshake};
use velody_store::memory::Memory;

use crate::config::Config;
use crate::deps::Deps;
use crate::gateway::Gateway;
use crate::phone::{Phone, PhoneRef};
use crate::spawn::{self, Tasks};
use crate::{hearing, line, log, side_talk};

/// `websockets`: so long an opening may take.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// `websockets`: the headers of a request and the length of one of its lines.
const MAX_HEADERS: usize = 128;
const MAX_LINE: usize = 8192;
/// The phone's line: `max_size=2**22, ping_interval=20, ping_timeout=40`.
const LIMITS: Limits = Limits { max_message: 1 << 22, ping_every: 20.0, ping_timeout: 40.0, close_timeout: 10.0 };

type Answered = io::Result<Response<Full<Bytes>>>;

/// `make_deps`: her memory, her ears, her voice and the quick looks at whom words are for. What the actions do is
/// added by `actions::phones::install`.
pub async fn make_deps(config: &Config) -> Deps {
    let memory = log::spared("her whole memory", false, Memory::new(&config.memory_db)).map(Arc::new);
    let voice = Rc::new(Voice::at(&config.tts_url));
    // Probe once before accepting lines, never from the live control loop.
    let synthesize_private: Option<crate::deps::PrivateSynthesis> = if voice.private_synthesis().await {
        let private = Rc::clone(&voice);
        Some(Rc::new(move |text| {
            let private = Rc::clone(&private);
            async move { private.synthesize_private(text).await }.boxed_local()
        }))
    } else {
        None
    };
    let (ears, around) = (Rc::clone(&voice), Rc::clone(&voice));
    // What the voice service was asked goes on when whoever waits is cancelled, as the Python's thread does.
    Deps {
        memory,
        synthesize_private,
        transcribe: Some(Rc::new(move |wav| {
            let voice = Rc::clone(&ears);
            async move { Ok(spawn::wait(voice.transcribe(&wav)).await??) }.boxed_local()
        })),
        overhear: Some(Rc::new(move |wav, words| {
            let voice = Rc::clone(&around);
            async move { Ok(spawn::wait(voice.overhear(&wav, &words)).await??) }.boxed_local()
        })),
        synthesize: Some(Rc::new(move |words| {
            let voice = Rc::clone(&voice);
            async move { Ok(Rc::from(spawn::wait(voice.synthesize(&words)).await??.as_slice())) }.boxed_local()
        })),
        for_her: Some(Rc::new(|core, words, turns, music| {
            async move { side_talk::ask_ear(&core, &words, &turns, music).await }.boxed_local()
        })),
        singing: Some(Rc::new(|core, words, moment| async move { side_talk::ask_singing(&core, &words, &moment).await }.boxed_local())),
        ..Deps::default()
    }
}

/// Serves the phones until the process ends: SIGTERM ends it at once, as it ends the Python, and the system closes
/// the sockets without a word.
pub async fn serve(gateway: Rc<Gateway>, listener: TcpListener) {
    if let Ok(address) = listener.local_addr() {
        tracing::info!(target: log::SERVER, "server listening on {address}");
        tracing::info!(target: log::GATEWAY, "velody gateway on {address}");
    }
    if let Some(start) = &gateway.core.deps.on_start {
        start(&gateway.core);
    }
    let lines = Tasks::new(&Cancel::new());
    transport::accept_each(
        listener,
        |stream, peer| {
            let gateway = Rc::clone(&gateway);
            lines.spawn("phone line", |cancel| async move {
                connection(gateway, stream, peer.ip(), &cancel).await;
                Ok(())
            });
        },
        |error| tracing::error!(target: log::SERVER, "accept failed: {error}; going on"),
    )
    .await;
}

async fn connection(gateway: Rc<Gateway>, stream: TcpStream, peer: IpAddr, cancel: &Cancel) {
    // and whether it is the operator's
    let opened = Rc::new(RefCell::new(None::<(OnUpgrade, bool)>));
    let service = {
        let gateway = Rc::clone(&gateway);
        let opened = Rc::clone(&opened);
        service_fn(move |mut request: Request<Incoming>| {
            let answer = answer(&gateway, peer, &mut request, &opened);
            async move { answer }
        })
    };
    let mut builder = transport::builder(OPEN_TIMEOUT, MAX_LINE.saturating_mul(MAX_HEADERS.saturating_add(2)));
    builder.max_headers(MAX_HEADERS).auto_date_header(true);
    // a caller who goes away in the middle is no fault of ours
    if builder.serve_connection(transport::io(stream), service).with_upgrades().await.is_err() {
        return;
    }
    let Some((upgrade, operator)) = opened.borrow_mut().take() else { return };
    let Ok(upgraded) = upgrade.await else { return };
    let (socket, mut incoming) = socket::open(TokioIo::new(upgraded), LIMITS, gateway.core.clock.clone(), cancel).await;
    let outcome = if operator { typed(&gateway, &socket, &mut incoming).await } else { handle(&gateway, &socket, incoming, cancel).await };
    // `conn_handler`: how the library closes a line whose handler is over
    match outcome {
        Ok(()) | Err(Stop::Cancelled) => socket.close(1000, "").await,
        Err(Stop::Failed(why)) => {
            tracing::error!(target: log::SERVER, "connection handler failed: {why}");
            socket.close(1011, "").await;
        }
    }
}

/// The request as `process_request` judges it, then the opening as `websockets` checks it.
fn answer(gateway: &Gateway, peer: IpAddr, request: &mut Request<Incoming>, opened: &RefCell<Option<(OnUpgrade, bool)>>) -> Answered {
    let headers = request.headers();
    // what the library does not read as a request, it drops without a word
    if request.method() != Method::GET
        || request.version() != Version::HTTP_11
        || headers.contains_key(header::CONTENT_LENGTH)
        || headers.contains_key(header::TRANSFER_ENCODING)
    {
        opening_failed();
        return Err(io::Error::other("unsupported request"));
    }
    let path = request.uri().path();
    if path == "/health" {
        let phones = gateway.phones.borrow();
        let health = json!({"ok": true, "sessions": phones.len(), "busy": phones.iter().any(|phone| phone.borrow().busy())});
        return rejected(StatusCode::OK, format!("{}\n", json_dumps(&health, true, false, false)));
    }
    let operator = path == "/v1/operator";
    if operator {
        if !["127.0.0.1", "::1"].contains(&peer.to_string().as_str()) {
            return rejected(StatusCode::FORBIDDEN, "operator is local only\n".to_owned());
        }
    } else if path != "/v1/voice" {
        return rejected(StatusCode::NOT_FOUND, "not found\n".to_owned());
    }
    // A browser always says which page asks, the app never does: no page gets in by the address of the phone it is open on.
    let named = !headers.contains_key(header::ORIGIN) && trusted(&peer.to_string(), &gateway.trusted);
    // `dict(p.split("=", 1) ...)`: nothing is decoded, the last one counts
    let query = request.uri().query().unwrap_or_default();
    let given = query.rsplit('&').find_map(|pair| pair.split_once('=').filter(|(name, _)| *name == "token"));
    let given = given.map_or("", |(_, token)| token);
    if !(named || bool::from(given.as_bytes().ct_eq(gateway.token.expose_secret().as_bytes()))) {
        return rejected(StatusCode::UNAUTHORIZED, "bad token\n".to_owned());
    }
    let accepted = handshake::accept_key(|name| headers.get_all(name).iter().map(HeaderValue::as_bytes));
    let accepted = match accepted {
        Ok(_) if headers.get_all(header::ORIGIN).iter().nth(1).is_some() => {
            let body = "Failed to open a WebSocket connection: invalid Origin header: multiple values.\n".to_owned();
            let response = rejected(StatusCode::BAD_REQUEST, body);
            opening_failed();
            return response;
        }
        Ok(accepted) => accepted,
        Err(refused) => {
            let status = StatusCode::from_u16(refused.status).map_err(io::Error::other)?;
            let mut response = rejected(status, refused.body)?;
            if status == StatusCode::UPGRADE_REQUIRED {
                response.headers_mut().insert(header::UPGRADE, HeaderValue::from_static("websocket"));
            }
            opening_failed();
            return Ok(response);
        }
    };
    let response = Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(header::UPGRADE, "websocket")
        .header(header::CONNECTION, "Upgrade")
        .header(header::SEC_WEBSOCKET_ACCEPT, accepted)
        .body(Full::default())
        .map_err(io::Error::other)?;
    *opened.borrow_mut() = Some((hyper::upgrade::on(request), operator));
    tracing::info!(target: log::SERVER, "connection open");
    Ok(response)
}

/// What the library says of a request that is no opening of a socket, after its answer.
fn opening_failed() {
    tracing::error!(target: log::SERVER, "opening handshake failed");
}

/// `connection.respond(status, text)`
fn rejected(status: StatusCode, text: String) -> Answered {
    tracing::info!(target: log::SERVER, "connection rejected ({} {})", status.as_u16(), status.canonical_reason().unwrap_or_default());
    Response::builder()
        .status(status)
        .header(header::CONNECTION, "close")
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Full::new(Bytes::from(text)))
        .map_err(io::Error::other)
}

/// Takes a phone out of the gateway's list, however its line ends.
struct Listed<'a> {
    gateway: &'a Gateway,
    phone: PhoneRef,
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        self.gateway.phones.borrow_mut().retain(|one| !Rc::ptr_eq(one, &self.phone));
        tracing::info!(target: log::GATEWAY, "phone disconnected {}", self.phone.borrow().id);
    }
}

async fn handle(gateway: &Gateway, socket: &Sender, incoming: socket::Incoming, cancel: &Cancel) -> Result<(), Stop> {
    let id = gateway.core.ids.hex(12).map_err(|why| Stop::Failed(format!("no random bytes for a phone's id: {why}").into()))?;
    let state = line::State { socket: socket.clone(), aecho_declared: false };
    let phone = Rc::new(RefCell::new(Phone::new(Rc::clone(&gateway.core), id, state, cancel)));
    gateway.phones.borrow_mut().push(Rc::clone(&phone));
    tracing::info!(target: log::GATEWAY, "phone connected {}", phone.borrow().id);
    let _listed = Listed { gateway, phone: Rc::clone(&phone) };
    line::run(&phone, incoming).await
}

/// `Gateway.operator`: workstation-side typed input into the newest phone session. `{"type": "inject", "text": "..."}`
/// is handled exactly as if the boss had said it on the phone (memory, router, actions, spoken report).
async fn typed(gateway: &Gateway, socket: &Sender, incoming: &mut socket::Incoming) -> Result<(), Stop> {
    while let Some(message) = incoming.recv().await {
        let raw: &[u8] = match &message {
            Data::Text(words) => words.as_bytes(),
            Data::Binary(bytes) => bytes,
        };
        let Ok(data) = serde_json::from_slice::<Value>(raw) else { continue };
        let target = gateway.phones.borrow().last().cloned();
        // `data.get` of what is no object raises
        let Value::Object(data) = data else { return Err(Stop::Failed("the operator sent what is no object".into())) };
        let inject = data.get("type").is_some_and(|kind| kind == "inject");
        let reply = match &target {
            Some(target) if inject => {
                let words = value::str_or(data.get("text"), "");
                hearing::unheard(target, text::strip(&words), false).await?;
                json!({"ok": true, "session": target.borrow().id})
            }
            Some(_) => json!({"ok": false, "error": "bad message"}),
            None => json!({"ok": false, "error": "no phone session"}),
        };
        socket.send(Data::from(json_dumps(&reply, true, false, false))).await?;
    }
    // `async for` ends quietly only on a line that was closed properly
    let ended = socket.ended();
    let proper = |close: &Option<(u16, String)>| matches!(close, Some((1000 | 1001 | 1005, _)));
    if proper(&ended.received) && proper(&ended.sent) { Ok(()) } else { Err(Stop::Failed("the operator's line was lost".into())) }
}
