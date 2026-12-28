use crate::args::{Answer, Args, Asked, NotAsked, got};
use crate::helpers::{answer, map, plain, raw, stubbed};
use serde_json::{Map, Value};
use velody_logic::dev_delivery::{self as delivery, Records, Rolled, held};
use velody_logic::py::{raised::Raised, text, value};

/// The record behind the path of a `Publications`, which a stub holds.
fn records(args: &Args) -> Result<Result<Records, Raised>, NotAsked> {
    let path = raw(args, 0, "self")?.pointer("/path").ok_or_else(|| NotAsked("a record lies at a path".to_owned()))?;
    let saved = stubbed(path, "read_text()")?;
    let saved = saved.as_str().ok_or_else(|| NotAsked("a file holds a text".to_owned()))?;
    match Records::read(saved) {
        Err(Raised::Python("JSONDecodeError")) => Err(NotAsked("no JSON: its words are those of Python's reader".to_owned())),
        read => Ok(read),
    }
}

/// What a case's `runner` says of every command: its code and its two streams.
fn ran(args: &Args) -> Result<(i64, String, String), NotAsked> {
    let runner = raw(args, 0, "self")?.pointer("/loop").ok_or_else(|| NotAsked("a delivery has a loop".to_owned()))?;
    serde_json::from_value(stubbed(runner, "runner()")?).map_err(|wrong| NotAsked(wrong.to_string()))
}

fn word(args: &Args, place: usize, name: &str) -> Result<String, NotAsked> {
    if args.arg(place, name, None).is_some() { args.text(place, name) } else { Ok(String::new()) }
}

/// The clock of a record in a case answers nothing.
fn item(result: Result<Map<String, Value>, Raised>) -> Asked {
    answer(result.map(Value::Object))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "Publications.records" => match records(args)? {
            Ok(records) => got(records.0.into_iter().map(|(tag, item)| (tag, Value::Object(item))).collect::<Map<_, _>>()),
            Err(wrong) => answer::<()>(Err(wrong)),
        },
        "Publications.blocked" => {
            let task = word(args, 1, "task_id")?;
            answer(records(args)?.map(|records| records.blocked(&task).to_owned()))
        }
        "Publications.reserve" => {
            let (tag, sha, task) = (args.text(1, "tag")?, args.text(2, "sha")?, word(args, 3, "task_id")?);
            let (pin, trial) = (args.flag(4, "pin", false)?, args.flag(5, "trial", false)?);
            item(records(args)?.and_then(|mut records| records.reserve(&tag, &sha, &task, pin, trial, Value::Null).map(|(item, _)| item)))
        }
        "Publications.mark" => {
            let (tag, sha, stage) = (args.text(1, "tag")?, args.text(2, "sha")?, args.text(3, "stage")?);
            let evidence = word(args, 4, "evidence")?;
            item(records(args)?.and_then(|mut records| records.mark(&tag, &sha, &stage, &evidence, Value::Null)))
        }
        "Delivery._remote" => {
            let (code, out, err) = ran(args)?;
            answer(delivery::remote(&args.text(1, "tag")?, &word(args, 2, "expected")?, code, &out, &err))
        }
        "Delivery._public" => {
            let (code, out, _) = ran(args)?;
            if code != 0 {
                return got(false);
            }
            let release: Value = serde_json::from_str(&out).map_err(|_unreadable| NotAsked("no JSON".to_owned()))?;
            answer(delivery::public(&args.text(1, "tag")?, &release))
        }
        "Delivery._finished" => {
            let task = raw(args, 1, "task")?;
            let approved = value::number(&stubbed(task, "approved_at")?).ok_or_else(|| NotAsked("a time".to_owned()))?;
            let merged = stubbed(task, "merged_sha")?;
            let merged = merged.as_str().ok_or_else(|| NotAsked("a commit".to_owned()))?;
            let looped = raw(args, 0, "self")?.pointer("/loop").ok_or_else(|| NotAsked("no loop".to_owned()))?;
            let now = value::number(&plain(&stubbed(looped, "now()")?)).ok_or_else(|| NotAsked("a time".to_owned()))?;
            match delivery::rolled(&map(args, 2, "result")?, approved, now, merged) {
                Ok(Rolled::No) => got(false),
                Ok(Rolled::Yes) => got(true),
                Ok(Rolled::Holding(_)) => match ran(args)? {
                    (0, _, _) => got(true),
                    (code, out, err) => {
                        let why = [err, out].into_iter().find(|said| !said.is_empty()).unwrap_or(format!("git merge-base: exit {code}"));
                        let Raised::Ours(name, words) = held(text::slice_chars(text::strip(&why), None, Some(240))) else {
                            return Err(NotAsked("held".to_owned()));
                        };
                        Ok(Answer::Says(name, words))
                    }
                },
                Err(wrong) => answer::<()>(Err(wrong)),
            }
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
