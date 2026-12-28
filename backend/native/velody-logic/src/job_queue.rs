//! What `job_queue.py` decides without reaching out: the signature of a request and the proof of its answer, what the outbox may
//! hold, and what is seen of his jobs. The wire and the file stand in `velody_out::queue`.
//!
//! The outbox is kept as the JSON it is, not as structs: a version before this one and the one after it take turns on the file, and
//! a field that only one of them knows, and the order of the fields, stay as they are.

use crate::py::{json, num, value};
use crate::{mac, memory};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::HashSet;

/// So long after the last word of the queue its jobs are still shown, in seconds.
pub const SEEN_S: f64 = 10.0;

pub fn queue_key(token: &[u8]) -> [u8; 32] {
    mac::digest(mac::stripped(token), b"velody-queue-key-v1")
}

/// The headers that prove a request, and the proof its answer has to carry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signed {
    pub time: String,
    pub nonce: String,
    pub authorization: String,
    pub proof: String,
}

/// `stamp` is the wall clock's second, `nonce` 32 random hex digits.
pub fn sign(key: &[u8], method: &str, target: &str, body: &[u8], stamp: u64, nonce: &str) -> Signed {
    let time = stamp.to_string();
    let body = <sha2::Sha256 as sha2::Digest>::digest(body);
    let request = ["velody-queue-request-v1", method, target, &time, nonce, &mac::hex(&body)].join("\n");
    Signed {
        authorization: format!("Velody-Queue {}", mac::hex(&mac::digest(key, request.as_bytes()))),
        proof: mac::hex(&mac::digest(key, format!("velody-queue-answer-v1\n{nonce}").as_bytes())),
        time,
        nonce: nonce.to_owned(),
    }
}

/// `_encode`: compact, as the file and the body of an order are written.
pub fn encode(row: &Value) -> String {
    num::json_dumps(row, false, true, false)
}

pub fn counter(value: &Value) -> bool {
    value.as_u64().is_some_and(|n| n < 1 << 53)
}

/// A point in time: a finite number that is not negative.
pub fn epoch(value: &Value) -> bool {
    value.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0)
}

/// What a row that is no order of his makes Python fall over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Misshapen {
    Key,
    Type,
    /// The body is no JSON: a `ValueError`.
    Json,
}

impl Misshapen {
    pub fn name(self) -> &'static str {
        match self {
            Self::Key => "KeyError",
            Self::Type => "TypeError",
            Self::Json => "ValueError",
        }
    }
}

/// `_valid_order`, asked in Python's order: the first fault is the one said.
pub fn valid_order(row: &Value) -> Result<bool, Misshapen> {
    let Value::Object(row) = row else { return Err(Misshapen::Type) };
    let field = |name: &str| row.get(name).ok_or(Misshapen::Key);
    for name in ["body", "device", "title"] {
        if !field(name)?.is_string() {
            return Ok(false);
        }
    }
    if !epoch(field("at")?) || !row.get("sent").is_none_or(Value::is_boolean) {
        return Ok(false);
    }
    let body = field("body")?.as_str().unwrap_or_default();
    if !json::parse(body).ok_or(Misshapen::Json)?.is_object() {
        return Ok(false);
    }
    match row.get("dropped") {
        None => Ok(true),
        Some(why) if !why.is_string() => Ok(false),
        Some(_) => Ok(epoch(field("dropped_at")?)),
    }
}

