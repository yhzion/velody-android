#![forbid(unsafe_code)]

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{self, BufRead, Write},
    path::PathBuf,
    time::Duration,
};
use tokio::{io::sink, time::timeout};
use tokio_util::sync::CancellationToken;
use velody_logic::roles::Entry;
use velody_out::net::{self, *};
use velody_out::roles::{Attempt, Pieces};

#[derive(Debug)]
enum DoorError {
    Args,
    Net(OutError),
}
impl From<OutError> for DoorError {
    fn from(value: OutError) -> Self {
        Self::Net(value)
    }
}
type DoorResult<T> = Result<T, DoorError>;

struct Args<'a>(&'a Value);
impl<'a> Args<'a> {
    fn val(&self, name: &str) -> Option<&'a Value> {
        self.0.get(name).filter(|v| !v.is_null())
    }
    fn obj(&self) -> DoorResult<&'a serde_json::Map<String, Value>> {
        self.0.as_object().ok_or(DoorError::Args)
    }
    fn text(&self, name: &str) -> DoorResult<&'a str> {
        self.opt_text(name)?.ok_or(DoorError::Args)
    }
    fn opt_text(&self, name: &str) -> DoorResult<Option<&'a str>> {
        self.val(name).map(|v| v.as_str().ok_or(DoorError::Args)).transpose()
    }
    fn string(&self, name: &str, default: &str) -> DoorResult<String> {
        Ok(self.opt_text(name)?.unwrap_or(default).into())
    }
    fn flag(&self, name: &str, default: bool) -> DoorResult<bool> {
        self.val(name).map_or(Ok(default), |v| v.as_bool().ok_or(DoorError::Args))
    }
    fn time(&self, name: &str, default: f64) -> DoorResult<f64> {
        Ok(self.opt_time(name)?.unwrap_or(default))
    }
    fn opt_time(&self, name: &str) -> DoorResult<Option<f64>> {
        self.val(name).map(|v| v.as_f64().filter(|v| *v >= 0.0 && *v <= 365.0 * 86400.0).ok_or(DoorError::Args)).transpose()
    }
    fn integer<T: TryFrom<u64>>(&self, name: &str) -> DoorResult<Option<T>> {
        self.val(name).map(|v| v.as_u64().and_then(|v| T::try_from(v).ok()).ok_or(DoorError::Args)).transpose()
    }
    fn array(&self, name: &str) -> DoorResult<&'a [Value]> {
        self.val(name).map_or(Ok(&[]), |v| v.as_array().map(Vec::as_slice).ok_or(DoorError::Args))
    }
    fn strings(&self, name: &str) -> DoorResult<Vec<String>> {
        self.array(name)?.iter().map(|v| v.as_str().map(str::to_owned).ok_or(DoorError::Args)).collect()
    }
    fn bytes(&self, name: &str) -> DoorResult<Option<Vec<u8>>> {
        self.opt_text(name)?.map(|v| STANDARD.decode(v).map_err(|_why| DoorError::Args)).transpose()
    }
    fn headers(&self) -> DoorResult<Headers> {
        let mut headers = Headers::default();
        if let Some(obj) = self.val("headers") {
            for (key, value) in Args(obj).obj()? {
                headers.set(key, value.as_str().ok_or(DoorError::Args)?);
            }
        }
        Ok(headers)
    }
    fn method(&self) -> DoorResult<Method> {
        match self.opt_text("method")?.unwrap_or("GET").to_ascii_uppercase().as_str() {
            "GET" => Ok(Method::Get),
            "POST" => Ok(Method::Post),
            "HEAD" => Ok(Method::Head),
            _ => Err(DoorError::Args),
        }
    }
}

fn retry(args: Args<'_>) -> DoorResult<RetryPolicy> {
    Ok(RetryPolicy {
        codes: args
            .array("codes")?
            .iter()
            .map(|v| v.as_u64().and_then(|v| u16::try_from(v).ok()).ok_or(DoorError::Args))
            .collect::<DoorResult<_>>()?,
        patience_s: args.time("patience_s", 0.0)?,
        default_after_s: args.time("default_after_s", 2.0)?,
        min_charge_s: args.time("min_charge_s", 0.5)?,
    })
}

