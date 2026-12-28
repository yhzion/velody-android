//! The cards above the screen, from `backend/stage/cards.py`: what a model or an answer has given, cut to what can be shown.

use crate::cues;
use crate::lookup::{self, Amounts};
use crate::py::{
    date::DateTime,
    num,
    re::{Flags, Re, ReError},
    text, value,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::LazyLock;

pub type Object = Map<String, Value>;

const FORMS: [&str; 7] = ["word", "photo", "gallery", "facts", "number", "list", "compare"];
/// Until the next one: he reads and sings along with it.
const STAYS_S: f64 = 600.0;
const WITH_BUTTONS_S: f64 = 40.0;
const ASKED_S: f64 = 45.0;

/// The first `most` letters, as far as words are whole; a first word that is longer is cut.
fn whole_words(words: &str, most: usize) -> &str {
    let head = words.char_indices().nth(most).map_or(words, |(end, _)| words.get(..end).unwrap_or(words));
    head.rsplit_once(' ').map_or(head, |(whole, _)| whole)
}

/// A text for a card. One that is too long ends with the last whole word.
pub fn cut(words: &str, most: usize) -> String {
    let words = text::split(words).join(" ");
    if text::len_chars(&words) <= most { words } else { format!("{}…", whole_words(&words, most.saturating_sub(1))) }
}

/// The same for what a model has written, which may be no text.
pub fn words(value: Option<&Value>, most: usize) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(words)) => cut(words, most),
        Some(other) => cut(&value::str(other), most),
    }
}

/// Lines for a card. What is too long ends with the last whole word.
pub fn kept(parts: &[String], most: usize) -> String {
    let (mut kept, mut left) = (Vec::new(), Some(most));
    for part in parts {
        let Some(room) = left else {
            break;
        };
        let long = text::len_chars(part);
        if long > room {
            if room > 1 {
                kept.push(Cow::Owned(format!("{}…", whole_words(part, room.saturating_sub(1)))));
            }
            break;
        }
        left = room.checked_sub(long.saturating_add(1));
        kept.push(Cow::Borrowed(part.as_str()));
    }
    kept.join("\n")
}

/// The object that a model has answered with, whatever stands around it.
pub fn json_in(answer: &str) -> Object {
    let found = answer.find('{').zip(answer.rfind('}')).and_then(|(from, to)| answer.get(from..=to));
    found.and_then(|json| serde_json::from_str(json).ok()).unwrap_or_default()
}

/// A picture that was found for a card.
#[derive(Deserialize)]
pub struct Photo {
    key: String,
    #[serde(default)]
    of: Option<String>,
    #[serde(default)]
    source: Option<String>,
}
#[derive(Serialize)]
struct Shown<'a> {
    key: &'a str,
    of: &'a str,
}
impl Photo {
    fn shown(&self) -> Shown<'_> {
        Shown { key: &self.key, of: self.of.as_deref().unwrap_or_default() }
    }
}

/// The names of where it is from, each once.
fn credited<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let mut once: Vec<&str> = Vec::new();
    for name in names {
        if !name.is_empty() && !once.contains(&name) {
            once.push(name);
        }
    }
    cut(&once.join(" · "), 60)
}

/// What a list holds. A model may write a text in its place: that is its letters, or the names in an object.
fn each(list: Option<&Value>) -> Result<Vec<Cow<'_, Value>>, NoList> {
    Ok(match list {
        Some(Value::Array(items)) => items.iter().map(Cow::Borrowed).collect(),
        Some(Value::String(letters)) => letters.chars().map(|c| Cow::Owned(Value::String(c.into()))).collect(),
        Some(Value::Object(named)) => named.keys().map(|name| Cow::Owned(Value::String(name.clone()))).collect(),
        Some(other) if value::truthy(other) => return Err(NoList),
        _ => Vec::new(),
    })
}

/// A number or `true` where a list belongs, or no number where one does: nothing of the answer counts then (`TypeError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoList;

