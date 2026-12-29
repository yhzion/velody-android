//! O5: `velody_out::calendar`, asked as `slices/calendar.py` asks the Python. The connectors of his Claude account are not of
//! this slice: a case says what they answer, on both sides.

use crate::made_up::{self, Heard};
use crate::microsoft::{self, got, search, time};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex, PoisonError};
use velody_logic::calendars::Calendar;
use velody_logic::company_read::Of;
use velody_logic::private_read::Search;
use velody_logic::py::date::{Date, DateTime};
use velody_out::calendar::{Calendars, Company, Connector, Diary, Error, Way, address_at_home};
use velody_out::microsoft::{Mail, Mails, Microsoft, Scope};

/// What the case says the connectors answer, and what they were asked.
type Scripted = (Map<String, Value>, Vec<Value>);

#[derive(Clone, Default)]
pub(crate) struct Script(Arc<Mutex<Scripted>>);

impl Script {
    pub(crate) fn set(&self, script: Map<String, Value>) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).0 = script;
    }

    pub(crate) fn taken(&self) -> Vec<Value> {
        std::mem::take(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner).1)
    }

    fn asked(&self, call: Value) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).1.push(call);
    }

    /// The next answer the case has for `key`; `{"unread": words}` raises.
    fn next(&self, key: &str) -> Result<Value, Error> {
        let take = |answers: &mut Vec<Value>| if answers.len() > 1 { Some(answers.remove(0)) } else { answers.first().cloned() };
        let answer = self.0.lock().unwrap_or_else(PoisonError::into_inner).0.get_mut(key).and_then(Value::as_array_mut).and_then(take);
        let Some(answer) = answer else {
            return Err(Error::Unread("nothing is scripted".into()));
        };
        match answer.get("unread").and_then(Value::as_str) {
            Some(words) if answer.get("undone").and_then(Value::as_bool) == Some(true) => Err(Error::Undone(words.into())),
            Some(words) => Err(Error::Unread(words.into())),
            None => Ok(answer),
        }
    }

    fn read<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<T, Error> {
        serde_json::from_value(self.next(key)?).map_err(|_why| Error::Failed("the script has another shape"))
    }
}

fn of_name(of: Of) -> &'static str {
    match of {
        Of::Microsoft => "claude.ai Microsoft 365",
        Of::Calendar => "claude.ai Google Calendar",
        Of::Gmail => "claude.ai Gmail",
    }
}

impl Connector for Script {
    fn there(&self, of: Of) -> bool {
        let script = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        script.0.get("there").and_then(Value::as_array).is_some_and(|there| there.iter().any(|one| one == of_name(of)))
    }

    async fn look(&self, of: Of) {
        self.asked(json!(["look", of_name(of)]));
    }

    async fn events(&self, first: DateTime, last: DateTime) -> Result<Vec<Map<String, Value>>, Error> {
        self.asked(json!(["events", first.isoformat(), last.isoformat()]));
        self.read("events")
    }

    async fn mails(&self, asked: &Search) -> Result<Mails, Error> {
        self.asked(json!(["mails", asked.words]));
        self.read("mails")
    }

    async fn mail(&self, id: &str) -> Result<Mail, Error> {
        self.asked(json!(["mail", id]));
        self.read("mail")
    }

    async fn ask(&self, tool: &str, inputs: Vec<Value>) -> Result<Vec<Vec<Map<String, Value>>>, Error> {
        self.asked(json!(["ask", tool, inputs]));
        self.read("ask")
    }
}

pub(crate) struct Case {
    company: Arc<Company<Script>>,
    diary: Diary<Script>,
    calendars: Calendars<Script>,
    script: Script,
}

impl Case {
    pub(crate) fn new(account: Microsoft) -> Self {
        let script = Script::default();
        let company = Arc::new(Company::new(account, script.clone()));
        Self {
            diary: Diary::new(Arc::clone(&company), address_at_home()),
            calendars: Calendars::new(Arc::clone(&company)),
            company,
            script,
        }
    }

