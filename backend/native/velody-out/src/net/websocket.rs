use super::{
    OutError, SecretString,
    connect::{self, Guard, Line},
    reader::{Budget, duration},
};
use futures_util::{SinkExt, StreamExt};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::{
    task::JoinHandle,
    time::{Instant, sleep_until, timeout},
};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{Error, Message, client::IntoClientRequest, protocol::WebSocketConfig},
};
use url::Url;

pub struct WsReq {
    pub url: SecretString,
    pub open_timeout_s: f64,
    pub ping_interval_s: Option<f64>,
    pub close_timeout_s: f64,
    pub max_size: Option<usize>,
    pub use_proxy: bool,
}

pub enum WsMessage {
    Text(String),
    Binary(Vec<u8>),
}

type Socket = WebSocketStream<Line>;

pub struct WsClient {
    tx: tokio::sync::mpsc::Sender<Command>,
    rx: tokio::sync::mpsc::Receiver<Result<Option<WsMessage>, OutError>>,
    actor: JoinHandle<()>,
    close_timeout: Duration,
    failed: Arc<OnceLock<u16>>,
}

enum Command {
    Send(Message, tokio::sync::oneshot::Sender<Result<(), OutError>>),
    Close(tokio::sync::oneshot::Sender<Result<(), OutError>>),
}

fn ws_error(err: Error) -> OutError {
    if matches!(err, Error::Capacity(_)) {
        OutError::TooLarge("WebSocket message too large".into())
    } else if matches!(err, Error::Tls(_)) {
        OutError::Tls("WebSocket TLS failed".into())
    } else if matches!(&err, Error::Io(err) if err.kind() == std::io::ErrorKind::TimedOut) {
        OutError::Timeout("WebSocket idle".into())
    } else {
        OutError::Network("WebSocket exchange failed".into())
    }
}

fn closed() -> OutError {
    OutError::Network("WebSocket is closed".into())
}

impl WsClient {
    pub async fn send(&mut self, message: WsMessage) -> Result<(), OutError> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let msg = match message {
            WsMessage::Text(v) => Message::Text(v.into()),
            WsMessage::Binary(v) => Message::Binary(v.into()),
        };
        self.tx.send(Command::Send(msg, tx)).await.map_err(|_why| closed())?;
        rx.await.map_err(|_why| closed())?
    }

    pub async fn recv(&mut self) -> Result<Option<WsMessage>, OutError> {
        self.rx.recv().await.unwrap_or(Ok(None))
    }

    /// The code with which the other side has closed, when it is not one of a quiet end (`websockets.OK_CLOSE_CODES`). Known once
    /// [`Self::recv`] has returned `None`.
    #[must_use]
    pub fn failed_with(&self) -> Option<u16> {
        self.failed.get().copied()
    }

    pub async fn close(self) -> Result<(), OutError> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        timeout(self.close_timeout, async {
            if self.tx.send(Command::Close(tx)).await.is_err() {
                return Ok(());
            }
            rx.await.unwrap_or(Ok(()))
        })
        .await
        .map_err(|_why| OutError::Timeout("WebSocket close timeout".into()))?
    }
}

impl Drop for WsClient {
    fn drop(&mut self) {
        self.actor.abort();
    }
}

async fn finish(socket: &mut Socket) -> Result<(), OutError> {
    match socket.close(None).await {
        Ok(()) => (),
        Err(Error::ConnectionClosed | Error::AlreadyClosed) => return Ok(()),
        Err(error) => return Err(ws_error(error)),
    }
    while let Some(message) = socket.next().await {
        match message {
            Ok(Message::Close(_)) | Err(Error::ConnectionClosed | Error::AlreadyClosed) => break,
            Ok(_) => (),
            Err(err) => return Err(ws_error(err)),
        }
    }
    Ok(())
}