/// What the model has filled in, as far as it can be shown; `None` when nothing of it can. `known`: the facts, in which a source
/// has to stand.
pub fn formed(raw: &Object, photos: &[Photo], known: &str) -> Result<Option<Value>, NoList> {
    #[derive(Serialize)]
    struct Side {
        name: String,
        points: Vec<String>,
    }
    let Some(asked) = raw.get("form").and_then(Value::as_str).filter(|form| FORMS.contains(form)) else { return Ok(None) };
    let lines = |list, most: usize| -> Result<Vec<String>, NoList> {
        Ok(each(list)?.iter().map(|line| words(Some(line), 60)).filter(|line| !line.is_empty()).take(most).collect())
    };
    let mut numbers: Vec<f64> = Vec::new();
    let mut pictures: Vec<&Photo> = Vec::new();
    for item in each(raw.get("photos"))? {
        if matches!(*item, Value::Array(_) | Value::Object(_)) {
            return Err(NoList);
        }
        let Some(n) = value::number(&item).filter(|n| !numbers.contains(n)) else {
            continue;
        };
        numbers.push(n);
        let at = value::int(&item).and_then(|n| usize::try_from(n.checked_sub(1)?).ok());
        pictures.extend(at.and_then(|at| photos.get(at)));
    }
    pictures.truncate(3);
    let mut facts: Vec<[String; 2]> = Vec::new();
    for pair in each(raw.get("facts"))? {
        if let Some([label, said]) = pair.as_array().map(Vec::as_slice) {
            facts.push([words(Some(label), 12), words(Some(said), 40)]);
        }
    }
    facts.retain(|[_, said]| !said.is_empty());
    facts.truncate(5);
    let items: Vec<String> = lines(raw.get("items"), 5)?;
    let sides: Vec<Side> = each(raw.get("sides"))?
        .iter()
        .filter_map(|side| side.as_object())
        .map(|side| Ok(Side { name: words(side.get("name"), 20), points: lines(side.get("points"), 4)? }))
        .collect::<Result<_, NoList>>()?;
    let (title, text, number) = (words(raw.get("title"), 40), words(raw.get("text"), 160), words(raw.get("number"), 16));

    let mut form = asked;
    if matches!(form, "photo" | "gallery") {
        form = match pictures.len() {
            0 if facts.len() > 1 => "facts",
            0 => "word",
            1 => "photo",
            _ => form,
        };
    }
    let whole = |side: &Side| !side.name.is_empty() && !side.points.is_empty();
    let empty = match form {
        "facts" => facts.is_empty(),
        "list" => items.is_empty(),
        "number" => number.is_empty(),
        "compare" => sides.len() != 2 || !sides.iter().all(whole),
        _ => false,
    };
    if empty {
        form = "word";
    }
    if title.is_empty() || form == "word" && text.is_empty() {
        return Ok(None);
    }
    let mut card = json!({"form": form, "title": title, "text": text});
    let mut put = |name: &str, what: Value| card.as_object_mut().map(|card| card.insert(name.to_owned(), what));
    let pictured = matches!(form, "photo" | "gallery");
    if pictured {
        let shown = if form == "photo" { 1 } else { 3 };
        put("photos", json!(pictures.iter().take(shown).map(|p| p.shown()).collect::<Vec<_>>()));
    }
    if matches!(form, "photo" | "facts") && !facts.is_empty() {
        facts.truncate(if form == "photo" { 3 } else { 5 });
        put("facts", json!(facts));
    }
    match form {
        "list" => drop(put("items", json!(items))),
        "compare" => drop(put("sides", json!(sides))),
        "number" => {
            put("number", json!(number));
            put("unit", json!(words(raw.get("unit"), 12)));
        }
        _ => {}
    }
    let source = raw.get("source").filter(|source| value::truthy(source)).map(value::str).unwrap_or_default();
    let named = source.split(',').map(text::strip).filter(|name| !name.is_empty() && known.contains(name)).take(2);
    put("source", json!(credited(named.chain(pictures.first().filter(|_| pictured).and_then(|p| p.source.as_deref())))));
    Ok(Some(card))
}

