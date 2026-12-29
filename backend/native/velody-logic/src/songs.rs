//! Songs heard before they are performed, from `backend/stage/songs.py`: what the ear says to the words, and what is known
//! of a recording without listening. Hearing, singing and keeping reach a process, a model or a file, and are the stage's.

use crate::py::{num, text, value};
use serde_json::{Map, Value, json};

/// `align.py` `AGREED`: the order that is enough for words that two hands have written alike.
const AGREED: f64 = 1.15;

/// What Python would fall over with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Key,
    Type,
    Memory,
}

pub type Result<T, E = Fault> = std::result::Result<T, E>;
type Object = Map<String, Value>;

fn field<'a>(of: &'a Object, key: &str) -> Result<&'a Value> {
    of.get(key).ok_or(Fault::Key)
}

fn line(of: &Value) -> Result<&Object> {
    of.as_object().ok_or(Fault::Type)
}

/// The lines as the ear is asked for them: `t_ms` becomes `t` in seconds.
pub fn known(words: &[Value]) -> Result<Vec<Value>> {
    words
        .iter()
        .map(|word| {
            let word = line(word)?;
            let mut out = Map::new();
            out.insert("text".to_owned(), field(word, "text")?.clone());
            if let Some(t_ms) = word.get("t_ms").filter(|v| !v.is_null()) {
                out.insert("t".to_owned(), json!(value::number(t_ms).ok_or(Fault::Type)? / 1000.0));
            }
            Ok(Value::Object(out))
        })
        .collect()
}

fn confirmed_by_two(check: &Object) -> bool {
    check.get("confirmed").is_some_and(value::truthy)
}

/// What the ear says when it has judged and says no; `None` when it is away, cannot read the letters, or says yes.
fn judged_unfit(heard: &Object) -> bool {
    heard.get("fits").is_some_and(|fits| !fits.is_null() && !value::truthy(fits))
}

/// Whether the ear refused words of one hand only by its stricter bar: by what is enough for two hands they pass, so two
/// hands may still bring the same.
pub fn doubted(check: &Object, heard: &Object) -> Result<bool> {
    if !judged_unfit(heard) {
        return Ok(false);
    }
    Ok(value::number(field(heard, "order")?).ok_or(Fault::Type)? >= AGREED && !confirmed_by_two(check))
}

/// Whether the ear has heard that these are not the words, whoever wrote them. It says nothing when it is away, or
/// cannot read their letters; words of one hand it may only have doubted (`doubted`).
pub fn refused(check: &Object, heard: &Object) -> Result<bool> {
    Ok(judged_unfit(heard) && !doubted(check, heard)?)
}

/// Of the words nobody confirms, the place of those that came nearest to being what is sung: what the ear only doubted
/// over what it could not judge over what it refused outright, then by the hands that wrote them. Of equals the first.
pub fn likeliest<'a>(unsure: impl IntoIterator<Item = (&'a Object, &'a Object)>) -> Result<Option<usize>> {
    let mut best: Option<((u8, f64, bool), usize)> = None;
    for (index, (check, heard)) in unsure.into_iter().enumerate() {
        let (kind, order) = if doubted(check, heard)? {
            let order = heard.get("order").filter(|v| value::truthy(v));
            (2, order.map_or(Ok(0.0), |v| value::number(v).ok_or(Fault::Type))?)
        } else if heard.get("fits").is_none_or(Value::is_null) {
            (1, 0.0)
        } else {
            (0, 0.0)
        };
        let rank = (kind, order, confirmed_by_two(check));
        if best.is_none_or(|(best, _)| rank > best) {
            best = Some((rank, index));
        }
    }
    Ok(best.map(|(_, index)| index))
}

/// What speaks for these lyrics, and what the ear says to them.
pub fn said(check: &Object, heard: &Object) -> Result<String> {
    let two = |v: &Value| value::number(v).map(|v| num::fixed(v, 2)).ok_or(Fault::Type);
    let ear = match heard.get("order").filter(|v| value::truthy(v)) {
        Some(order) => format!("ear {}", two(order)?),
        None => "ear cannot tell".to_owned(),
    };
    let alike = match check.get("agreement").filter(|v| value::truthy(v)) {
        Some(agreement) => format!(" (agreement {})", two(agreement)?),
        None => String::new(),
    };
    let by = match check.get("by") {
        Some(Value::Array(names)) => names.iter().map(|name| name.as_str().ok_or(Fault::Type)).collect::<Result<Vec<_>>>()?.join(" + "),
        Some(_) => return Err(Fault::Type),
        None => "an unknown source".to_owned(),
    };
    Ok(format!("{by}{alike} + {ear}"))
}

