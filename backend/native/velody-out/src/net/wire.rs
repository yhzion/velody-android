use super::{
    Headers, Method, OutError, Redirects, SecretString,
    connect::{self, Guard, Line},
    error::BODY_CUT,
    ftp,
    reader::{Budget, IdleIo},
};
use http_body_util::{BodyExt, Full};
use hyper::{
    Request,
    body::{Bytes, Incoming},
    client::conn::http1,
};
use hyper_util::rt::TokioIo;
use std::{
    collections::HashMap,
    error::Error,
    future::{Future, poll_fn},
    io,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use url::Url;
use velody_logic::agent_reach;

const REDIRECT_CODES: [u16; 5] = [301, 302, 303, 307, 308];
const MAX_HEAD: usize = 64 * 1024;

pub(super) struct RequestData {
    pub url: Url,
    pub method: Method,
    pub headers: Headers,
    pub body: Option<Bytes>,
}

pub(super) fn address(secret: &SecretString, guard: Guard) -> Result<Url, OutError> {
    if guard == Guard::Agent && has_userinfo(secret.expose_secret()) {
        return Err(scheme_error(guard));
    }
    let url = Url::parse(secret.expose_secret()).map_err(|_why| scheme_error(guard))?;
    check_url(&url, guard)?;
    Ok(url)
}

fn scheme_error(guard: Guard) -> OutError {
    if guard == Guard::Agent {
        OutError::Refused("http나 https 주소만 볼 수 있다".into())
    } else {
        OutError::Forbidden("only http and https addresses are supported".into())
    }
}

fn check_url(url: &Url, guard: Guard) -> Result<(), OutError> {
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || (guard == Guard::Agent
            && (!matches!(url.port_or_known_default(), Some(80 | 443)) || !url.username().is_empty() || url.password().is_some()))
    {
        return Err(scheme_error(guard));
    }
    Ok(())
}

fn has_userinfo(reference: &str) -> bool {
    let authority = reference.strip_prefix("//").or_else(|| {
        let (scheme, tail) = reference.split_once("://")?;
        matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https").then_some(tail)
    });
    authority.and_then(|tail| tail.split(['/', '?', '#']).next()).is_some_and(|host| host.contains('@'))
}

fn error_kind(err: &hyper::Error) -> Option<io::ErrorKind> {
    let mut cause: &dyn Error = err;
    while let Some(next) = cause.source() {
        if let Some(io) = next.downcast_ref::<io::Error>() {
            return Some(io.kind());
        }
        cause = next;
    }
    None
}

fn hyper_error(err: &hyper::Error) -> OutError {
    match error_kind(err) {
        Some(io::ErrorKind::TimedOut) => OutError::Timeout("network idle".into()),
        Some(io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof) => OutError::Incomplete("connection ended early".into()),
        _ if err.is_incomplete_message() => OutError::Incomplete("connection ended early".into()),
        _ => OutError::Network("HTTP exchange failed".into()),
    }
}

// HeaderMap groups duplicate names. Observe just the head to retain wire order
// and original spelling; Hyper remains responsible for HTTP framing.
#[derive(Default)]
struct Capture {
    bytes: Vec<u8>,
    finished: bool,
}

struct WireIo {
    line: IdleIo<Line>,
    capture: Arc<Mutex<Capture>>,
}

impl AsyncRead for WireIo {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, dst: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let me = self.get_mut();
        let start = dst.filled().len();
        let mut result = Pin::new(&mut me.line).poll_read(cx, dst);
        if let Poll::Ready(Ok(())) = result
            && let Some(new) = dst.filled().get(start..)
        {
            match me.capture.lock() {
                Ok(mut head) if !head.finished => {
                    let count = MAX_HEAD.saturating_sub(head.bytes.len()).min(new.len());
                    head.bytes.extend(new.iter().take(count));
                }
                Ok(_) => {}
                Err(_) => result = Poll::Ready(Err(io::Error::other("response capture failed"))),
            }
        }
        result
    }
}

impl AsyncWrite for WireIo {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().line).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().line).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().line).poll_shutdown(cx)
    }
}

type Driver = http1::Connection<TokioIo<WireIo>, Full<Bytes>>;

fn poll_line(driver: &mut Option<Pin<Box<Driver>>>, cx: &mut Context<'_>) -> Option<hyper::Error> {
    let line = driver.as_mut()?;
    if let Poll::Ready(result) = line.as_mut().poll(cx) {
        *driver = None;
        return result.err();
    }
    None
}

struct HttpBody {
    cl: bool,
    incoming: Incoming,
    driver: Option<Pin<Box<Driver>>>,
    driver_error: Option<hyper::Error>,
}

