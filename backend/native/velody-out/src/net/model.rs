use super::{
    Headers, Method, OutError, Redirects, SecretString,
    connect::Guard,
    http::{json_body, strict_utf8},
    reader::Budget,
    wire::{self, RequestData},
};
use hyper::body::Bytes;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use url::Url;
use velody_logic::py::text::utf8_ignore;
use velody_logic::{model_choice, models, py::num};

const MAX_LINE: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamDialect {
    Stage,
    Raon,
}

pub struct ModelStreamReq {
    pub dialect: StreamDialect,
    pub url: SecretString,
    pub model: String,
    pub messages: Vec<Value>,
    pub max_tokens: u32,
    pub effort: Option<String>,
    pub timeout_s: f64,
    pub hurried: bool,
}

pub enum StreamEvent {
    Taken,
    Delta(String),
}

/// The local proxy is given its constant key.
fn is_loopback(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        host == "localhost" || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
    })
}

/// The request of `stage/models.py`, byte for byte as its `json.dumps` and `http.client` send it.
fn stage_data(req: &ModelStreamReq, url: &Url, effort: Option<&str>) -> Result<RequestData, OutError> {
    let bad = || OutError::Decode("invalid model request".into());
    let mut payload = serde_json::Map::new();
    payload.insert("model".into(), json!(req.model));
    payload.insert("max_tokens".into(), json!(req.max_tokens));
    payload.insert("stream".into(), json!(true));
    if let Some(effort) = effort {
        payload.insert("reasoning_effort".into(), json!(effort));
    }
    if req.hurried && models::provider(&req.model) == "gpt" {
        payload.insert("service_tier".into(), json!("priority"));
    }
    payload.insert("messages".into(), Value::Array(req.messages.clone()));
    let payload = model_choice::shaped(payload).map_err(|_why| bad())?;
    let body = num::json_dumps(&Value::Object(payload), true, false, false);
    let mut headers = Headers::default();
    headers.set("Content-Type", "application/json");
    if is_loopback(url) {
        headers.set("Authorization", "Bearer opencodex-loopback");
    }
    // `http.client` does not say that it will close.
    headers.set("Connection", "");
    Ok(RequestData { url: url.clone(), method: Method::Post, headers, body: Some(Bytes::from(body)) })
}

fn data(req: &ModelStreamReq, url: &Url, effort: Option<&str>) -> Result<RequestData, OutError> {
    if req.dialect == StreamDialect::Stage {
        return stage_data(req, url, effort);
    }
    let provider = req.model.split_once('/').map_or("gpt", |(provider, _)| provider);
    let mut tokens = req.max_tokens;
    let mut payload = json!({"model":req.model, "messages":req.messages, "max_tokens":tokens, "stream":true});
    let obj = payload.as_object_mut().ok_or_else(|| OutError::Decode("invalid model request".into()))?;
    if req.dialect == StreamDialect::Raon {
        obj.insert("temperature".into(), json!(0.7));
        obj.insert("top_k".into(), json!(20));
        obj.insert("top_p".into(), json!(0.8));
    } else {
        let effort = if effort == Some("none") && provider == "anthropic" {
            tokens = tokens.saturating_add(1024);
            Some("minimal")
        } else {
            effort
        };
        if let Some(effort) = effort {
            obj.insert("reasoning_effort".into(), json!(effort));
        }
        if req.model == "local/dmvm-flash" {
            obj.insert("temperature".into(), json!(0.3));
            if matches!(effort, None | Some("none" | "minimal")) {
                obj.remove("reasoning_effort");
                let finished = json!({"role":"assistant","content":"","reasoning_content":"Answer now.","reasoning":"Answer now."});
                if let Some(messages) = obj.get_mut("messages").and_then(Value::as_array_mut)
                    && messages.last() != Some(&finished)
                {
                    messages.push(finished);
                }
                tokens = tokens.saturating_add(8);
            }
        }
        obj.insert("max_tokens".into(), json!(tokens));
    }
    let mut headers = Headers::default();
    headers.set("Content-Type", "application/json");
    if req.dialect != StreamDialect::Raon && is_loopback(url) {
        headers.set("Authorization", "Bearer opencodex-loopback");
    }
    let body = serde_json::to_vec(&payload).map_err(|_why| OutError::Decode("invalid model request".into()))?;
    Ok(RequestData { url: url.clone(), method: Method::Post, headers, body: Some(Bytes::from(body)) })
}

