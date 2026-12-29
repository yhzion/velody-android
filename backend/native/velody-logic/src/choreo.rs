//! What she dances to a song, from `backend/stage/choreo.py`: which dances suit it, its signature move, what a model is
//! told of it and what is read of its answer.

use crate::py::{
    num,
    re::{Flags, Re, ReError},
    text, value,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::LazyLock;

/// A dict of the Python; `serde_json`'s `preserve_order`, which the stage turns on, keeps the order of its keys.
type Object = Map<String, Value>;

/// Where the Python raises.
#[derive(Debug)]
pub enum Fault {
    Pattern(ReError),
    /// `KeyError`.
    Key(&'static str),
    /// `TypeError`, `AttributeError` or `ValueError`: a value of another kind than the Python takes.
    Kind(&'static str),
    /// `IndexError`.
    Index,
    /// `ZeroDivisionError`: no dance has a move that can stand for a song.
    NoMove,
    /// The repertoire is no JSON.
    Json,
}

impl fmt::Display for Fault {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pattern(why) => write!(out, "{why}"),
            Self::Key(key) => write!(out, "KeyError: {key}"),
            Self::Kind(what) => write!(out, "a {what} of another kind"),
            Self::Index => out.write_str("IndexError"),
            Self::NoMove => out.write_str("no move can stand for a song"),
            Self::Json => out.write_str("the repertoire is no JSON"),
        }
    }
}

impl std::error::Error for Fault {}

impl From<ReError> for Fault {
    fn from(why: ReError) -> Self {
        Self::Pattern(why)
    }
}

macro_rules! re {
    ($pattern:expr, $flags:expr) => {{
        static RE: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new($pattern, $flags));
        RE.as_ref().map_err(Clone::clone)?
    }};
}

const MOST: usize = 420; // characters of a move of its own
const HANDS: [&str; 9] = ["soft", "open", "fist", "point", "gun", "vee", "thumb", "flat", "pinch"];

/// Kinds of music (the keys of the taste of a track and of the sheet's GENRE) -> dances, the most fitting first.
const SUITS: [(&str, &[&str]); 44] = [
    ("kpop", &["kpop", "hiphop", "waacking"]),
    ("jpop", &["kpop", "silly", "disco"]),
    ("pop", &["kpop", "jazz", "disco"]),
    ("ballad", &["sway", "contemporary"]),
    ("trot", &["disco", "swing", "silly"]),
    ("gugak", &["korean-mask", "korean-fan"]),
    ("citypop", &["disco", "waacking"]),
    ("rock", &["headbang", "silly"]),
    ("metal", &["headbang"]),
    ("punk", &["headbang", "silly"]),
    ("indie", &["sway", "swing"]),
    ("folk", &["folk", "sway"]),
    ("country", &["folk", "swing"]),
    ("hiphop", &["hiphop", "popping", "krump"]),
    ("rnb", &["hiphop", "popping", "sway"]),
    ("funk", &["locking", "disco", "waacking"]),
    ("edm", &["shuffle", "house"]),
    ("synthwave", &["moonwalk", "robot", "disco"]),
    ("ambient", &["sway", "contemporary"]),
    ("jazz", &["swing", "jazz"]),
    ("blues", &["swing", "sway"]),
    ("classical", &["ballet", "waltz"]),
    ("latin", &["salsa", "samba"]),
    ("reggae", &["dancehall", "sway"]),
    ("children", &["silly", "folk"]),
    // finer names, where somebody knows them
    ("disco", &["disco", "waacking"]),
    ("house", &["house", "voguing"]),
    ("techno", &["robot", "house"]),
    ("dubstep", &["popping", "robot"]),
    ("trance", &["shuffle"]),
    ("swing", &["swing"]),
    ("salsa", &["salsa"]),
    ("bachata", &["bachata"]),
    ("samba", &["samba"]),
    ("tango", &["tango"]),
    ("reggaeton", &["reggaeton", "hiphop"]),
    ("flamenco", &["flamenco"]),
    ("dancehall", &["dancehall"]),
    ("afrobeats", &["afrobeats"]),
    ("bollywood", &["bollywood"]),
    ("irish", &["irish", "folk"]),
    ("celtic", &["irish", "folk"]),
    ("afrobeat", &["afrobeats"]),
    ("waltz", &["waltz", "ballet"]),
];