/// Whether anything in the order, a name of a field included, holds a secret.
pub fn secret(value: &Value, patterns: &memory::Patterns) -> bool {
    match value {
        Value::String(text) => patterns.is_secret(text),
        Value::Object(fields) => fields.iter().any(|(name, value)| patterns.is_secret(name) || secret(value, patterns)),
        Value::Array(items) => items.iter().any(|item| secret(item, patterns)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// `prefix` and 32 lowercase hex digits.
fn id_of(text: &str, prefix: &str) -> bool {
    text.strip_prefix(prefix).is_some_and(|rest| rest.len() == 32 && rest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

pub fn is_job_id(text: &str) -> bool {
    id_of(text, "q-")
}

pub fn is_order_key(text: &str) -> bool {
    id_of(text, "g-")
}

/// The three tables of the outbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    /// His orders the queue has not admitted, by their keys.
    Orders,
    /// The jobs on their way to a phone, by their ids.
    Open,
    /// The ends the gateway has told of and the queue does not know it yet.
    Told,
}

impl Table {
    pub fn name(self) -> &'static str {
        match self {
            Self::Orders => "orders",
            Self::Open => "open",
            Self::Told => "told",
        }
    }
}

/// Parts of the outbox that are written anew.
#[derive(Clone, Debug, Default)]
pub struct Changes {
    pub after: Option<u64>,
    pub order_no: Option<u64>,
    pub tables: Vec<(Table, Map<String, Value>)>,
}

/// The outbox, as the file holds it: always an object. The order of the fields is the file's only where `serde_json` keeps it
/// (`preserve_order`), which `velody-out`, who writes the file, turns on.
#[derive(Clone, Debug, PartialEq)]
pub struct Document(Value);

impl Document {
    /// What is there before there is a file.
    pub fn fresh() -> Self {
        let empty = || Value::Object(Map::new());
        Self(Value::Object(Map::from_iter([
            ("after".to_owned(), 0.into()),
            ("order_no".to_owned(), 0.into()),
            ("orders".to_owned(), empty()),
            ("told".to_owned(), empty()),
        ])))
    }

    /// `_load`'s judgement of the bytes of a file; `None`: no outbox, to be set aside.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let data: Value = serde_json::from_slice(bytes).ok()?;
        let table = |name| data.get(name).and_then(Value::as_object);
        let sound = counter(data.get("after")?)
            && counter(data.get("order_no")?)
            && table("orders")?.iter().all(|(key, row)| is_order_key(key) && valid_order(row) == Ok(true))
            && table("told")?.iter().all(|(id, row)| {
                let text = |name| row.get(name).is_some_and(Value::is_string);
                is_job_id(id) && text("state") && text("episode") && row.get("order_no").is_some_and(counter)
            });
        sound.then(|| Self(data))
    }

    pub fn encode(&self) -> String {
        encode(&self.0)
    }

    pub fn after(&self) -> u64 {
        self.0.get("after").and_then(Value::as_u64).unwrap_or(0)
    }

    pub fn order_no(&self) -> u64 {
        self.0.get("order_no").and_then(Value::as_u64).unwrap_or(0)
    }

    /// The rows of a table in their order; none when the file has no such table.
    pub fn rows(&self, table: Table) -> impl Iterator<Item = (&String, &Value)> {
        self.table(table).into_iter().flatten()
    }

    fn table(&self, table: Table) -> Option<&Map<String, Value>> {
        self.0.get(table.name()).and_then(Value::as_object)
    }

    pub fn row(&self, table: Table, key: &str) -> Option<&Value> {
        self.table(table).and_then(|rows| rows.get(key))
    }

    /// `data | changes`: what is there keeps its place, what is new comes last.
    pub fn change(&mut self, changes: Changes) {
        let Value::Object(data) = &mut self.0 else { return };
        if let Some(after) = changes.after {
            data.insert("after".to_owned(), after.into());
        }
        if let Some(order_no) = changes.order_no {
            data.insert("order_no".to_owned(), order_no.into());
        }
        for (table, rows) in changes.tables {
            data.insert(table.name().to_owned(), Value::Object(rows));
        }
    }

    /// `_map`'s table: the rows with `key` set to `row`, or without it.
    pub fn with_row(&self, table: Table, key: &str, row: Option<Value>) -> Map<String, Value> {
        let mut rows = self.table(table).cloned().unwrap_or_default();
        match row {
            Some(row) => {
                rows.insert(key.to_owned(), row);
            }
            None => rows.retain(|name, _| name != key),
        }
        rows
    }
}

/// A job as the queue tells of it and the screen shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub device: String,
    pub state: String,
    pub strict: bool,
    /// How its pill stands: `wait`, `run` or `ask`.
    pub s: String,
    pub kind: String,
}

/// `_summary`; `None` where the answer of the queue lacks a field or has another kind of value there.
pub fn summary(job: &Value, s: &str) -> Option<Summary> {
    let text = |name| job.get(name).and_then(Value::as_str).map(str::to_owned);
    Some(Summary {
        id: text("id")?,
        title: text("title")?,
        device: text("device")?,
        state: text("state")?,
        strict: job.get("strict")?.as_bool()?,
        s: s.to_owned(),
        kind: match job.get("kind") {
            None => String::new(),
            Some(kind) => kind.as_str()?.to_owned(),
        },
    })
}

/// One entry of the phone's row of background work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Pill {
    pub id: String,
    pub t: String,
    pub s: String,
    pub p: bool,
    #[serde(rename = "do", skip_serializing_if = "Option::is_none")]
    pub act: Option<&'static str>,
}

