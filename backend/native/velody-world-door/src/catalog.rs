//! The learning catalogue, with request and file observations made by the surrounding world.

use serde_json::{Value, json};
use velody_logic::sys;
use velody_out::catalog::page;
use velody_store::dances;

pub(crate) async fn call(name: &str, args: &[Value]) -> Value {
    if let ("catalog.members", Some(artist)) = (name, args.first().and_then(Value::as_str)) {
        return match velody_logic::catalog::members(artist) {
            Ok(count) => json!({"got": count}),
            Err(why) => json!({"raises": velody_store::Error::Raised(why).as_python().0}),
        };
    }
    let ("catalog.wanted", Some(at)) = (name, args.first().and_then(Value::as_f64)) else {
        return json!({"not_asked": name});
    };
    let file = sys::home_dir().join("catalog.json");
    match dances::wanted(&file, || at, page, async || {}).await {
        Ok(rows) => json!({"got": rows}),
        Err(error) => json!({"raises": error.as_python().0}),
    }
}