/// `taste.get(key) or []`, its first `most` pairs.
fn pairs<'a>(taste: &'a Object, key: &str, most: usize) -> Result<Vec<(&'a Value, &'a Value)>, Fault> {
    let Some(of) = taste.get(key).filter(|of| value::truthy(of)) else { return Ok(Vec::new()) };
    let of = of.as_array().ok_or(Fault::Kind("taste"))?;
    of.iter()
        .take(most)
        .map(|pair| match pair.as_array().map(Vec::as_slice) {
            Some([name, likely]) => Ok((name, likely)),
            _ => Err(Fault::Kind("taste")),
        })
        .collect()
}

/// `track.get("taste") or {}`.
fn taste_of(track: &Object) -> Result<Option<&Object>, Fault> {
    let taste = track.get("taste").filter(|of| value::truthy(of));
    taste.map(|of| of.as_object().ok_or(Fault::Kind("taste"))).transpose()
}

fn above(likely: &Value, bar: f64) -> Result<bool, Fault> {
    Ok(value::number(likely).ok_or(Fault::Kind("likelihood"))? > bar)
}

/// The dances for a kind of music. Empty when nobody knows it: then its tempo decides, on the page.
pub fn by_rule(track: &Object, sheet: Option<&BTreeMap<String, String>>) -> Result<Object, Fault> {
    let said_of = |key| track.get(key).map_or_else(String::new, value::str);
    let who = format!("{} {}", said_of("title"), said_of("artist"));
    let known_for = [
        (re!(r"michael jackson|마이클 ?잭슨", Flags::IGNORECASE), ["moonwalk", "popping"]),
        (re!(r"james brown|bruno mars", Flags::IGNORECASE), ["locking", "disco"]),
        (re!(r"daft punk|kraftwerk", Flags::IGNORECASE), ["robot", "disco"]),
    ];
    for (named, dances) in known_for {
        if named.search(&who)?.is_some() {
            return Ok(Object::from_iter([("styles".to_owned(), json!(dances))]));
        }
    }
    let mut heard = Vec::new();
    if let Some(taste) = taste_of(track)? {
        for (name, likely) in pairs(taste, "style", usize::MAX)? {
            if above(likely, 0.3)? {
                let name = text::lower(name.as_str().ok_or(Fault::Kind("style"))?);
                heard.push(name.rsplit(' ').next().unwrap_or_default().to_owned());
            }
        }
        for (name, likely) in pairs(taste, "genre", 2)? {
            if above(likely, 0.15)? {
                heard.extend(name.as_str().map(str::to_owned));
            }
        }
    }
    let told = format!("{} {}", said_of("style"), said_of("title"));
    let said =
        re!(r"\b(salsa|bachata|samba|tango|reggaeton|flamenco|waltz|disco|swing|bollywood|irish|afrobeats|dancehall)\b", Flags::IGNORECASE);
    let said: Vec<String> = said.finditer(&told)?.into_iter().filter_map(|found| found.group(1)).map(text::lower).collect();
    let genre = sheet.and_then(|sheet| sheet.get("GENRE")).map_or("", String::as_str);
    let written = text::lower(text::strip_of(genre.split(' ').next().unwrap_or_default(), ",."));
    let mut styles: Vec<&str> = Vec::new();
    for kind in said.iter().chain([&written]).chain(&heard) {
        let dances = SUITS.iter().find(|(name, _)| name == kind).map_or(&[][..], |(_, dances)| dances);
        for dance in dances {
            if !styles.contains(dance) {
                styles.push(dance);
            }
        }
    }
    styles.truncate(3);
    Ok(if styles.is_empty() { Object::new() } else { Object::from_iter([("styles".to_owned(), json!(styles))]) })
}

/// Every dance with its moves: those written in counts, and those recorded from dancers.
pub struct Repertoire(Object);

fn moves_in(dance: &Value) -> Result<&Object, Fault> {
    dance.get("moves").ok_or(Fault::Key("moves"))?.as_object().ok_or(Fault::Kind("dance"))
}

