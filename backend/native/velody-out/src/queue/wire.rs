//! One connection to the queue. The proof of the server and the order go over it and no other: it is not the pooled client, and
//! nothing here connects a second time, so whoever takes the next connection on the port gets nothing, no token either.

use serde_json::{Map, Value};
use std::io;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;
use velody_logic::py::{num, text};
use velody_logic::{job_queue, mac, sys};

const CONNECT: Duration = Duration::from_secs(1);
/// For one request and its answer.
const EXCHANGE: Duration = Duration::from_secs(2);
const HEAD: usize = 64 * 1024;
const BODY: u64 = 16 * 1024 * 1024;
/// The largest chunk of the news stream.
const FRAME: u64 = 1024 * 1024;

/// Why the line came to nothing. The words are ours: none holds the token or what was sent.
#[derive(Debug, thiserror::Error)]
pub enum Why {
    #[error("the queue was not reached: {0}")]
    Io(#[from] io::Error),
    #[error("the queue did not answer in time")]
    Timeout,
    #[error("queue proof missing or invalid")]
    Unproven,
    #[error("the queue closed the line")]
    Closed,
    #[error("invalid queue answer: {0}")]
    Garbled(&'static str),
}

/// An exchange that has no answer. `sent`: the request may have reached the queue, so what came of it is not known.
#[derive(Debug, thiserror::Error)]
#[error("{why}")]
pub struct Lost {
    pub sent: bool,
    pub why: Why,
}

#[derive(Debug, PartialEq)]
pub struct Reply {
    pub status: u16,
    /// What the answer says; an empty object where it says nothing, and for a stream that has begun.
    pub body: Value,
}

pub struct Line {
    stream: BufReader<TcpStream>,
    key: [u8; 32],
    port: u16,
}

impl Line {
    /// A connection whose other end has proved that it holds the key. `token` is the file it comes from.
    pub async fn connect(port: u16, token: &Path) -> Result<Self, Why> {
        let mut line = Self::open(port, token, CONNECT).await?;
        line.exchange("GET", "/v1/health", b"", &[], false).await.map_err(|lost| lost.why)?;
        Ok(line)
    }

    async fn open(port: u16, token: &Path, within: Duration) -> Result<Self, Why> {
        let token = token.to_owned();
        let token = sys::blocking(move || super::token(&token)).await.map_err(io::Error::other)??;
        let stream = timeout(within, TcpStream::connect(("127.0.0.1", port))).await.map_err(|_late| Why::Timeout)??;
        stream.set_nodelay(true)?;
        Ok(Self { stream: BufReader::new(stream), key: job_queue::queue_key(&token), port })
    }

    /// Sends one request and reads its answer, which counts only with the proof for this very request. With `stream` an answer
    /// 200 is the news stream, to be read with [`Line::chunk`].
    pub async fn exchange(
        &mut self,
        method: &str,
        target: &str,
        body: &[u8],
        headers: &[(&str, &str)],
        stream: bool,
    ) -> Result<Reply, Lost> {
        let (status, bytes) = timeout_of(EXCHANGE, self.transfer(method, target, body, headers, stream, false)).await?;
        let body = if bytes.is_empty() {
            Value::Object(Map::new())
        } else {
            serde_json::from_slice(&bytes).map_err(|_why| Lost { sent: true, why: Why::Garbled("the body is no JSON") })?
        };
        Ok(Reply { status, body })
    }

    /// The bytes of one exchange. `sent` becomes true once a byte of the request may have left.
    async fn transfer(
        &mut self,
        method: &str,
        target: &str,
        body: &[u8],
        headers: &[(&str, &str)],
        stream: bool,
        as_http_client: bool,
    ) -> Sent<(u16, Vec<u8>)> {
        let mut sent = false;
        let answer = async {
            let nonce = super::uuid4_hex()?;
            let signed = job_queue::sign(&self.key, method, target, body, sys::now_secs(), &nonce);
            // `health` writes its request as `http.client` does, which says first that it takes no encoding
            let identity = if as_http_client { "Accept-Encoding: identity\r\n" } else { "" };
            let mut request = format!(
                "{method} {target} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{identity}X-Velody-Time: {}\r\nX-Velody-Nonce: {}\r\nAuthorization: {}\r\n",
                self.port, signed.time, signed.nonce, signed.authorization
            );
            for (name, value) in headers {
                request.extend([name, ": ", value, "\r\n"]);
            }
            if method == "POST" {
                request.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
            }
            request.push_str("\r\n");
            if !request.is_ascii() {
                return Err(Why::Garbled("the request is not ASCII"));
            }
            let mut request = request.into_bytes();
            request.extend_from_slice(body);
            sent = true;
            self.stream.write_all(&request).await?;
            self.answer(&signed.proof, stream, as_http_client).await
        }
        .await;
        match answer {
            Ok(answer) => Ok(answer),
            Err(why) => Err(Lost { sent, why }),
        }
    }

    /// The answer to what was sent. With `as_http_client`, what is no HTTP is refused before the proof is looked at, and a body of
    /// no stated length is read to its end.
    async fn answer(&mut self, proof: &str, stream: bool, as_http_client: bool) -> Result<(u16, Vec<u8>), Why> {
        let head = self.until(b"\r\n\r\n", HEAD).await?;
        // latin-1
        let head: String = head.iter().map(|&b| char::from(b)).collect();
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap_or_default();
        if as_http_client && !status_line.starts_with("HTTP/") {
            return Err(Why::Garbled("no status line"));
        }
        let (mut shown, mut length, mut encoding) = ("", None, None);
        for line in lines.filter(|line| !line.is_empty()) {
            let (name, value) = line.split_once(':').ok_or(Why::Garbled("a header line without a colon"))?;
            let value = text::strip(value);
            match text::lower(name).as_str() {
                "x-velody-proof" => shown = value,
                "content-length" => length = Some(value),
                "transfer-encoding" => encoding = Some(value),
                _ => {}
            }
        }
        if !mac::same(shown, proof) {
            return Err(Why::Unproven);
        }
        let status = text::split(status_line).get(1).and_then(|code| num::int_of(code).ok()).and_then(|code| u16::try_from(code).ok());
        let status = status.ok_or(Why::Garbled("no status"))?;
        if stream && status == 200 {
            return match encoding {
                Some("chunked") => Ok((status, Vec::new())),
                _ => Err(Why::Garbled("the stream is not chunked")),
            };
        }
        if as_http_client {
            if encoding.is_some_and(|encoding| text::lower(encoding) == "chunked") {
                return Ok((status, self.all_chunks().await?));
            }
            if length.is_none() {
                return Ok((status, self.rest().await?));
            }
        }
        let size = length.and_then(|length| num::int_of(length).ok()).and_then(|length| u64::try_from(length).ok());
        let size = size.filter(|size| *size <= BODY).ok_or(Why::Garbled("no length of a body that is taken"))?;
        Ok((status, self.exactly(size).await?))
    }

    async fn all_chunks(&mut self) -> Result<Vec<u8>, Why> {
        let mut body = Vec::new();
        loop {
            match self.sized_chunk().await? {
                Some(chunk) if u64::try_from(body.len().saturating_add(chunk.len())).is_ok_and(|size| size <= BODY) => body.extend(chunk),
                Some(_) => return Err(Why::Garbled("the body is too long")),
                None => return Ok(body),
            }
        }
    }

    async fn rest(&mut self) -> Result<Vec<u8>, Why> {
        let mut body = Vec::new();
        (&mut self.stream).take(BODY.saturating_add(1)).read_to_end(&mut body).await?;
        if u64::try_from(body.len()).is_ok_and(|size| size <= BODY) { Ok(body) } else { Err(Why::Garbled("the body is too long")) }
    }

    /// One chunk of a chunked body; `None`: the one of no size, which ends it.
    async fn sized_chunk(&mut self) -> Result<Option<Vec<u8>>, Why> {
        let size = self.until(b"\r\n", HEAD).await?;
        let size = size.split(|&b| b == b';').next().unwrap_or_default().trim_ascii();
        let size = std::str::from_utf8(size).ok().and_then(|size| u64::from_str_radix(size, 16).ok());
        let size = size.filter(|size| *size <= FRAME).ok_or(Why::Garbled("no size of a chunk that is taken"))?;
        if size == 0 {
            return Ok(None);
        }
        let mut chunk = self.exactly(size.saturating_add(2)).await?;
        if !chunk.ends_with(b"\r\n") {
            return Err(Why::Garbled("a chunk without its end"));
        }
        chunk.truncate(chunk.len().saturating_sub(2));
        Ok(Some(chunk))
    }

    /// The bytes up to `end`, which is read and left out. More than `limit` before it is refused.
    async fn until(&mut self, end: &[u8], limit: usize) -> Result<Vec<u8>, Why> {
        let mut found = Vec::new();
        loop {
            let buffered = self.stream.fill_buf().await?;
            if buffered.is_empty() {
                return Err(Why::Closed);
            }
            let (had, more) = (found.len(), buffered.len());
            found.extend_from_slice(buffered);
            // the mark may have begun in what was there before
            let from = had.saturating_sub(end.len());
            let at = found.get(from..).and_then(|tail| tail.windows(end.len()).position(|window| window == end));
            if let Some(at) = at.map(|at| at.saturating_add(from)) {
                if at > limit {
                    return Err(Why::Garbled("the head is too long"));
                }
                self.stream.consume(at.saturating_add(end.len()).saturating_sub(had));
                found.truncate(at);
                return Ok(found);
            }
            self.stream.consume(more);
            if found.len() > limit.saturating_add(end.len()) {
                return Err(Why::Garbled("the head is too long"));
            }
        }
    }

    async fn exactly(&mut self, size: u64) -> Result<Vec<u8>, Why> {
        let mut bytes = Vec::new();
        (&mut self.stream).take(size).read_to_end(&mut bytes).await?;
        if u64::try_from(bytes.len()).is_ok_and(|read| read == size) { Ok(bytes) } else { Err(Why::Closed) }
    }

    /// The next chunk of the news stream, `within` so long. The end of the stream is an error: the queue says `: bye` before it.
    pub async fn chunk(&mut self, within: Duration) -> Result<Vec<u8>, Why> {
        timeout(within, self.sized_chunk()).await.map_err(|_late| Why::Timeout)??.ok_or(Why::Garbled("the stream ended"))
    }
}

type Sent<T> = Result<T, Lost>;

/// A time limit over an exchange. When it runs out the request may have left, unless it was never begun: the queue is then taken
/// to have it.
async fn timeout_of<T>(within: Duration, exchange: impl Future<Output = Sent<T>>) -> Sent<T> {
    timeout(within, exchange).await.map_err(|_late| Lost { sent: true, why: Why::Timeout })?
}

/// `_call`: one request on a connection of its own.
pub async fn call(port: u16, token: &Path, method: &str, target: &str, body: &[u8]) -> Result<Reply, Lost> {
    let mut line = Line::connect(port, token).await.map_err(|why| Lost { sent: false, why })?;
    line.exchange(method, target, body, &[], false).await
}

/// The health of the queue, for who looks after it. An answer without a body is none.
pub async fn health(port: u16, token: &Path, within: Duration) -> Result<Reply, Why> {
    let asked = async {
        let mut line = Line::open(port, token, within).await?;
        let (status, bytes) = line.transfer("GET", "/v1/health", b"", &[], false, true).await.map_err(|lost| lost.why)?;
        let body = serde_json::from_slice(&bytes).map_err(|_why| Why::Garbled("the health answer is no JSON"))?;
        Ok(Reply { status, body })
    };
    timeout(within, asked).await.map_err(|_late| Why::Timeout)?
}
