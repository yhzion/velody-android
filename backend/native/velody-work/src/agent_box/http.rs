//! As much of HTTP/1.0 as `BaseHTTPRequestHandler` of Python speaks: one request a connection, the same refusals.

use std::io;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use velody_logic::py::text;

/// The longest line of a request, and the most lines of its head.
const LINE: u64 = 65_536;
const HEADERS: usize = 100;

pub(super) struct Post {
    pub(super) path: String,
    /// Not for a request that calls itself HTTP/0.9: only the body is written then.
    pub(super) headers_out: bool,
}

pub(super) enum Head {
    Closed,
    /// Answered by the head alone.
    Refused(Reply),
    /// A `POST`, with what its `Content-Length` says.
    Post(Post, Option<String>),
}

/// An answer that is written whole.
pub(super) struct Reply {
    status: u16,
    /// The words after the status.
    phrase: String,
    kind: &'static str,
    body: Vec<u8>,
    close: bool,
    /// Whether the status line and the headers go before the body.
    headed: Option<bool>,
    /// Its length is told and it is not sent: an answer to `HEAD`.
    bodiless: bool,
}

/// The phrases of `http.HTTPStatus`.
fn phrase(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Content Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        _ => "",
    }
}

impl Reply {
    /// `answer(code, text)` of the broker.
    pub(super) fn new(status: u16, said: &str) -> Self {
        Self {
            status,
            phrase: phrase(status).to_owned(),
            kind: "text/plain; charset=utf-8",
            body: said.as_bytes().to_vec(),
            close: false,
            headed: None,
            bodiless: false,
        }
    }

    /// Whether it gives what was asked for.
    pub(super) fn ok(&self) -> bool {
        self.status == 200
    }

    /// `send_error(code, message, explain)`: a page that says it, the message in the status line too.
    fn error(status: u16, message: Option<&str>, explain: Option<&str>, headed: bool, bodiless: bool) -> Self {
        let (short, long) = match status {
            400 => ("Bad Request", "Bad request syntax or unsupported method"),
            414 => ("URI Too Long", "URI is too long"),
            431 => (
                "Request Header Fields Too Large",
                "The server is unwilling to process the request because its header fields are too large",
            ),
            501 => ("Not Implemented", "Server does not support this operation"),
            _ => ("HTTP Version Not Supported", "Cannot fulfill request"),
        };
        let message = message.unwrap_or(short);
        let explain = explain.unwrap_or(long);
        let escaped = |said: &str| said.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let page = format!(
            "<!DOCTYPE HTML>\n<html lang=\"en\">\n    <head>\n        <meta charset=\"utf-8\">\n        <style type=\"text/css\">\n            :root {{\n                color-scheme: light dark;\n            }}\n        </style>\n        <title>Error response</title>\n    </head>\n    <body>\n        <h1>Error response</h1>\n        <p>Error code: {status}</p>\n        <p>Message: {}.</p>\n        <p>Error code explanation: {status} - {}.</p>\n    </body>\n</html>\n",
            escaped(message),
            escaped(explain)
        );
        Self {
            status,
            phrase: message.to_owned(),
            kind: "text/html;charset=utf-8",
            body: page.into_bytes(),
            close: true,
            headed: Some(headed),
            bodiless,
        }
    }
}

pub(super) struct Reader(BufReader<OwnedReadHalf>);

pub(super) struct Writer {
    stream: OwnedWriteHalf,
    headed: bool,
}

pub(super) fn split(stream: UnixStream) -> (Reader, Writer) {
    let (reading, writing) = stream.into_split();
    (Reader(BufReader::new(reading)), Writer { stream: writing, headed: true })
}

