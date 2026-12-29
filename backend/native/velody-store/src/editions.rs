//! The private ledger of premium stages, from `backend/stage/editions.py`: who does what in one performance of a song, how that is
//! known, and which package may be played. It shares its file with the song library.
//!
//! What was reviewed is held by its digest: this revision of the manifest, this package, this renderer, these rules, these
//! measurements, this one time. Any other content needs a review of its own, and only `approve` lets a package on stage. Once the
//! package fails, what was approved before stays withdrawn.

use crate::{Error, Result, db};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use velody_logic::answer::reader::Json as Python;
use velody_logic::dance_review;
use velody_logic::editions::{self as rules, Manifest, Review, Revision, Window};
use velody_logic::py::value;

/// Of the rules of this ledger, one more whenever they change; those of the comparison have a number of their own.
const RULES: u32 = 2;
/// It and all that it imports draw the stage.
const PLAYER: &str = "take.js";

const SCHEMA: &str = r"
CREATE TABLE IF NOT EXISTS premium_editions (
        recording TEXT NOT NULL, edition TEXT NOT NULL, revision INTEGER NOT NULL, digest TEXT NOT NULL,
        manifest TEXT NOT NULL, saved REAL NOT NULL, PRIMARY KEY (recording, edition, revision));
CREATE TABLE IF NOT EXISTS premium_packages (digest TEXT PRIMARY KEY, package TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS premium_reviews (
        id INTEGER PRIMARY KEY, recording TEXT NOT NULL, edition TEXT NOT NULL, revision INTEGER NOT NULL, digest TEXT NOT NULL,
        manifest TEXT NOT NULL, reference TEXT NOT NULL, rendered TEXT NOT NULL, package TEXT NOT NULL, renderer TEXT NOT NULL,
        ruleset TEXT NOT NULL, verdict TEXT NOT NULL, result TEXT NOT NULL, reviewed REAL NOT NULL);
CREATE TABLE IF NOT EXISTS premium_approvals (
        id INTEGER PRIMARY KEY, recording TEXT NOT NULL, edition TEXT NOT NULL, digest TEXT NOT NULL, approved REAL NOT NULL);
";

/// What stands between an edition and the stage: of the `evidence`, the `review` or the `approval`.
#[derive(Debug, Serialize)]
pub struct Missing {
    pub stage: &'static str,
    pub rule: String,
    pub what: String,
    #[serde(flatten)]
    pub time: Option<Window>,
}

impl Missing {
    fn new(stage: &'static str, rule: &str, what: String) -> Self {
        Self { stage, rule: rule.to_owned(), what, time: None }
    }
}

/// What the comparison of two rehearsals (`dance_review.py`) has judged.
pub struct Compared {
    pub verdict: String,
    pub issues: Vec<Value>,
    pub measures: Vec<Value>,
}

/// `dance_review.compare`, as [`Ledger::review`] takes it. It refuses nothing: what it cannot read is an issue of the judgement.
#[must_use]
pub fn compare(reference: &Value, rendered: &Value) -> Compared {
    let judged = dance_review::compare(&Python::of(reference), &Python::of(rendered));
    let Ok(Value::Object(mut judged)) = serde_json::to_value(judged) else {
        // A judgement of texts, whole numbers and finite fractions is always JSON.
        return Compared { verdict: "incomplete".to_owned(), issues: Vec::new(), measures: Vec::new() };
    };
    let verdict = judged.get("verdict").and_then(Value::as_str).unwrap_or("incomplete").to_owned();
    let mut list = |key: &str| match judged.remove(key) {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    };
    Compared { verdict, issues: list("issues"), measures: list("measures") }
}

/// The ledger file, the code that draws the stage, and the rule number of the comparison.
pub struct Ledger {
    path: PathBuf,
    web: PathBuf,
    comparison: u32,
}

/// (revision, manifest) of what is known now; the revision's digest is that of the manifest's text.
fn current(db: &Connection, recording: &str, edition: &str) -> rusqlite::Result<Option<(Revision, String)>> {
    db.query_row(
        "SELECT revision, digest, manifest FROM premium_editions WHERE recording=? AND edition=? ORDER BY revision DESC LIMIT 1",
        [recording, edition],
        |row| Ok((Revision { revision: row.get(0)?, digest: row.get(1)? }, row.get(2)?)),
    )
    .optional()
}

fn read(text: &str) -> Result<Value> {
    Ok(serde_json::from_str(text)?)
}

fn manifest(text: &str) -> Result<Manifest> {
    Ok(serde_json::from_str(text)?)
}

impl Ledger {
    /// The ledger at `path` for the stage whose code lies in `web`; `comparison` is `dance_review.RULESET`.
    pub fn new(path: &Path, web: &Path, comparison: u32) -> Self {
        Self { path: path.to_owned(), web: web.to_owned(), comparison }
    }

    fn open(&self) -> Result<Connection> {
        let db = db::private(&self.path)?;
        db.execute_batch(SCHEMA)?;
        Ok(db)
    }

    /// The digest of the code that draws, which a rehearsal writes into its measurements as "renderer".
    pub fn renderer(&self) -> Result<String> {
        // The worker, WASM, styles and page overlays affect the measured result without being imported by the player.
        let mut files = BTreeSet::from([PLAYER.to_owned()]);
        for entry in fs::read_dir(&self.web)? {
            if let Ok(name) = entry?.file_name().into_string()
                && Path::new(&name).extension().is_some_and(|e| ["js", "css", "html", "wasm", "webp"].iter().any(|known| e == *known))
            {
                files.insert(name);
            }
        }
        if let Ok(dances) = fs::read_dir(self.web.join("dance")) {
            for entry in dances {
                if let Ok(name) = entry?.file_name().into_string()
                    && name.ends_with(".json")
                {
                    files.insert(format!("dance/{name}"));
                }
            }
        }
        let mut marks = Vec::with_capacity(files.len());
        for name in files {
            let mark = rules::sha(&fs::read(self.web.join(&name))?);
            marks.push((name, mark));
        }
        Ok(rules::renderer(marks)?)
    }

    fn ruleset(&self) -> String {
        format!("{RULES}.{}", self.comparison)
    }

    /// Keeps the manifest as the next revision. The same content again is no new revision. A new one needs a new review, even when
    /// it goes back to what was approved before.
    pub fn save(&self, content: &Value, now: f64) -> Result<Revision> {
        let text = rules::strict(content)?;
        let m = rules::check(&read(&text)?)?;
        let (recording, edition) = m.key();
        let mark = rules::sha(text.as_bytes());
        let mut db = self.open()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = current(&write, recording, edition)?;
        let next = rules::next_revision(before.as_ref().map(|(revision, _)| revision), mark);
        if before.is_none_or(|(revision, _)| revision.digest != next.digest) {
            write.execute(
                "INSERT INTO premium_editions VALUES (?, ?, ?, ?, ?, ?)",
                params![recording, edition, next.revision, next.digest, text, now],
            )?;
        }
        write.commit()?;
        Ok(next)
    }

    /// The manifest as it was saved last.
    pub fn load(&self, recording: &str, edition: &str) -> Result<Option<Value>> {
        current(&self.open()?, recording, edition)?.map(|(_, text)| read(&text)).transpose()
    }

    /// The manifest and the digest of the package of a review that passed and still holds; a `ValueError` tells why it does not.
    fn standing(&self, db: &Connection, recording: &str, edition: &str, review: &str) -> Result<(Value, String)> {
        let now = current(db, recording, edition)?;
        let row = db
            .query_row(
                "SELECT id, verdict, revision, manifest, package, renderer, ruleset FROM premium_reviews WHERE recording=? AND edition=? AND digest=?",
                [recording, edition, review],
                |row| {
                    let review = Review {
                        verdict: row.get(1)?,
                        revision: row.get(2)?,
                        manifest: row.get(3)?,
                        package: row.get(4)?,
                        renderer: row.get(5)?,
                        ruleset: row.get(6)?,
                    };
                    Ok((row.get::<_, i64>(0)?, review))
                },
            )
            .optional()?;
        let serial = row.as_ref().map_or(0, |(serial, _)| *serial);
        let package = rules::standing::<Error>(
            now.as_ref().map(|(revision, _)| revision),
            row.as_ref().map(|(_, review)| review),
            || self.renderer(),
            &self.ruleset(),
            // The same package may have been measured again, and worse. If it passes after that, it is the later review that needs
            // the operator's word.
            |held| {
                Ok(db
                    .query_row(
                        "SELECT verdict FROM premium_reviews WHERE recording=? AND edition=? AND revision=? AND package=? AND renderer=? AND ruleset=?
                          AND id>? AND verdict<>'pass' LIMIT 1",
                        params![recording, edition, held.revision, held.package, held.renderer, held.ruleset, serial],
                        |row| row.get(0),
                    )
                    .optional()?)
            },
        )?;
        let text = now.as_ref().map_or("", |(_, text)| text);
        Ok((read(text)?, package.to_owned()))
    }

    /// What stands between this edition and the stage. A review is worth its time once nothing of the stage `evidence` is left; an
    /// empty list means that a package is approved and current.
    pub fn missing(&self, recording: &str, edition: &str) -> Result<Vec<Missing>> {
        let db = self.open()?;
        let Some((revision, text)) = current(&db, recording, edition)? else {
            return Ok(vec![Missing::new("evidence", "unknown_edition", format!("{recording} {edition}"))]);
        };
        let blockers = rules::blockers(&manifest(&text)?)?;
        if !blockers.is_empty() {
            return Ok(blockers
                .into_iter()
                .map(|b| Missing { stage: b.stage, rule: b.rule.to_owned(), what: b.what, time: b.time })
                .collect());
        }
        let approved: Option<String> = db
            .query_row(
                "SELECT digest FROM premium_approvals WHERE recording=? AND edition=? ORDER BY id DESC LIMIT 1",
                [recording, edition],
                |row| row.get(0),
            )
            .optional()?;
        let last: Option<(String, String, String)> = db
            .query_row(
                "SELECT digest, verdict, result FROM premium_reviews WHERE recording=? AND edition=? AND revision=? ORDER BY id DESC LIMIT 1",
                params![recording, edition, revision.revision],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((latest, verdict, result)) = last else {
            return Ok(vec![Missing::new("review", "not_reviewed", format!("revision {}", revision.revision))]);
        };
        let mut reason = String::new();
        for mark in approved.iter().chain([&latest]) {
            match self.standing(&db, recording, edition, mark) {
                Ok(_) if approved.as_ref() == Some(mark) => return Ok(Vec::new()),
                Ok(_) => return Ok(vec![Missing::new("approval", "not_approved", mark.clone())]),
                Err(Error::Value(why)) => reason = why,
                Err(Error::Json(why)) => reason = why.to_string(),
                Err(error) => return Err(error),
            }
        }
        drop(db);
        if verdict == "pass" {
            return Ok(vec![Missing::new("review", "stale_review", reason)]);
        }
        let result = read(&result)?;
        let issues = result.get("issues").and_then(Value::as_array).ok_or(Error::Key("issues"))?;
        let told = issues
            .iter()
            .map(|issue| {
                let of = |key: &'static str| issue.get(key).ok_or(Error::Key(key));
                let text = |key| of(key).map(value::str);
                let frame = of("frame")?.as_i64().ok_or_else(|| Error::Value("frame".to_owned()))?;
                let what = format!("{} {} {}", text("state")?, text("member")?, text("view")?);
                Ok(Missing {
                    stage: "review",
                    rule: format!("{}:{}", text("axis")?, text("rule")?),
                    what: velody_logic::py::text::strip(&what).to_owned(),
                    time: Some(Window { from: frame, till: frame.saturating_add(1) }),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(if told.is_empty() { vec![Missing::new("review", "not_passed", verdict)] } else { told })
    }

    /// Judges a package by the measurements of its rehearsal and keeps the judgement: `{"digest", "verdict", "issues", "measures",
    /// ...}`. `reference` and `rendered` are those of `compare`; besides, `reference["sources"]` names the sources it was measured
    /// from, and `rendered` has "package" (`digest` of the package), "renderer" (`renderer`) and `camera["aim"]`. A package that is
    /// malformed or does not belong to the manifest is a `ValueError`: there is nothing to judge.
    #[allow(clippy::too_many_arguments, reason = "the arguments of Python's review, with its comparison and its clock")]
    pub fn review(
        &self,
        recording: &str,
        edition: &str,
        reference: &Value,
        rendered: &Value,
        package: &Value,
        compare: impl FnOnce(&Value, &Value) -> Compared,
        now: impl FnOnce() -> f64,
    ) -> Result<Value> {
        let known = current(&self.open()?, recording, edition)?;
        let Some((revision, text)) = known else { return Err(Error::Value(format!("unknown edition: {recording} {edition}"))) };
        let m = manifest(&text)?;
        let text = rules::strict(package)?;
        let package = read(&text)?;
        let made = rules::unpacked(&package, &m)?;
        let mark = rules::sha(text.as_bytes());
        let drawn = self.renderer()?;
        let ruleset = self.ruleset();
        let mut issues = Vec::new();
        let mut issue = |found: rules::Finding<'_>| {
            issues.push(json!({"state": found.state, "axis": found.axis, "rule": found.rule, "section": "", "frame": found.frame,
                "member": found.member, "view": ""}));
        };
        for b in rules::blockers(&m)? {
            let frame = b.time.map_or(0, |time| time.from);
            issue(rules::Finding { state: "incomplete", axis: "evidence", rule: b.rule, frame, member: "" });
        }
        if let Err(why) = rules::bind(&m, reference, rendered, &made, &mark, &drawn, &mut issue) {
            tracing::info!("{recording} {edition}: measurements are not complete: {}", why.name());
            issue(rules::Finding { state: "incomplete", axis: "evidence", rule: "missing_or_invalid_measurement", frame: 0, member: "" });
        }
        let judged = compare(reference, rendered);
        issues.extend(judged.issues);
        let mut states = vec![judged.verdict.as_str()];
        for found in &issues {
            states.push(found.get("state").and_then(Value::as_str).ok_or(Error::Key("state"))?);
        }
        let verdict = ["redo", "incomplete", "review", "pass"].into_iter().find(|v| states.contains(v)).unwrap_or("incomplete");
        let passed = verdict == "pass";
        let (reference, rendered) =
            (rules::sha(rules::json(reference, true)?.as_bytes()), rules::sha(rules::json(rendered, true)?.as_bytes()));
        let mut result = Map::new();
        for (key, value) in [
            ("recording", json!(recording)),
            ("edition", json!(edition)),
            ("revision", json!(revision.revision)),
            ("manifest", json!(revision.digest)),
            ("package", json!(mark)),
            ("renderer", json!(drawn)),
            ("ruleset", json!(ruleset)),
            ("reference", json!(reference)),
            ("rendered", json!(rendered)),
            ("verdict", json!(verdict)),
            ("issues", Value::Array(issues)),
            ("measures", Value::Array(judged.measures)),
        ] {
            result.insert(key.to_owned(), value);
        }
        let mut db = self.open()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Its number is part of its digest: the same measurements again are another review, and no approval of an earlier one counts
        // for it.
        let serial: i64 = write.query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM premium_reviews", [], |row| row.get(0))?;
        result.insert("serial".to_owned(), json!(serial));
        let kept = rules::json(&Value::Object(result), true)?;
        let digest = rules::sha(kept.as_bytes());
        if passed {
            // What failed is never played, its digest is enough.
            write.execute("INSERT OR REPLACE INTO premium_packages VALUES (?, ?)", [&mark, &text])?;
        }
        write.execute(
            "INSERT INTO premium_reviews(id, recording, edition, revision, digest, manifest, reference, rendered, package, renderer, ruleset, verdict, result, reviewed)
                      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![serial, recording, edition, revision.revision, digest, revision.digest, reference, rendered, mark, drawn, ruleset, verdict, kept, now()],
        )?;
        write.commit()?;
        let mut told = Map::from_iter([("digest".to_owned(), Value::String(digest))]);
        if let Value::Object(kept) = read(&kept)? {
            told.extend(kept);
        }
        Ok(Value::Object(told))
    }

    /// The operator's own word for the review with this digest. Nothing in the program says it for him. A `ValueError` when it did
    /// not pass or is out of date.
    pub fn approve(&self, recording: &str, edition: &str, digest: &str, now: f64) -> Result<()> {
        let mut db = self.open()?;
        let write = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.standing(&write, recording, edition, digest)?;
        write.execute(
            "INSERT INTO premium_approvals(recording, edition, digest, approved) VALUES (?, ?, ?, ?)",
            params![recording, edition, digest, now],
        )?;
        write.commit()?;
        Ok(())
    }

    /// The package that was approved for this very recording, or nothing. Of several editions the one approved last, unless
    /// `track["edition"]` names one. The song plays without it, so whatever is wrong here is only noted.
    pub fn playable(&self, track: &Map<String, Value>) -> Option<Value> {
        let recording = track.get("id")?.as_str()?;
        let long = track.get("duration_ms").filter(|v| v.is_number())?.as_f64()?;
        if !self.path.is_file() {
            return None;
        }
        let edition = track.get("edition").filter(|v| !v.is_null());
        self.approved(recording, edition, long).unwrap_or_else(|why| {
            tracing::warn!("no premium stage: {why}");
            None
        })
    }

    fn approved(&self, recording: &str, edition: Option<&Value>, long: f64) -> Result<Option<Value>> {
        let db = self.open()?;
        let approvals = db::rows(
            &db,
            "SELECT edition, digest FROM premium_approvals
                                            WHERE id IN (SELECT MAX(id) FROM premium_approvals WHERE recording=? GROUP BY edition) ORDER BY id DESC",
            [recording],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )?;
        for (name, mark) in approvals {
            if edition.is_some_and(|wanted| wanted.as_str() != Some(&name)) {
                continue;
            }
            let (m, wanted) = match self.standing(&db, recording, &name, &mark) {
                Ok(held) => held,
                Err(Error::Value(why)) => {
                    tracing::info!("{recording} {name} is not played: {why}");
                    continue;
                }
                Err(error) => return Err(error),
            };
            let measured = m.get("recording").and_then(|r| r.get("duration_ms")).ok_or(Error::Key("duration_ms"))?;
            let measured = measured.as_i64().ok_or_else(|| Error::Value("the recording was not measured".to_owned()))?;
            if !rules::of_length(long, measured) {
                tracing::info!("{recording} {name} is not played: it is {long} ms long");
                continue;
            }
            let package: Option<String> =
                db.query_row("SELECT package FROM premium_packages WHERE digest=?", [&wanted], |row| row.get(0)).optional()?;
            if let Some(package) = package.filter(|package| rules::sha(package.as_bytes()) == wanted) {
                return Ok(Some(read(&package)?));
            }
            tracing::warn!("{recording} {name} is not played: its package is damaged");
        }
        Ok(None)
    }
}
