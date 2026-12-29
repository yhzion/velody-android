//! O7: `velody_out::mail`, asked as `slices/mail.py` asks the Python. The connectors of his Claude account are scripted.

use crate::calendar::Script;
use crate::microsoft::got;
use serde_json::{Map, Value, json};
use velody_logic::mails::{Account, Folder, movable};
use velody_logic::py::raised::Raised;
use velody_out::calendar::Error;
use velody_out::mail::{Letter, Mails};

pub(crate) struct Case {
    mails: Mails<Script>,
    script: Script,
}

impl Case {
    pub(crate) fn new() -> Self {
        let script = Script::default();
        Self { mails: Mails::new(script.clone()), script }
    }
}

fn raised(why: &Raised) -> Value {
    match why {
        Raised::Ours(name, words) => json!({"raises": name, "text": words}),
        Raised::Python(name) => json!({"raises": name}),
        Raised::Pattern(_) => json!({"raises": "error"}),
    }
}

fn said(why: &Error) -> Value {
    match why {
        Error::Unread(words) | Error::Undone(words) => json!({"raises": "Unread", "text": words}),
        Error::Refused(words) => json!({"raises": "Refused", "text": words}),
        Error::Failed(name) => json!({"raises": name}),
        Error::Microsoft(why) => crate::microsoft::said(why),
    }
}

fn folder(word: &str) -> Option<Folder> {
    serde_json::from_value(word.into()).ok()
}

pub(crate) async fn call(case: &Case, name: &str, args: &[Value]) -> Value {
    let text = |at: usize| args.get(at).and_then(Value::as_str);
    let texts = |at: usize| args.get(at).and_then(Value::as_array).map(|all| all.iter().filter_map(Value::as_str).collect::<Vec<_>>());
    let answer = async {
        Some(match name {
            "connector" => {
                case.script.set(args.first()?.as_object()?.clone());
                got(Value::Null)
            }
            "calls" => got(case.script.taken()),
            "mails.note" => {
                let found: Vec<Map<String, Value>> = args.first()?.as_array()?.iter().filter_map(Value::as_object).cloned().collect();
                case.mails.note(&found);
                got(Value::Null)
            }
            "mails.seen" => match case.mails.seen(args.first()?) {
                Ok(found) => got(found),
                Err(why) => raised(&why),
            },
            "mails.movable" => match movable(texts(0)?, folder(text(1)?)?) {
                Ok(()) => got(Value::Null),
                Err(why) => raised(&why),
            },
            "mails.move" => match case.mails.move_to(&texts(0)?, folder(text(1)?)?).await {
                Ok(missed) => got(missed),
                Err(why) => said(&why),
            },
            "mails.send" => {
                let account = if text(0)? == "company" { Account::Company } else { Account::Google };
                let letter = Letter { to: args.get(1)?, cc: args.get(2)?, bcc: args.get(3)?, subject: args.get(4)?, body: args.get(5)? };
                match case.mails.send(account, letter).await {
                    Ok(()) => got(Value::Null),
                    Err(why) => said(&why),
                }
            }
            _ => return None,
        })
    };
    answer.await.unwrap_or_else(|| json!({"not_asked": format!("mail has no call {name} with these")}))
}
