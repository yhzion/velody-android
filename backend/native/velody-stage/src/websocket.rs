use crate::http::{self, Answer, Call, Head};
use base64::{Engine, engine::general_purpose::STANDARD};
use hyper::body::Bytes;
use hyper::header::{CONNECTION, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE};
use hyper::http::{Extensions, HeaderName, StatusCode};
use hyper::upgrade::{OnUpgrade, Upgraded};
use hyper_util::rt::TokioIo;
use sha1::{Digest, Sha1};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;
use velody_logic::sys;

pub(crate) enum Kind {
    Cast,
    Eyes,
    Control,
    Watch,
    Page,
}

impl Kind {
    pub(crate) fn page(query: &[u8]) -> Self {
        if form_urlencoded::parse(query).any(|(key, _)| key == "watch") { Self::Watch } else { Self::Page }
    }
}

pub(crate) fn admit(call: &Call, mut extensions: Extensions, kind: Kind) -> Answer {
    let values = |name: HeaderName| {
        call.headers
            .get_all(name)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(',').map(str::trim))
            .filter(|item| !item.is_empty())
            .collect::<Vec<_>>()
    };
    let connection = values(CONNECTION);
    if !connection.iter().any(|value| value.eq_ignore_ascii_case("upgrade")) {
        return need_upgrade("Connection", &connection);
    }
    let upgrade = values(UPGRADE);
    if upgrade.len() != 1 || !upgrade.first().is_some_and(|value| value.eq_ignore_ascii_case("websocket")) {
        return need_upgrade("Upgrade", &upgrade);
    }
    let key = match call.one(SEC_WEBSOCKET_KEY) {
        Ok(Some(key)) if STANDARD.decode(key).is_ok_and(|decoded| decoded.len() == 16) => key,
        Ok(None) => return invalid("missing Sec-WebSocket-Key header"),
        Err(_) => return invalid("invalid Sec-WebSocket-Key header: multiple values"),
        _ => return invalid("invalid Sec-WebSocket-Key header"),
    };
    match call.one(SEC_WEBSOCKET_VERSION) {
        Ok(Some("13")) => {}
        Ok(None) => return invalid("missing Sec-WebSocket-Version header"),
        Err(_) => return invalid("invalid Sec-WebSocket-Version header: multiple values"),
        _ => return invalid("invalid Sec-WebSocket-Version header"),
    }
    let Some(handoff) = extensions.remove::<OnUpgrade>() else {
        return http::internal();
    };
    let mut digest = Sha1::new();
    digest.update(key.as_bytes());
    digest.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let mut head = Head::new(StatusCode::SWITCHING_PROTOCOLS);
    head.static_field(CONNECTION, "Upgrade");
    head.static_field(UPGRADE, "websocket");
    head.field(SEC_WEBSOCKET_ACCEPT, &STANDARD.encode(digest.finalize()))?;
    sys::task(async move {
        let Ok(socket) = handoff.await else {
            return;
        };
        match kind {
            Kind::Cast => cast_link(socket).await,
            Kind::Eyes => eyes_link(socket).await,
            Kind::Control => control_link(socket).await,
            Kind::Watch => watch_link(socket).await,
            Kind::Page => page_link(socket).await,
        }
    });
    head.finish(http::full(Bytes::new()))
}

fn need_upgrade(header: &str, supplied: &[&str]) -> Answer {
    let reason =
        if supplied.is_empty() { format!("missing {header} header") } else { format!("invalid {header} header: {}", supplied.join(", ")) };
    let body = format!(
        "Failed to open a WebSocket connection: {reason}.\n\nYou cannot access a WebSocket server directly with a browser. You need a WebSocket client.\n"
    );
    let mut head = http::text_head(StatusCode::UPGRADE_REQUIRED, body.len())?;
    head.static_field(UPGRADE, "websocket");
    head.finish(http::full(body))
}

fn invalid(reason: &str) -> Answer {
    let body = format!("Failed to open a WebSocket connection: {reason}.\n");
    http::text_head(StatusCode::BAD_REQUEST, body.len())?.finish(http::full(body))
}

async fn cast_link(socket: Upgraded) {
    close(socket).await;
}
async fn eyes_link(socket: Upgraded) {
    close(socket).await;
}
async fn control_link(socket: Upgraded) {
    close(socket).await;
}
async fn watch_link(socket: Upgraded) {
    close(socket).await;
}
async fn page_link(socket: Upgraded) {
    close(socket).await;
}

async fn close(socket: Upgraded) {
    // Two seconds for a good-bye; whoever does not take it is gone all the same.
    drop(timeout(Duration::from_secs(2), close_frame(TokioIo::new(socket))).await);
}

async fn close_frame(mut socket: impl AsyncRead + AsyncWrite + Unpin) -> std::io::Result<()> {
    socket.write_all(&[0x88, 2, 0x03, 0xe8]).await?; // RFC 6455 normal closure (1000).
    let (op, len) = (socket.read_u8().await?, socket.read_u8().await?);
    let size = usize::from(len & 0x7f);
    if op == 0x88 && len & 0x80 != 0 && size <= 125 {
        let mut frame = [0; 129];
        if let Some(frame) = frame.get_mut(..size.saturating_add(4)) {
            socket.read_exact(frame).await?;
        }
    }
    socket.shutdown().await
}
