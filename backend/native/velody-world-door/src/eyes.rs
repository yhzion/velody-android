//! S8: `velody_out::eyes`, asked as `slices/eyes.py` asks the Python.

use serde_json::{Value, json};

/// Where `eyes.py` finds the service when nothing else is said.
const URL: &str = "http://127.0.0.1:8132";

pub(crate) async fn call(name: &str, args: &[Value]) -> Value {
    let asked = (args.first().and_then(Value::as_str), args.get(1).and_then(Value::as_i64), args.get(2).and_then(Value::as_f64));
    let ("eyes.look", (Some(jpeg), Some(turn), Some(focal))) = (name, asked) else { return json!({"not_asked": name}) };
    match velody_out::eyes::look(URL, jpeg.into(), turn, focal).await {
        Ok(seen) => json!({"got": {"things": seen.things, "lanes": seen.lanes, "thumb": seen.thumb}}),
        Err(_) => json!({"raises": "away"}),
    }
}
