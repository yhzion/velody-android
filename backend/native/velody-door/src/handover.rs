use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;
use velody_logic::handover::{self, Handed, Patterns, Said, Sentence, Settling, Stretch, Whole};
use velody_logic::phrases;

static PATTERNS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);
static WORDS: LazyLock<Result<phrases::Patterns, String>> = LazyLock::new(phrases::Patterns::load);

fn words() -> Result<&'static phrases::Patterns, NotAsked> {
    WORDS.as_ref().map_err(|wrong| NotAsked(wrong.clone()))
}

/// Something said, as a case writes it: only its words where nothing else is known of it.
fn said_of(written: &Value) -> Result<Said, NotAsked> {
    match written {
        Value::String(text) => Ok(Said { text: text.clone(), ..Said::default() }),
        other => Said::deserialize(other).map_err(|wrong| NotAsked(wrong.to_string())),
    }
}

/// ... and as Python writes it back.
fn written_said(said: &Value) -> Value {
    match said.as_object() {
        Some(fields) if fields.len() == 1 => said["text"].clone(),
        _ => said.clone(),
    }
}

/// Every thing said of a request and of those it follows, as an object the rules can read.
fn spelled_out(request: &mut Value) {
    if let Some(said) = request.get_mut("said").and_then(Value::as_array_mut) {
        for one in said {
            if one.is_string() {
                *one = json!({ "text": one.take() });
            }
        }
    }
    if let Some(older) = request.get_mut("follows").filter(|older| older.is_object()) {
        spelled_out(older);
    }
}

/// Whether every request that one follows is a request: a list would be read as an empty one.
fn follows_requests(request: &Value) -> bool {
    match &request["follows"] {
        Value::Null => true,
        older @ Value::Object(_) => follows_requests(older),
        _ => false,
    }
}

/// Python's `Sentence` as a case writes it. Its stretches are copies there, so none of them is another.
#[derive(Deserialize)]
struct Written {
    heard_at: f64,
    quick: bool,
    began: f64,
    over_sound: bool,
    stretches: Vec<Stretch<Value>>,
    current: Option<Stretch<Value>>,
    waited: i64,
    fresh: bool,
    stopped: bool,
    reply: String,
    stop_word: Option<Stretch<Value>>,
    farewell: Option<Stretch<Value>>,
    handed: Option<Value>,
    settled: bool,
}

fn sentence(written: Written) -> Sentence<Value, Value> {
    let mut out = Sentence {
        heard_at: written.heard_at,
        quick: written.quick,
        began: written.began,
        over_sound: written.over_sound,
        waited: written.waited,
        fresh: written.fresh,
        stopped: written.stopped,
        reply: written.reply,
        handed: written.handed,
        settled: written.settled,
        ..Sentence::default()
    };
    for one in written.stretches {
        let at = out.keep(one);
        out.stretches.push(at);
    }
    out.current = written.current.map(|one| out.keep(one));
    out.stop_word = written.stop_word.map(|one| out.keep(one));
    out.farewell = written.farewell.map(|one| out.keep(one));
    out
}

/// The object of the case with what the rules may have changed in it.
fn rewritten(raw: &Value, after: &Sentence<Value, Value>) -> Result<Value, NotAsked> {
    let one = |at: Option<usize>| value(at.and_then(|at| after.kept.get(at)));
    let mut out = raw.clone();
    out["stretches"] = value(after.stretches.iter().filter_map(|&at| after.kept.get(at)).collect::<Vec<_>>())?;
    out["current"] = one(after.current)?;
    out["stop_word"] = one(after.stop_word)?;
    out["farewell"] = one(after.farewell)?;
    out["stopped"] = json!(after.stopped);
    out["reply"] = json!(after.reply);
    Ok(out)
}

fn after(answer: Value, object: Value) -> Answer {
    Answer::After(answer, Map::from_iter([("0".to_owned(), object)]))
}

/// The future of a request as a case writes it: a finished or unfinished one, or something that only answers.
fn whole(written: &Value) -> Whole {
    let told = |name: &str, stub: &str| {
        written.pointer(&format!("/$task/{name}")).or_else(|| written.pointer(&format!("/$stub/{stub}"))) == Some(&Value::Bool(true))
    };
    if told("cancelled", "cancelled()") {
        Whole::TakenBack
    } else if told("done", "done()") {
        Whole::Over
    } else {
        Whole::Waiting
    }
}

/// As `Task.cancel` of the stand-ins of the cases: what is not done is told to stop.
fn stop(task: &mut Value) {
    if task.pointer("/$task/done") == Some(&Value::Bool(false)) {
        task["$task"]["cancelling"] = json!(true);
    }
}

fn withdrawn_in(object: &mut Value) -> Result<(), NotAsked> {
    stop(&mut object["whole"]);
    let tasks = object["_tasks"].as_array_mut().into_iter().flatten();
    for task in tasks {
        if task.get("$task").is_none() && task.get("$stub").is_none() {
            return Err(NotAsked("what cannot be stopped is no task".to_owned()));
        }
        stop(task);
    }
    Ok(())
}

fn request(raw: &Value) -> Result<Handed, NotAsked> {
    if !follows_requests(raw) {
        return Err(NotAsked("what it follows is no request".to_owned()));
    }
    let mut read = raw.clone();
    spelled_out(&mut read);
    let mut handed = Handed::deserialize(&read).map_err(|wrong| NotAsked(wrong.to_string()))?;
    handed.whole = whole(&raw["whole"]);
    Ok(handed)
}