/// What an answer has put in words: what it said first, then what was added to it. A line of signs alone is not words.
pub fn said_in<'a>(patterns: &cues::Patterns, now: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Vec<String>, ReError> {
    static DRAWN: LazyLock<Result<Re, ReError>> =
        LazyLock::new(|| Re::new(r"<(svg|figure|img|canvas|video|iframe|table)\b|data-(material|day|say|film)\b", Flags::IGNORECASE));
    let drawn = DRAWN.as_ref().map_err(Clone::clone)?;
    let mut said = Vec::new();
    for (name, cue) in now {
        // drawn, not read
        if matches!(name.split('-').next(), Some("velody" | "world" | "main" | "aside" | "thing" | "choices")) {
            continue;
        }
        let op = cues::attr(patterns, cue, "op")?;
        if matches!(op.as_deref(), None | Some("" | "add" | "patch")) && drawn.search(cue)?.is_none() {
            said.extend(cues::lines(patterns, cue)?.into_iter().filter(|line| line.chars().any(text::is_alnum)));
        }
    }
    Ok(said)
}

/// What of an answer can be read while a song is on the stage, as a card. `photo`: the first that came with it.
pub fn popup(said: &[String], photo: Option<&Photo>) -> Option<Value> {
    let (first, more) = said.split_first()?;
    let (title, text) = (cut(first, 40), kept(more, 160));
    Some(match photo {
        Some(photo) => json!({"form": "photo", "title": title, "text": text, "photos": [photo.shown()]}),
        None => json!({"form": "word", "title": title, "text": text}),
    })
}

/// The card as it stands while its picture is on the way: in the order it will have then, so that no line he reads changes its place.
/// Other forms have no room for one.
pub fn with_room(mut form: Object) -> Object {
    if matches!(form.get("form").and_then(Value::as_str), Some("word" | "facts")) {
        form.insert("form".to_owned(), json!("photo"));
        form.insert("photos".to_owned(), json!([]));
        if let Some(Value::Array(facts)) = form.get_mut("facts") {
            facts.truncate(3);
        }
    }
    form
}

pub fn with_photo(mut form: Object, picture: &Photo) -> Object {
    let source = form.get("source").and_then(Value::as_str).unwrap_or_default();
    let source = credited(source.split(" · ").chain(picture.source.as_deref()));
    form.insert("photos".to_owned(), json!([picture.shown()]));
    form.insert("source".to_owned(), json!(source));
    form
}

/// What the gateway wants shown.
#[derive(Deserialize)]
pub struct Card {
    kind: String,
    title: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    buttons: Option<Vec<Value>>,
    #[serde(default)]
    rows: Option<bool>,
}

/// The card as it can lie there at once.
pub fn plain(card: &Card) -> Value {
    let (title, text) = (&card.title, card.text.as_deref().unwrap_or_default());
    let source = card.source.as_deref().unwrap_or_default();
    let buttons = card.buttons.as_deref().unwrap_or_default();
    match card.kind.as_str() {
        "scripture" => {
            let lines = text::splitlines(text);
            let verses: Vec<_> = lines.iter().filter_map(|line| line.split_once(' ')).collect();
            json!({"title": title, "text": "", "source": source, "form": "scripture", "verses": verses})
        }
        "hymn" => json!({"title": title, "text": text, "source": source, "form": "sheet", "photos": []}),
        kind if !buttons.is_empty() || ["situation", "note", "order", "summary", "repair"].contains(&kind) => {
            let mut form = json!({"title": title, "text": text, "source": source, "form": "note", "buttons": buttons});
            if let (Some(true), Some(form)) = (card.rows, form.as_object_mut()) {
                form.insert("rows".to_owned(), json!(true));
            }
            form
        }
        _ => json!({"title": title, "text": text, "source": source, "form": "word"}),
    }
}