/// A job or order of his as a row, so that he can name it and take it back.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Named {
    pub id: String,
    pub title: Value,
    pub device: String,
    pub state: &'static str,
    pub s: &'static str,
    pub strict: bool,
    pub kind: Value,
}

/// What the client holds of the queue: the outbox, what he has taken back, and what was last seen.
#[derive(Debug, Default)]
pub struct Book {
    /// `None` until the file has been read.
    pub data: Option<Document>,
    /// Orders and jobs he has taken back in this run; the file keeps it over a restart.
    pub back: HashSet<String>,
    /// Orders that were handed in and are not yet in the file.
    pub unwritten: HashSet<String>,
    /// The jobs the queue shows, in the order they came.
    pub seen: Vec<Summary>,
    /// When the queue was last heard, on the monotonic clock.
    pub heard: Option<f64>,
}

/// The text of a field of a row that is no order's own, `""` where there is none.
fn field<'a>(row: &'a Value, name: &str) -> &'a str {
    row.get(name).and_then(Value::as_str).unwrap_or_default()
}

impl Book {
    fn rows(&self, table: Table) -> impl Iterator<Item = (&String, &Value)> {
        self.data.iter().flat_map(move |data| data.rows(table))
    }

    /// What he has taken back, noted in what is written. An order never sent is left out: nothing, not even a version
    /// before this one, can send it then.
    pub fn noted(&self, mut data: Document) -> Document {
        if self.back.is_empty() {
            return data;
        }
        let Value::Object(document) = &mut data.0 else { return data };
        for table in [Table::Orders, Table::Open] {
            let entry = document.entry(table.name()).or_insert_with(|| Value::Object(Map::new()));
            let Value::Object(rows) = entry else { continue };
            if table == Table::Orders {
                rows.retain(|key, row| !self.back.contains(key) || row.get("sent").is_some_and(value::truthy));
            }
            for (key, row) in rows.iter_mut() {
                if let (true, Value::Object(row)) = (self.back.contains(key), row) {
                    row.insert("back".to_owned(), true.into());
                }
            }
        }
        data
    }

    /// Whether he has taken back this order or job: then it is in no view and does not count as being made.
    pub fn taken_back(&self, id: &str) -> bool {
        self.back.contains(id)
            || self.data.as_ref().is_some_and(|data| {
                [Table::Orders, Table::Open].into_iter().any(|table| data.row(table, id).is_some_and(|row| row.get("back").is_some()))
            })
    }

    pub fn jobs(&self, now: f64) -> impl Iterator<Item = &Summary> {
        let fresh = self.heard.is_some_and(|heard| now - heard < SEEN_S);
        self.seen.iter().filter(move |job| fresh && !self.taken_back(&job.id))
    }

    pub fn pills(&self, device: &str, now: f64) -> Vec<Pill> {
        self.jobs(now)
            .filter(|job| job.device == device)
            .map(|job| Pill {
                id: job.id.clone(),
                t: job.title.clone(),
                s: job.s.clone(),
                p: job.strict,
                act: (job.s == "ask").then_some("job_ask"),
            })
            .collect()
    }

    /// His orders for this phone that the queue has not admitted.
    pub fn pending(&self, device: &str) -> Vec<Named> {
        self.rows(Table::Orders)
            .filter(|(key, row)| field(row, "device") == device && row.get("dropped").is_none() && !self.taken_back(key))
            .map(|(key, row)| Named {
                id: key.clone(),
                title: row.get("title").cloned().unwrap_or_default(),
                device: device.to_owned(),
                state: "waiting to be handed in",
                s: "wait",
                strict: false,
                kind: serde_json::from_str::<Value>(field(row, "body"))
                    .ok()
                    .and_then(|body| body.get("kind").cloned())
                    .unwrap_or_else(|| "".into()),
            })
            .collect()
    }

    /// Whether this order is still to be handed in: not admitted, not refused and not taken back.
    pub fn waits(&self, key: &str) -> bool {
        self.unwritten.contains(key)
            || self.data.as_ref().and_then(|data| data.row(Table::Orders, key)).is_some_and(|row| row.get("dropped").is_none())
                && !self.taken_back(key)
    }

