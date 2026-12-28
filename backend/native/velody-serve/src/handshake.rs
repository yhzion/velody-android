//! The opening of a WebSocket, as the `websockets` library under today's servers answers it: what a request must bring, the
//! accept key of the 101, and the words of the refusals. The HTTP answer itself is the server's.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha1::{Digest as _, Sha1};

/// Why a request opens no socket.
#[derive(Debug, PartialEq, Eq)]
pub struct Refused {
    /// 426 also carries `Upgrade: websocket`; both bodies are `text/plain; charset=utf-8`.
    pub status: u16,
    pub body: String,
}

/// The `Sec-WebSocket-Accept` of a request; `values` gives every value of the header of that (lower case) name.
///
/// # Errors
///
/// What the server answers instead of 101.
pub fn accept_key<'a, I: Iterator<Item = &'a [u8]>>(values: impl Fn(&'static str) -> I) -> Result<String, Refused> {
    let tokens = |name| {
        values(name)
            .filter(|value| value.iter().all(|&byte| byte == b'\t' || (b' '..=b'~').contains(&byte)))
            .filter_map(|value| std::str::from_utf8(value).ok())
            .flat_map(|value| value.split(',').map(str::trim))
            .filter(|item| !item.is_empty())
            .collect::<Vec<_>>()
    };
    let connection = tokens("connection");
    if !connection.iter().any(|value| value.eq_ignore_ascii_case("upgrade")) {
        return Err(need_upgrade("Connection", &connection));
    }
    let upgrade = tokens("upgrade");
    if upgrade.len() != 1 || !upgrade.first().is_some_and(|value| value.eq_ignore_ascii_case("websocket")) {
        return Err(need_upgrade("Upgrade", &upgrade));
    }
    let mut keys = values("sec-websocket-key");
    let key = match (keys.next(), keys.next()) {
        (Some(key), None) if STANDARD.decode(key).is_ok_and(|decoded| decoded.len() == 16) => key,
        (None, _) => return Err(invalid("missing Sec-WebSocket-Key header")),
        (Some(_), Some(_)) => return Err(invalid("invalid Sec-WebSocket-Key header: multiple values")),
        (Some(key), None) => return Err(invalid_value("Sec-WebSocket-Key", key)),
    };
    let mut versions = values("sec-websocket-version");
    match (versions.next(), versions.next()) {
        (Some(b"13"), None) => {}
        (None, _) => return Err(invalid("missing Sec-WebSocket-Version header")),
        (Some(_), Some(_)) => return Err(invalid("invalid Sec-WebSocket-Version header: multiple values")),
        (Some(version), None) => return Err(invalid_value("Sec-WebSocket-Version", version)),
    }
    let mut digest = Sha1::new();
    digest.update(key);
    digest.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    Ok(STANDARD.encode(digest.finalize()))
}

fn need_upgrade(header: &str, supplied: &[&str]) -> Refused {
    let reason =
        if supplied.is_empty() { format!("missing {header} header") } else { format!("invalid {header} header: {}", supplied.join(", ")) };
    let body = format!(
        "Failed to open a WebSocket connection: {reason}.\n\nYou cannot access a WebSocket server directly with a browser. You need a WebSocket client.\n"
    );
    Refused { status: 426, body }
}

/// The library says which value it refuses.
fn invalid_value(header: &str, value: &[u8]) -> Refused {
    invalid(&format!("invalid {header} header: {}", String::from_utf8_lossy(value)))
}

fn invalid(reason: &str) -> Refused {
    Refused { status: 400, body: format!("Failed to open a WebSocket connection: {reason}.\n") }
}
