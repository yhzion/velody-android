use serde_json::{Value, json};
use velody_out::run::OutError;

pub(crate) async fn call(name: &str, args: &[Value]) -> Value {
    let (service, since) = match (name, args) {
        ("growth.journal", [Value::String(service)]) => (service, "yesterday"),
        ("growth.journal", [Value::String(service), Value::String(since)]) => (service, since.as_str()),
        _ => return json!({"not_asked": name}),
    };
    match velody_out::journal::lines(service, since).await {
        Ok(lines) => json!({"got":lines}),
        Err(why) => match why.kind() {
            OutError::NotFound => json!({"raises":"FileNotFoundError"}),
            OutError::Timeout { .. } => json!({"raises":"TimeoutExpired"}),
            OutError::InvalidArg
            | OutError::NotExecutable
            | OutError::Cancelled
            | OutError::Decode
            | OutError::HelperEnded
            | OutError::HelperError(_)
            | OutError::Spawn(_)
            | OutError::Context { .. } => json!({"raises":why.name()}),
        },
    }
}
