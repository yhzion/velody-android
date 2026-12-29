//! What he asks of the songs while they play, from `backend/stage/wishes.py`: what holds after one more wish, and how the
//! Korean under a foreign song is asked for and read. The file and the translators are the stage's.

use crate::py::re::{Flags, Re, ReError};
use crate::py::{num, text, value};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

/// So many wishes for the looks are heeded, the last ones.
const KEPT: usize = 4;
/// The smallest and the largest that the words become, two wishes away from the usual.
const SMALLEST: f64 = 0.6;
const LARGEST: f64 = 1.9;
/// So long after his last wish words of the smallest or largest size are the usual ones again: that far one only goes when
/// trying.
const TRIED_S: f64 = 3.0 * 3600.0;

/// What Python would fall over with.
#[derive(Debug)]
pub enum Fault {
    Type,
    Attribute,
    Pattern(ReError),
}

impl From<ReError> for Fault {
    fn from(why: ReError) -> Self {
        Self::Pattern(why)
    }
}

pub type Result<T, E = Fault> = std::result::Result<T, E>;
type Object = Map<String, Value>;

/// `{"translation", "looks", "size", "color"}`, as at first.
pub fn usual() -> Object {
    let mut out = Map::new();
    out.insert("translation".to_owned(), false.into());
    out.insert("looks".to_owned(), json!([]));
    out.insert("size".to_owned(), json!(1.0));
    out.insert("color".to_owned(), Value::Null);
    out
}

/// What holds for a device, out of all that is kept (`of`).
pub fn of(all: &Value, device: &str, now: f64) -> Result<Object> {
    let empty = Map::new();
    let kept = match all.as_object().ok_or(Fault::Attribute)?.get(device) {
        Some(kept) => kept.as_object().ok_or(Fault::Attribute)?,
        None => &empty,
    };
    let mut wishes = usual();
    for (key, held) in &mut wishes {
        if let Some(said) = kept.get(key) {
            held.clone_from(said);
        }
    }
    let size = wishes.get("size").and_then(value::number).ok_or(Fault::Type)?;
    if !(SMALLEST < size && size < LARGEST) {
        let at = kept.get("at").map_or(Some(0.0), value::number).ok_or(Fault::Type)?;
        if now - at > TRIED_S {
            wishes.insert("size".to_owned(), json!(1.0));
        }
    }
    Ok(wishes)
}

/// One more wish on what holds (`add`): what holds from now on, and what of it cannot be done. `held` is [`of`] the device,
/// or [`usual`] when the wish asks for that first.
pub fn add(mut held: Object, wish: &Object) -> Result<(Object, Vec<String>)> {
    let mut cannot = Vec::new();
    if let Some(translation) = wish.get("translation").filter(|v| !v.is_null()) {
        held.insert("translation".to_owned(), (*translation == Value::Bool(true)).into());
    }
    if let Some(letters) = wish.get("letters").filter(|v| value::truthy(v)) {
        let old = held.get("size").and_then(value::number).ok_or(Fault::Type)?;
        let back = letters == "usual";
        let size = if back { 1.0 } else { (old * if letters == "larger" { 1.4 } else { 0.7 }).clamp(SMALLEST, LARGEST) };
        if size == old && !back {
            cannot.push(
                if letters == "larger" {
                    "글자는 이미 가장 커서 더 키울 수 없다"
                } else {
                    "글자는 이미 가장 작아서 더 줄일 수 없다"
                }
                .to_owned(),
            );
        }
        held.insert("size".to_owned(), json!(size));
    }
    if let Some(color) = wish.get("color").filter(|v| value::truthy(v)) {
        held.insert("color".to_owned(), if color == "usual" { Value::Null } else { color.clone() });
    }
    if let Some(words) = wish.get("text").filter(|v| value::truthy(v)) {
        let mut looks = held.get("looks").and_then(Value::as_array).ok_or(Fault::Type)?.clone();
        looks.push(words.clone());
        looks.drain(..looks.len().saturating_sub(KEPT));
        held.insert("looks".to_owned(), Value::Array(looks));
    }
    Ok((held, cannot))
}

/// The wishes for the looks, as every hand gets them.
pub fn asked(looks: &[String]) -> String {
    if looks.is_empty() {
        return String::new();
    }
    let listed: Vec<String> = looks.iter().map(|words| format!("- {words}")).collect();
    format!(
        "The person watching has asked for this while the songs play. It goes before everything said above about looks; where two contradict each other, the later one counts:\n{}",
        listed.join("\n")
    )
}

// ------------------------------------------------------------------ Korean

static HANGUL: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new("[가-힣]", Flags::EMPTY));
static ROW: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"\s*(\d+)\s*\|\s*(.+?)\s*$", Flags::EMPTY));
static NO_WORD: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"\W", Flags::EMPTY));

fn compiled(re: &'static Result<Re, ReError>) -> Result<&'static Re> {
    re.as_ref().map_err(|why| Fault::Pattern(why.clone()))
}

pub fn hangul(words: &str) -> Result<bool> {
    Ok(compiled(&HANGUL)?.search(words)?.is_some())
}

/// A line that wants Korean under it.
fn foreign(words: &str) -> Result<bool> {
    Ok(!hangul(words)? && words.chars().any(|c| text::isalpha(c.encode_utf8(&mut [0; 4]))))
}

/// The numbers of the foreign lines, those from line `start` on first.
pub fn wanted(lines: &[(i64, String)], start: i64) -> Result<Vec<i64>> {
    let mut wanted = Vec::new();
    for (n, words) in lines {
        if foreign(words)? {
            wanted.push(*n);
        }
    }
    let (mut first, then): (Vec<i64>, Vec<i64>) = wanted.into_iter().partition(|n| *n >= start);
    first.extend(then);
    Ok(first)
}

/// What a translator is asked: the whole song, so that it is of one piece.
pub fn prompt(song: &Value, lines: &[(i64, String)], wanted: &[i64]) -> String {
    let words: Vec<String> = lines.iter().map(|(n, line)| format!("{n}|{line}")).collect();
    let numbers: Vec<String> = wanted.iter().map(i64::to_string).collect();
    format!(
        "The song: {}\n\n{}\n\nIt is playing; the first number asked for is sung now. Give the lines {}, in this order.",
        num::json_dumps(song, false, false, false),
        words.join("\n"),
        numbers.join(", ")
    )
}

/// One row of an answer, `number|Korean`; `None` when it is none.
pub fn row(said: &str) -> Result<Option<(i64, String)>> {
    let Some(found) = compiled(&ROW)?.match_(said)? else { return Ok(None) };
    let (Some(n), Some(korean)) = (found.group(1), found.group(2)) else { return Ok(None) };
    // a number that no line of a song has is as good as any other
    let n = num::int_of(n).ok().and_then(|n| i64::try_from(n).ok()).unwrap_or(i64::MAX);
    Ok(Some((n, korean.to_owned())))
}

/// Under what a line is remembered, so that what is sung again reads the same again.
pub fn sung_again(words: &str) -> Result<String> {
    Ok(compiled(&NO_WORD)?.sub("", &text::lower(words))?)
}
