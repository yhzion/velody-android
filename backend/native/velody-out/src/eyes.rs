//! What `eyes.py` asks of the service of `tools/eyes`, and what it makes of the answer. What that means around him stands in
//! `velody_logic::eyes`.

use crate::net::{self, Headers, HttpReq, HttpValue, Method, OutError};
use serde::Deserialize as _;
use serde_json::Value;
use std::fmt;
use velody_logic::eyes::{self, Line, Seen, Thing};
use velody_logic::py::num::NumError;
use velody_logic::py::value;

const ASK_S: f64 = 5.0;

/// What one picture holds: things and lines of lanes around him, and a small copy of it when the service sends one.
pub struct Look {
    pub things: Vec<Thing>,
    pub lanes: Vec<Line>,
    pub thumb: Option<Value>,
}

/// Why nothing is seen. The map goes on without the camera's things.
#[derive(Debug)]
pub enum EyesError {
    /// The service was not reached, or refused.
    Net(OutError),
    /// The answer is not what the service says it sends.
    Unreadable,
    /// A place that cannot be told in numbers.
    Number(NumError),
}

impl fmt::Display for EyesError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Net(why) => write!(out, "{why}"),
            Self::Unreadable => out.write_str("the answer cannot be read"),
            Self::Number(why) => write!(out, "{why}"),
        }
    }
}

impl std::error::Error for EyesError {}

impl From<OutError> for EyesError {
    fn from(error: OutError) -> Self {
        Self::Net(error)
    }
}

impl From<NumError> for EyesError {
    fn from(error: NumError) -> Self {
        Self::Number(error)
    }
}

/// Shows the service at `url` one picture, to be turned by `turn` degrees, and places what it finds by the pixels `focal` of its
/// focal length.
pub async fn look(url: &str, jpeg: Vec<u8>, turn: i64, focal: f64) -> Result<Look, EyesError> {
    let mut headers = Headers::default();
    headers.set("Content-Type", "image/jpeg");
    headers.set("X-Turn", turn.to_string());
    let request = HttpReq {
        url: format!("{url}/see").into(),
        method: Method::Post,
        headers,
        body: Some(jpeg),
        timeout_s: ASK_S,
        decode: net::Decode::Raw,
        error_body: false,
        ..HttpReq::default()
    };
    let HttpValue::Raw(bytes) = net::http(request).await?.value else { return Err(EyesError::Unreadable) };
    // Python's `json.load` also takes a byte order mark.
    let mut said: Value =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).map_err(|_why| EyesError::Unreadable)?;
    let Value::Object(fields) = &mut said else { return Err(EyesError::Unreadable) };
    // `seen.get("objects") or ()`
    for list in ["objects", "lanes"] {
        if fields.get(list).is_some_and(|found| !value::truthy(found)) {
            fields.remove(list);
        }
    }
    let thumb = fields.remove("thumb").filter(value::truthy);
    let mut seen = Seen::deserialize(said).map_err(|_why| EyesError::Unreadable)?;
    let (things, lanes) = eyes::place(&mut seen, focal)?;
    Ok(Look { things, lanes, thumb })
}
