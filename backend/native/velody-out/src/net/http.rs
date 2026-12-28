use super::{
    OutError, SecretString,
    connect::Guard,
    reader::{Budget, duration},
    wire::{self, RequestData},
};
use hyper::body::Bytes;
use serde_json::Value;
use std::{fmt, slice};

#[derive(Clone, Default)]
pub struct Headers(Vec<(String, SecretString)>);

impl Headers {
    pub fn append(&mut self, name: impl Into<String>, value: impl Into<SecretString>) {
        self.0.push((name.into(), value.into()));
    }
    pub fn set(&mut self, name: &str, value: impl Into<SecretString>) {
        self.remove(name);
        self.append(name, value);
    }
    pub fn get(&self, name: &str) -> Option<&SecretString> {
        self.0.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value)
    }
    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
    pub fn remove(&mut self, name: &str) {
        self.0.retain(|(key, _)| !key.eq_ignore_ascii_case(name));
    }
    pub(crate) fn remove_credentials(&mut self) {
        self.0.retain(|(key, _)| !credential(key));
    }

    pub(crate) fn loopback_credential(&self) -> bool {
        self.0.iter().any(|(key, value)| {
            key.eq_ignore_ascii_case("authorization") && value.expose_secret().split_ascii_whitespace().last() == Some("opencodex-loopback")
        })
    }
    pub(crate) fn has_credentials(&self) -> bool {
        self.0.iter().any(|(name, _)| credential(name))
    }
}

fn credential(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(name.as_str(), "authorization" | "proxy-authorization" | "cookie" | "cookie2")
        || name.contains("token")
        || name.contains("api-key")
        || name.contains("secret")
        || name.contains("password")
}