impl Repertoire {
    /// Of the texts of `dance/dances.json` and `dance/recorded.json` of the page.
    pub fn new(dances: &str, recorded: &str) -> Result<Self, Fault> {
        let mut known: Object = serde_json::from_str(dances).map_err(|_no_json| Fault::Json)?;
        let recorded: Object = serde_json::from_str(recorded).map_err(|_no_json| Fault::Json)?;
        for (style, dance) in &recorded {
            let mut more = Object::new();
            for (name, found) in moves_in(dance)? {
                let mut kept = Object::new();
                for key in ["counts", "energy", "says"] {
                    kept.insert(key.to_owned(), found.get(key).ok_or(Fault::Key(key))?.clone());
                }
                more.insert(name.clone(), Value::Object(kept));
            }
            let moves = known.get_mut(style).ok_or(Fault::Key("style"))?.get_mut("moves").ok_or(Fault::Key("moves"))?;
            moves.as_object_mut().ok_or(Fault::Kind("dance"))?.extend(more);
        }
        Ok(Self(known))
    }

    /// One line per dance, as the model that makes a choreography reads them (`_told`).
    pub fn told(&self) -> Result<String, Fault> {
        let mut rows = Vec::with_capacity(self.0.len());
        for (style, dance) in &self.0 {
            let about = value::str(dance.get("about").ok_or(Fault::Key("about"))?);
            let mut moves = Vec::new();
            for (name, found) in moves_in(dance)? {
                let counts = match found.get("counts").filter(|counts| value::truthy(counts)) {
                    Some(counts) => value::str(counts),
                    None => {
                        let written = found.get("text").ok_or(Fault::Key("text"))?.as_str().ok_or(Fault::Kind("move"))?;
                        text::split(written).first().ok_or(Fault::Index)?.to_string()
                    }
                };
                let energy = value::str(found.get("energy").ok_or(Fault::Key("energy"))?);
                let says = value::str(found.get("says").ok_or(Fault::Key("says"))?);
                moves.push(format!("{name} {counts} {energy}: {says}"));
            }
            rows.push(format!("{style} ({about}): {}", moves.join("; ")));
        }
        Ok(rows.join("\n"))
    }

    /// The signature move of a song for which nobody has written one: with limbs, out of its dances, the same every time.
    pub fn made(&self, track: &Object, plan: &Object) -> Result<Object, Fault> {
        let mut styles: Vec<&str> = Vec::new();
        if let Some(of) = plan.get("styles").filter(|of| value::truthy(of)) {
            let of = of.as_array().ok_or(Fault::Kind("plan"))?;
            styles.extend(of.iter().filter_map(Value::as_str).filter(|style| self.0.contains_key(*style)));
        }
        if styles.is_empty() {
            styles.push("kpop");
        }
        styles.push("kpop");
        let mut moves: Vec<(&String, &Value)> = Vec::new();
        for style in styles {
            for (name, found) in moves_in(self.0.get(style).ok_or(Fault::Key("kpop"))?)? {
                let limbs = found.get("limbs").map_or(Some(""), Value::as_str).ok_or(Fault::Kind("move"))?;
                if !limbs.contains("arm") {
                    continue;
                }
                if value::number(found.get("energy").ok_or(Fault::Key("energy"))?).ok_or(Fault::Kind("move"))? < 4.0 {
                    continue;
                }
                // `[:1] in "48"`: what has no text is taken too, and then falls over it.
                let written = found.get("text").map_or(Some(""), Value::as_str).ok_or(Fault::Kind("move"))?;
                if written.chars().next().is_none_or(|first| "48".contains(first)) {
                    moves.push((name, found));
                }
            }
        }
        let id = track.get("id").ok_or(Fault::Key("id"))?.as_str().ok_or(Fault::Kind("id"))?;
        let at = u64::from(crc32(id.as_bytes())).checked_rem(moves.len() as u64).ok_or(Fault::NoMove)?;
        let (name, found) = usize::try_from(at).ok().and_then(|at| moves.get(at)).ok_or(Fault::NoMove)?;
        let written = found.get("text").ok_or(Fault::Key("text"))?;
        let made = [("name", json!(name)), ("text", written.clone()), ("hands", json!(["soft", "soft"])), ("kind", json!("made"))];
        Ok(made.into_iter().map(|(key, of)| (key.to_owned(), of)).collect())
    }