async fn drive(
    mut socket: Socket,
    mut commands: tokio::sync::mpsc::Receiver<Command>,
    events: tokio::sync::mpsc::Sender<Result<Option<WsMessage>, OutError>>,
    interval: Option<Duration>,
    failed: Arc<OnceLock<u16>>,
) {
    let mut ping_at = interval.and_then(|interval| Instant::now().checked_add(interval));
    let mut pong_by = None;
    let mut pending = None;
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Send(message, result)) => {
                    if result.is_closed() { continue; }
                    let out = timeout(Duration::from_secs(20), socket.send(message)).await
                        .map_err(|_why| OutError::Timeout("WebSocket send timeout".into())).and_then(|result| result.map_err(ws_error));
                    let failed = out.is_err();
                    drop(result.send(out));
                    if failed { break; }
                }
                Some(Command::Close(result)) => { drop(result.send(finish(&mut socket).await)); break; }
                None => break,
            },
            permit = events.reserve(), if pending.is_some() => {
                let Ok(permit) = permit else { break; };
                if let Some(next) = pending.take() { permit.send(next); }
            }
            item = socket.next(), if pending.is_none() => match item {
                Some(Ok(Message::Text(v))) => pending = Some(Ok(Some(WsMessage::Text(v.to_string())))),
                Some(Ok(Message::Binary(v))) => pending = Some(Ok(Some(WsMessage::Binary(v.to_vec())))),
                Some(Ok(Message::Pong(v))) if v.as_ref() == b"velody" => { pong_by = None; }
                Some(Ok(Message::Ping(_))) => {
                    if let Err(err) = socket.flush().await { drop(events.send(Err(ws_error(err))).await); break; }
                }
                Some(Ok(Message::Close(frame))) => {
                    if let Some(code) = frame.map(|frame| u16::from(frame.code)).filter(|code| !matches!(code, 1000 | 1001 | 1005)) {
                        failed.get_or_init(|| code);
                    }
                    let result = match socket.flush().await {
                        Ok(()) | Err(Error::ConnectionClosed | Error::AlreadyClosed) => Ok(None),
                        Err(error) => Err(ws_error(error)),
                    };
                    drop(events.send(result).await);
                    break;
                }
                None | Some(Err(Error::ConnectionClosed)) => break,
                Some(Err(err)) => { drop(events.send(Err(ws_error(err))).await); break; }
                Some(Ok(_)) => (),
            },
            () = sleep_until(pong_by.unwrap_or_else(Instant::now)), if pong_by.is_some() => {
                drop(events.send(Err(OutError::Timeout("WebSocket ping timeout".into()))).await);
                break;
            }
            () = sleep_until(ping_at.unwrap_or_else(Instant::now)), if ping_at.is_some() && pong_by.is_none() && pending.is_none() => {
                if let Err(err) = socket.send(Message::Ping(b"velody".as_slice().into())).await {
                    drop(events.send(Err(ws_error(err))).await);
                    break;
                }
                ping_at = interval.and_then(|interval| Instant::now().checked_add(interval));
                pong_by = Instant::now().checked_add(Duration::from_secs(20));
            }
        }
    }
}

pub async fn ws_connect(req: WsReq) -> Result<WsClient, OutError> {
    let bad = || OutError::Decode("invalid WebSocket address".into());
    let mut url = Url::parse(req.url.expose_secret()).map_err(|_why| bad())?;
    if !matches!(url.scheme(), "ws" | "wss") || !url.has_host() || url.fragment().is_some() {
        return Err(bad());
    }
    let auth = connect::basic_auth(&url);
    url.set_username("").map_err(|_why| bad())?;
    url.set_password(None).map_err(|_why| bad())?;
    let budget = Budget::new(req.open_timeout_s, Some(req.open_timeout_s))?;
    let interval = req.ping_interval_s.map(duration).transpose()?.map(|d| d.max(Duration::from_millis(1)));
    let close_timeout = duration(req.close_timeout_s)?;
    let config = WebSocketConfig::default().max_message_size(req.max_size).max_frame_size(req.max_size);
    let mut request = url.as_str().into_client_request().map_err(|_why| bad())?;
    if let Some(auth) = auth {
        let mut auth = auth.expose_secret().parse::<hyper::header::HeaderValue>().map_err(|_why| bad())?;
        auth.set_sensitive(true);
        request.headers_mut().insert("Authorization", auth);
    }
    let socket = budget
        .wall(async {
            let conn = connect::open(&url, Guard::Off, req.use_proxy, budget).await?;
            let (socket, _) = client_async_with_config(request, conn.line, Some(config)).await.map_err(ws_error)?;
            Ok(socket)
        })
        .await?;
    let (tx, commands) = tokio::sync::mpsc::channel(16);
    let (events, rx) = tokio::sync::mpsc::channel(16);
    let failed = Arc::default();
    let actor = velody_logic::sys::task(drive(socket, commands, events, interval, Arc::clone(&failed)));
    Ok(WsClient { tx, rx, actor, close_timeout, failed })
}