/// Latin-1, which every byte is a character of.
fn latin(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

fn digits(said: &str) -> bool {
    !said.is_empty() && said.len() <= 10 && said.bytes().all(|byte| byte.is_ascii_digit())
}

impl Reader {
    /// One line with its end, at most one byte more than the longest that is taken.
    async fn line(&mut self) -> io::Result<Vec<u8>> {
        let mut line = Vec::new();
        (&mut self.0).take(LINE + 1).read_until(b'\n', &mut line).await?;
        Ok(line)
    }

    /// `parse_request` and the choice of the method.
    pub(super) async fn head(&mut self) -> io::Result<Head> {
        let first = self.line().await?;
        if first.len() as u64 > LINE {
            return Ok(Head::Refused(Reply::error(414, None, None, true, false)));
        }
        if first.is_empty() {
            return Ok(Head::Closed);
        }
        let written = latin(&first);
        let written = written.trim_end_matches(['\r', '\n']);
        let words = text::split(written);
        let Some(last) = words.last() else { return Ok(Head::Closed) };
        let mut version = "HTTP/0.9";
        if words.len() >= 3 {
            let number = last.strip_prefix("HTTP/").map(|base| base.split('.').collect::<Vec<_>>());
            let parts = number.filter(|parts| parts.len() == 2 && parts.iter().all(|part| digits(part)));
            let Some(parts) = parts else {
                let message = format!("Bad request version ({})", text::repr_str(last));
                return Ok(Head::Refused(Reply::error(400, Some(&message), None, false, false)));
            };
            if parts.first().and_then(|major| major.parse::<u64>().ok()).is_some_and(|major| major >= 2) {
                let message = format!("Invalid HTTP version ({})", last.strip_prefix("HTTP/").unwrap_or_default());
                return Ok(Head::Refused(Reply::error(505, Some(&message), None, false, false)));
            }
            version = last;
        }
        let headed = version != "HTTP/0.9";
        if !(2..=3).contains(&words.len()) {
            let message = format!("Bad request syntax ({})", text::repr_str(written));
            return Ok(Head::Refused(Reply::error(400, Some(&message), None, headed, false)));
        }
        let (Some(command), Some(path)) = (words.first(), words.get(1)) else { return Ok(Head::Closed) };
        if words.len() == 2 && *command != "GET" {
            let message = format!("Bad HTTP/0.9 request type ({})", text::repr_str(command));
            return Ok(Head::Refused(Reply::error(400, Some(&message), None, false, false)));
        }
        let path = if path.starts_with("//") { format!("/{}", path.trim_start_matches('/')) } else { (*path).to_owned() };
        let length = if words.len() == 2 {
            None
        } else {
            match self.headers(headed).await? {
                Ok(length) => length,
                Err(refused) => return Ok(Head::Refused(refused)),
            }
        };
        if *command != "POST" {
            let message = format!("Unsupported method ({})", text::repr_str(command));
            return Ok(Head::Refused(Reply::error(501, Some(&message), None, headed, *command == "HEAD")));
        }
        Ok(Head::Post(Post { path, headers_out: headed }, length))
    }

    /// `parse_headers`: what the first `Content-Length` says, as the e-mail parser of Python reads the lines.
    async fn headers(&mut self, headed: bool) -> io::Result<Result<Option<String>, Reply>> {
        let mut all = Vec::new();
        let mut count: usize = 0;
        loop {
            let line = self.line().await?;
            if line.len() as u64 > LINE {
                let explain = "got more than 65536 bytes when reading header line";
                return Ok(Err(Reply::error(431, Some("Line too long"), Some(explain), headed, false)));
            }
            count = count.saturating_add(1);
            if count > HEADERS {
                let explain = "got more than 100 headers";
                return Ok(Err(Reply::error(431, Some("Too many headers"), Some(explain), headed, false)));
            }
            let end = matches!(line.as_slice(), b"\r\n" | b"\n" | b"");
            all.extend_from_slice(&line);
            if end {
                return Ok(Ok(content_length(&latin(&all))));
            }
        }
    }

    /// `rfile.read(size)`: so many bytes, or as many as come; all of them when the size is below nothing.
    pub(super) async fn body(&mut self, size: i128) -> io::Result<Vec<u8>> {
        let mut body = Vec::new();
        let limit = u64::try_from(size).unwrap_or(u64::MAX);
        (&mut self.0).take(limit).read_to_end(&mut body).await?;
        Ok(body)
    }
}

/// The lines of a head, as universal newlines cut them.
fn content_length(head: &str) -> Option<String> {
    let mut lines = head.split_inclusive(['\r', '\n']).map(|line| line.trim_end_matches(['\r', '\n'])).peekable();
    let mut found: Option<String> = None;
    let mut taking = false;
    for line in lines.by_ref() {
        if line.starts_with([' ', '\t']) {
            // what goes on with the header before
            if let Some(value) = found.as_mut().filter(|_| taking) {
                value.push('\n');
                value.push_str(line);
            }
            continue;
        }
        if line.is_empty() {
            continue; // the two halves of `\r\n`, and the empty line at the end
        }
        if line.starts_with("From ") {
            continue;
        }
        let name = line.split_once(':').filter(|(name, _)| name.bytes().all(|byte| (0x21..=0x7e).contains(&byte)));
        let Some((name, value)) = name else { break };
        taking = found.is_none() && name.eq_ignore_ascii_case("content-length");
        if taking {
            found = Some(value.trim_start_matches([' ', '\t']).to_owned());
        }
    }
    found
}

impl Writer {
    pub(super) fn set(&mut self, headed: bool) {
        self.headed = headed;
    }

    /// The head of an answer whose body comes in pieces and ends with the connection.
    pub(super) async fn head(&mut self, status: u16, kind: &str) -> io::Result<()> {
        if self.headed {
            let head = format!("HTTP/1.0 {status} {}\r\nContent-Type: {kind}\r\n\r\n", phrase(status));
            self.write(head.as_bytes()).await?;
        }
        Ok(())
    }

    pub(super) async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes).await
    }

    pub(super) async fn send(&mut self, reply: &Reply) -> io::Result<()> {
        let mut out = Vec::new();
        if reply.headed.unwrap_or(self.headed) {
            let close = if reply.close { "Connection: close\r\n" } else { "" };
            let head = format!(
                "HTTP/1.0 {} {}\r\n{close}Content-Type: {}\r\nContent-Length: {}\r\n\r\n",
                reply.status,
                reply.phrase,
                reply.kind,
                reply.body.len()
            );
            out = head.chars().map(|c| u8::try_from(c).unwrap_or(b'?')).collect();
        }
        if !reply.bodiless {
            out.extend_from_slice(&reply.body);
        }
        self.write(&out).await
    }

    /// `shutdown(SHUT_WR)`, then the connection goes.
    pub(super) async fn close(&mut self) {
        // the box may have hung up already
        drop(self.stream.shutdown().await);
    }
}
