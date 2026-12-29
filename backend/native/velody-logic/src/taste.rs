//! What kind of music a song is, from `backend/stage/taste.py`: the one record that is made for everybody of what
//! `palate.py` has heard. No language model.

use crate::py::{
    num,
    re::{Flags, Re, ReError},
    text, value,
};
use crate::sing_along::{self, Sample};
use serde_json::{Map, Number, Value, json};
use std::fmt;
use std::sync::LazyLock;

/// A dict of the Python; `serde_json`'s `preserve_order`, which the stage turns on, keeps the order of its keys.
type Object = Map<String, Value>;

/// So much of a song is enough for a first answer.
pub const PART_S: u32 = 15;
/// And that far in it has shown what it is; its first seconds often are only an intro.
pub const INSIDE: f64 = 0.3;
/// How long the palate has for one answer.
pub const PATIENCE_S: f64 = 30.0;
/// How much of it is left when a genre is heard in a song of another language.
const RARE: f64 = 0.1;
/// By the language of the song.
const ELSEWHERE: [(&str, &[&str]); 3] =
    [("ko", &["jpop", "pop", "country"]), ("ja", &["kpop", "gugak", "pop", "country"]), ("", &["gugak", "jpop", "kpop", "trot"])];
/// What the network calls a mood and is none.
const NO_MOOD: [&str; 21] = [
    "action",
    "adventure",
    "advertising",
    "background",
    "ballad",
    "children",
    "christmas",
    "commercial",
    "corporate",
    "documentary",
    "film",
    "game",
    "holiday",
    "melodic",
    "movie",
    "nature",
    "soundscape",
    "sport",
    "summer",
    "trailer",
    "travel",
];

/// Where the Python raises.
#[derive(Debug)]
pub enum Fault {
    Pattern(ReError),
    /// `KeyError`.
    Key(&'static str),
    /// `TypeError` or `AttributeError`: a value of another kind than the Python takes.
    Kind(&'static str),
    /// `IndexError`.
    Index,
    /// `ZeroDivisionError`.
    Zero,
    /// `ValueError` or `OverflowError` of a number.
    Number,
}

impl fmt::Display for Fault {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pattern(why) => write!(out, "{why}"),
            Self::Key(key) => write!(out, "KeyError: {key}"),
            Self::Kind(what) => write!(out, "a {what} of another kind"),
            Self::Index => out.write_str("IndexError"),
            Self::Zero => out.write_str("division by zero"),
            Self::Number => out.write_str("a number that cannot be one"),
        }
    }
}

impl std::error::Error for Fault {}

impl From<ReError> for Fault {
    fn from(why: ReError) -> Self {
        Self::Pattern(why)
    }
}

impl From<num::NumError> for Fault {
    fn from(_: num::NumError) -> Self {
        Self::Number
    }
}

macro_rules! re {
    ($pattern:expr) => {{
        static RE: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new($pattern, Flags::EMPTY));
        RE.as_ref().map_err(Clone::clone)?
    }};
}

fn item<'a>(of: &'a Value, key: &'static str) -> Result<&'a Value, Fault> {
    of.as_object().ok_or(Fault::Kind(key))?.get(key).ok_or(Fault::Key(key))
}

fn number(of: &Value) -> Result<f64, Fault> {
    value::number(of).ok_or(Fault::Kind("number"))
}

fn samples(of: &Value) -> Result<Vec<Sample>, Fault> {
    let sample = |of: &Value| match of {
        Value::Bool(is) => Ok(Sample::Integer(i64::from(*is))),
        Value::Number(n) => n.as_i64().map(Sample::Integer).or_else(|| n.as_f64().map(Sample::Float)).ok_or(Fault::Number),
        _ => Err(Fault::Kind("measurement")),
    };
    of.as_array().ok_or(Fault::Kind("measurements"))?.iter().map(sample).collect()
}

fn rounded(x: f64, digits: i64) -> Result<Value, Fault> {
    Number::from_f64(num::round_to(x, digits)?).map(Value::Number).ok_or(Fault::Number)
}

/// `[[key of GENRES, how likely], ...]`, the likeliest first: what is heard, and what is known of the words (`genres`).
pub fn genres(heard: &Object, tongue: Option<&str>) -> Result<Vec<(String, Value)>, Fault> {
    let elsewhere = ELSEWHERE.iter().find(|(language, _)| Some(*language) == tongue).map_or(&[][..], |(_, keys)| keys);
    let mut likely = Vec::with_capacity(heard.len());
    for (key, p) in heard {
        likely.push((key, number(p)? * if elsewhere.contains(&key.as_str()) { RARE } else { 1.0 }));
    }
    let total = num::sum(likely.iter().map(|(_, p)| *p));
    let total = if total == 0.0 { 1.0 } else { total };
    let mut out = Vec::with_capacity(likely.len());
    for (key, p) in likely {
        out.push((key.clone(), num::round_to(p / total, 3)?));
    }
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    out.into_iter().map(|(key, p)| Ok((key, Number::from_f64(p).map(Value::Number).ok_or(Fault::Number)?))).collect()
}

