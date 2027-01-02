//! What Velody would like to have repaired, from `backend/growth.py`: her own mistakes become proposals, and nothing changes her by
//! itself. One JSON file, read and changed by one at a time: the night's look and the gateway are two processes, and he may press a
//! button twice.

use crate::{Error, Result, db};
use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::fs::{self, File};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};
use velody_logic::growth::{AGAIN_S, ASK_AGAIN_S, OFTEN, errors, proposal, repair_key};
use velody_logic::py::{num::json_dumps, value::truthy};
use velody_logic::sys;

pub struct Repairs {
    patience: Option<Duration>,
    path: PathBuf,
}

/// A repair that waits for his word: `order` is what the development loop is told when he agrees.
#[derive(Debug, Deserialize, Serialize)]
pub struct Proposal {
    pub key: String,
    pub text: String,
    pub order: String,
}

fn number(value: &Value) -> Result<f64> {
    value.as_f64().ok_or(Error::Kept("TypeError", "a time that is no number"))
}

fn waiting(kept: &mut Map<String, Value>) -> Result<&mut Vec<Value>> {
    kept.get_mut("waiting").and_then(Value::as_array_mut).ok_or(Error::Kept("AttributeError", "what waits is no list"))
}

fn read(one: &Value) -> Result<Proposal> {
    Ok(Proposal::deserialize(one)?)
}

impl Repairs {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), patience: None }
    }

    /// Waits only so long while another one has them, instead of until it is done.
    #[must_use]
    pub fn patient_for(mut self, patience: Duration) -> Self {
        self.patience = Some(patience);
        self
    }

    /// Hands what is kept to `change` and writes it where that has changed it, under the lock of the file beside it.
    #[expect(clippy::disallowed_methods, reason = "sleeps only where a patience is set, as in the one-shot roll: no service waits here")]
    fn open<T>(&self, change: impl FnOnce(&mut Map<String, Value>) -> Result<T>) -> Result<T> {
        db::make_parent(&self.path)?;
        let lock = File::create(self.path.with_extension("lock"))?;
        let began = Instant::now();
        loop {
            let how = if self.patience.is_none() { FlockOperation::LockExclusive } else { FlockOperation::NonBlockingLockExclusive };
            match flock(&lock, how) {
                Ok(()) => break,
                Err(rustix::io::Errno::WOULDBLOCK) if self.patience.is_some_and(|patience| began.elapsed() < patience) => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(std::io::Error::from(error).into()),
            }
        }
        let mut kept =
            Map::from_iter([("known".to_owned(), json!({})), ("waiting".to_owned(), json!([])), ("asked_at".to_owned(), json!(0.0))]);
        // what cannot be read is begun anew
        match fs::read_to_string(&self.path).ok().and_then(|written| serde_json::from_str(&written).ok()) {
            Some(Value::Object(found)) => kept.extend(found),
            Some(Value::Null | Value::Bool(_) | Value::Number(_)) => return Err(Error::Kept("TypeError", "what is kept is no object")),
            Some(Value::String(_) | Value::Array(_)) | None => {}
        }
        let mut whole = Value::Object(kept);
        let before = json_dumps(&whole, true, false, false);
        let Value::Object(kept) = &mut whole else { return Err(Error::Kept("TypeError", "what is kept is no object")) };
        let done = change(kept)?;
        if json_dumps(&whole, true, false, false) != before {
            sys::replace_file(&self.path, 0o666, json_dumps(&whole, false, false, false).as_bytes())?;
        }
        Ok(done)
    }

    /// `what` names it, so that it is not proposed again for two weeks. Returns whether it is now proposed.
    pub fn propose(&self, what: &str, text: &str, order: &str, now: f64) -> Result<bool> {
        self.propose_about(what, text, order, "", now)
    }

    /// The same for a proposal that may come to be untrue: `about`, where not empty, is what `withdraw` asks about.
    pub fn propose_about(&self, what: &str, text: &str, order: &str, about: &str, now: f64) -> Result<bool> {
        let key = repair_key(what);
        self.open(|kept| {
            let known =
                kept.get_mut("known").and_then(Value::as_object_mut).ok_or(Error::Kept("AttributeError", "what is known is no object"))?;
            if now - known.get(&key).map_or(Ok(0.0), number)? < AGAIN_S {
                return Ok(false);
            }
            known.insert(key.clone(), json!(now));
            // `about` only where there is one: the others are kept as they always were
            let mut one = json!(Proposal { key, text: text.to_owned(), order: order.to_owned() });
            if !about.is_empty()
                && let Some(fields) = one.as_object_mut()
            {
                fields.insert("about".to_owned(), about.into());
            }
            waiting(kept)?.push(one);
            Ok(true)
        })
    }

    /// Takes back what waits with `text` about something that `landed` says is done, and what else waits under its name. It may be
    /// proposed anew. What names nothing it is about stays: nothing shows that it is no longer true.
    pub fn withdraw(&self, text: &str, mut landed: impl FnMut(&str) -> bool) -> Result<()> {
        self.open(|kept| {
            let waiting = waiting(kept)?;
            let done: Vec<String> = waiting
                .iter()
                .filter(|one| {
                    one.get("text").and_then(Value::as_str) == Some(text)
                        && one.get("about").and_then(Value::as_str).is_some_and(&mut landed)
                })
                .filter_map(|one| one.get("key").and_then(Value::as_str).map(str::to_owned))
                .collect();
            waiting.retain(|one| !one.get("key").and_then(Value::as_str).is_some_and(|key| done.iter().any(|gone| gone == key)));
            if let Some(known) = kept.get_mut("known").and_then(Value::as_object_mut) {
                for key in &done {
                    known.remove(key);
                }
            }
            Ok(())
        })
    }

    /// The one to ask him about now, if there is one and he was not asked today.
    pub fn next(&self, now: f64) -> Result<Option<Proposal>> {
        self.open(|kept| {
            // `not kept["waiting"]`: also what is no list and is empty says that nothing waits
            if !kept.get("waiting").is_some_and(truthy) || now - number(kept.get("asked_at").unwrap_or(&Value::Null))? < ASK_AGAIN_S {
                return Ok(None);
            }
            kept.insert("asked_at".to_owned(), json!(now));
            waiting(kept)?.first().map(read).transpose()
        })
    }

    /// He has decided about it; returns it, once.
    pub fn decided(&self, key: &str) -> Result<Option<Proposal>> {
        self.open(|kept| {
            if kept.get("waiting").is_some_and(|waiting| !truthy(waiting)) {
                return Ok(None);
            }
            let waiting = waiting(kept)?;
            let mut found = None;
            for (place, one) in waiting.iter().enumerate() {
                let of = one.as_object().and_then(|one| one.get("key")).ok_or(Error::Kept("KeyError", "a proposal without its key"))?;
                if of.as_str() == Some(key) {
                    found = Some(place);
                    break;
                }
            }
            found.map(|place| read(&waiting.remove(place))).transpose()
        })
    }
}