/// What is known of a recording without listening: the lines at the times they came with, and no beat. `length_known`
/// tells whether the duration is that of the recording; otherwise it is made up, and nothing may be kept by it.
pub fn unheard(track: &Object, known: &[Value]) -> Result<Object> {
    let given = match track.get("duration_ms").filter(|v| value::truthy(v)) {
        Some(ms) => value::number(ms).ok_or(Fault::Type)? / 1000.0,
        None => 0.0,
    };
    let duration = match known.last() {
        _ if given != 0.0 => given,
        Some(last) => match line(last)?.get("t") {
            Some(t) => value::number(t).ok_or(Fault::Type)? + 10.0,
            None => 240.0,
        },
        None => 240.0,
    };
    let mut lines = Vec::new();
    if known.iter().all(|l| l.get("t").is_some()) {
        for (n, l) in known.iter().enumerate() {
            let l = line(l)?;
            let words = field(l, "text")?.as_str().ok_or(Fault::Type)?;
            let size = words.chars().filter(|c| !text::is_space(*c)).count();
            let given = field(l, "t")?;
            let t = value::number(given).ok_or(Fault::Type)?;
            let next = match n.checked_add(1).and_then(|next| known.get(next)) {
                Some(next) => value::number(field(line(next)?, "t")?).ok_or(Fault::Type)?,
                None => duration,
            };
            let end = next.min(t + 0.35 * size as f64 + 1.0);
            if size > 0 && end > t {
                let chars: Vec<f64> = (0..size).map(|i| t + (end - t) * 0.85 * i as f64 / size as f64).collect();
                lines.push(json!({"n": n, "t": given, "end": end, "text": words, "chars": chars}));
            }
        }
    }
    // Python holds a number for every second of it: of a song of thirty years it cannot
    if duration > 1e9 {
        return Err(Fault::Memory);
    }
    let whole = i64::try_from(num::trunc(duration).map_err(|_nan| Fault::Type)?).map_err(|_beyond| Fault::Memory)?;
    let level = Value::Array(vec![json!(0.6); usize::try_from(whole).unwrap_or(0)]);
    let sections: Vec<Value> = (0..whole.saturating_sub(10).max(1)).step_by(25).map(|t| json!(t as f64)).collect();
    let mut beats = Map::new();
    for (name, v) in [
        ("tempo", json!(0)),
        ("beats", json!([])),
        ("downbeats", json!([])),
        ("downbeatPhase", json!(0)),
        ("fps", json!(1)),
        ("duration", json!(duration)),
        ("length_known", json!(track.get("duration_ms").is_some_and(value::truthy))),
        ("sections", Value::Array(sections)),
    ] {
        beats.insert(name.to_owned(), v);
    }
    for name in ["rms", "energy", "bass", "mid", "high", "onset", "vocal"] {
        beats.insert(name.to_owned(), level.clone());
    }
    let mut out = Map::new();
    out.insert("beats".to_owned(), Value::Object(beats));
    out.insert("lines".to_owned(), Value::Array(lines));
    Ok(out)
}

/// Whether the ear has confirmed these words; when the ear is away but they came confirmed, at the times they came with,
/// and `heard` is given those lines.
pub fn confirmed(track: &Object, words: &[Value], check: &Object, heard: &mut Object) -> Result<bool> {
    if heard.get("fits").is_none_or(Value::is_null) && confirmed_by_two(check) {
        let lines = unheard(track, &known(words)?)?.remove("lines").ok_or(Fault::Key)?;
        let any = value::truthy(&lines);
        heard.insert("lines".to_owned(), lines);
        return Ok(any);
    }
    if !heard.get("fits").is_some_and(value::truthy) {
        return Ok(false);
    }
    Ok(value::truthy(field(heard, "lines")?))
}

/// The lines to be sung, each with the number of the verse or chorus it stands in.
pub fn written_lines(lyrics: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut part: i64 = -1;
    for row in text::splitlines(lyrics) {
        let row = text::strip(&row);
        if row.starts_with('[') {
            part = part.saturating_add(1);
        } else if !row.is_empty() {
            out.push(json!({"text": row, "part": part.max(0)}));
        }
    }
    out
}
