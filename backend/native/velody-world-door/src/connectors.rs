//! O7: `velody_out::connectors`, `velody_store::{secrets, scripture}`, asked as `slices/connectors.py` asks the Python. The
//! connector of his Claude account and what he lets be read are scripted; Microsoft is the made-up one.

use crate::made_up::{self, Heard};
use crate::microsoft::{self, got};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use std::fs;
use std::io::Write;
use std::sync::{Arc, Mutex, PoisonError};
use velody_logic::company_read::{Of, State};
use velody_logic::connectors::{Kept, KeptState};
use velody_logic::private_read::Search;
use velody_logic::py::date::DateTime;
use velody_logic::scripture::{passages, verses};
use velody_logic::sys;
use velody_out::calendar::{Company, Connector, Error};
use velody_out::connectors::{Claude, Connectors, Consents};
use velody_out::microsoft::{Mail, Mails, Microsoft, Scope};
use velody_store::scripture::Scripture;
use velody_store::secrets::has_secret;

/// What a case says of the connector and of what he lets be read, and what was asked.
#[derive(Default)]
struct Scripted {
    claude: Map<String, Value>,
    reads: Map<String, Value>,
    decided: Map<String, Value>,
    calls: Vec<Value>,
}

#[derive(Clone, Default)]
struct Script(Arc<Mutex<Scripted>>);

impl Script {
    fn with<T>(&self, look: impl FnOnce(&mut Scripted) -> T) -> T {
        look(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn unscripted() -> Error {
    Error::Unread("nothing is scripted".into())
}

impl Connector for Script {
    fn there(&self, _of: Of) -> bool {
        self.with(|script| script.claude.get("there").and_then(Value::as_bool).unwrap_or(false))
    }

    async fn look(&self, _of: Of) {
        self.with(|script| script.calls.push(json!(["look", false])));
    }

    async fn events(&self, _first: DateTime, _last: DateTime) -> Result<Vec<Map<String, Value>>, Error> {
        Err(unscripted())
    }

    async fn mails(&self, _asked: &Search) -> Result<Mails, Error> {
        Err(unscripted())
    }

    async fn mail(&self, _id: &str) -> Result<Mail, Error> {
        Err(unscripted())
    }

    async fn ask(&self, _tool: &str, _inputs: Vec<Value>) -> Result<Vec<Vec<Map<String, Value>>>, Error> {
        Err(unscripted())
    }
}

impl Claude for Script {
    fn state(&self) -> Kept {
        self.with(|script| {
            let number = |key| script.claude.get(key).and_then(Value::as_f64).unwrap_or(0.0);
            let state = match script.claude.get("state").and_then(Value::as_str) {
                Some("on") => Some(KeptState::On),
                word => word.and_then(State::read).map(KeptState::Failed),
            };
            Kept { state, at: number("at"), until: number("until"), read: number("read") }
        })
    }

    async fn look_again(&self, again: bool) -> Result<(), Error> {
        self.with(|script| script.calls.push(json!(["look", again])));
        Ok(())
    }
}

impl Consents for Script {
    fn reads(&self, scope: Scope) -> bool {
        self.with(|script| script.reads.get(scope.name()).and_then(Value::as_bool).unwrap_or(false))
    }

    fn allow(&self, consent: &str, on: bool) -> Result<(), Error> {
        self.with(|script| {
            script.calls.push(json!(["allow", consent, on]));
            script.decided.insert(consent.to_owned(), on.into());
        });
        Ok(())
    }

    fn asked_before(&self, consent: &str) -> bool {
        self.with(|script| script.decided.contains_key(consent))
    }
}

pub(crate) struct Case {
    connectors: Connectors<Script, Script>,
    script: Script,
    scripture: Scripture,
}

impl Case {
    pub(crate) fn new(account: Microsoft) -> Self {
        let script = Script::default();
        let company = Arc::new(Company::new(account, script.clone()));
        Self { connectors: Connectors::new(company, script.clone(), script.clone()), script, scripture: Scripture::from_env() }
    }
}

fn said(error: &Error) -> Value {
    let name = match error {
        Error::Microsoft(why) => return json!({"raises": microsoft::said(why).get("raises")}),
        Error::Unread(_) | Error::Undone(_) => "Unread",
        Error::Refused(_) => "Refused",
        Error::Failed(name) => name,
    };
    json!({"raises": name})
}

fn done(result: std::io::Result<()>) -> Value {
    match result {
        Ok(()) => got(Value::Null),
        Err(why) => json!({"not_done": why.to_string()}),
    }
}

pub(crate) async fn call(case: &Case, heard: &Heard, name: &str, args: &[Value]) -> Value {
    let text = |at: usize| args.get(at).and_then(Value::as_str);
    let object = |at: usize| args.get(at).and_then(Value::as_object).cloned();
    let fixture = || {
        let path = std::path::Path::new(text(0)?);
        path.components().all(|part| matches!(part, std::path::Component::Normal(_))).then(|| sys::home_dir().join(path))
    };
    let put = |bytes: &[u8]| {
        let path = fixture()?;
        Some(done(fs::create_dir_all(path.parent()?).and_then(|()| fs::File::create(path)?.write_all(bytes))))
    };
    let script = &case.script;
    let answer = async {
        Some(match name {
            "put" => put(&STANDARD.decode(text(1)?).ok()?)?,
            "fill" => {
                let length = usize::try_from(args.get(1)?.as_u64()?).ok().filter(|n| *n <= 4 << 20)?;
                let mut contents = vec![b'x'; length];
                STANDARD.decode_vec(text(2)?, &mut contents).ok()?;
                put(&contents)?
            }
            "claude" => {
                let claude = object(0)?;
                script.with(|script| script.claude = claude);
                got(Value::Null)
            }
            "decided" => {
                let decided = object(0)?;
                script.with(|script| script.decided.extend(decided));
                got(Value::Null)
            }
            "reads" => {
                let reads = object(0)?;
                script.with(|script| script.reads.extend(reads));
                got(Value::Null)
            }
            "calls" => got(script.with(|script| std::mem::take(&mut script.calls))),
            "connectors.cards" => match case.connectors.cards(text(0)?, None, "") {
                Ok(cards) => got(cards),
                Err(why) => said(&why),
            },
            "connectors.answer" => match case.connectors.answer(text(0)?, &object(1)?).await {
                Ok((kind, what)) => got(json!([kind, what])),
                Err(why) => said(&why),
            },
            "secrets.has" => {
                let (path, name) = (fixture()?, text(1)?.to_owned());
                let runtime = tokio::runtime::Handle::current();
                let found = sys::blocking(move || fs::File::open(path).map(|mut file| has_secret(&mut file, name, &runtime)));
                match found.await {
                    Ok(Ok(found)) => got(found),
                    Ok(Err(why)) => json!({"raises": "FileNotFoundError", "why": why.to_string()}),
                    Err(why) => json!({"not_done": why.to_string()}),
                }
            }
            "scripture.passages" => {
                let found = passages(text(0)?, || case.scripture.bible()).and_then(|found| {
                    found
                        .iter()
                        .map(|one| {
                            Ok(json!([one.book, one.chapter, one.first, one.last, one.name()?, verses(one, case.scripture.bible())]))
                        })
                        .collect::<Result<Vec<_>, _>>()
                });
                match found {
                    Ok(found) => got(found),
                    Err(_) => json!({"raises": "failed"}),
                }
            }
            _ => return made_up::call(heard, name, args),
        })
    };
    answer.await.unwrap_or_else(|| json!({"not_asked": format!("connectors has no call {name} with these")}))
}