/// The requests of a case, the last first, and with each thing said what the case wrote for it.
fn written_answers<'a>(mut raw: &'a Value, mut handed: &'a Handed) -> Vec<(&'a Said, &'a Value)> {
    let mut out = Vec::new();
    loop {
        out.extend(handed.said.iter().zip(raw["said"].as_array().into_iter().flatten()));
        match handed.follows.as_deref() {
            Some(older) => (raw, handed) = (&raw["follows"], older),
            None => return out,
        }
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let text = |place, name| args.read::<String>(place, name, None);
    let myself = || args.arg(0, "self", None).ok_or_else(|| NotAsked("missing self".to_owned()));
    let (class, method) = name.split_once('.').unwrap_or(("", name));
    match class {
        "Said" => {
            let raw = myself()?;
            if !raw.is_object() {
                return Err(NotAsked("plain words have no method of a thing said".to_owned()));
            }
            let mut said = said_of(raw)?;
            match method {
                "heard" if said.share.is_finite() => got(said.heard(words()?)),
                "given" => got(said.given()),
                "give" => {
                    let mut out = raw.clone();
                    said.give();
                    out["before"] = json!(said.before);
                    out["piece"] = json!(said.piece);
                    Ok(after(out.clone(), out))
                }
                _ => Err(NotAsked(format!("not ported: {name}"))),
            }
        }
        "Sentence" => {
            let raw = myself()?;
            let mut heard = sentence(args.read(0, "self", None)?);
            match method {
                "text" => got(heard.text()),
                "open" => got(heard.open()),
                "answered" => {
                    heard.answered();
                    Ok(after(Value::Null, rewritten(raw, &heard)?))
                }
                "_cut" | "stop" | "closes" => {
                    let at = heard.keep(args.read(1, "stretch", None)?);
                    let size = args.read(2, "size", None)?;
                    let done = match method {
                        "_cut" => {
                            let said = args.positional.iter().skip(3).map(Stretch::deserialize);
                            let said: Result<Vec<Stretch<Value>>, _> = said.collect();
                            let said = said.map_err(|wrong| NotAsked(wrong.to_string()))?;
                            let said: Vec<usize> = said.into_iter().map(|one| heard.keep(one)).collect();
                            heard.cut(at, size, said)
                        }
                        "stop" => heard.stop(at, size, &text(3, "words")?, &text(4, "reply")?),
                        _ => heard.closes(at, size, &text(3, "before")?, &text(4, "words")?),
                    };
                    if done { Ok(after(Value::Null, rewritten(raw, &heard)?)) } else { Ok(Answer::Raises("ValueError")) }
                }
                _ => Err(NotAsked(format!("not ported: {name}"))),
            }
        }
        "Handed" => {
            let raw = myself()?;
            let mut handed = request(raw)?;
            let mut out = raw.clone();
            match method {
                "enter" => match handed.may_work() {
                    Err(_) => Ok(Answer::Says("CancelledError", String::new())),
                    Ok(()) => Err(NotAsked("needs the running task".to_owned())),
                },
                "all_words" => got(handed.all_words()),
                "answers" => {
                    let written = written_answers(raw, &handed);
                    let said: Vec<Value> = handed
                        .answers()
                        .filter_map(|one| written.iter().find(|(said, _)| std::ptr::eq(*said, one)).map(|(_, raw)| written_said(raw)))
                        .collect();
                    got(said)
                }
                "speaks" => match handed.speaks(said_of(args.arg(1, "text", None).ok_or_else(|| NotAsked("missing text".to_owned()))?)?) {
                    Err(_) => Ok(Answer::Says("CancelledError", String::new())),
                    Ok(()) => {
                        // a list that has grown is written anew, one that has not stands as it was
                        if let (Some(said), Some(new)) = (out["said"].as_array_mut(), args.arg(1, "text", None))
                            && said.len() < handed.said.len()
                        {
                            said.push(new.clone());
                            said.iter_mut().for_each(|one| *one = written_said(one));
                        }
                        Ok(after(Value::Null, out))
                    }
                },
                "settle" => {
                    let mut settled = raw.pointer("/sentence/settled").and_then(Value::as_bool).unwrap_or_default();
                    match handed.settle(&mut settled) {
                        Settling::Nothing => Ok(after(Value::Null, out)),
                        // the stand-in future of a recorded case takes no result, so Python only falls over there
                        Settling::Now if raw["whole"].get("$stub").is_none() => {
                            Err(NotAsked("the future of the case takes no result".to_owned()))
                        }
                        Settling::Now => {
                            out["sentence"]["settled"] = json!(settled);
                            Ok(after(Value::Null, out))
                        }
                        Settling::Twice => {
                            withdrawn_in(&mut out)?;
                            Ok(after(Value::Null, out))
                        }
                    }
                }
                "withdraw" => {
                    if handed.withdraw() {
                        withdrawn_in(&mut out)?;
                    }
                    Ok(after(Value::Null, out))
                }
                _ => Err(NotAsked(format!("not ported: {name}"))),
            }
        }
        _ => match name {
            "is_over" | "withdrawn" => Err(NotAsked("reads the request of the running task, which no case writes".to_owned())),
            "alike" => got(handover::alike(&text(0, "one")?, &text(1, "other")?)),
            "_heard_as" => got(handover::heard_as(&text(0, "word")?, &text(1, "request")?)),
            "amended" => {
                let pair: Option<(String, String)> = args.read(2, "pair", None)?;
                let pair = pair.as_ref().map(|(wrong, right)| (wrong.as_str(), right.as_str()));
                let patterns = PATTERNS.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?;
                got(patterns.amended(words()?, &text(0, "said")?, &text(1, "request")?, pair)?)
            }
            _ => Err(NotAsked(format!("not ported: {name}"))),
        },
    }
}