/// Once a night (`velody-growth.timer`): the most frequent new mistake of each service is laid ready for him. `journal` reads the
/// lines of a service (`velody_out::journal::lines`), or says why it cannot. Returns what was laid ready.
pub fn look(
    repairs: &Repairs,
    services: &[&str],
    mut journal: impl FnMut(&str) -> std::result::Result<Vec<String>, String>,
    mut now: impl FnMut() -> f64,
) -> Result<Vec<String>> {
    let mut made = Vec::new();
    for service in services {
        let lines = match journal(service) {
            Ok(lines) => lines,
            Err(why) => {
                tracing::warn!(target: "velody.growth", "no log of {service}: {why}");
                continue;
            }
        };
        let mut found = errors(service, lines.iter().map(String::as_str)).map_err(|why| Error::Rules(format!("{why:?}")))?.0;
        // the most frequent first; among equals the one seen first
        found.sort_by_key(|(_, times)| std::cmp::Reverse(*times));
        for (mistake, times) in found {
            if times < OFTEN {
                break;
            }
            let (text, order) = proposal(&mistake, times);
            if repairs.propose(&mistake, &text, &order, now())? {
                made.push(mistake);
                break;
            }
        }
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nightly_proposals_wait_for_his_decision_and_do_not_repeat() -> Result<()> {
        let room = tempfile::tempdir()?;
        let repairs = Repairs::new(room.path().join("growth.json"));
        let lines =
            ["Traceback (most recent call last):", r#"  File "/fixture/backend/actions.py", line 12, in find"#, "JSONDecodeError: private"];
        let report = |times, now| {
            look(&repairs, &["velody-gateway"], |_| Ok(std::iter::repeat_n(lines, times).flatten().map(str::to_owned).collect()), || now)
        };
        let start = 1e9;
        assert!(report(2, start)?.is_empty());
        assert_eq!(report(4, start)?, ["velody-gateway: JSONDecodeError in backend/actions.py, find"]);
        for days in [1.0, 2.0] {
            assert!(report(4, start + days * 86400.0)?.is_empty());
        }
        assert!(repairs.propose("another", "?", "!", start)?);
        let first = repairs.next(start)?.expect("the recurring fault");
        assert!(first.order.contains("JSONDecodeError in backend/actions.py, find"));
        assert!(repairs.next(start + 3600.0)?.is_none(), "asked again too soon");
        assert_eq!(repairs.decided(&first.key)?.map(|proposal| proposal.order), Some(first.order));
        assert!(repairs.decided(&first.key)?.is_none());
        assert_eq!(repairs.next(start + 86400.0)?.expect("remaining proposal").order, "!");
        assert!(report(4, start + AGAIN_S - 1.0)?.is_empty());
        assert_eq!(report(4, start + AGAIN_S)?, ["velody-gateway: JSONDecodeError in backend/actions.py, find"]);
        Ok(())
    }
}