    /// What a model has written, without whatever she does not know.
    pub fn read(&self, written: &str, sections: i64) -> Result<Object, Fault> {
        let mut known: Vec<&str> = Vec::new();
        for dance in self.0.values() {
            known.extend(moves_in(dance)?.keys().map(String::as_str));
        }
        let row = re!(r"[\s*`-]*([A-Za-z]+\d*(?: [\w-]+){0,3})\s*[*`]*:\s*(.+)", Flags::EMPTY);
        let lines = text::splitlines(written);
        let mut rows = Vec::new();
        for line in &lines {
            if let Some(found) = row.match_(line)? {
                let group = |at| text::strip(found.group(at).unwrap_or_default()).to_owned();
                rows.push((group(1), group(2)));
            }
        }
        let mut out = Answer { styles: json!([]), own: Object::new(), sections: Object::new(), more: Object::new() };
        for (key, value) in &rows {
            let upper = text::upper(key);
            if upper.starts_with("POINT") && value.contains('|') && !out.more.contains_key("point") {
                let shapes: Vec<&str> = match re!(r"\|\s*hands\s+(\w+)\W+(\w+)", Flags::EMPTY).search(value)? {
                    Some(found) => [1, 2]
                        .into_iter()
                        .map(|group| found.group(group).filter(|word| HANDS.contains(word)).map_or("soft", |word| word))
                        .collect(),
                    None => vec!["soft", "soft"],
                };
                let bare = re!(r"\|\s*hands\b.*", Flags::EMPTY).sub("", value)?;
                let notation = clean(text::strip(&re!(r"[^\w\s|.,:-]", Flags::EMPTY).sub("", &bare)?));
                // without arms it is no gesture
                if re!(r"[48]\b[^|]*\|", Flags::EMPTY).match_(&notation)?.is_some()
                    && re!(r"\b[LRB]\s*-?[\d.]", Flags::EMPTY).search(&notation)?.is_some()
                {
                    let name = key.chars().skip(5).collect::<String>();
                    let name = text::lower(text::strip(&name));
                    let name = if name.is_empty() { "point" } else { &name };
                    let point = [("name", json!(name)), ("text", json!(notation)), ("hands", json!(shapes)), ("kind", json!("made"))];
                    out.more.insert("point".to_owned(), Value::Object(point.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()));
                }
            }
            if upper.starts_with("OWN ") && value.contains('|') && out.own.len() < 4 {
                let name = text::lower(&key.chars().skip(4).collect::<String>());
                if !known.contains(&name.as_str()) {
                    out.own.insert(name, Value::String(cleaned(value)?));
                }
            }
        }
        for (key, value) in &rows {
            let key = text::upper(key);
            if key == "STYLES" {
                let styles: Vec<String> = words_of(value)?.into_iter().filter(|style| self.0.contains_key(style)).take(3).collect();
                out.styles = json!(styles);
            } else if key == "HOOK" {
                let mut hook = out.more.get("hook").and_then(Value::as_array).cloned().unwrap_or_default();
                hook.extend(out.moves(value, &known)?.into_iter().map(Value::String));
                hook.truncate(2);
                out.more.insert("hook".to_owned(), Value::Array(hook));
            } else if key == "FINAL" {
                let last = out.moves(value, &known)?.into_iter().next();
                out.more.insert("final".to_owned(), last.map_or(Value::Null, Value::String));
            } else if re!(r"S\d+", Flags::EMPTY).fullmatch(&key)?.is_some() {
                let number = key.get(1..).unwrap_or_default();
                // a number too long to be read is none of a section
                if num::int_of(number).is_ok_and(|at| at < i128::from(sections)) {
                    let chosen = out.moves(value, &known)?;
                    if !chosen.is_empty() {
                        out.sections.insert(number.to_owned(), json!(chosen));
                    }
                }
            }
        }
        let parts = [("styles", out.styles), ("own", Value::Object(out.own)), ("sections", Value::Object(out.sections))];
        Ok(parts.into_iter().map(|(key, of)| (key.to_owned(), of)).chain(out.more).filter(|(_, of)| value::truthy(of)).collect())
    }
}

/// What [`Repertoire::read`] has read so far; `more` holds point, hook and final in the order they came.
struct Answer {
    styles: Value,
    own: Object,
    sections: Object,
    more: Object,
}

