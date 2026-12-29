//! The cases of the relay are read as they are written, tagged: a binary message and a text may not look alike.

use crate::args::{Answer, Asked, NotAsked, base64, plain, unbase64};
use serde_json::{Map, Value, json};
use velody_logic::cast::{Cast, Empty, Frame, Receiver, Said};

fn not(what: &str) -> NotAsked {
    NotAsked(format!("not {what}"))
}

/// The fields of an object of a class.
fn fields(of: &Value) -> Result<&Map<String, Value>, NotAsked> {
    of.get("fields").and_then(Value::as_object).ok_or_else(|| not("an object"))
}

fn frame(of: &Value) -> Result<Frame, NotAsked> {
    let bytes = of.get("$bytes").and_then(Value::as_str).and_then(unbase64);
    bytes.map(Frame::from).ok_or_else(|| not("bytes"))
}

fn text(of: &Value) -> Result<&str, NotAsked> {
    of.get("$str").and_then(Value::as_str).ok_or_else(|| not("a text"))
}

fn optional<T>(of: Option<&Value>, read: impl FnOnce(&Value) -> Result<T, NotAsked>) -> Result<Option<T>, NotAsked> {
    of.filter(|v| v.get("$none").is_none()).map(read).transpose()
}

fn list(of: &Value) -> Result<&Vec<Value>, NotAsked> {
    of.get("$list").and_then(Value::as_array).ok_or_else(|| not("a list"))
}

fn said(of: &Value) -> Result<Said, NotAsked> {
    match of.get("$tuple").and_then(Value::as_array).map(Vec::as_slice) {
        Some([kind, m]) => Ok(Said::Text(text(kind)?.to_owned(), text(m)?.into())),
        _ => frame(of).map(Said::Frame),
    }
}

fn number(of: &Map<String, Value>, name: &str) -> Result<usize, NotAsked> {
    of.get(name).map_or(Ok(0), |v| plain(v).as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| not("a count")))
}

fn flag(of: &Map<String, Value>, name: &str) -> Result<bool, NotAsked> {
    of.get(name).map_or(Ok(false), |v| plain(v).as_bool().ok_or_else(|| not("a flag")))
}

fn receiver(of: &Value) -> Result<Receiver, NotAsked> {
    let of = fields(of)?;
    Ok(Receiver {
        line: of.get("line").map(list).transpose()?.into_iter().flatten().map(said).collect::<Result<_, _>>()?,
        weight: number(of, "weight")?,
        lost: flag(of, "lost")?,
        more: of.get("more").and_then(|v| v.get("$event")?.as_bool()).unwrap_or_default(),
        bare: flag(of, "bare")?,
    })
}

fn cast(of: &Map<String, Value>) -> Result<Cast, NotAsked> {
    let text_of = |name| optional(of.get(name), |v| text(v).map(Into::into));
    let frame_of = |name| optional(of.get(name), frame);
    Ok(Cast {
        receivers: of.get("receivers").map(list).transpose()?.into_iter().flatten().map(receiver).collect::<Result<_, _>>()?,
        sending: text_of("sending")?,
        quiet: text_of("quiet")?,
        video: frame_of("video")?,
        tune: frame_of("tune")?,
        tail: of.get("tail").map(list).transpose()?.into_iter().flatten().map(frame).collect::<Result<_, _>>()?,
        weight: number(of, "weight")?,
        idle: flag(of, "idle")?,
    })
}

fn line(r: &Receiver) -> Value {
    r.line
        .iter()
        .map(|m| match m {
            Said::Frame(m) => Value::String(base64(m)),
            Said::Text(kind, m) => json!([kind, &**m]),
        })
        .collect()
}

/// All of a receiver: the judge wants every field of an object, also the socket it does not read.
fn receiver_after(r: &Receiver, given: Option<&Value>) -> Value {
    let ws = given.and_then(|g| g.get("fields")?.get("ws")).map_or(Value::Null, plain);
    json!({"ws": ws, "line": line(r), "weight": r.weight, "lost": r.lost, "more": {"$event": r.more}, "bare": r.bare})
}

fn after(of: Map<String, Value>) -> Asked {
    Ok(Answer::After(Value::Null, Map::from_iter([("0".to_owned(), Value::Object(of))])))
}

fn cast_after(c: &Cast, given: &Map<String, Value>) -> Asked {
    let bytes = |m: &Option<Frame>| m.as_ref().map_or(Value::Null, |m| Value::String(base64(m)));
    let receivers = given.get("receivers").map(list).transpose()?;
    let receivers: Vec<Value> =
        c.receivers.iter().enumerate().map(|(k, r)| receiver_after(r, receivers.and_then(|all| all.get(k)))).collect();
    let fields = [
        ("sending", json!(c.sending.as_deref())),
        ("quiet", json!(c.quiet.as_deref())),
        ("video", bytes(&c.video)),
        ("tune", bytes(&c.tune)),
        ("tail", c.tail.iter().map(|m| Value::String(base64(m))).collect()),
        ("weight", json!(c.weight)),
        ("idle", json!(c.idle)),
        ("receivers", Value::Array(receivers)),
    ];
    after(fields.into_iter().map(|(name, v)| (name.to_owned(), v)).collect())
}

fn done(c: &Cast, given: &Map<String, Value>, result: Result<(), Empty>) -> Asked {
    match result {
        Ok(()) => cast_after(c, given),
        Err(Empty) => Ok(Answer::Raises("IndexError")),
    }
}

pub(crate) fn call(name: &str, case: &Value) -> Asked {
    let args = case.get("args").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let of = args.first().ok_or_else(|| not("asked without an object"))?;
    let argument = |place: usize, name: &str| {
        args.get(place).or_else(|| case.get("kwargs")?.get(name)).ok_or_else(|| NotAsked(format!("missing argument {name}")))
    };
    if name == "Receiver.put" {
        let mut r = receiver(of)?;
        let m = argument(1, "m")?;
        let kind = argument(2, "key").map_or(Ok(""), text)?;
        r.put(match m.get("$str").and_then(Value::as_str) {
            Some(m) => Said::Text(kind.to_owned(), m.into()),
            None => Said::Frame(frame(m)?),
        });
        let Value::Object(fields) = receiver_after(&r, Some(of)) else { return Err(not("a receiver")) };
        return after(fields);
    }
    let given = fields(of)?;
    let mut c = cast(given)?;
    match name {
        "Cast._forget" => {
            c.forget();
            cast_after(&c, given)
        }
        "Cast._keep" => {
            let result = c.keep(&frame(argument(1, "m")?)?);
            done(&c, given, result)
        }
        "Cast._take" => {
            let raw = argument(1, "raw")?;
            let result = match raw.get("$str").and_then(Value::as_str) {
                Some(raw) => c.take_text(raw),
                None => c.take_frame(&frame(raw)?),
            };
            done(&c, given, result)
        }
        "Cast._tell_receivers" => {
            let (m, kind) = (argument(1, "m")?, argument(2, "key").map_or(Ok(""), text)?);
            let said = match m.get("$str").and_then(Value::as_str) {
                Some(m) => Said::Text(kind.to_owned(), m.into()),
                None => Said::Frame(frame(m)?),
            };
            let result = c.tell_receivers(&said);
            done(&c, given, result)
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