fn multipart(args: Args<'_>) -> DoorResult<Multipart> {
    let fields = args
        .val("fields")
        .map(|fields| {
            Args(fields)
                .obj()?
                .iter()
                .map(|(k, v)| Ok((k.clone(), v.as_str().ok_or(DoorError::Args)?.into())))
                .collect::<DoorResult<Vec<_>>>()
        })
        .transpose()?
        .unwrap_or_default();
    let file = args
        .val("file")
        .map(|v| {
            let a = Args(v);
            Ok::<_, DoorError>(MultipartFile {
                field: a.text("field")?.into(),
                name: a.text("name")?.into(),
                data: a.bytes("data_b64")?.ok_or(DoorError::Args)?,
            })
        })
        .transpose()?;
    Ok(Multipart { fields, file })
}

async fn http_call(a: Args<'_>) -> DoorResult<Value> {
    let req = HttpReq {
        url: a.text("url")?.into(),
        method: a.method()?,
        headers: a.headers()?,
        body: a.bytes("body_b64")?,
        timeout_s: a.time("timeout_s", 8.0)?,
        max_bytes: a.integer("max_bytes")?,
        use_proxy: a.flag("use_proxy", true)?,
        redirects: match a.opt_text("redirects")?.unwrap_or("urllib") {
            "urllib" => Redirects::Urllib,
            "none" => Redirects::None,
            "https_only" => Redirects::HttpsOnly,
            _ => return Err(DoorError::Args),
        },
        read_mode: match a.opt_text("read_mode")?.unwrap_or("all") {
            "all" => ReadMode::All,
            "bounded" => ReadMode::Bounded,
            _ => return Err(DoorError::Args),
        },
        decode: match a.opt_text("decode")?.unwrap_or("json") {
            "json" => Decode::Json,
            "utf8" => Decode::Utf8,
            "utf8_sig" => Decode::Utf8Sig,
            "raw_b64" => Decode::Raw,
            _ => return Err(DoorError::Args),
        },
        retry: a.val("retry").map(|v| retry(Args(v))).transpose()?,
        effort_retry: a.flag("effort_retry", false)?,
        multipart: a.val("multipart").map(|v| multipart(Args(v))).transpose()?,
        redact_url: a.flag("redact_url", false)?,
        error_body: true,
        error_max: 4000,
        any_status: false,
    };
    let resp = net::http(req).await?;
    Ok(match resp.value {
        HttpValue::Raw(bytes) => json!(STANDARD.encode(bytes)),
        HttpValue::Json(value) => value,
        HttpValue::Text(text) => json!(text),
    })
}

async fn stranger_call(a: Args<'_>) -> DoorResult<Value> {
    let mode = match a.text("mode")? {
        "agent_reach" => StrangerMode::AgentReach,
        "finder" => StrangerMode::Finder,
        "lookup" => StrangerMode::Lookup { stranger: a.flag("stranger", true)? },
        _ => return Err(DoorError::Args),
    };
    let limit = if matches!(mode, StrangerMode::Lookup { .. }) { 12_000_000 } else { 8 * 1024 * 1024 };
    let result = net::stranger(StrangerReq {
        mode,
        url: a.text("url")?.into(),
        headers: a.headers()?,
        body: a.bytes("body_b64")?,
        timeout_s: a.time("timeout_s", 10.0)?,
        limit: a.integer("limit")?.unwrap_or(limit),
        into: a.opt_text("into")?.filter(|v| !v.is_empty()).map(PathBuf::from),
    })
    .await?;
    let body = result.body.map(|data| STANDARD.encode(data));
    Ok(if matches!(mode, StrangerMode::AgentReach) {
        json!({"url":result.url.expose_secret(),"kind":result.kind,"body_b64":body,"file_bytes":result.file_bytes})
    } else {
        json!({"body_b64":body})
    })
}

async fn pieces_call(a: Args<'_>) -> DoorResult<Value> {
    let req = PiecesReq {
        url: a.text("url")?.into(),
        method: a.method()?,
        headers: a.headers()?,
        body: a.bytes("body_b64")?,
        timeout_s: a.time("timeout_s", 10.0)?,
        wall_s: a.opt_time("wall_s")?,
        chunk_bytes: a.integer("chunk_bytes")?.unwrap_or(65536),
        max_bytes: a.integer("max_bytes")?,
        check_length: a.flag("check_length", true)?,
        pass_status: a.flag("pass_status", false)?,
    };
    let meta = match a.opt_text("into")?.filter(|v| !v.is_empty()) {
        Some(path) => net::fetch_pieces_file(req, path.into()).await?,
        None => net::fetch_pieces(req, sink()).await?,
    };
    serde_json::to_value(meta).map_err(|_why| DoorError::Args)
}