impl<'a> IntoIterator for &'a Headers {
    type Item = &'a (String, SecretString);
    type IntoIter = slice::Iter<'a, (String, SecretString)>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl fmt::Debug for Headers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Headers([redacted])")
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Method {
    #[default]
    Get,
    Post,
    Head,
}
impl Method {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Head => "HEAD",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Redirects {
    #[default]
    Urllib,
    None,
    HttpsOnly,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ReadMode {
    #[default]
    All,
    Bounded,
    /// Follow redirects normally, then leave the final body unread. A success holds empty raw bytes.
    Head,
}

#[derive(Clone, Copy, Debug, Default)]
pub enum Decode {
    Raw,
    #[default]
    Json,
    Utf8,
    Utf8Sig,
}

#[derive(Clone, Debug)]
pub struct RetryPolicy {
    pub codes: Vec<u16>,
    pub patience_s: f64,
    pub default_after_s: f64,
    pub min_charge_s: f64,
}

#[derive(Clone)]
pub struct Multipart {
    pub fields: Vec<(String, String)>,
    pub file: Option<MultipartFile>,
}

#[derive(Clone)]
pub struct MultipartFile {
    pub field: String,
    pub name: String,
    pub data: Vec<u8>,
}

pub struct HttpReq {
    pub url: SecretString,
    pub method: Method,
    pub headers: Headers,
    pub body: Option<Vec<u8>>,
    pub timeout_s: f64,
    pub max_bytes: Option<usize>,
    pub redirects: Redirects,
    pub use_proxy: bool,
    pub read_mode: ReadMode,
    pub decode: Decode,
    pub retry: Option<RetryPolicy>,
    pub effort_retry: bool,
    pub multipart: Option<Multipart>,
    pub redact_url: bool,
    /// Whether the text of a refusal is read; without it the line is closed at its head.
    pub error_body: bool,
    /// How much of that text is kept.
    pub error_max: usize,
    /// A status outside 2xx is answered, not an error: its head alone, the body is not read.
    pub any_status: bool,
}

impl Default for HttpReq {
    fn default() -> Self {
        Self {
            url: SecretString::default(),
            method: Method::Get,
            headers: Headers::default(),
            body: None,
            timeout_s: 8.0,
            max_bytes: None,
            redirects: Redirects::Urllib,
            use_proxy: true,
            read_mode: ReadMode::All,
            decode: Decode::Json,
            retry: None,
            effort_retry: false,
            multipart: None,
            redact_url: false,
            error_body: true,
            error_max: 4000,
            any_status: false,
        }
    }
}

pub enum HttpValue {
    Raw(Vec<u8>),
    Json(Value),
    Text(String),
}
pub struct HttpResp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub value: HttpValue,
}

fn quoted(value: &str) -> Result<String, OutError> {
    if value.chars().any(char::is_control) {
        return Err(OutError::Decode("invalid multipart name".into()));
    }
    Ok(value.replace('"', "'"))
}

fn render(multi: Multipart) -> Result<(String, Bytes), OutError> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_why| OutError::Network("multipart boundary unavailable".into()))?;
    let boundary: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut body = Vec::new();
    for (key, value) in multi.fields {
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{value}\r\n", quoted(&key)?).bytes());
    }
    if let Some(file) = multi.file {
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: application/octet-stream\r\n\r\n", quoted(&file.field)?, quoted(&file.name)?).bytes());
        body.extend(file.data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend(format!("--{boundary}--\r\n").bytes());
    Ok((format!("multipart/form-data; boundary={boundary}"), body.into()))
}

pub(super) fn strict_utf8(bytes: &[u8]) -> Result<&str, OutError> {
    std::str::from_utf8(bytes).map_err(|_why| OutError::Decode("invalid UTF-8".into()))
}

pub(crate) fn utf8_ignore(mut bytes: &[u8]) -> String {
    let mut text = String::new();
    loop {
        match std::str::from_utf8(bytes) {
            Ok(rest) => {
                text.push_str(rest);
                return text;
            }
            Err(error) => {
                let at = error.valid_up_to();
                if let Some(valid) = bytes.get(..at).and_then(|valid| std::str::from_utf8(valid).ok()) {
                    text.push_str(valid);
                }
                let Some(n) = error.error_len() else {
                    return text;
                };
                let Some(rest) = bytes.get(at.saturating_add(n)..) else {
                    return text;
                };
                bytes = rest;
            }
        }
    }
}

pub(super) fn json_body(bytes: &[u8]) -> Result<Value, OutError> {
    serde_json::from_str(strict_utf8(bytes)?).map_err(|_why| OutError::Decode("invalid JSON".into()))
}

fn decode(mode: Decode, bytes: Vec<u8>) -> Result<HttpValue, OutError> {
    match mode {
        Decode::Raw => Ok(HttpValue::Raw(bytes)),
        Decode::Utf8 => Ok(HttpValue::Text(String::from_utf8(bytes).map_err(|_why| OutError::Decode("invalid UTF-8".into()))?)),
        Decode::Utf8Sig => Ok(HttpValue::Text(String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).into_owned())),
        Decode::Json => Ok(HttpValue::Json(json_body(&bytes)?)),
    }
}

fn without_effort(body: Option<&Bytes>) -> Result<Option<Bytes>, OutError> {
    let Some(body) = body else {
        return Ok(None);
    };
    let mut json = json_body(body)?;
    if json.as_object_mut().and_then(|obj| obj.remove("reasoning_effort")).is_none() {
        return Ok(None);
    }
    serde_json::to_vec(&json).map(Bytes::from).map(Some).map_err(|_why| OutError::Decode("invalid JSON payload".into()))
}

/// The body of a success, as it came.
pub async fn http_bytes(req: HttpReq) -> Result<Vec<u8>, OutError> {
    match http(HttpReq { decode: Decode::Raw, ..req }).await?.value {
        HttpValue::Raw(bytes) => Ok(bytes),
        HttpValue::Json(_) | HttpValue::Text(_) => Err(OutError::Decode("raw bytes were asked for".into())),
    }
}

pub async fn http(mut req: HttpReq) -> Result<HttpResp, OutError> {
    let url = wire::address(&req.url, Guard::Off)?;
    let mut body = req.body.take().map(Bytes::from);
    if let Some(multi) = req.multipart.take() {
        let (kind, data) = render(multi)?;
        req.headers.set("Content-Type", kind);
        req.headers.remove("Content-Length");
        body = Some(data);
    }
    if req.method == Method::Post && body.is_some() && !req.headers.has("Content-Type") {
        req.headers.set("Content-Type", "application/x-www-form-urlencoded");
    }
    if req.redirects != Redirects::None && !req.headers.has("User-Agent") {
        req.headers.set("User-Agent", "Python-urllib/3.12");
    }
    let mut patience = req.retry.as_ref().map_or(0.0, |retry| retry.patience_s);
    if let Some(retry) = &req.retry {
        duration(retry.patience_s)?;
        duration(retry.default_after_s)?;
        if duration(retry.min_charge_s)?.is_zero() {
            return Err(OutError::Decode("retry charge must be positive".into()));
        }
    }
    let budget = Budget::new(req.timeout_s, None)?;
    loop {
        let mut call = RequestData { url: url.clone(), method: req.method, headers: req.headers.clone(), body: body.clone() };
        let (_, mut reply) =
            wire::exchange_with_budget(&mut call, Guard::Off, req.redirects, req.use_proxy, budget, req.redact_url).await?;
        let partial = req.read_mode == ReadMode::Bounded;
        let head = req.read_mode == ReadMode::Head;
        if req.any_status && !(200..=299).contains(&reply.status) {
            return Ok(HttpResp { status: reply.status, headers: reply.headers, value: HttpValue::Raw(Vec::new()) });
        }
        if (200..=299).contains(&reply.status) {
            let value =
                if head { HttpValue::Raw(Vec::new()) } else { decode(req.decode, reply.collect(req.max_bytes, false, partial).await?)? };
            return Ok(HttpResp { status: reply.status, headers: reply.headers, value });
        }
        if req.effort_retry && matches!(reply.status, 400 | 422) {
            req.effort_retry = false;
            if let Some(next) = without_effort(body.as_ref())? {
                req.headers.remove("Content-Length");
                body = Some(next);
                continue;
            }
        }
        if let Some(retry) = &req.retry
            && retry.codes.contains(&reply.status)
        {
            let pause = reply.first("retry-after").and_then(|value| wire::retry_after(value.trim())).unwrap_or(retry.default_after_s);
            if pause <= patience {
                drop(reply);
                patience -= pause.max(retry.min_charge_s);
                tokio::time::sleep(duration(pause)?).await;
                continue;
            }
        }
        let body = if head
            || !req.error_body
            || req.redact_url
            || (req.headers.has_credentials() && !req.headers.loopback_credential())
            || !url.username().is_empty()
            || url.password().is_some()
        {
            String::new()
        } else {
            String::from_utf8_lossy(&reply.collect(Some(req.error_max), true, true).await?).into_owned()
        };
        return Err(wire::status_error(&reply, body));
    }
}