/// The language of a song by its letters: "ko", "ja", "" for any other; none when only a name in Latin letters is
/// known (`tongue`).
pub fn tongue(track: &Object) -> Result<Option<&'static str>, Fault> {
    let lyrics = track.get("lyrics").filter(|lyrics| value::truthy(lyrics));
    let lyrics = lyrics.map(|lyrics| lyrics.as_array().ok_or(Fault::Kind("lyrics"))).transpose()?;
    let mut words = vec![];
    for line in lyrics.into_iter().flatten() {
        words.push(item(line, "text")?);
    }
    let mut said = Vec::with_capacity(words.len().saturating_add(2));
    let named = |key| track.get(key).map_or(Some(""), Value::as_str);
    said.extend([named("title"), named("artist")]);
    said.extend(words.iter().map(|word| word.as_str()));
    let said = said.into_iter().collect::<Option<Vec<_>>>().ok_or(Fault::Kind("name"))?.join(" ");
    let korean = re!("[가-힣]").finditer(&said)?.len();
    let japanese = re!("[ぁ-ヿ]").finditer(&said)?.len();
    Ok(if korean > japanese.max(1) {
        Some("ko")
    } else if japanese > 1 || re!("[一-鿿]{2}").search(&said)?.is_some() {
        Some("ja")
    } else if words.is_empty() {
        None
    } else {
        Some("")
    })
}

/// `_mean`.
pub fn mean(values: &[Sample]) -> Result<Value, Fault> {
    if values.is_empty() {
        return rounded(0.0, 2);
    }
    rounded(sing_along::sum(values) / values.len() as f64, 2)
}

/// `v * f` of the Python: two whole numbers make a whole one.
fn times(v: Sample, f: Sample) -> Sample {
    match (v, f) {
        (Sample::Integer(v), Sample::Integer(f)) => Sample::Integer(v.saturating_mul(f)),
        _ => Sample::Float(v.value() * f.value()),
    }
}

/// Whose voice it is; the moments in which it is clear count (`_voice`).
pub fn voice(steps: &Value) -> Result<&'static str, Fault> {
    let (voice, female) = (samples(item(steps, "voice")?)?, samples(item(steps, "female")?)?);
    let sung: Vec<(Sample, Sample)> = voice.iter().zip(&female).filter(|(v, _)| v.value() > 0.5).map(|(v, f)| (*v, *f)).collect();
    if (sung.len() as f64) < 0.25 * voice.len() as f64 {
        return Ok("none");
    }
    let weighed: Vec<Sample> = sung.iter().map(|(v, f)| times(*v, *f)).collect();
    let weight = sing_along::sum(&sung.iter().map(|(v, _)| *v).collect::<Vec<_>>());
    if weight == 0.0 {
        return Err(Fault::Zero);
    }
    let female = sing_along::sum(&weighed) / weight;
    Ok(if female > 0.58 {
        "female"
    } else if female < 0.45 {
        "male"
    } else {
        "mixed"
    })
}

/// The styles that are heard, the likeliest first, at most eight of them.
fn styles_of(styles: &Object) -> Result<Vec<(String, Value)>, Fault> {
    let mut heard = Vec::with_capacity(styles.len());
    for (name, p) in styles {
        heard.push((name, p, number(p)?));
    }
    heard.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    heard.truncate(8);
    heard.into_iter().map(|(name, p, _)| Ok((text::lower(name.split("---").nth(1).ok_or(Fault::Index)?), p.clone()))).collect()
}

/// How much of it is rap: `round(max(..., default=0.0), 2)`, which keeps a whole number whole.
fn rap(styles: &Object) -> Result<Value, Fault> {
    let named = re!(r"^Hip Hop---(?!Instrumental|Turntablism|Beatbox)|Pop Rap");
    let mut most: Option<(&Value, f64)> = None;
    for (name, p) in styles {
        if named.search(name)?.is_some() {
            let likely = number(p)?;
            if most.is_none_or(|(_, so_far)| likely > so_far) {
                most = Some((p, likely));
            }
        }
    }
    match most {
        Some((p, likely)) => value::int(p).map_or_else(|| rounded(likely, 2), |whole| Ok(num::int_value(whole))),
        None => rounded(0.0, 2),
    }
}

