use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::http::{HeaderMap, header};

pub(crate) mod wire;

use super::{BAD_JSON, Failure, Reply};

pub(crate) const MAX_CONNECTIONS: usize = 100;
const MAX_HEADER_BYTES: usize = 8192;
const MAX_BODY_BYTES: usize = 16_384;
const BODY_WAIT: Duration = Duration::from_secs(5);
pub(crate) const BAD_TOKEN: Failure =
    Failure::new(401, "bad_token", "invalid or missing signature");
pub(crate) const BAD_REQUEST: Failure =
    Failure::new(400, "bad_request", "request framing is malformed");
const HEAD_LARGE: Failure = Failure::new(413, "headers_too_large", "header block too large");
const BODY_LARGE: Failure = Failure::new(413, "body_too_large", "request body too large");

pub(crate) fn headers(headers: &HeaderMap) -> Reply<()> {
    let bytes: usize = headers
        .iter()
        .map(|(name, value)| name.as_str().len() + value.len() + 4)
        .sum();
    if bytes > MAX_HEADER_BYTES {
        return Err(HEAD_LARGE);
    }
    Ok(())
}

pub(crate) async fn body(mut body: Body) -> Reply<Bytes> {
    if body.size_hint().lower() > MAX_BODY_BYTES as u64 {
        return Err(BODY_LARGE);
    }
    tokio::time::timeout(BODY_WAIT, async move {
        let mut out = Vec::new();
        while let Some(frame) =
            std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx)).await
        {
            let frame = frame.map_err(|_| BAD_REQUEST)?;
            if let Ok(data) = frame.into_data() {
                if data.len() > MAX_BODY_BYTES - out.len() {
                    return Err(BODY_LARGE);
                }
                out.extend_from_slice(&data);
            }
        }
        Ok(out.into())
    })
    .await
    .unwrap_or(Err(Failure::new(
        408,
        "body_timeout",
        "request body took too long",
    )))
}

/// Content codings are not accepted. Dechunking is transport, not decompression.
pub(super) fn content_encoding(headers: &HeaderMap) -> Reply<()> {
    if headers
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .any(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(BAD_JSON);
    }
    Ok(())
}
