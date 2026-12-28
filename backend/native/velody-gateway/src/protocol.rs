//! The wire contract with the phone, as much of `backend/protocol.py` as the gateway says (`backend/contracts/phone`).
//! `tests/test_contract_play.py` holds its greeting to the Python's: after a release of the Python it is moved along.

use serde_json::{Map, Value};
use velody_logic::py::num::json_dumps;

pub const GATEWAY_PORT: u16 = 8121;
pub const SERVER_VERSION: &str = "1.2.58";
pub const FEATURES: [&str; 9] = ["haru", "wake", "stop_phrase", "stage", "music", "memory", "models", "question", "connectors"];
/// What he does with the services she reads for him.
pub const CONNECTING: [&str; 5] = ["connectors", "set_connector", "connect", "disconnect", "signed_in"];

/// `msg(kind, **fields)`: one JSON object, its type first, as `json.dumps(..., ensure_ascii=False)` writes it.
pub fn msg(kind: &str, fields: impl IntoIterator<Item = (&'static str, Value)>) -> String {
    let mut object = Map::new();
    object.insert("type".to_owned(), Value::from(kind));
    object.extend(fields.into_iter().map(|(name, value)| (name.to_owned(), value)));
    json_dumps(&Value::Object(object), false, false, false)
}
