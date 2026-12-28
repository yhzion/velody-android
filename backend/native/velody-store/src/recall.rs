//! What was said some time ago, found by what it means, from `backend/recall.py`. `memory.rs` keeps the facts about him, of which
//! the mind is given the surest; here they are all found, and everything else: what he and Velody have said to each other, what was
//! said around him (`support_store.rs`) and the minutes of it.
//!
//! The words themselves are kept, not somebody's account of them, and a question finds the ones that mean the same. The index is
//! made from the two stores and holds nothing of its own: what is forgotten there is gone here with the next question. Without the
//! senses the letters are compared, which finds half as much.

use crate::memory::{begin, commit};
use crate::{Error, Result, db};
use rusqlite::{Row, params};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use velody_logic::py::{date::strftime_system, text};
use velody_logic::recall::{self, Minutes};

/// So many new pieces are read in one go.
const AT_ONCE: usize = 256;

/// Why the senses gave no numbers for a sentence.
#[derive(Debug)]
pub enum NoMeaning {
    /// They are away, or what they say cannot be read: the letters must do.
    Letters(String),
    Failed(String),
}

/// What was said that may answer a question.
#[derive(Debug, Serialize)]
pub struct Found {
    pub when: String,
    pub what: &'static str,
    pub words: String,
}

pub struct Recall {
    memory_db: PathBuf,
    support_db: PathBuf,
    path: PathBuf,
    minutes: Minutes,
    /// One search at a time: two would read the same new pieces.
    searching: Mutex<()>,
}

/// key -> (when, words)
type Piece = (String, (f64, String));

