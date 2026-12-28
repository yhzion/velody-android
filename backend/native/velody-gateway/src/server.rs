//! The server of the gateway (`Gateway.serve`, `process_request`, `handler`): the routes beside the socket, the opening
//! as the `websockets` library under the Python answers it, and one task for each connection.
//!
//! `/v1/operator` (typed words from the workstation) is judged as today and then refused: what it does needs the
//! request's course (`PhoneSession.unheard`).

use std::cell::RefCell;
use std::io;
use std::net::IpAddr;
use std::rc::Rc;
use std::time::Duration;

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::{self, HeaderValue};
use hyper::service::service_fn;
use hyper::upgrade::OnUpgrade;
use hyper::{Method, Request, Response, StatusCode, Version};
use hyper_util::rt::TokioIo;
use serde_json::json;
use subtle::ConstantTimeEq;
use tokio::net::{TcpListener, TcpStream};
use velody_logic::access::trusted;
use velody_logic::line as transport;
use velody_logic::py::num::json_dumps;
use velody_serve::socket::{self, Limits, Sender};
use velody_serve::{Cancel, Stop, handshake, not_yet};

use crate::config::Config;
use crate::deps::Deps;
use crate::gateway::Gateway;
use crate::line;
use crate::log;
use crate::phone::{Phone, PhoneRef};
use crate::spawn::Tasks;

/// `websockets`: so long an opening may take.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// `websockets`: the headers of a request and the length of one of its lines.
const MAX_HEADERS: usize = 128;
const MAX_LINE: usize = 8192;
/// The phone's line: `max_size=2**22, ping_interval=20, ping_timeout=40`.
const LIMITS: Limits = Limits { max_message: 1 << 22, ping_every: 20.0, ping_timeout: 40.0, close_timeout: 10.0 };

type Answered = io::Result<Response<Full<Bytes>>>;

/// `make_deps`: recognition, the voice and the rest that the gateway asks of others.
#[must_use]
pub fn make_deps(_config: &Config) -> Deps {
    not_yet("G1", "make_deps")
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
    let opened = Rc::new(RefCell::new(None::<OnUpgrade>));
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
    let Some(upgrade) = opened.borrow_mut().take() else { return };
    let Ok(upgraded) = upgrade.await else { return };
    let (socket, incoming) = socket::open(TokioIo::new(upgraded), LIMITS, gateway.core.clock.clone(), cancel).await;
    handle(&gateway, socket, incoming, cancel).await;
}

/// The request as `process_request` judges it, then the opening as `websockets` checks it.
fn answer(gateway: &Gateway, peer: IpAddr, request: &mut Request<Incoming>, opened: &RefCell<Option<OnUpgrade>>) -> Answered {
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
    if operator {
        return rejected(StatusCode::NOT_IMPLEMENTED, "the operator's line is not built yet\n".to_owned());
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
    *opened.borrow_mut() = Some(hyper::upgrade::on(request));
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

async fn handle(gateway: &Gateway, socket: Sender, incoming: socket::Incoming, cancel: &Cancel) {
    let id = match gateway.core.ids.hex(12) {
        Ok(id) => id,
        Err(why) => {
            tracing::error!(target: log::GATEWAY, "no random bytes for a phone's id: {why}");
            return socket.close(1011, "").await;
        }
    };
    let state = line::State { socket: socket.clone(), aecho_declared: false };
    let phone = Rc::new(RefCell::new(Phone::new(Rc::clone(&gateway.core), id, state, cancel)));
    gateway.phones.borrow_mut().push(Rc::clone(&phone));
    tracing::info!(target: log::GATEWAY, "phone connected {}", phone.borrow().id);
    let outcome = {
        let _listed = Listed { gateway, phone: Rc::clone(&phone) };
        line::run(&phone, incoming).await
    };
    match outcome {
        Ok(()) | Err(Stop::Cancelled) => socket.close(1000, "").await,
        Err(Stop::Failed(why)) => {
            tracing::error!(target: log::SERVER, "connection handler failed: {why}");
            socket.close(1011, "").await;
        }
    }
}