/// The answer of one model of a role (`roles._pieces`).
async fn role_call(a: Args<'_>) -> DoorResult<Value> {
    let entry = Entry {
        model: a.text("model")?.into(),
        reasoning_effort: a.opt_text("effort")?.map(str::to_owned),
        thinks_with: None,
        finished_thought: None,
        timeout: Some(a.time("timeout_s", 10.0)?),
    };
    let stop_after: Option<usize> = a.integer("stop_after_chunks")?;
    let (refused_efforts, refused_thoughts) = Default::default();
    let attempt = Attempt {
        url: a.text("url")?,
        entry: &entry,
        messages: a.array("messages")?,
        max_tokens: a.integer("max_tokens")?.unwrap_or(128),
        thinks: false,
        refused_efforts: &refused_efforts,
        refused_thoughts: &refused_thoughts,
    };
    let mut chunks = Vec::new();
    let mut pieces = Pieces::open(attempt).await?;
    while let Some(text) = pieces.next().await? {
        chunks.push(text);
        if stop_after.is_some_and(|n| chunks.len() >= n) {
            break;
        }
    }
    Ok(json!({"chunks":chunks,"taken":true}))
}

async fn model_call(a: Args<'_>) -> DoorResult<Value> {
    let dialect = match a.text("dialect")? {
        "stage" => StreamDialect::Stage,
        "roles" => return role_call(a).await,
        "raon" => StreamDialect::Raon,
        _ => return Err(DoorError::Args),
    };
    let req = ModelStreamReq {
        dialect,
        url: a.text("url")?.into(),
        model: a.text("model")?.into(),
        messages: a.array("messages")?.to_vec(),
        max_tokens: a.integer("max_tokens")?.unwrap_or(128),
        effort: a.opt_text("effort")?.map(str::to_owned),
        timeout_s: a.time("timeout_s", 10.0)?,
        hurried: a.flag("hurried", false)?,
    };
    let stop_after: Option<usize> = a.integer("stop_after_chunks")?;
    let stop = CancellationToken::new();
    let mut chunks = Vec::new();
    let mut taken = false;
    net::model_stream(req, stop.clone(), |event| match event {
        StreamEvent::Taken => taken = true,
        StreamEvent::Delta(text) => {
            chunks.push(text);
            if stop_after.is_some_and(|n| chunks.len() >= n) {
                stop.cancel();
            }
        }
    })
    .await?;
    Ok(json!({"chunks":chunks,"taken":taken}))
}

async fn ws_call(a: Args<'_>) -> DoorResult<Value> {
    let mode = a.text("mode")?;
    let req = WsReq {
        url: a.text("url")?.into(),
        open_timeout_s: a.time("open_timeout_s", 5.0)?,
        ping_interval_s: if a.0.get("ping_interval_s").is_some() { a.opt_time("ping_interval_s")? } else { Some(20.0) },
        close_timeout_s: a.time("close_timeout_s", 10.0)?,
        max_size: a.integer("max_size")?,
        use_proxy: a.flag("use_proxy", true)?,
    };
    match mode {
        "raw" => {
            let mut send = Vec::new();
            for item in a.array("send")? {
                let frame = Args(item);
                send.push(match frame.text("kind")? {
                    "text" => WsMessage::Text(frame.text("data")?.into()),
                    "bin" => WsMessage::Binary(frame.bytes("data")?.ok_or(DoorError::Args)?),
                    _ => return Err(DoorError::Args),
                });
            }
            let recv_count = a.integer::<u32>("recv_count")?.unwrap_or_default();
            let mut ws = net::ws_connect(req).await?;
            for message in send {
                ws.send(message).await?;
            }
            let mut messages = Vec::new();
            for _ in 0..recv_count {
                let message = timeout(Duration::from_secs(5), ws.recv())
                    .await
                    .map_err(|_why| OutError::Timeout("WebSocket receive timeout".into()))??
                    .ok_or_else(|| OutError::Network("WebSocket closed early".into()))?;
                messages.push(match message {
                    WsMessage::Text(text) => json!({"kind":"text","data":text}),
                    WsMessage::Binary(bytes) => {
                        let sha256: String = Sha256::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect();
                        json!({"kind":"bin","len":bytes.len(),"sha256":sha256})
                    }
                });
            }
            ws.close().await?;
            Ok(json!({"messages":messages}))
        }
        "haru" => {
            let mut session = net::haru_open(HaruReq {
                socket: req,
                open_wait_s: a.time("open_wait_s", 120.0)?,
                instructions: a.string("instructions", "hi")?,
                reference_wav: a.bytes("ref_wav_b64")?.ok_or(DoorError::Args)?,
                speak_first: false,
            })
            .await?;
            let frame = session.step(&[0.0; 3200]).await?;
            session.close().await?;
            Ok(json!({"samples":frame.audio.len(),"text":frame.text,"index":frame.index}))
        }
        "stage_link" => {
            let Ok(mut socket) = net::ws_connect(req).await else {
                return Ok(json!({"connected":false,"facts":null}));
            };
            socket.send(WsMessage::Text(json!({"type":"ask","id":"m1"}).to_string())).await?;
            let facts = timeout(Duration::from_secs(2), async {
                while let Ok(Some(frame)) = socket.recv().await {
                    let WsMessage::Text(text) = frame else {
                        continue;
                    };
                    let Ok(event) = serde_json::from_str::<Value>(&text) else {
                        continue;
                    };
                    if event.get("type").and_then(Value::as_str) == Some("facts") && event.get("id").and_then(Value::as_str) == Some("m1") {
                        return event.get("data").cloned();
                    }
                }
                None
            })
            .await
            .ok()
            .flatten();
            Ok(json!({"connected":true,"facts":facts}))
        }
        _ => Err(DoorError::Args),
    }
}

