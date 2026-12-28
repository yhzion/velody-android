use super::{
    OutError, SecretString,
    connect::{self, Guard, Line},
    http::json_body,
    reader::{Budget, duration},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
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

pub struct HaruReq {
    pub socket: WsReq,
    pub open_wait_s: f64,
    pub instructions: String,
    pub reference_wav: Vec<u8>,
    pub speak_first: bool,
}

pub struct HaruFrame {
    pub audio: Vec<f32>,
    pub text: String,
    pub index: u64,
}

pub struct HaruSession {
    socket: WsClient,
    index: u64,
}

fn haru(code: &str, text: &str) -> OutError {
    OutError::HaruError { code: code.into(), text: text.into() }
}

fn unavailable() -> OutError {
    haru("haru_unavailable", "Haru session did not start")
}

fn protocol_error(event: &Value) -> OutError {
    let code = event
        .get("error")
        .and_then(|v| v.get("code"))
        .and_then(Value::as_str)
        .filter(|code| !code.is_empty() && code.len() <= 64 && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .unwrap_or("haru_error");
    haru(code, "Haru reported a protocol error")
}

async fn next_event(socket: &mut WsClient) -> Result<Value, OutError> {
    loop {
        match socket.recv().await.map_err(|_why| unavailable())? {
            Some(WsMessage::Text(text)) => return json_body(text.as_bytes()).map_err(|_why| unavailable()),
            Some(WsMessage::Binary(_)) => (),
            None => return Err(unavailable()),
        }
    }
}

pub async fn haru_open(req: HaruReq) -> Result<HaruSession, OutError> {
    if req.instructions.chars().count() > 4000 {
        return Err(haru("prompt_too_long", "card is longer than 4000 characters"));
    }
    let reference = wav_uri(&req.reference_wav)?;
    let wait = duration(req.open_wait_s)?;
    let mut socket = ws_connect(req.socket).await.map_err(|_why| haru("haru_down", "cannot reach Haru"))?;
    let update = json!({"type":"session.update", "session":{
        "modalities":["audio","text"], "instructions":req.instructions, "input_audio_format":"pcm_f32le",
        "output_audio_format":"pcm16", "sample_rate_hz":24000,
        "audio":{"input":{"sample_rate_hz":24000}, "output":{"sample_rate_hz":24000}},
        "turn_detection":null, "temperature":0.7,
        "extra_body":{"auto_response":true,"guidance_scale":1.5,"top_k":25,"top_p":1.0,"speak_first":req.speak_first},
        "ref_audio":reference
    }});
    socket.send(WsMessage::Text(update.to_string())).await.map_err(|_why| unavailable())?;
    loop {
        let event = timeout(wait, next_event(&mut socket)).await.map_err(|_why| unavailable())??;
        match event.get("type").and_then(Value::as_str) {
            Some("session.created") => return Ok(HaruSession { socket, index: 0 }),
            Some("error") => return Err(protocol_error(&event)),
            _ => (),
        }
    }
}

impl HaruSession {
    pub async fn step(&mut self, audio: &[f32]) -> Result<HaruFrame, OutError> {
        let data: Vec<u8> = audio.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        self.socket
            .send(WsMessage::Text(
                json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(data),"format":"pcm_f32le","sample_rate_hz":24000})
                    .to_string(),
            ))
            .await?;
        let mut text = String::new();
        loop {
            let event = next_event(&mut self.socket).await?;
            match event.get("type").and_then(Value::as_str) {
                Some("error") => return Err(protocol_error(&event)),
                Some("response.output_audio_transcript.delta") => {
                    text.push_str(event.get("delta").and_then(Value::as_str).unwrap_or_default())
                }
                Some("response.output_audio.delta") => {
                    let bytes = STANDARD
                        .decode(event.get("delta").and_then(Value::as_str).ok_or_else(unavailable)?)
                        .map_err(|_why| unavailable())?;
                    let pcm = bytes.as_chunks::<2>();
                    if !pcm.1.is_empty() {
                        return Err(unavailable());
                    }
                    let audio = pcm.0.iter().map(|pair| f32::from(i16::from_le_bytes(*pair)) * (1.0 / 32768.0)).collect();
                    let index = self.index;
                    self.index = self.index.saturating_add(1);
                    return Ok(HaruFrame { audio, text, index });
                }
                _ => (),
            }
        }
    }

    pub async fn close(mut self) -> Result<(), OutError> {
        self.socket.send(WsMessage::Text("{\"type\":\"session.close\"}".into())).await?;
        self.socket.close().await
    }
}

fn wav_uri(raw: &[u8]) -> Result<String, OutError> {
    let bad = || OutError::Decode("reference voice must be 16-bit 24 kHz WAV".into());
    if !raw.starts_with(b"RIFF") || raw.get(8..12) != Some(b"WAVE".as_slice()) {
        return Err(bad());
    }
    let mut chunks = raw.get(12..).ok_or_else(bad)?;
    let (mut channels, mut samples) = (0usize, None);
    while let Some((head, rest)) = chunks.split_at_checked(8) {
        let (tag, size) = head.split_at_checked(4).ok_or_else(bad)?;
        let size = usize::try_from(u32::from_le_bytes(size.try_into().map_err(|_why| bad())?)).map_err(|_why| bad())?;
        let (chunk, next) = rest.split_at_checked(size).ok_or_else(bad)?;
        if tag == b"fmt " {
            let read = |at: usize| chunk.get(at..at.saturating_add(2)).and_then(|b| b.try_into().ok()).map(u16::from_le_bytes);
            if read(0) != Some(1) || read(14) != Some(16) || chunk.get(4..8) != Some(24000u32.to_le_bytes().as_slice()) {
                return Err(bad());
            }
            channels = usize::from(read(2).filter(|n| *n > 0).ok_or_else(bad)?);
        } else if tag == b"data" {
            samples = Some(chunk);
            break;
        }
        chunks = if size % 2 == 0 { next } else { next.get(1..).ok_or_else(bad)? };
    }
    let samples = samples.ok_or_else(bad)?;
    let width = channels.saturating_mul(2);
    if width == 0 || !samples.len().is_multiple_of(width) {
        return Err(bad());
    }
    let data_len = u32::try_from(samples.len().checked_div(channels).ok_or_else(bad)?).map_err(|_why| bad())?;
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend(data_len.checked_add(36).ok_or_else(bad)?.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(24000u32.to_le_bytes());
    wav.extend(48000u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(data_len.to_le_bytes());
    for frame in samples.chunks_exact(width) {
        let sum: f64 = frame.as_chunks::<2>().0.iter().map(|pair| f64::from(i16::from_le_bytes(*pair))).sum();
        #[expect(clippy::cast_possible_truncation, reason = "a mean of samples of 16 bits, made a little smaller")]
        let sample = (sum / (channels as f64) * (32767.0 / 32768.0)) as i16;
        wav.extend(sample.to_le_bytes());
    }
    Ok(format!("data:audio/wav;base64,{}", STANDARD.encode(wav)))
}
