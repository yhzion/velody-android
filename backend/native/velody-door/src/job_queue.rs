use crate::args::{Answer, Args, Asked, NotAsked, base64, got};
use serde::Deserialize;
use serde_json::{Value, json};
use velody_logic::job_queue::{self, Book, Document, Summary};

/// Whether the case holds a number that neither the file nor an order could: one beyond 64 bits, or no finite one.
fn beyond_json(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(beyond_json),
        Value::Object(fields) => {
            fields.contains_key("$int")
                || fields.get("$float").and_then(Value::as_str).is_some_and(|text| text.contains(['n', 'N']))
                || fields.values().any(beyond_json)
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => false,
    }
}

/// The value as it stands after unpacking, when every number of it is one that JSON holds.
pub(crate) fn untagged<'a>(tagged: &Args, value: &'a Value) -> Result<&'a Value, NotAsked> {
    if tagged.positional.iter().chain(tagged.named.values()).any(beyond_json) {
        return Err(NotAsked("a number that JSON does not hold".to_owned()));
    }
    Ok(value)
}

/// A number as it is read from the file: a whole one beyond 64 bits stands there as the nearest float.
fn as_read(tagged: &Args, value: &Value) -> Result<Value, NotAsked> {
    match tagged.arg(0, "value", None).and_then(|raw| raw.get("$int")).and_then(Value::as_str) {
        Some(digits) => serde_json::from_str(digits).map_err(|wrong| NotAsked(wrong.to_string())),
        None => Ok(value.clone()),
    }
}

pub(crate) fn call(name: &str, args: &Args, tagged: &Args) -> Asked {
    args.json_keys()?;
    let arg = |i, key| args.arg(i, key, None).ok_or_else(|| NotAsked(format!("missing argument {key}")));
    match name {
        "queue_key" => got(base64(&job_queue::queue_key(&args.bytes(0, "token")?))),
        "_encode" => got(base64(job_queue::encode(untagged(tagged, arg(0, "row")?)?).as_bytes())),
        "_counter" => got(job_queue::counter(&as_read(tagged, arg(0, "value")?)?)),
        "_epoch" => got(job_queue::epoch(&as_read(tagged, arg(0, "value")?)?)),
        "_valid_order" => match job_queue::valid_order(arg(0, "row")?) {
            Ok(sound) => got(sound),
            // the words are Python's json module's; all its callers ask is that it is a ValueError, and the file is set aside
            Err(job_queue::Misshapen::Json) => Err(NotAsked("a body that is no JSON".to_owned())),
            Err(wrong) => Ok(Answer::Raises(wrong.name())),
        },
        "_prove" => {
            if velody_logic::mac::same(&args.text(0, "received")?, &args.text(1, "expected")?) {
                got(json!(null))
            } else {
                Ok(Answer::Raises("OSError"))
            }
        }
        // Python draws the time and the nonce itself; a case says them
        "sign" => {
            let stamp = args.read(4, "stamp", None)?;
            let signed = job_queue::sign(
                &args.bytes(0, "key")?,
                &args.text(1, "method")?,
                &args.text(2, "target")?,
                args.text(3, "body")?.as_bytes(),
                stamp,
                &args.text(5, "nonce")?,
            );
            got((
                json!({"X-Velody-Time": signed.time, "X-Velody-Nonce": signed.nonce, "Authorization": signed.authorization}),
                signed.proof,
            ))
        }
        _ => match name.strip_prefix("JobQueue.") {
            Some(method) => of_book(method, args),
            None => Err(NotAsked(format!("unknown call: job_queue.{name}"))),
        },
    }
}

/// What the client holds, as a case says it: its outbox, what he has taken back, what is not yet written, the jobs it shows and
/// how long ago the queue was heard.
#[derive(Deserialize)]
struct State {
    data: Value,
    back: Vec<String>,
    unwritten: Vec<String>,
    seen: Vec<Seen>,
    age: Option<f64>,
}

#[derive(Deserialize)]
struct Seen {
    id: String,
    title: String,
    device: String,
    state: String,
    strict: bool,
    s: String,
    kind: String,
}

fn of_book(method: &str, args: &Args) -> Asked {
    const NOW: f64 = 1000.0;
    let state: State = args.read(0, "state", None)?;
    let data = Document::read(state.data.to_string().as_bytes()).ok_or_else(|| NotAsked("no outbox".to_owned()))?;
    let seen = state.seen.into_iter().map(|Seen { id, title, device, state, strict, s, kind }| Summary {
        id,
        title,
        device,
        state,
        strict,
        s,
        kind,
    });
    let book = Book {
        data: Some(data),
        back: state.back.into_iter().collect(),
        unwritten: state.unwritten.into_iter().collect(),
        seen: seen.collect(),
        heard: state.age.map(|age| NOW - age),
    };
    let text = || args.text(1, "name");
    match method {
        "jobs" => got(book.jobs(NOW).collect::<Vec<_>>()),
        "taken_back" => got(book.taken_back(&text()?)),
        "waits" => got(book.waits(&text()?)),
        "pills" => got(book.pills(&text()?, NOW)),
        "pending" => got(book.pending(&text()?)),
        "unseen" => got(book.unseen(&text()?, NOW)),
        "making" => got(book.making(&text()?, &args.text(2, "kind")?)),
        _ => Err(NotAsked(format!("unknown call: job_queue.JobQueue.{method}"))),
    }
}