fn safe_text(mut text: String, url: &Url) -> String {
    text = text.replace("opencodex-loopback", "[redacted]");
    for secret in [Some(url.as_str()), url.password(), Some(url.username()), url.query(), url.path().strip_prefix('/')] {
        if let Some(secret) = secret.filter(|s| !s.is_empty()) {
            text = text.replace(secret, "[redacted]");
        }
    }
    for (_, value) in url.query_pairs().filter(|(_, value)| !value.is_empty()) {
        text = text.replace(value.as_ref(), "[redacted]");
    }
    for part in url.path_segments().into_iter().flatten().filter(|part| part.len() >= 8) {
        text = text.replace(part, "[redacted]");
    }
    text
}

fn refused(status: u16, body: String, retry_after: Option<f64>, url: &Url) -> OutError {
    OutError::ModelRefused { status, body: safe_text(body, url).chars().take(160).collect(), retry_after }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
        Value::Number(v) => v.as_f64() != Some(0.0),
    }
}

async fn run(req: ModelStreamReq, stop: &CancellationToken, mut emit: impl FnMut(StreamEvent)) -> Result<(), OutError> {
    let url = wire::address(&req.url, Guard::Off)?;
    let stage = req.dialect == StreamDialect::Stage;
    let mut effort = req.effort.as_deref().filter(|s| !s.is_empty());
    if stage && effort.is_none() {
        effort = Some(if req.model.starts_with("anthropic/") || req.model.starts_with("zai/") { "minimal" } else { "none" });
    }
    let idle = if stage { 90.0 } else { 10.0 };
    let budget = Budget::new(idle, None)?;
    let mut reply = loop {
        let mut request = data(&req, &url, effort)?;
        let (_, mut reply) = wire::exchange_with_budget(
            &mut request,
            Guard::Off,
            if stage { Redirects::None } else { Redirects::Urllib },
            !stage,
            budget,
            true,
        )
        .await?;
        if stage && reply.status != 200 {
            let raw = reply.collect(Some(4000), true, true).await?;
            if reply.status == 400 && effort != Some("low") {
                effort = Some("low");
                continue;
            }
            return Err(refused(reply.status, utf8_ignore(&raw).into_owned(), wire::retry_after(&reply.joined("retry-after")), &url));
        }
        if !(200..=299).contains(&reply.status) {
            return Err(wire::status_error(&reply, String::new()));
        }
        break reply;
    };
    emit(StreamEvent::Taken);
    let mut parser = Events { dialect: req.dialect, model: &req.model, url: &url, finished: false };
    let mut line = Vec::new();
    loop {
        let bytes = match reply.read(64 * 1024, true).await {
            Ok(Some(bytes)) => bytes,
            Ok(None) => break,
            // `http.client` ends the lines quietly where a body is cut short: what was said tells whether it was the end.
            Err(err) if stage && err.body_cut() => break,
            Err(err) => return Err(err),
        };
        let mut parts = bytes.split_inclusive(|byte| *byte == b'\n');
        for part in &mut parts {
            if line.len().saturating_add(part.len()) > MAX_LINE {
                return Err(OutError::TooLarge("model event is too large".into()));
            }
            line.extend_from_slice(part);
            if line.ends_with(b"\n") {
                // `models.py` looks for a stop when a line has come, before it reads it.
                if stage && stop.is_cancelled() {
                    return Ok(());
                }
                if parser.handle(&line, &mut emit)? {
                    return Ok(());
                }
                if !stage && stop.is_cancelled() {
                    return Ok(());
                }
                line.clear();
            }
        }
    }
    if stage && stop.is_cancelled() || !line.is_empty() && parser.handle(&line, &mut emit)? {
        return Ok(());
    }
    if parser.finished || req.dialect == StreamDialect::Raon {
        return Ok(());
    }
    Err(OutError::Incomplete("model stream ended before the answer".into()))
}

struct Events<'a> {
    dialect: StreamDialect,
    model: &'a str,
    url: &'a Url,
    finished: bool,
}