    pub(crate) async fn settle(&self) {
        self.diary.settle().await;
    }
}

fn said(error: &Error) -> Value {
    match error {
        Error::Microsoft(why) => microsoft::said(why),
        Error::Unread(words) | Error::Undone(words) => json!({"raises": "Unread", "text": words}),
        Error::Refused(words) => json!({"raises": "Refused", "text": words}),
        Error::Failed(_) => json!({"raises": "failed"}),
    }
}

fn told(result: Result<impl Serialize, Error>) -> Value {
    match result {
        Ok(value) => got(value),
        Err(error) => said(&error),
    }
}

fn way(way: Option<Way>) -> Option<&'static str> {
    way.map(|way| match way {
        Way::Microsoft => "microsoft",
        Way::Claude => "claude",
    })
}

fn scope(word: &str) -> Option<Scope> {
    Scope::ALL.into_iter().find(|scope| scope.name() == word)
}

fn account_of(word: &str) -> Option<Calendar> {
    match word {
        "company" => Some(Calendar::Company),
        "google" => Some(Calendar::Google),
        _ => None,
    }
}

fn date(value: Option<&Value>) -> Option<Date> {
    Date::fromisoformat(value?.as_str()?).ok()
}

pub(crate) async fn call(case: &Case, heard: &Heard, name: &str, args: &[Value]) -> Value {
    if let Some(done) = made_up::call(heard, name, args) {
        return done;
    }
    let text = |at: usize| args.get(at).and_then(Value::as_str);
    let flag = |at: usize| args.get(at).and_then(Value::as_bool);
    let object = |at: usize| args.get(at).and_then(Value::as_object);
    let (company, diary, calendars) = (&case.company, &case.diary, &case.calendars);
    let answer = async {
        Some(match name {
            "connector" => {
                case.script.set(object(0)?.clone());
                got(Value::Null)
            }
            "calls" => got(case.script.taken()),
            "company.way" => told(company.way(scope(text(0)?)?).map(way)),
            "company.look" => told(company.look().await),
            "company.reads" => {
                let allowed = flag(1)?;
                told(company.reads(scope(text(0)?)?, || allowed))
            }
            "company.consents" => {
                let allowed = object(0)?;
                told(company.consents(|scope| allowed.get(scope.name()).and_then(Value::as_bool).unwrap_or(false)))
            }
            "company.quick" => told(company.quick()),
            "company.events" => told(company.events(time(args.first())?, time(args.get(1))?).await),
            "company.mails" => told(company.mails(&search(args.first())?).await),
            "company.mail" => told(company.mail(text(0)?).await),
            "diary.there" => told(diary.there()),
            "diary.forget" => {
                diary.forget();
                got(Value::Null)
            }
            "diary.warm" => {
                diary.warm().await;
                got(Value::Null)
            }
            "diary.look" => told(diary.look(text(0)).await),
            "diary.checked" => told(diary.checked().await),
            "calendars.readable" => told(calendars.readable(account_of(text(0)?)?).await),
            "calendars.entries" => {
                let (first, last) = (date(args.get(1))?, date(args.get(2))?);
                told(calendars.entries(account_of(text(0)?)?, first, last, text(3)?).await)
            }
            "calendars.busy" => told(calendars.busy(account_of(text(0)?)?, time(args.get(1))?, time(args.get(2))?, text(3)?).await),
            "calendars.put" => told(calendars.put(account_of(text(0)?)?, object(1)?).await),
            "calendars.change" => told(calendars.change(account_of(text(0)?)?, text(1)?, object(2)?).await),
            "calendars.rid" => told(calendars.rid(account_of(text(0)?)?, text(1)?).await),
            "calendars.entry" => told(calendars.entry(args.first()).map(|(account, id, event)| {
                let account = match account {
                    Calendar::Company => "company",
                    Calendar::Google => "google",
                };
                json!({"account": account, "id": id, "event": event})
            })),
            _ => return None,
        })
    }
    .await;
    answer.unwrap_or_else(|| json!({"not_asked": name}))
}
