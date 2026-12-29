//! Both of his calendars, the company's and his own at Google, from `backend/calendars.py`, as entries an agent may name again:
//! an entry is put in, moved or taken out only through a frozen proposal that he has pressed for, by one run of Claude Code per
//! thing.
//!
//! The marks by which the agent names an entry (`c1`, `g2`) live here, in the memory of the one process that reads for the job,
//! and go when it goes. Of an entry that is not for everybody only its time is told; and nothing that was read is written down.

use super::diary::his_now;
use super::{Company, Connector, Error, shape};
use crate::microsoft::Scope;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use velody_logic::calendars::{self, Calendar, Fault, Marks, ZONE};
use velody_logic::company_calendar::{Days, Shown, edges, entries, on_days, spans_of};
use velody_logic::company_read::{OF_GOOGLE, OF_SERVER, Of, PAGES};
use velody_logic::py::{
    date::{Date, DateTime},
    value,
};

pub struct Calendars<C> {
    company: Arc<Company<C>>,
    marks: Mutex<Marks>,
}

fn fault(why: Fault) -> Error {
    match why {
        Fault::Refused(words) => Error::Refused(words),
        Fault::Python(_) => shape(),
    }
}

/// A time of an entry that was frozen, as it goes back out of the proposal.
fn when(of: &Map<String, Value>, key: &str, what: &str) -> Result<DateTime, Error> {
    calendars::when(Some(of.get(key).ok_or_else(shape)?), what).map_err(fault)
}

/// Puts `of[from]` into `given` under `to` when something stands there.
fn pass(given: &mut Map<String, Value>, to: &str, of: &Map<String, Value>, from: &str) {
    if let Some(said) = of.get(from).filter(|said| value::truthy(said)) {
        given.insert(to.into(), said.clone());
    }
}

impl<C: Connector> Calendars<C> {
    pub fn new(company: Arc<Company<C>>) -> Self {
        Self { company, marks: Mutex::default() }
    }

    /// His company account and the connectors, as these calendars are read.
    pub fn company(&self) -> &Company<C> {
        &self.company
    }

    /// Whether this calendar of his is connected now: the company's by either of its ways, his own only through Claude.
    pub async fn readable(&self, calendar: Calendar) -> Result<bool, Error> {
        match calendar {
            Calendar::Company => Ok(self.company.way(Scope::Calendar)?.is_some()),
            Calendar::Google => {
                // Never looked at, or he may have connected it again since; `look` itself lets a failure rest.
                self.company.connector.look(Of::Calendar).await;
                Ok(self.company.connector.there(Of::Calendar))
            }
        }
    }

    /// What stands on these days, as the agent asks for it: each entry under the mark that names it again, and nothing that may not
    /// be told.
    pub async fn entries(&self, calendar: Calendar, first: Date, last: Date, words: &str) -> Result<Days, Error> {
        let (opens, closes) = edges(&[first, last]).map_err(|_why| shape())?;
        let events = self.raw(calendar, opens, closes).await?;
        let mut days = entries(&events, first, last, words, true, his_now()?).map_err(|_why| shape())?;
        let raws: HashMap<String, Map<String, Value>> =
            events.into_iter().map(|event| (event.get("id").map_or_else(|| "None".to_owned(), value::str), event)).collect();
        for told in days.days.iter_mut().flat_map(|day| &mut day.events) {
            // One without a key of its account cannot be named again.
            if let Some(key) = told.id.take().filter(|key| !key.is_empty()) {
                let raw = raws.get(&key).cloned().unwrap_or_default();
                told.id = Some(self.marks.lock().unwrap_or_else(PoisonError::into_inner).mark(calendar, key, raw));
            }
        }
        Ok(days)
    }

    /// What stands in the way then, told as it may be told; the entry itself out, when it is the one being moved.
    pub async fn busy(&self, calendar: Calendar, first: DateTime, last: DateTime, keep: &str) -> Result<Vec<Shown>, Error> {
        let mut events = self.raw(calendar, first, last).await?;
        events.retain(|event| event.get("id").map_or_else(|| "None".to_owned(), value::str) != keep);
        let spans = spans_of(&events).map_err(|_why| shape())?;
        let told = on_days(&spans, &[first.date()], his_now()?, false).map_err(|_why| shape())?;
        Ok(told.days.into_iter().flat_map(|day| day.events).collect())
    }