impl Events<'_> {
    fn handle(&mut self, raw: &[u8], emit: &mut impl FnMut(StreamEvent)) -> Result<bool, OutError> {
        let stage = self.dialect == StreamDialect::Stage;
        let ignored;
        let line = if stage {
            ignored = utf8_ignore(raw);
            ignored.trim()
        } else {
            strict_utf8(raw)?.trim()
        };
        let payload = if let Some(data) = line.strip_prefix("data:") {
            data.trim()
        } else if self.dialect == StreamDialect::Raon {
            line
        } else {
            return Ok(false);
        };
        if payload == "[DONE]" {
            return Ok(true);
        }
        if payload.is_empty() && self.dialect == StreamDialect::Raon {
            return Ok(false);
        }
        let event = json_body(payload.as_bytes())?;
        // `models.py` falls over an event of another shape, and the next model is asked.
        let odd = || OutError::Decode("malformed response".into());
        if stage && !event.is_object() {
            return Err(odd());
        }
        if stage && let Some(error) = event.get("error").filter(|v| truthy(v)) {
            return Err(refused(502, error.as_str().map_or_else(|| error.to_string(), str::to_owned), None, self.url));
        }
        let choice = event.get("choices").and_then(Value::as_array).and_then(|choices| choices.first());
        if stage {
            let listed = event.get("choices").filter(|choices| truthy(choices)).is_none_or(Value::is_array);
            let shaped = choice
                .is_none_or(|choice| choice.is_object() && choice.get("delta").filter(|delta| truthy(delta)).is_none_or(Value::is_object));
            if !listed || !shaped {
                return Err(odd());
            }
        }
        if choice.is_none() && self.dialect == StreamDialect::Raon {
            return Err(OutError::Network("missing model choice".into()));
        }
        let reason = choice.and_then(|v| v.get("finish_reason")).and_then(Value::as_str).unwrap_or_default();
        if stage && reason == "content_filter" {
            return Err(OutError::Declined(format!("{} declined", safe_text(self.model.into(), self.url))));
        }
        self.finished |= !reason.is_empty() || stage && choice.and_then(|v| v.get("finish_reason")).is_some_and(truthy);
        let content = choice.and_then(|v| v.get("delta")).and_then(|v| v.get("content"));
        if stage && content.is_some_and(|content| truthy(content) && !content.is_string()) {
            return Err(odd());
        }
        let text = content.and_then(Value::as_str).unwrap_or_default();
        if !text.is_empty() {
            emit(StreamEvent::Delta(text.to_owned()));
        }
        Ok(false)
    }
}

/// An answer as it is written, asked for with the caller's own request, read line by line as the caller takes them.
pub struct ModelLines {
    /// `None` once the lines have ended.
    reply: Option<wire::Reply>,
    /// What has come and is not handed out yet.
    come: Bytes,
    line: Vec<u8>,
}

impl ModelLines {
    /// `timeout_s` is how long nothing may come.
    pub async fn open(url: &SecretString, body: Vec<u8>, timeout_s: f64) -> Result<Self, OutError> {
        let url = wire::address(url, Guard::Off)?;
        let mut headers = Headers::default();
        headers.set("Content-Type", "application/json");
        if is_loopback(&url) {
            headers.set("Authorization", "Bearer opencodex-loopback");
        }
        headers.set("User-Agent", "Python-urllib/3.12");
        let mut request = RequestData { url, method: Method::Post, headers, body: Some(Bytes::from(body)) };
        let budget = Budget::new(timeout_s, None)?;
        let (_, reply) = wire::exchange_with_budget(&mut request, Guard::Off, Redirects::Urllib, true, budget, true).await?;
        if !(200..=299).contains(&reply.status) {
            return Err(wire::status_error(&reply, String::new()));
        }
        Ok(Self { reply: Some(reply), come: Bytes::new(), line: Vec::new() })
    }

    /// The next line, its end with it. `None`: the lines have ended, and an answer cut short ends them too, as in `urllib`.
    pub async fn next(&mut self) -> Result<Option<&[u8]>, OutError> {
        self.line.clear();
        loop {
            let end = self.come.iter().position(|byte| *byte == b'\n');
            let part = self.come.split_to(end.map_or(self.come.len(), |at| at.saturating_add(1)));
            if self.line.len().saturating_add(part.len()) > MAX_LINE {
                return Err(OutError::TooLarge("model event is too large".into()));
            }
            self.line.extend_from_slice(&part);
            if end.is_some() {
                return Ok(Some(&self.line));
            }
            let Some(reply) = self.reply.as_mut() else { break };
            match reply.read(64 * 1024, true).await {
                Ok(Some(bytes)) => self.come = bytes,
                Ok(None) => self.reply = None,
                Err(error) if error.body_cut() => self.reply = None,
                Err(error) => return Err(error),
            }
        }
        Ok((!self.line.is_empty()).then_some(&self.line))
    }
}

pub async fn model_stream(req: ModelStreamReq, stop: CancellationToken, mut on_chunk: impl FnMut(StreamEvent)) -> Result<(), OutError> {
    // The stage hears a stop only between two lines of the answer: a call under way goes on until one comes.
    if req.dialect == StreamDialect::Stage {
        return run(req, &stop, on_chunk).await;
    }
    tokio::select! {
        biased;
        () = stop.cancelled() => Ok(()),
        result = run(req, &stop, |event| { if !stop.is_cancelled() { on_chunk(event); } }) => {
            if stop.is_cancelled() { Ok(()) } else { result }
        }
    }
}