/// What the stage gets, from what `palate.py` has heard and, if it is there already, what the ear has measured
/// (`record`).
pub fn record(heard: &Object, track: &Object, beats: Option<&Object>) -> Result<Object, Fault> {
    let of = |key: &'static str| heard.get(key).ok_or(Fault::Key(key));
    let (steps, styles) = (of("steps")?, of("styles")?);
    let genre = of("genre")?.as_object().ok_or(Fault::Kind("genre"))?;
    let tongue = tongue(track)?;
    let genre: Vec<Value> = genres(genre, tongue)?.into_iter().take(5).map(|(key, p)| json!([key, p])).collect();
    let styles = styles.as_object().ok_or(Fault::Kind("styles"))?;
    let style: Vec<Value> = styles_of(styles)?.into_iter().map(|(name, p)| json!([name, p])).collect();
    let heard_of = |key: &'static str| mean(&samples(item(steps, key)?)?);
    let (valence, arousal) = (heard_of("valence")?, heard_of("arousal")?);
    let words = of("words")?;
    let words: Vec<&str> = match words {
        Value::Object(words) => words.keys().map(String::as_str).collect(),
        Value::Array(words) => words.iter().map(|word| word.as_str().ok_or(Fault::Kind("words"))).collect::<Result<_, _>>()?,
        _ => return Err(Fault::Kind("words")),
    };
    let words: Vec<&str> = words.into_iter().filter(|word| !NO_MOOD.contains(word)).take(3).collect();
    let (dance, acoustic, electronic) = (heard_of("dance")?, heard_of("acoustic")?, heard_of("electronic")?);
    let voiced = voice(steps)?;
    let rap = rap(styles)?;
    let from = of("from")?;
    let mut out = Object::new();
    for (key, told) in [
        ("genre", Value::Array(genre)),
        ("style", Value::Array(style)),
        ("mood", json!({"valence": valence, "arousal": arousal, "words": words})),
        ("dance", dance),
        ("acoustic", acoustic),
        ("electronic", electronic),
        ("voice", json!(voiced)),
        ("rap", rap),
        ("from", from.clone()),
    ] {
        out.insert(key.to_owned(), told);
    }
    if let Some(beats) = beats.filter(|beats| !beats.is_empty())
        && from.as_str() == Some("whole")
    {
        let sections = sections(heard, beats)?;
        let energy: Vec<Value> = sections.iter().filter_map(|section| section.get("energy").cloned()).collect();
        out.insert("sections".to_owned(), Value::Array(sections));
        out.insert("energy".to_owned(), Value::Array(energy));
    }
    Ok(out)
}

/// What changes from one section of the ear to the next.
fn sections(heard: &Object, beats: &Object) -> Result<Vec<Value>, Fault> {
    let of = |key: &'static str| beats.get(key).ok_or(Fault::Key(key));
    let starts = of("sections")?.as_array().ok_or(Fault::Kind("sections"))?;
    let duration = of("duration")?;
    let ends = starts.iter().skip(1).chain([duration]);
    let steps = heard.get("steps").and_then(Value::as_object).ok_or(Fault::Kind("steps"))?;
    let mut out = Vec::new();
    for (start, end) in starts.iter().zip(ends) {
        let every = number(heard.get("every").ok_or(Fault::Key("every"))?)?;
        if every == 0.0 {
            return Err(Fault::Zero);
        }
        let first = num::trunc(number(start)? / every)?;
        let past = num::round(number(end)? / every)?.max(first.saturating_add(1));
        let mut part = Object::new();
        for (key, values) in steps {
            let values = values.as_array().ok_or(Fault::Kind("measurements"))?;
            let mut of_part = value::slice(values, first, past);
            if of_part.is_empty() {
                of_part = value::slice(values, -1, i128::MAX);
            }
            part.insert(key.clone(), Value::Array(of_part.to_vec()));
        }
        let energy = of("energy")?.as_array().ok_or(Fault::Kind("energy"))?;
        let fps = number(of("fps")?)?;
        let level = value::slice(energy, num::trunc(number(start)? * fps)?, num::trunc(number(end)? * fps)?);
        let level = mean(&samples(&Value::Array(level.to_vec()))?)?;
        let part = Value::Object(part);
        let mean_of = |key: &'static str| mean(&samples(item(&part, key)?)?);
        let (valence, arousal, dance) = (mean_of("valence")?, mean_of("arousal")?, mean_of("dance")?);
        out.push(json!({"start": start, "end": end, "energy": level, "valence": valence, "arousal": arousal, "dance": dance, "voice": voice(&part)?}));
    }
    Ok(out)
}

/// The recording of a song that is being sung: `str(Path(audio).with_suffix(".wav"))`. None where the path has no name.
pub fn wave_of(audio: &str) -> Option<String> {
    let root = if audio.starts_with("//") && !audio.starts_with("///") {
        "//"
    } else if audio.starts_with('/') {
        "/"
    } else {
        ""
    };
    let mut parts: Vec<&str> = audio.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
    let name = parts.pop()?;
    let suffix = name.trim_start_matches('.');
    let suffix = suffix.rfind('.').map_or(0, |at| suffix.len().saturating_sub(at));
    let stem = name.get(..name.len().saturating_sub(suffix))?;
    let folder = if parts.is_empty() { String::new() } else { format!("{}/", parts.join("/")) };
    Some(format!("{root}{folder}{stem}.wav"))
}
