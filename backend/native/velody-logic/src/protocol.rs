//! `protocol.py`: the wire contract between the Velody phone app and the voice gateway. The messages themselves stand in
//! `backend/contracts`; the transport is told in `protocol.py`.

use serde_json::{Map, Value};

/// PCM16 little-endian, mono, of the microphone and of her voice.
pub const SAMPLE_RATE: u32 = 24_000;
pub const GATEWAY_PORT: u16 = 8121;
pub const TAP_IDLE_SECONDS: f64 = 2.5;
pub const MODES: [&str; 3] = ["idle", "tap", "continuous"];
pub const STATES: [&str; 4] = ["idle", "listening", "thinking", "speaking"];
/// `android_task_press`: a task's `blocked` may say that only a button of the owner is left.
pub const FEATURES: [&str; 9] =
    ["wake", "stop_phrase", "stage", "music", "memory", "models", "question", "connectors", "android_task_press"];
/// Optional top-level welcome field, not a member of the released feature enum.
pub const ANDROID_TASK_SPEECH: &str = "android_task_speech";
/// What he does with the services she reads for him.
pub const CONNECTING: [&str; 5] = ["connectors", "set_connector", "connect", "disconnect", "signed_in"];

/// A release keeps the app's version and the server's the same (`guards/release.py`), so it is read where the app's stands.
const RELEASE: &str = include_str!("../../../../gradle.properties");

/// `SERVER_VERSION`.
pub fn server_version() -> &'static str {
    RELEASE.lines().find_map(|line| line.strip_prefix("VELODY_VERSION_NAME=")).map_or("", str::trim)
}

/// The answer of the button the boss touched, with the question it belongs to. It is the proof that he pressed, which words
/// with the same text are not. The session alone makes one: for a touch, and for the approving words said aloud.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pressed {
    pub answer: String,
    pub question_id: String,
}

/// A message to the phone, as `json.dumps` writes it: `type` first, then the fields in the order given.
pub fn msg<K: Into<String>>(kind: &str, fields: impl IntoIterator<Item = (K, Value)>) -> String {
    let mut message = Map::from_iter([("type".to_owned(), Value::from(kind))]);
    message.extend(fields.into_iter().map(|(name, value)| (name.into(), value)));
    crate::py::num::json_dumps(&Value::Object(message), false, false, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_says_the_version_of_the_release() {
        let parts: Vec<&str> = server_version().split('.').collect();
        assert!(parts.len() == 3 && parts.iter().all(|part| part.parse::<u32>().is_ok()), "{:?}", server_version());
    }
}
