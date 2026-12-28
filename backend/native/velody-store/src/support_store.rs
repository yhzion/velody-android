//! What was said around him while conversation support was on, from `backend/support_store.py`: one record for every meeting, with its
//! words, its cards and its summary. The gateway writes, the stage server reads and forgets for the page; both open the same file.
//! Sound is never kept, only what was understood of it.

use crate::{Error, Result, db};
use rusqlite::{Connection, OptionalExtension, Row, ToSql, TransactionBehavior, params, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use velody_logic::py::{num::json_dumps, text};
use velody_logic::support_store::{DAY_S, Kind, WORTH_CHARS, laid_at, like};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS modes (device TEXT PRIMARY KEY, is_on INTEGER NOT NULL, situation TEXT NOT NULL DEFAULT '', hint TEXT NOT NULL DEFAULT '', at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS records (id TEXT PRIMARY KEY, device TEXT NOT NULL, began REAL NOT NULL, ended REAL, last REAL NOT NULL, situation TEXT NOT NULL DEFAULT '',
    hint TEXT NOT NULL DEFAULT '', title TEXT NOT NULL DEFAULT '', summary TEXT NOT NULL DEFAULT '', summed INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS lines (id INTEGER PRIMARY KEY AUTOINCREMENT, record TEXT NOT NULL, at REAL NOT NULL, kind TEXT NOT NULL, text TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS cards (id TEXT PRIMARY KEY, record TEXT NOT NULL, at REAL NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL, text TEXT NOT NULL DEFAULT '',
    form TEXT NOT NULL DEFAULT '', outcome TEXT NOT NULL DEFAULT '');
CREATE INDEX IF NOT EXISTS lines_of ON lines(record, id);
CREATE INDEX IF NOT EXISTS cards_of ON cards(record, at);
CREATE TABLE IF NOT EXISTS days (device TEXT NOT NULL, since REAL NOT NULL, upto INTEGER NOT NULL, at REAL NOT NULL, summary TEXT NOT NULL, PRIMARY KEY (device, since));
CREATE INDEX IF NOT EXISTS records_last ON records(last);
"#;

pub struct Store {
    path: PathBuf,
}

/// Whether it is on for a phone, and what is known of where he is.
#[derive(Debug, Default, Serialize)]
pub struct Mode {
    pub on: bool,
    pub situation: String,
    pub hint: String,
}

/// A card as it is laid down.
#[derive(Debug, Deserialize)]
pub struct Card {
    pub id: String,
    #[serde(default)]
    pub at: Option<f64>,
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct Line {
    pub id: i64,
    pub at: f64,
    pub kind: String,
    pub text: String,
}

/// A line with the record it is of.
#[derive(Debug, Serialize)]
pub struct Newer {
    pub id: i64,
    pub record: String,
    pub at: f64,
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct Head {
    pub id: String,
    pub device: String,
    pub began: f64,
    pub ended: Option<f64>,
    pub last: f64,
    pub situation: String,
    pub hint: String,
    pub title: String,
    pub summed: i64,
    pub summary: Option<Value>,
}

/// A card as it is read back.
#[derive(Debug, Serialize)]
pub struct Kept {
    pub id: String,
    pub at: f64,
    pub kind: String,
    pub title: String,
    pub text: String,
    pub form: Option<Value>,
    pub outcome: String,
}

#[derive(Debug, Serialize)]
pub struct Record {
    #[serde(flatten)]
    pub head: Head,
    pub lines: Vec<Line>,
    pub cards: Vec<Kept>,
}

/// A record in a list: how many lines it has and the first of them.
#[derive(Debug, Serialize)]
pub struct Found {
    #[serde(flatten)]
    pub head: Head,
    pub said: i64,
    pub first: String,
}

/// Which records are wanted: with `words` only those in which all of them occur, somewhere in the title, the summary or what was said.
/// `before`: only those whose last word is older than that. `since`: only those that began in the day from then on.
#[derive(Debug)]
pub struct Search<'a> {
    pub device: &'a str,
    pub words: &'a str,
    pub limit: i64,
    pub before: Option<f64>,
    pub since: Option<f64>,
}

impl Default for Search<'_> {
    fn default() -> Self {
        Self { device: "", words: "", limit: 60, before: None, since: None }
    }
}

/// A day: its records, the first first, the account that was written of it, whether enough was said for one (`worth`) and whether
/// more has been said than is in it (`stale`).
#[derive(Debug, Serialize)]
pub struct Day {
    pub records: Vec<Found>,
    pub summary: Option<Map<String, Value>>,
    pub worth: bool,
    pub stale: bool,
}

/// `json.loads(text) if text else None`.
fn loaded(text: &str) -> Result<Option<Value>> {
    Ok(if text.is_empty() { None } else { Some(serde_json::from_str(text)?) })
}

/// The columns of `records` that a caller sees, and the stored summary, which is read after the database is left.
fn head(row: &Row<'_>) -> rusqlite::Result<(Head, String)> {
    let head = Head {
        id: row.get("id")?,
        device: row.get("device")?,
        began: row.get("began")?,
        ended: row.get("ended")?,
        last: row.get("last")?,
        situation: row.get("situation")?,
        hint: row.get("hint")?,
        title: row.get("title")?,
        summed: row.get("summed")?,
        summary: None,
    };
    Ok((head, row.get("summary")?))
}

impl Store {
    pub fn new(path: impl Into<PathBuf>) -> Result<Self> {
        let store = Self { path: path.into() };
        db::make_parent(&store.path)?;
        db::touch_private(&store.path)?; // what people have said is nobody else's
        let db = store.open()?;
        db.execute_batch("PRAGMA journal_mode=WAL")?;
        db.execute_batch(SCHEMA)?;
        Ok(store)
    }

    fn open(&self) -> rusqlite::Result<Connection> {
        db::connect(&self.path)
    }

    // ------------------------------------------------- the mode of a phone

    /// It outlives the line and the gateway: a phone that comes back in a meeting is still silent.
    pub fn mode(&self, device: &str) -> Result<Mode> {
        let row =
            |row: &Row<'_>| Ok(Mode { on: row.get::<_, i64>("is_on")? != 0, situation: row.get("situation")?, hint: row.get("hint")? });
        let mode = self.open()?.query_row("SELECT is_on, situation, hint FROM modes WHERE device = ?", [device], row).optional()?;
        Ok(mode.unwrap_or_default())
    }

    pub fn set_mode(&self, device: &str, on: bool, situation: &str, hint: &str, now: f64) -> Result<()> {
        self.open()?.execute(
            "INSERT INTO modes VALUES (?,?,?,?,?) ON CONFLICT(device) DO UPDATE SET is_on=excluded.is_on, situation=excluded.situation, hint=excluded.hint, at=excluded.at",
            params![device, on, situation, hint, now],
        )?;
        Ok(())
    }

    // --------------------------------------------------------- one record

    /// `record` is its new name: twelve hex digits of chance.
    pub fn begin(&self, record: &str, device: &str, at: f64) -> Result<()> {
        self.open()?.execute("INSERT INTO records (id, device, began, last) VALUES (?,?,?,?)", params![record, device, at, at])?;
        Ok(())
    }

    /// The record that goes on: the last one of this phone, if it was not ended and somebody has spoken since `since`.
    pub fn open_record(&self, device: &str, since: f64) -> Result<Option<String>> {
        let sql = "SELECT id FROM records WHERE device = ? AND ended IS NULL AND last >= ? ORDER BY last DESC LIMIT 1";
        Ok(self.open()?.query_row(sql, params![device, since], |row| row.get("id")).optional()?)
    }

    /// The records that nobody has ended, and those of the time after `since` that still lack their summary, the oldest first.
    pub fn unfinished(&self, device: &str, since: f64) -> Result<Vec<String>> {
        let sql = "SELECT id FROM records WHERE device = ? AND (ended IS NULL OR summary = '' AND ended >= ?) ORDER BY last";
        Ok(db::rows(&self.open()?, sql, params![device, since], |row| row.get("id"))?)
    }

    /// Returns the number of the line.
    pub fn line(&self, record: &str, at: f64, text: &str, kind: Kind) -> Result<i64> {
        let mut db = self.open()?;
        let both = db.transaction()?;
        both.execute("INSERT INTO lines (record, at, kind, text) VALUES (?,?,?,?)", params![record, at, kind.word(), text])?;
        let line = both.last_insert_rowid();
        both.execute("UPDATE records SET last = MAX(last, ?) WHERE id = ?", params![at, record])?;
        both.commit()?;
        Ok(line)
    }

    pub fn place(&self, record: &str, situation: &str, hint: &str) -> Result<()> {
        self.open()?.execute("UPDATE records SET situation = ?, hint = ? WHERE id = ?", [situation, hint, record])?;
        Ok(())
    }

    /// Keeps a card as it was laid down.
    pub fn card(&self, record: &str, card: &Card, now: f64) -> Result<()> {
        self.open()?.execute(
            "INSERT INTO cards (id, record, at, kind, title, text) VALUES (?,?,?,?,?,?)",
            params![card.id, record, laid_at(card.at, now), card.kind, card.title, card.text],
        )?;
        Ok(())
    }

    /// The form it has got (`stage/cards.py`).
    pub fn drawn(&self, card: &str, form: &Value) -> Result<()> {
        self.open()?.execute("UPDATE cards SET form = ? WHERE id = ?", [json_dumps(form, false, false, false).as_str(), card])?;
        Ok(())
    }

    /// It was never shown: nothing was found for it.
    pub fn withdraw(&self, card: &str) -> Result<()> {
        self.open()?.execute("DELETE FROM cards WHERE id = ?", [card])?;
        Ok(())
    }

    /// What he did with it: "kept", "away" (put away before it could be read) or "read". The first two are his own doing and are not
    /// overwritten by the last.
    pub fn outcome(&self, card: &str, how: &str) -> Result<()> {
        self.open()?.execute("UPDATE cards SET outcome = ? WHERE id = ? AND (outcome = '' OR ? <> 'read')", [how, card, how])?;
        Ok(())
    }

    /// For every kind of card, how often he did what with it.
    pub fn outcomes(&self, since: f64) -> Result<BTreeMap<String, BTreeMap<String, i64>>> {
        let sql = "SELECT kind, outcome, COUNT(*) AS n FROM cards WHERE at >= ? AND outcome <> '' GROUP BY kind, outcome";
        let mut counts: BTreeMap<String, BTreeMap<String, i64>> = BTreeMap::new();
        let found = db::rows(&self.open()?, sql, [since], |row| {
            Ok((row.get::<_, String>("kind")?, row.get::<_, String>("outcome")?, row.get::<_, i64>("n")?))
        })?;
        for (kind, outcome, n) in found {
            counts.entry(kind).or_default().insert(outcome, n);
        }
        Ok(counts)
    }

    /// Ends a record with its last word; one in which nobody has said anything is gone. Returns whether there is something in it.
    pub fn end(&self, record: &str) -> Result<bool> {
        let mut db = self.open()?;
        let said = db.query_row("SELECT 1 FROM lines WHERE record = ? LIMIT 1", [record], |_| Ok(())).optional()?.is_some();
        if said {
            db.execute("UPDATE records SET ended = COALESCE(ended, last) WHERE id = ?", [record])?;
        } else {
            let both = db.transaction()?;
            both.execute("DELETE FROM cards WHERE record = ?", [record])?;
            both.execute("DELETE FROM records WHERE id = ?", [record])?;
            both.commit()?;
        }
        Ok(said)
    }

    /// `upto`: the last line that is in it.
    pub fn summarise(&self, record: &str, title: &str, summary: &Value, upto: i64) -> Result<()> {
        let summary = json_dumps(summary, false, false, false);
        self.open()?
            .execute("UPDATE records SET title = ?, summary = ?, summed = ? WHERE id = ?", params![title, summary, upto, record])?;
        Ok(())
    }

    // ------------------------------------------------------------- reading

    pub fn lines(&self, record: &str, after: i64, limit: i64) -> Result<Vec<Line>> {
        let sql = "SELECT id, at, kind, text FROM lines WHERE record = ? AND id > ? ORDER BY id LIMIT ?";
        let line = |row: &Row<'_>| Ok(Line { id: row.get("id")?, at: row.get("at")?, kind: row.get("kind")?, text: row.get("text")? });
        Ok(db::rows(&self.open()?, sql, params![record, after, limit], line)?)
    }

    /// All of one record; of its lines only those after line `after`.
    pub fn record(&self, record: &str, after: i64) -> Result<Option<Record>> {
        let db = self.open()?;
        let Some((mut head, summary)) = db.query_row("SELECT * FROM records WHERE id = ?", [record], head).optional()? else {
            return Ok(None);
        };
        let sql = "SELECT id, at, kind, title, text, form, outcome FROM cards WHERE record = ? ORDER BY at";
        let cards = db::rows(&db, sql, [record], |row| {
            let card = Kept {
                id: row.get("id")?,
                at: row.get("at")?,
                kind: row.get("kind")?,
                title: row.get("title")?,
                text: row.get("text")?,
                form: None,
                outcome: row.get("outcome")?,
            };
            Ok((card, row.get::<_, String>("form")?))
        })?;
        drop(db);
        head.summary = loaded(&summary)?;
        let lines = self.lines(record, after, 20000)?;
        let cards = cards.into_iter().map(|(card, form)| Ok(Kept { form: loaded(&form)?, ..card })).collect::<Result<_>>()?;
        Ok(Some(Record { head, lines, cards }))
    }

    /// The latest first.
    pub fn records(&self, search: &Search<'_>) -> Result<Vec<Found>> {
        let mut wanted = vec!["EXISTS (SELECT 1 FROM lines WHERE record = r.id)"];
        let likes: Vec<String> = text::split(search.words).into_iter().map(like).collect();
        let until = search.since.map(|since| since + DAY_S);
        let mut given: Vec<&dyn ToSql> = Vec::new();
        if !search.device.is_empty() {
            wanted.push("r.device = ?");
            given.push(&search.device);
        }
        if let Some(before) = &search.before {
            wanted.push("r.last < ?");
            given.push(before);
        }
        if let (Some(since), Some(until)) = (&search.since, &until) {
            wanted.push("r.began >= ? AND r.began < ?");
            given.extend([since as &dyn ToSql, until]);
        }
        for like in &likes {
            wanted.push(r"(r.title LIKE ? ESCAPE '\' OR r.summary LIKE ? ESCAPE '\' OR EXISTS (SELECT 1 FROM lines WHERE record = r.id AND text LIKE ? ESCAPE '\'))");
            given.extend([like as &dyn ToSql, like, like]);
        }
        given.push(&search.limit);
        let sql = format!(
            "SELECT r.*, (SELECT COUNT(*) FROM lines WHERE record = r.id) AS said, (SELECT text FROM lines WHERE record = r.id ORDER BY id LIMIT 1) AS first \
             FROM records r WHERE {} ORDER BY r.last DESC LIMIT ?",
            wanted.join(" AND ")
        );
        let found = db::rows(&self.open()?, &sql, params_from_iter(given), |row| Ok((head(row)?, row.get("said")?, row.get("first")?)))?;
        found
            .into_iter()
            .map(|((head, summary), said, first)| Ok(Found { head: Head { summary: loaded(&summary)?, ..head }, said, first }))
            .collect()
    }

    /// The day that begins at `since`, midnight where his phone is.
    pub fn day(&self, device: &str, since: f64) -> Result<Day> {
        let mut records = self.records(&Search { device, limit: -1, since: Some(since), ..Search::default() })?;
        records.sort_by(|a, b| a.head.began.total_cmp(&b.head.began));
        let db = self.open()?;
        let (chars, upto): (i64, i64) = db.query_row(
            "SELECT COALESCE(SUM(LENGTH(l.text)), 0) AS chars, COALESCE(MAX(l.id), 0) AS upto FROM records r JOIN lines l ON l.record = r.id \
             WHERE r.device = ? AND r.began >= ? AND r.began < ? AND l.kind <> 'song'",
            params![device, since, since + DAY_S],
            |row| Ok((row.get("chars")?, row.get("upto")?)),
        )?;
        let sql = "SELECT upto, at, summary FROM days WHERE device = ? AND since = ?";
        let account = |row: &Row<'_>| Ok((row.get::<_, i64>("upto")?, row.get::<_, f64>("at")?, row.get::<_, String>("summary")?));
        let row = db.query_row(sql, params![device, since], account).optional()?;
        drop(db);
        let worth = chars >= WORTH_CHARS;
        let stale = worth && upto > row.as_ref().map_or(0, |(upto, ..)| *upto);
        let summary = match row {
            Some((_, at, summary)) => {
                let Value::Object(mut account) = serde_json::from_str(&summary)? else { return Err(Error::NoObject) };
                account.insert("at".to_owned(), Value::from(at));
                Some(account)
            }
            None => None,
        };
        Ok(Day { records, summary, worth, stale })
    }

    /// The account of one day, written from `records` up to line `upto`; not kept when one of them has been forgotten meanwhile.
    pub fn keep_day(&self, device: &str, since: f64, upto: i64, summary: &Value, records: &[String], now: f64) -> Result<bool> {
        let mut db = self.open()?;
        let both = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let sql = format!("SELECT COUNT(*) FROM records WHERE id IN ({})", vec!["?"; records.len()].join(","));
        let there: i64 = both.query_row(&sql, params_from_iter(records), |row| row.get(0))?;
        if usize::try_from(there) != Ok(records.len()) {
            return Ok(false);
        }
        both.execute(
            "INSERT OR REPLACE INTO days VALUES (?,?,?,?,?)",
            params![device, since, upto, now, json_dumps(summary, false, false, false)],
        )?;
        both.commit()?;
        Ok(true)
    }

    /// What was said after line `after`, in every record: for the memory (`recall.py`).
    pub fn newer_lines(&self, after: i64, limit: i64) -> Result<Vec<Newer>> {
        let sql = "SELECT id, record, at, kind, text FROM lines WHERE id > ? AND kind <> 'song' ORDER BY id LIMIT ?";
        let line = |row: &Row<'_>| {
            Ok(Newer { id: row.get("id")?, record: row.get("record")?, at: row.get("at")?, kind: row.get("kind")?, text: row.get("text")? })
        };
        Ok(db::rows(&self.open()?, sql, [after, limit], line)?)
    }

    /// Takes a record away, and with it the account of its day.
    pub fn forget(&self, record: &str) -> Result<bool> {
        let mut db = self.open()?;
        let all = db.transaction()?;
        all.execute(
            "DELETE FROM days WHERE EXISTS (SELECT 1 FROM records r WHERE r.id = ? AND r.device = days.device AND r.began >= days.since AND r.began < days.since + ?)",
            params![record, DAY_S],
        )?;
        all.execute("DELETE FROM lines WHERE record = ?", [record])?;
        all.execute("DELETE FROM cards WHERE record = ?", [record])?;
        let gone = all.execute("DELETE FROM records WHERE id = ?", [record])?;
        all.commit()?;
        Ok(gone > 0)
    }
}
