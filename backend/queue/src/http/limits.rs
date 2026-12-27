use std::time::Duration;
use tokio::time::Instant;

use axum::body::{Body, Bytes, HttpBody};
use axum::http::{HeaderMap, header, request::Parts};

pub(crate) mod wire;

use super::{BAD_JSON, Failure, Reply};

pub(crate) const MAX_CONNECTIONS: usize = 100;
const MAX_HEADER_BYTES: usize = 8192;
const MAX_BODY_BYTES: usize = 16_384;
const BODY_WAIT: Duration = Duration::from_secs(5);
pub(crate) const BAD_TOKEN: Failure =
    Failure::new(401, "bad_token", "invalid or missing signature");
const BAD_REQUEST: Failure = Failure::new(400, "bad_request", "request framing is malformed");
const HEAD_LARGE: Failure = Failure::new(413, "headers_too_large", "header block too large");
const BODY_LARGE: Failure = Failure::new(413, "body_too_large", "request body too large");
const BODY_TIMEOUT: Failure = Failure::new(408, "body_timeout", "request body took too long");

pub(crate) fn headers(parts: &Parts, target: &str) -> Reply<()> {
    // The parsed request line, fields and final CRLF, with canonical whitespace.
    let mut bytes = parts.method.as_str().len();
    bytes = bytes.saturating_add(target.len());
    bytes = bytes.saturating_add("  HTTP/1.1\r\n\r\n".len());
    for (name, value) in &parts.headers {
        bytes = bytes
            .saturating_add(name.as_str().len())
            .saturating_add(value.len())
            .saturating_add(4);
    }
    if bytes > MAX_HEADER_BYTES {
        return Err(HEAD_LARGE);
    }
    Ok(())
}

pub(crate) async fn body(mut body: Body, first_deadline: Option<Instant>) -> Reply<Bytes> {
    if body.size_hint().lower() > u64::try_from(MAX_BODY_BYTES).unwrap_or(u64::MAX) {
        return Err(BODY_LARGE);
    }
    let until = first_deadline.unwrap_or_else(|| {
        Instant::now()
            .checked_add(BODY_WAIT)
            .unwrap_or_else(Instant::now)
    });
    tokio::time::timeout_at(until, async move {
        let mut out = Vec::new();
        while let Some(frame) =
            std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx)).await
        {
            let frame = frame.map_err(|error| {
                tracing::debug!("body framing: {error}");
                BAD_REQUEST
            })?;
            if let Ok(data) = frame.into_data() {
                if data.len() > MAX_BODY_BYTES.saturating_sub(out.len()) {
                    return Err(BODY_LARGE);
                }
                out.extend_from_slice(&data);
            }
        }
        if first_deadline.is_some() && Instant::now() >= until {
            Err(BODY_TIMEOUT)
        } else {
            Ok(out.into())
        }
    })
    .await
    .unwrap_or(Err(BODY_TIMEOUT))
}

/// Content codings are not accepted. Dechunking is transport, not decompression.
pub(super) fn require_identity_encoding(headers: &HeaderMap) -> Reply<()> {
    if headers
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .any(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(BAD_JSON);
    }
    Ok(())
}