enum Body {
    Http(HttpBody),
    Ftp(Box<ftp::Transfer>),
}

pub(super) struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    body: Body,
    pending: Bytes,
    budget: Budget,
}

impl Reply {
    pub(crate) fn first(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    pub(crate) fn joined(&self, name: &str) -> String {
        let mut values = self.headers.iter().filter(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str());
        let mut joined = values.next().unwrap_or_default().to_owned();
        for value in values {
            joined.push_str(", ");
            joined.push_str(value);
        }
        joined
    }

    async fn frame(&mut self, chunk: usize, partial_cl: bool) -> Result<Option<Bytes>, OutError> {
        let body = match &mut self.body {
            Body::Ftp(transfer) => return self.budget.wall(transfer.read(chunk)).await,
            Body::Http(body) => body,
        };
        self.budget
            .wall(poll_fn(|cx| {
                if let Some(error) = poll_line(&mut body.driver, cx) {
                    body.driver_error = Some(error);
                }
                let mut frame = std::pin::pin!(body.incoming.frame());
                match frame.as_mut().poll(cx) {
                    Poll::Ready(Some(Ok(frame))) => Poll::Ready(Ok(Some(frame.into_data().unwrap_or_default()))),
                    Poll::Ready(Some(Err(err))) => {
                        let error = body.driver_error.take().unwrap_or(err);
                        if partial_cl && body.cl && error_kind(&error) == Some(io::ErrorKind::UnexpectedEof) {
                            Poll::Ready(Ok(None))
                        } else {
                            let kind = error_kind(&error);
                            let cut = kind != Some(io::ErrorKind::ConnectionReset)
                                && (kind == Some(io::ErrorKind::UnexpectedEof) || error.is_incomplete_message());
                            Poll::Ready(Err(if cut { OutError::Incomplete(BODY_CUT.into()) } else { hyper_error(&error) }))
                        }
                    }
                    Poll::Ready(None) => Poll::Ready(Ok(None)),
                    Poll::Pending => Poll::Pending,
                }
            }))
            .await
    }

    pub(crate) async fn read(&mut self, chunk: usize, partial_cl: bool) -> Result<Option<Bytes>, OutError> {
        while self.pending.is_empty() {
            match self.frame(chunk, partial_cl).await {
                Ok(Some(data)) => self.pending = data,
                Ok(None) => return Ok(None),
                Err(err) => return Err(err),
            }
        }
        Ok(Some(self.pending.split_to(chunk.min(self.pending.len()))))
    }

    pub(crate) async fn collect(&mut self, limit: Option<usize>, truncate: bool, partial_cl: bool) -> Result<Vec<u8>, OutError> {
        let mut data = Vec::new();
        loop {
            let left = limit.map_or(usize::MAX, |max| max.saturating_sub(data.len()));
            if truncate && left == 0 {
                break;
            }
            let width = if truncate { left } else { left.saturating_add(1) };
            let Some(bytes) = self.read(width.min(64 * 1024), partial_cl).await? else {
                break;
            };
            if bytes.len() > left {
                return Err(OutError::TooLarge("response too large".into()));
            }
            data.extend_from_slice(&bytes);
        }
        Ok(data)
    }
}

fn headers(capture: &Mutex<Capture>, status: u16) -> Result<Vec<(String, String)>, OutError> {
    let bad = || OutError::Network("invalid HTTP response headers".into());
    let bytes = {
        let mut capture = capture.lock().map_err(|_why| bad())?;
        capture.finished = true;
        std::mem::take(&mut capture.bytes)
    };
    let mut rest = bytes.as_slice();
    loop {
        let mut lines = [httparse::EMPTY_HEADER; 128];
        let mut parsed = httparse::Response::new(&mut lines);
        let httparse::Status::Complete(n) = parsed.parse(rest).map_err(|_why| bad())? else {
            return Err(bad());
        };
        if parsed.code == Some(status) {
            return Ok(parsed.headers.iter().map(|h| (h.name.to_owned(), h.value.iter().copied().map(char::from).collect())).collect());
        }
        rest = rest.get(n..).ok_or_else(bad)?;
    }
}

async fn once(req: &RequestData, guard: Guard, proxy: bool, budget: Budget) -> Result<Reply, OutError> {
    check_url(&req.url, guard)?;
    let bad = || OutError::Decode("invalid HTTP request".into());
    let mut clean = req.url.clone();
    clean.set_username("").map_err(|_why| bad())?;
    clean.set_password(None).map_err(|_why| bad())?;
    clean.set_fragment(None);
    let guard = if guard == Guard::Off && req.headers.loopback_credential() { Guard::Loopback } else { guard };
    let connected = connect::open(&clean, guard, proxy, budget).await?;
    let direct;
    // `agent_reach._get` speaks http.client itself: it quotes the path again and does not say that it will close.
    let agent = guard == Guard::Agent;
    let path = if connected.forward {
        clean.as_str()
    } else if agent {
        direct = Some(agent_reach::target(clean.path(), clean.query()));
        direct.as_deref().unwrap_or_default()
    } else {
        direct = clean.query().map(|query| format!("{}?{query}", clean.path()));
        direct.as_deref().unwrap_or_else(|| clean.path())
    };
    let mut request = Request::builder().method(req.method.as_str()).uri(path);
    for (key, value) in &req.headers {
        // An empty `Connection` asks that none be sent.
        let unsaid = key.eq_ignore_ascii_case("connection") && value.expose_secret().is_empty();
        if !unsaid && !key.eq_ignore_ascii_case("proxy-authorization") {
            let mut field = hyper::header::HeaderValue::from_str(value.expose_secret()).map_err(|_why| bad())?;
            field.set_sensitive(true);
            request = request.header(key, field);
        }
    }
    if let Some(auth) = connected.proxy_authorization {
        let mut field = hyper::header::HeaderValue::from_str(auth.expose_secret()).map_err(|_why| bad())?;
        field.set_sensitive(true);
        request = request.header("Proxy-Authorization", field);
    }
    // It speaks to an https server through `HTTPConnection`, which knows no port as usual but 80.
    let host = match clean.port_or_known_default() {
        Some(port) if agent && port != 80 => format!("{}:{port}", clean.host_str().unwrap_or_default()),
        _ => connect::authority(&clean),
    };
    for (key, value) in [("Host", host), ("Accept-Encoding", "identity".into()), ("Connection", "close".into())] {
        if !req.headers.has(key) && !(agent && key == "Connection") {
            request = request.header(key, value);
        }
    }
    if req.method == Method::Post && req.body.as_ref().is_none_or(Bytes::is_empty) && !req.headers.has("Content-Length") {
        request = request.header("Content-Length", "0");
    }
    let request = request.body(Full::new(req.body.clone().unwrap_or_default())).map_err(|_why| bad())?;
    let capture = Arc::new(Mutex::new(Capture::default()));
    let io = WireIo { line: IdleIo::new(connected.line, budget.idle), capture: Arc::clone(&capture) };
    let (mut send, line) =
        http1::Builder::new().max_headers(128).max_buf_size(MAX_HEAD).handshake(TokioIo::new(io)).await.map_err(|e| hyper_error(&e))?;
    let mut driver = Some(Box::pin(line));
    let mut response = std::pin::pin!(send.send_request(request));
    let response = budget
        .wall(poll_fn(|cx| {
            let answer = response.as_mut().poll(cx);
            if let Some(error) = poll_line(&mut driver, cx) {
                return Poll::Ready(Err(hyper_error(&error)));
            }
            answer.map(|r| r.map_err(|e| hyper_error(&e)))
        }))
        .await?;
    let status = response.status().as_u16();
    let headers = headers(&capture, status)?;
    let cl = response.headers().contains_key("content-length") && !response.headers().contains_key("transfer-encoding");
    let body = Body::Http(HttpBody { cl, incoming: response.into_body(), driver, driver_error: None });
    Ok(Reply { status, headers, body, pending: Bytes::new(), budget })
}

pub(super) async fn exchange_with_budget(
    req: &mut RequestData,
    guard: Guard,
    redirects: Redirects,
    proxy: bool,
    budget: Budget,
    sensitive: bool,
) -> Result<(Url, Reply), OutError> {
    let mut visited = HashMap::<Url, usize>::new();
    let mut hops = 0usize;
    loop {
        let mut reply = once(req, guard, proxy, budget).await?;
        let agent = guard == Guard::Agent;
        let location = if agent {
            reply.joined("location")
        } else {
            reply.first("location").or_else(|| reply.first("uri")).unwrap_or_default().to_owned()
        };
        if redirects == Redirects::None || !REDIRECT_CODES.contains(&reply.status) || location.is_empty() {
            return Ok((req.url.clone(), reply));
        }
        // urllib puts `%XX` for what is not plain in a Location, byte by byte as it came.
        let joined = if agent { req.url.join(&location) } else { req.url.join(&plain_bytes(&location)) };
        let next = joined.map_err(|_why| scheme_error(guard))?;
        // `http.client` cannot open an address that names somebody before its host, even with an empty name, so `urllib`
        // follows none.
        if !agent && (has_userinfo(&location) || !next.username().is_empty() || next.password().is_some()) {
            return Err(scheme_error(guard));
        }
        if redirects == Redirects::HttpsOnly && next.scheme() != "https" {
            return Err(OutError::Forbidden("led away from https".into()));
        }
        if !agent
            && (!matches!(next.scheme(), "http" | "https" | "ftp") || (req.method == Method::Post && matches!(reply.status, 307 | 308)))
        {
            return Ok((req.url.clone(), reply));
        }
        if agent {
            if hops == 5 {
                return Err(OutError::Refused("다른 곳으로 너무 여러 번 넘긴다".into()));
            }
            if has_userinfo(&location) {
                return Err(scheme_error(guard));
            }
            hops = hops.saturating_add(1);
        } else {
            if visited.len() >= 10 || visited.get(&next).is_some_and(|n| *n >= 4) {
                return Ok((req.url.clone(), reply));
            }
            let count = visited.entry(next.clone()).or_default();
            *count = count.saturating_add(1);
            // urllib drains the redirect response before opening the next hop.
            while reply.read(64 * 1024, false).await?.is_some() {}
        }
        if next.scheme() == "ftp" && !agent {
            if guard != Guard::Off {
                return Err(scheme_error(guard));
            }
            if sensitive || req.headers.has_credentials() {
                return Err(OutError::Forbidden("credentials cannot follow an FTP redirect".into()));
            }
            drop(reply);
            let (transfer, headers) = ftp::open(&next, budget).await?;
            let reply = Reply { status: 200, headers, body: Body::Ftp(Box::new(transfer)), pending: Bytes::new(), budget };
            return Ok((next, reply));
        }
        let same_origin = req.url.origin() == next.origin();
        if !same_origin {
            if sensitive && carries_address_secret(&req.url, &next) {
                return Err(OutError::Forbidden("address credentials cannot follow this redirect".into()));
            }
            if sensitive || req.headers.loopback_credential() || agent || redirects == Redirects::HttpsOnly {
                req.headers.remove_credentials();
            }
        }
        req.headers.remove("Host");
        if !agent {
            if req.method == Method::Post {
                req.method = Method::Get;
            }
            req.body = None;
            req.headers.remove("Content-Type");
            req.headers.remove("Content-Length");
        }
        req.url = next;
    }
}

/// `quote(value, encoding="iso-8859-1", safe=string.punctuation)` of a header's value.
fn plain_bytes(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for letter in value.chars() {
        if letter.is_ascii_graphic() {
            out.push(letter);
        } else {
            out.push_str(&format!("%{:02X}", u32::from(letter)));
        }
    }
    out
}

pub(super) fn retry_after(value: &str) -> Option<f64> {
    (!value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| value.parse::<f64>().ok())
        .flatten()
        .filter(|n| n.is_finite())
}

pub(super) fn status_error(reply: &Reply, body: String) -> OutError {
    OutError::HttpStatus { status: reply.status, body, retry_after: reply.first("retry-after").and_then(retry_after) }
}

fn carries_address_secret(from: &Url, to: &Url) -> bool {
    let destination = percent_encoding::percent_decode_str(to.as_str()).decode_utf8_lossy();
    let appears = |part: &str| {
        let part = percent_encoding::percent_decode_str(part).decode_utf8_lossy();
        !part.is_empty() && destination.contains(part.as_ref())
    };
    from.password().is_some_and(appears)
        || from.query_pairs().any(|(_, value)| value.len() >= 8 && appears(&value))
        || from.path_segments().is_some_and(|mut parts| parts.any(|part| part.len() >= 8 && appears(part)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_head_preserves_duplicate_fields_in_wire_order() -> Result<(), OutError> {
        let capture = Mutex::new(Capture {
            bytes:
                b"HTTP/1.1 103 Early Hints\r\nLink: </a>\r\n\r\nHTTP/1.1 200 OK\r\nX-Order: one\r\nOther: two\r\nx-Order: three\r\n\r\ndata"
                    .to_vec(),
            finished: false,
        });
        assert_eq!(
            headers(&capture, 200)?,
            [
                (String::from("X-Order"), String::from("one")),
                (String::from("Other"), String::from("two")),
                (String::from("x-Order"), String::from("three"))
            ]
        );
        Ok(())
    }

    #[test]
    fn secret_url_is_not_forwarded_verbatim_across_origins() -> Result<(), url::ParseError> {
        let from = Url::parse("https://calendar.example.invalid/38cf751a1234/calendar.ics?key=a02937f1")?;
        let path_echo = Url::parse("https://other.example.invalid/%33%38cf751a1234/read")?;
        let query_echo = Url::parse("https://other.example.invalid/read?echo=a02937f1")?;
        let clean = Url::parse("https://other.example.invalid/read")?;
        assert!(carries_address_secret(&from, &path_echo));
        assert!(carries_address_secret(&from, &query_echo));
        assert!(!carries_address_secret(&from, &clean));
        Ok(())
    }
}