impl Answer {
    /// The moves a row names, or the one that is written out in it.
    fn moves(&mut self, value: &str, known: &[&str]) -> Result<Vec<String>, Fault> {
        // written out where a name was asked for
        if re!(r"\s*[123468]\b[^|]*\|", Flags::EMPTY).match_(value)?.is_some() && self.own.len() < 6 {
            let name = format!("own-{}", self.own.len().saturating_add(1));
            self.own.insert(name.clone(), Value::String(cleaned(value)?));
            return Ok(vec![name]);
        }
        let words = words_of(value)?;
        Ok(words.into_iter().filter(|word| known.contains(&word.as_str()) || self.own.contains_key(word)).take(4).collect())
    }
}

fn clean(notation: &str) -> String {
    notation.chars().take(MOST).collect()
}

/// A move of its own, as it may stand in the choreography.
fn cleaned(value: &str) -> Result<String, Fault> {
    Ok(clean(&re!(r"[^\w\s|.,:-]", Flags::EMPTY).sub("", value)?))
}

fn words_of(value: &str) -> Result<Vec<String>, Fault> {
    let lower = text::lower(value);
    let words = re!(r"[a-z][\w-]*", Flags::EMPTY).finditer(&lower)?;
    Ok(words.into_iter().filter_map(|found| found.group(0).map(str::to_owned)).collect())
}

/// `zlib.crc32`.
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0_u32, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| if crc & 1 == 1 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 })
    })
}

/// The song, as a model is told of it (`_song`): what it is, what is usual for its kind, and its sections.
pub fn song(
    track: &Object,
    sections: &[Value],
    words: &BTreeMap<i64, String>,
    sheet: &BTreeMap<String, String>,
    beats: Option<&Object>,
) -> Result<String, Fault> {
    let tempo = match beats.and_then(|beats| beats.get("tempo")).filter(|tempo| value::truthy(tempo)) {
        Some(tempo) => value::round(tempo).ok_or(Fault::Kind("tempo"))?.map_err(|_no_number| Fault::Kind("tempo"))?,
        None => 0,
    };
    let mut kind = Vec::new();
    if let Some(taste) = taste_of(track)? {
        for (name, _) in pairs(taste, "genre", 2)? {
            kind.push(name.clone());
        }
    }
    let of_sheet = |key| sheet.get(key).map_or(Value::Null, |said| Value::String(said.clone()));
    let of_track = |key| track.get(key).cloned().unwrap_or(Value::Null);
    let said = [
        ("title", of_track("title")),
        ("artist", of_track("artist")),
        ("tempo", num::int_value(tempo)),
        ("kind", if kind.is_empty() { of_sheet("GENRE") } else { Value::Array(kind) }),
        ("about", of_sheet("ABOUT")),
        ("mood", of_sheet("MOOD")),
    ];
    let said: Object = said.into_iter().filter(|(_, of)| value::truthy(of)).map(|(key, of)| (key.to_owned(), of)).collect();
    let mut rows = Vec::with_capacity(sections.len());
    for (k, section) in sections.iter().enumerate() {
        let lines = section.get("lines").ok_or(Fault::Key("lines"))?.as_array().ok_or(Fault::Kind("section"))?;
        let lines: Vec<&str> = lines.iter().take(6).filter_map(|n| n.as_i64().and_then(|n| words.get(&n))).map(String::as_str).collect();
        let lines = lines.join(" / ");
        let number = |of: &Value| value::number(of).ok_or(Fault::Kind("section"));
        let long = match (section.get("end").filter(|end| value::truthy(end)), section.get("start").filter(|start| !start.is_null())) {
            (Some(end), Some(start)) => format!("{} s, ", num::fixed(number(end)? - number(start)?, 0)),
            _ => String::new(),
        };
        let energy = section.get("energy").filter(|energy| value::truthy(energy)).map_or(Ok(0.5), number)?;
        let energy = num::round(energy * 10.0).map_err(|_no_number| Fault::Kind("section"))?;
        let lines = if lines.is_empty() { "instrumental" } else { &lines };
        rows.push(format!("S{k}: {long}energy {energy}, {lines}"));
    }
    let usual = match by_rule(track, Some(sheet))?.get("styles").and_then(Value::as_array) {
        Some(styles) => {
            let styles: Vec<&str> = styles.iter().filter_map(Value::as_str).collect();
            format!("\nUsual for this kind of music: {}. You may know better.\n", styles.join(", "))
        }
        None => "\n".to_owned(),
    };
    let said = num::json_dumps(&Value::Object(said), false, false, false);
    Ok(format!("{said}{usual}{}", rows.join("\n")))
}