    /// Whether one of this kind is on its way to this phone: not yet admitted, or admitted and its end not yet heard.
    pub fn making(&self, device: &str, kind: &str) -> bool {
        self.pending(device).iter().any(|row| row.kind == kind)
            || self.rows(Table::Open).any(|(id, job)| field(job, "device") == device && field(job, "kind") == kind && !self.taken_back(id))
    }

    /// His jobs on their way that the queue cannot show now.
    pub fn unseen(&self, device: &str, now: f64) -> Vec<Named> {
        let seen: HashSet<&str> = self.jobs(now).map(|job| job.id.as_str()).collect();
        self.rows(Table::Open)
            .filter(|(id, job)| field(job, "device") == device && !seen.contains(id.as_str()) && !self.taken_back(id))
            .map(|(id, job)| Named {
                id: id.clone(),
                title: job.get("title").cloned().unwrap_or_default(),
                device: device.to_owned(),
                state: "being made",
                s: "running",
                strict: false,
                kind: job.get("kind").cloned().unwrap_or_default(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The signing vector of `tests/test_job_queue.py`, which the service accepts.
    #[test]
    fn a_request_is_signed_as_the_service_checks_it() {
        let key = queue_key(b" example-token\n");
        assert_eq!(mac::hex(&key), "79adef1a7b70c040202518e1d0ca2e5a9e5d38551682f78dd3d4adb298778911");
        let signed = sign(&key, "POST", "/v1/jobs", b"{}", 1_234_567_890, &"0123456789abcdef".repeat(2));
        assert_eq!(signed.authorization, "Velody-Queue 8b7d6eb906b02c0a998dbbda29e135553b720309a2152efa7c726d070419afec");
        assert_eq!(signed.proof, "b37c8de5b6e5e611bf7c995c7e38e842f1632c1c601842c9536a0f185421ca5e");
    }

    /// He takes back an order that went out and one that did not, and a job: the first is noted, the second is gone.
    #[test]
    fn what_he_takes_back_is_noted_in_what_is_written() {
        let [sent, unsent] = ["1", "2"].map(|digit| format!("g-{}", digit.repeat(32)));
        let job = format!("q-{}", "3".repeat(32));
        let row = |was_sent: bool| json!({"device": "fold", "title": "T", "body": "{\"kind\":\"podcast\"}", "at": 1.5, "sent": was_sent});
        let bytes = json!({"after": 1, "order_no": 2, "orders": {(sent.clone()): row(true), (unsent.clone()): row(false)}, "told": {}});
        let mut book = Book { data: Document::read(bytes.to_string().as_bytes()), ..Book::default() };
        assert_eq!(book.pending("fold").len(), 2);
        assert!(book.making("fold", "podcast"));
        book.back = [sent.clone(), unsent.clone(), job].into();
        assert!(book.pending("fold").is_empty() && !book.making("fold", "podcast") && !book.waits(&sent));
        let written = book.noted(book.data.clone().expect("read"));
        assert_eq!(written.row(Table::Orders, &sent).and_then(|row| row.get("back")), Some(&true.into()));
        assert_eq!(written.row(Table::Orders, &unsent), None);
        assert!(written.encode().contains("\"open\":{}"), "{}", written.encode());
    }

    #[test]
    fn a_secret_anywhere_in_an_order_is_found() {
        let patterns = memory::Patterns::load().expect("patterns");
        assert!(secret(&json!({"request": [{"about": "password: x"}]}), &patterns));
        assert!(secret(&json!({"ghp_abcd1234": 1}), &patterns), "the name of a field");
        assert!(!secret(&json!({"title": "garden", "gpu": 0, "replaces": [true, null]}), &patterns));
    }

    #[test]
    fn jobs_are_shown_for_ten_seconds_after_the_queue_was_heard() {
        let job =
            summary(&json!({"id": "q", "title": "T", "device": "fold", "state": "awaiting_user", "strict": false}), "ask").expect("whole");
        let book = Book { seen: vec![job], heard: Some(100.0), ..Book::default() };
        assert_eq!(book.pills("fold", 109.9).first().and_then(|pill| pill.act), Some("job_ask"));
        assert!(book.pills("fold", 110.0).is_empty());
        assert!(book.pills("other", 100.0).is_empty());
    }
}