/// The rows of one of the two stores; none when it is not there or was never written to.
fn rows<T>(path: &Path, sql: &str, take: impl FnMut(&Row<'_>) -> rusqlite::Result<T>) -> Result<Vec<T>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let db = db::read_only(path, Duration::from_secs(5))?;
    db::rows(&db, sql, [], take).or_else(|error| {
        let error = Error::from(error);
        if error.as_python().0 != "OperationalError" {
            return Err(error);
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        tracing::warn!(target: "velody.recall", "nothing to read in {name}: {error}");
        Ok(Vec::new())
    })
}

/// Whether the kept vectors make one table of numbers, as `numpy` wants them.
fn stack(vectors: &[Vec<u8>]) -> bool {
    vectors.first().is_some_and(|first| first.len().is_multiple_of(4) && vectors.iter().all(|one| one.len() == first.len()))
}

/// How the vectors of the pieces and that of the question go together; `None` when they are not of one length.
fn scores(vectors: &[Vec<u8>], question: &[f32]) -> Option<Vec<f32>> {
    let width = question.len().checked_mul(4)?;
    vectors
        .iter()
        .map(|vector| {
            (vector.len() == width).then(|| {
                let numbers = vector.as_chunks::<4>().0.iter().map(|bytes| f32::from_le_bytes(*bytes));
                numbers.zip(question).fold(0.0, |sum, (one, other)| sum + one * other)
            })
        })
        .collect()
}

impl Recall {
    pub fn new(memory_db: impl Into<PathBuf>, support_db: impl Into<PathBuf>, path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        db::make_parent(&path)?;
        db::touch_private(&path)?;
        db::connect(&path)?
            .execute_batch("CREATE TABLE IF NOT EXISTS vectors (key TEXT PRIMARY KEY, of TEXT NOT NULL, vector BLOB NOT NULL)")?;
        let minutes = Minutes::load().map_err(Error::Rules)?;
        Ok(Self { memory_db: memory_db.into(), support_db: support_db.into(), path, minutes, searching: Mutex::new(()) })
    }

    /// All there is to find.
    fn pieces(&self) -> Result<Vec<Piece>> {
        let sql = "SELECT id, ts, role, text FROM turns WHERE role IN ('user', 'assistant') ORDER BY id";
        let turns: Vec<(i64, f64, String, String)> =
            rows(&self.memory_db, sql, |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?;
        let mut found = recall::talks(turns.iter().map(|(id, at, who, said)| (*id, *at, who.as_str(), said.as_str()))).0;
        let sql = "SELECT key, value, evidence, updated_ts FROM facts";
        found.extend(rows(&self.memory_db, sql, |row| {
            let (key, value, evidence): (String, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
            Ok((format!("fact/{key}"), (row.get(3)?, recall::fact(&key, &value, &evidence))))
        })?);
        let sql = "SELECT id, record, at, text FROM lines WHERE kind <> 'song' ORDER BY record, id";
        let lines: Vec<(i64, String, f64, String)> =
            rows(&self.support_db, sql, |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?;
        found.extend(recall::heard(lines.iter().map(|(id, record, at, said)| (*id, record.as_str(), *at, said.as_str()))).0);
        let sql = "SELECT id, began, title, summary FROM records WHERE summary <> ''";
        let records: Vec<(String, f64, String, String)> =
            rows(&self.support_db, sql, |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?;
        for (record, began, title, summary) in records {
            found.push((format!("notes/{record}"), (began, self.minutes.notes(&title, &summary)?)));
        }
        Ok(found)
    }

    /// One vector for each piece, as kept. Only what is new or has changed is asked for; `Ok(Err(..))`: it could not be, and the
    /// index is as before.
    fn vectors<R: AsRef<[f32]>>(
        &self,
        pieces: &[Piece],
        mean: &mut impl FnMut(&[&str], bool, f64) -> std::result::Result<Vec<R>, NoMeaning>,
    ) -> Result<std::result::Result<Vec<Vec<u8>>, NoMeaning>> {
        let marks: Vec<String> = pieces.iter().map(|(_, (_, words))| recall::mark(words)).collect();
        let index = db::connect(&self.path)?;
        let mut known: HashMap<String, (String, Vec<u8>)> =
            db::rows(&index, "SELECT key, of, vector FROM vectors", [], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?
                .into_iter()
                .collect();
        let there: HashSet<&str> = pieces.iter().map(|(key, _)| key.as_str()).collect();
        begin(&index)?;
        for gone in known.keys().filter(|key| !there.contains(key.as_str())) {
            index.execute("DELETE FROM vectors WHERE key = ?", [gone])?;
        }
        let new: Vec<(&str, &str, &str)> = pieces
            .iter()
            .zip(&marks)
            .filter(|((key, _), mark)| known.get(key).is_none_or(|(of, _)| of != *mark))
            .map(|((key, (_, words)), mark)| (key.as_str(), words.as_str(), mark.as_str()))
            .collect();
        for some in new.chunks(AT_ONCE) {
            let words: Vec<&str> = some.iter().map(|(_, words, _)| *words).collect();
            let found = match mean(&words, false, 30.0) {
                Ok(found) if found.len() == some.len() => found,
                Ok(_) => return Ok(Err(NoMeaning::Letters("the senses answered for another number of sentences".to_owned()))),
                Err(why) => return Ok(Err(why)),
            };
            for ((key, _, mark), vector) in some.iter().zip(found) {
                let bytes: Vec<u8> = vector.as_ref().iter().flat_map(|one| one.to_le_bytes()).collect();
                index.execute("INSERT OR REPLACE INTO vectors VALUES (?,?,?)", params![key, mark, bytes])?;
                known.insert((*key).to_owned(), ((*mark).to_owned(), bytes));
            }
        }
        commit(&index)?;
        Ok(Ok(pieces.iter().filter_map(|(key, _)| known.remove(key)).map(|(_, vector)| vector).collect()))
    }

    /// What was said that may answer `question`, at most `most` of them, the best first, and then the facts about him that come
    /// closest. `before`: nothing newer than that, which stands in the present talk anyway. `mean` gives one vector for each
    /// sentence: whether it is a question, and in how many seconds at most.
    pub fn find<R: AsRef<[f32]>>(
        &self,
        question: &str,
        most: usize,
        before: Option<f64>,
        mut mean: impl FnMut(&[&str], bool, f64) -> std::result::Result<Vec<R>, NoMeaning>,
    ) -> Result<Vec<Found>> {
        let _searching = self.searching.lock().unwrap_or_else(PoisonError::into_inner);
        let mut pieces = self.pieces()?;
        pieces.retain(|(_, (_, words))| words.chars().nth(5).is_some());
        if pieces.is_empty() || text::strip(question).is_empty() {
            return Ok(Vec::new());
        }
        let began = Instant::now();
        let by_meaning = match self.vectors(&pieces, &mut mean)? {
            Err(why) => Err(why),
            Ok(vectors) if !stack(&vectors) => Err(NoMeaning::Letters("the kept vectors are not of one length".to_owned())),
            Ok(vectors) => mean(&[question], true, 3.0).and_then(|asked| {
                let asked = asked.first().ok_or_else(|| NoMeaning::Failed("the senses answered nothing".to_owned()))?;
                scores(&vectors, asked.as_ref()).ok_or_else(|| NoMeaning::Letters("the vectors are not of one length".to_owned()))
            }),
        };
        let scores = match by_meaning {
            Ok(scores) => scores,
            Err(NoMeaning::Failed(why)) => return Err(Error::Asked(why)),
            Err(NoMeaning::Letters(why)) => {
                tracing::warn!(target: "velody.recall", "the letters must do: {why}");
                let mut scores = recall::by_letters(question, pieces.iter().map(|(_, (_, words))| words.as_str()));
                for score in &mut scores {
                    if *score <= 0.0 {
                        *score = f32::NEG_INFINITY;
                    }
                }
                scores
            }
        };
        let ranked: Vec<&Piece> = recall::ranked(&scores)
            .into_iter()
            .filter_map(|place| pieces.get(place))
            .filter(|(_, (at, _))| before.is_none_or(|before| *at < before))
            .collect();
        let keys: Vec<&str> = ranked.iter().map(|(key, _)| key.as_str()).collect();
        let told = recall::told(&keys, most);
        tracing::info!(target: "velody.recall", "recall among {} pieces in {:.2} s", pieces.len(), began.elapsed().as_secs_f64());
        told.into_iter()
            .filter_map(|key| ranked.iter().find(|(one, _)| one == key))
            .map(|(key, (at, words))| {
                Ok(Found { when: strftime_system("%Y-%m-%d %H:%M", *at)?, what: recall::what(key), words: words.clone() })
            })
            .collect()
    }
}