    /// The entries of one of his calendars that touch this time, every one as its account gives it.
    async fn raw(&self, calendar: Calendar, first: DateTime, last: DateTime) -> Result<Vec<Map<String, Value>>, Error> {
        if calendar == Calendar::Company {
            return self.company.events(first, last).await;
        }
        let mut about = json!({"startTime": calendars::go(first), "endTime": calendars::go(last), "pageSize": 100});
        let mut found = Vec::new();
        for _ in 0..PAGES {
            let answers = self.company.connector.ask(&format!("{OF_GOOGLE}list_events"), vec![about.clone()]).await?;
            let [parts] = answers.as_slice() else { return Err(shape()) };
            let page = parts.iter().find(|part| part.get("events").is_some_and(Value::is_array));
            for event in page.and_then(|page| page.get("events")).and_then(Value::as_array).into_iter().flatten() {
                let event = event.as_object().ok_or_else(shape)?;
                if event.get("status").and_then(Value::as_str) != Some("cancelled") {
                    let Value::Object(own) = calendars::own(event).map_err(fault)? else { return Err(shape()) };
                    found.push(own);
                }
            }
            let next = page.and_then(|page| page.get("nextPageToken")).filter(|token| value::truthy(token));
            let Some(next) = next else { break };
            if let Some(about) = about.as_object_mut() {
                about.insert("pageToken".into(), next.clone());
            }
        }
        Ok(found)
    }

    /// Runs one tool of a connector that changes something; the connectors answer a write in words, an error says it is not done.
    async fn write(&self, calendar: Calendar, company: &str, google: &str, given: Map<String, Value>) -> Result<(), Error> {
        let tool = match calendar {
            Calendar::Company => format!("{OF_SERVER}{company}"),
            Calendar::Google => format!("{OF_GOOGLE}{google}"),
        };
        self.company.connector.ask(&tool, vec![Value::Object(given)]).await.map(drop)
    }

    /// An entry into one of his calendars: one run, with the input that was frozen.
    pub async fn put(&self, calendar: Calendar, what: &Map<String, Value>) -> Result<(), Error> {
        let (begins, ends) = (when(what, "start", "시작")?, when(what, "end", "끝")?);
        let title = what.get("title").ok_or_else(shape)?.clone();
        let whole = what.get("whole").is_some_and(value::truthy);
        let mut given = Map::new();
        match calendar {
            Calendar::Company => {
                given.insert("subject".into(), title);
                given.insert("start".into(), calendars::ms(begins));
                given.insert("end".into(), calendars::ms(ends));
                pass(&mut given, "location", what, "place");
                if whole {
                    given.insert("isAllDay".into(), json!(true));
                }
            }
            Calendar::Google => {
                given.insert("summary".into(), title);
                given.insert("startTime".into(), json!(calendars::go(begins)));
                given.insert("endTime".into(), json!(calendars::go(ends)));
                given.insert("timeZone".into(), json!(ZONE));
                pass(&mut given, "location", what, "place");
                if whole {
                    given.insert("allDay".into(), json!(true));
                }
            }
        }
        self.write(calendar, "outlook_create_event", "create_event", given).await
    }

    /// What was frozen changed in an entry of his, by the key its account knows it by.
    pub async fn change(&self, calendar: Calendar, key: &str, changes: &Map<String, Value>) -> Result<(), Error> {
        let google = calendar == Calendar::Google;
        let mut given = Map::from_iter([("eventId".to_owned(), json!(key))]);
        if google {
            given.insert("timeZone".into(), json!(ZONE));
        }
        pass(&mut given, if google { "summary" } else { "subject" }, changes, "title");
        pass(&mut given, "location", changes, "place");
        for (key, to_google, what) in [("start", "startTime", "시작"), ("end", "endTime", "끝")] {
            if changes.contains_key(key) {
                let at = when(changes, key, what)?;
                if google {
                    given.insert(to_google.into(), json!(calendars::go(at)));
                } else {
                    given.insert(key.into(), calendars::ms(at));
                }
            }
        }
        if let Some(whole) = changes.get("whole") {
            given.insert(if google { "allDay" } else { "isAllDay" }.into(), json!(*whole == Value::Bool(true)));
        }
        self.write(calendar, "outlook_update_event", "update_event", given).await
    }

    /// An entry out of one of his calendars, by the key its account knows it by.
    pub async fn rid(&self, calendar: Calendar, key: &str) -> Result<(), Error> {
        let given = Map::from_iter([("eventId".to_owned(), json!(key))]);
        self.write(calendar, "outlook_delete_event", "delete_event", given).await
    }

    /// What a mark stands for: the account, the key, and the entry as the job read it.
    pub fn entry(&self, mark: Option<&Value>) -> Result<(Calendar, String, Map<String, Value>), Error> {
        let marks = self.marks.lock().unwrap_or_else(PoisonError::into_inner);
        marks.entry(mark).map(|named| (named.account, named.id.clone(), named.event.clone())).map_err(fault)
    }
}