async fn smtp_call(a: Args<'_>) -> DoorResult<Value> {
    let mut attachments = Vec::new();
    for value in a.array("attachments")? {
        let item = Args(value);
        attachments.push(Attachment { name: item.text("name")?.into(), data: item.bytes("data_b64")?.ok_or(DoorError::Args)? });
    }
    let result = net::smtp_send(SmtpReq {
        host: a.text("host")?.into(),
        port: a.integer("port")?.unwrap_or(587),
        user: a.text("user")?.into(),
        password: a.text("password")?.into(),
        from: a.text("from")?.into(),
        to: a.strings("to")?,
        cc: a.strings("cc")?,
        bcc: a.strings("bcc")?,
        subject: a.string("subject", "")?,
        body: a.string("body", "")?,
        message_id: a.string("message_id", "<m1@velody>")?,
        attachments,
        timeout_s: a.time("timeout_s", 60.0)?,
    })
    .await
    .map_err(|e| e.why)?;
    Ok(json!({"refused":result.into_iter().collect::<std::collections::BTreeMap<_, _>>()}))
}

async fn call(line: Value) -> DoorResult<Value> {
    let input = Args(&line);
    let args = Args(input.val("args").ok_or(DoorError::Args)?);
    args.obj()?;
    match input.text("call")? {
        "out.dns_public" => Ok(json!(net::dns_public(args.text("host")?).await?.to_string())),
        "out.http" => http_call(args).await,
        "out.stranger" => stranger_call(args).await,
        "out.pieces" => pieces_call(args).await,
        "out.model_stream" => model_call(args).await,
        "out.ws" => ws_call(args).await,
        "out.smtp" => smtp_call(args).await,
        _ => Err(DoorError::Args),
    }
}

fn answer(result: DoorResult<Value>) -> Value {
    match result {
        Ok(value) => json!({"got":value}),
        Err(DoorError::Args) => json!({"not_asked":"unknown call or invalid arguments"}),
        Err(DoorError::Net(error)) => {
            let mut out = serde_json::Map::new();
            out.insert("raises".into(), json!(error.kind()));
            out.insert("text".into(), json!(error.to_string()));
            match error {
                OutError::ModelRefused { status, retry_after, .. } | OutError::HttpStatus { status, retry_after, .. } => {
                    out.insert("status".into(), json!(status));
                    if let Some(after) = retry_after {
                        out.insert("retry_after".into(), json!(after));
                    }
                }
                OutError::HaruError { code, .. } => {
                    out.insert("code".into(), json!(code));
                }
                OutError::Refused(_)
                | OutError::Declined(_)
                | OutError::CutShort(_)
                | OutError::Forbidden(_)
                | OutError::Timeout(_)
                | OutError::TooLarge(_)
                | OutError::Incomplete(_)
                | OutError::Tls(_)
                | OutError::Decode(_)
                | OutError::Network(_) => (),
            }
            Value::Object(out)
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let reader = io::stdin().lock();
    let mut writer = io::stdout().lock();
    for line in reader.lines() {
        let result = match serde_json::from_str::<Value>(&line?) {
            Ok(value) => call(value).await,
            Err(_) => Err(DoorError::Args),
        };
        serde_json::to_writer(&mut writer, &answer(result))?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    Ok(())
}