/// How many seconds it lies there: as long as it takes to notice and read it, and what he has asked for longer. `None`: until he
/// has touched it.
pub fn life(form: &Object, asked: bool, kind: &str) -> Option<f64> {
    if kind == "repair" {
        return None; // nobody waits for it: it lies there when he takes the phone in his hand
    }
    let has = |name| form.get(name).is_some_and(value::truthy);
    if matches!(form.get("form").and_then(Value::as_str), Some("scripture" | "sheet")) {
        return Some(STAYS_S);
    }
    if has("buttons") {
        return Some(WITH_BUTTONS_S);
    }
    let read = ["title", "text", "facts", "items", "sides", "number"].into_iter().filter_map(|name| form.get(name));
    let letters: usize = read.map(|value| text::len_chars(&value::str(value))).sum();
    let seconds = (6.0 + 0.12 * letters as f64 + if has("photos") { 3.0 } else { 0.0 }).clamp(8.0, 20.0);
    Some(if asked { seconds.max(ASKED_S) } else { seconds })
}

/// A sum that a model has written down for the program to work out.
#[derive(Deserialize)]
pub struct Sum {
    expr: String,
    unit: String,
}
#[derive(Deserialize)]
pub struct Reckoning {
    title: String,
    sum: Sum,
    /// What was said around it.
    #[serde(default)]
    said: Option<Vec<String>>,
}

/// What a sum comes to; `None` when its numbers were told by nobody, or its currencies do not add up.
fn reckoned(expr: &str, unit: &str, what: &str, told: &Amounts, now: DateTime) -> lookup::Result<Option<String>> {
    let today = now.date();
    if !lookup::grounded(expr, told, today)? || !lookup::adds_up(expr, unit, &BTreeMap::new(), told, &Vec::new())? {
        return Ok(None);
    }
    let year = lookup::year_named(what, today)?.map(i64::from);
    lookup::calculate(expr, &BTreeMap::new(), unit, year, now).map(Some)
}

/// The card of a sum. A language model multiplies wrongly and hears 팔십사 as 80: it writes only the expression, the program works it
/// out, and he sees both. `said`: whether somebody has named this result. `None` when it cannot be worked out, or not from what
/// was said.
pub fn worked_out(card: &Reckoning, now: DateTime) -> lookup::Result<Option<Value>> {
    static NUMBER: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"\d+(?:\.\d+)?", Flags::EMPTY));
    let told = card.said.as_deref().unwrap_or_default().join("\n");
    let expr = text::split(&card.sum.expr).concat().replace('^', "**");
    let Ok(Some(done)) = reckoned(&expr, text::strip(&card.sum.unit), &card.title, &lookup::amounts(&told)?, now) else {
        return Ok(None);
    };
    let digits = |c: char| c.is_ascii_digit() || c == ',';
    let after = |s: &str| s.find(|c| !digits(c)).unwrap_or(s.len());
    let mut end = usize::from(done.starts_with('-'));
    let whole = after(done.get(end..).unwrap_or_default());
    if whole == 0 {
        return Ok(None);
    }
    end = end.saturating_add(whole);
    if let Some(cents) = done.get(end..).and_then(|rest| rest.strip_prefix('.')) {
        let cents = cents.find(|c: char| !c.is_ascii_digit()).unwrap_or(cents.len());
        if cents > 0 {
            end = end.saturating_add(cents).saturating_add(1);
        }
    }
    let (result, unit) = done.split_at_checked(end).unwrap_or((&done, ""));
    let shown = NUMBER.as_ref().map_err(Clone::clone)?.sub_with(&expr, |m, _| {
        let number = m.group(0).unwrap_or_default();
        Ok(if number.contains('.') {
            num::float_of(number).map_or_else(|_| number.to_owned(), |n| num::comma_general(n, 10))
        } else {
            lookup::grouped(Some(number.trim_start_matches('0')).filter(|n| !n.is_empty()).unwrap_or("0"))
        })
    })?;
    let shown = [("**", "^"), ("*", " × "), ("/", " ÷ "), ("+", " + "), ("-", " − ")]
        .into_iter()
        .fold(shown, |shown, (sign, printed)| shown.replace(sign, printed));
    let named = num::float_of(&result.replace(',', "")).map_or(Ok(false), |n| lookup::amounts_in(&told).map(|told| told.contains(&n)))?;
    Ok(Some(json!({"form": "number", "title": card.title, "number": result, "unit": text::strip(unit), "text": cut(&shown, 160),
        "source": "", "said": named})))
}
