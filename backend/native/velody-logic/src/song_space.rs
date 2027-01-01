//! Pure scene planning and the notation accepted from the director.

use crate::atmosphere;
use crate::py::{
    num::{self, sum},
    re::{Flags, Re, ReError},
    text,
};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Debug)]
pub enum Fault {
    Pattern(ReError),
    UserPattern { error: ReError, source: String },
    Missing(&'static str),
    InvalidNumber,
    NumberTooLarge,
    IndexOutside,
    EmptySelection,
    ZeroDuration,
    WrongColorDomain,
    ComplexLuminance([f64; 2]),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "song_space: {self:?}")
    }
}

impl std::error::Error for Fault {}

impl From<ReError> for Fault {
    fn from(error: ReError) -> Self {
        Self::Pattern(error)
    }
}

impl From<num::NumError> for Fault {
    fn from(error: num::NumError) -> Self {
        match error {
            num::NumError::Value => Self::InvalidNumber,
            num::NumError::Overflow => Self::NumberTooLarge,
        }
    }
}

type Result<T, E = Fault> = std::result::Result<T, E>;
type Pattern = LazyLock<std::result::Result<Re, ReError>>;

fn pattern(re: &Pattern) -> Result<&Re> {
    re.as_ref().map_err(|error| Fault::Pattern(ReError { pos: error.pos, msg: error.msg.clone() }))
}

macro_rules! re {
    ($regex:expr) => {{
        static PATTERN: Pattern = LazyLock::new(|| Re::new($regex, Flags::EMPTY));
        pattern(&PATTERN)?
    }};
}

fn matches<'a>(re: &Re, value: &'a str) -> Result<Vec<&'a str>> {
    Ok(re.finditer(value)?.iter().filter_map(|m| m.group(0)).collect())
}

pub fn _word_parts(value: &str) -> Result<Vec<String>> {
    Ok(matches(re!(r"[a-z][a-z-]*"), &text::lower(value))?.into_iter().map(str::to_owned).collect())
}

pub fn _word(value: &str) -> Result<String> {
    Ok(text::strip_of(&re!(r"[^a-z0-9]+").sub("-", &text::lower(value))?, "-").to_owned())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stunt {
    pub stunt: String,
    pub accent: f64,
}

pub fn _stunt(value: &str) -> Result<Option<Stunt>> {
    let value = text::lower(text::strip(value));
    let Some(cue) = re!(r"(pixel|flight|fall|reef|still)(?:\s+(\d{1,3})%?)?").fullmatch(&value)? else { return Ok(None) };
    let accent = cue.group(2).map(num::int_of).transpose()?.unwrap_or(50).clamp(25, 75) as f64 / 100.0;
    Ok(Some(Stunt { stunt: cue.group(1).ok_or(Fault::Missing("stunt kind"))?.to_owned(), accent }))
}

pub fn _moment(words: &str, place: &str, energy: f64) -> Result<Option<Stunt>> {
    let clues = [
        ("pixel", re!(r"(?i)\b(?:pixels?|arcade|8-bit|side-scroller)\b|픽셀|오락실|도트 게임")),
        ("fall", re!(r"(?i)\b(?:free ?fall(?:ing)?|plunge|skydiving)\b|자유\s*낙하|추락|뛰어내")),
        ("flight", re!(r"(?i)\b(?:flying|soar|wings?|glide)\b|날아|날개|활공|비행")),
        ("reef", re!(r"(?i)\b(?:underwater|coral|deep sea|seabed|jellyfish)\b|물속|바닷속|산호|심해|해저")),
    ];
    let make = |kind: &str| Stunt { stunt: kind.to_owned(), accent: if energy > 0.65 { 0.42 } else { 0.61 } };
    for (kind, pattern) in clues {
        if pattern.search(words)?.is_some() {
            return Ok(Some(make(kind)));
        }
    }
    Ok(match place {
        "reef" => Some(make("reef")),
        "sky" => Some(make("flight")),
        _ => None,
    })
}

pub fn _call(pattern: &str, words: &str) -> Result<usize> {
    if pattern.is_empty() {
        return Ok(0);
    }
    let pattern = escaped_spaces(pattern);
    let re = compile_user_pattern(&pattern, Flags::IGNORECASE)?;
    let mut at = 0;
    let mut count = 0usize;
    while let Some(found) = re.search_at(words, at)? {
        let Some((start, end)) = found.byte_span(0) else { break };
        count = count.saturating_add(1);
        if start != end {
            at = end;
            continue;
        }
        let Some(tail) = words.get(end..) else { break };
        let Some(next) = tail.chars().next() else { break };
        let pos = words.get(..end).map_or(0, |s| s.chars().count());
        let retry = Re::new(&format!(r"(?:{pattern})(?<!\A[\s\S]{{{pos}}})"), Flags::IGNORECASE)?;
        if let Some((s, e)) = retry.search_at(words, end)?.and_then(|m| m.byte_span(0))
            && s == end
            && e > end
        {
            count = count.saturating_add(1);
            at = e;
        } else {
            at = end.saturating_add(next.len_utf8());
        }
    }
    Ok(count)
}

fn escaped_spaces(pattern: &str) -> std::borrow::Cow<'_, str> {
    if !pattern.contains('\\') {
        return pattern.into();
    }
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(c) if text::is_space(c) => out.push(c),
            Some(c) => {
                out.push('\\');
                out.push(c);
            }
            None => out.push('\\'),
        }
    }
    out.into()
}

fn compile_user_pattern(source: &str, flags: Flags) -> Result<Re> {
    let compiled = Re::new(source, flags);
    let syntax = re!(r"\\\\|\\[bBAzZ][?*+]|\[(?:\\.|[^\]\\])*\]|\$[?*+]|\(\?[aiLmsux]+\)");
    let mut header = 0;
    for m in syntax.finditer(source)? {
        let (Some(token), Some((at, end))) = (m.group(0), m.span(0)) else { continue };
        let issue = if token.starts_with("(?") {
            if at == header {
                header = end;
                continue;
            }
            Some((at, "global flags not at the start of the expression"))
        } else if token.starts_with('$') || token.starts_with('\\') && token.len() == 3 {
            Some((end, "nothing to repeat"))
        } else {
            None
        };
        if let Some((pos, msg)) = issue {
            if compiled.as_ref().err().is_none_or(|e| e.msg.starts_with("translated pattern rejected:") || e.pos >= at) {
                return Err(Fault::UserPattern { error: ReError { pos, msg: msg.into() }, source: source.to_owned() });
            }
            break;
        }
    }
    compiled.map_err(|mut error| {
        if matches!(error.msg.as_str(), "unterminated group" | "unterminated character set") {
            let mut groups = Vec::new();
            let mut class: Option<usize> = None;
            let mut escaped = false;
            for (i, c) in source.chars().enumerate() {
                if escaped {
                    escaped = false;
                    continue;
                }
                if c == '\\' {
                    escaped = true;
                    continue;
                }
                if let Some(start) = class {
                    if c == ']' && i > start.saturating_add(1) {
                        class = None;
                    }
                } else {
                    match c {
                        '[' => class = Some(i),
                        '(' => groups.push(i),
                        ')' => {
                            groups.pop();
                        }
                        _ => {}
                    }
                }
            }
            error.pos = if error.msg == "unterminated group" { groups.last().copied().unwrap_or(0) } else { class.unwrap_or(0) };
        }
        Fault::UserPattern { error, source: source.to_owned() }
    })
}

#[derive(Clone, Debug, Deserialize)]
pub struct Section {
    #[serde(default, deserialize_with = "present")]
    pub start: Option<Nullable<f64>>,
    #[serde(default, deserialize_with = "present")]
    pub end: Option<Nullable<f64>>,
    pub energy: Option<f64>,
    pub lines: Vec<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hook: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub energy: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sections: Option<Vec<usize>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<String>>,
}

impl Scene {
    fn duration(&self) -> Result<f64> {
        Ok(self.end.ok_or(Fault::Missing("end"))? - self.t.ok_or(Fault::Missing("t"))?)
    }
}

#[derive(Debug, Deserialize)]
pub struct Lyric {
    pub n: Option<i64>,
    pub t: Option<f64>,
    pub end: Option<f64>,
    pub chars: Option<Vec<f64>>,
}

pub type Text = Vec<(i64, String)>;
pub type Sheet = std::collections::BTreeMap<String, String>;

fn by_line(text: &Text, n: i64) -> Option<&str> {
    text.iter().rev().find(|(key, _)| *key == n).map(|(_, value)| value.as_str())
}

pub fn hooks(sections: &[Section], text: &Text) -> Result<Vec<usize>> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut where_ = BTreeMap::<String, BTreeSet<usize>>::new();
    let mut own = Vec::with_capacity(sections.len());
    for (k, section) in sections.iter().enumerate() {
        let mut words = BTreeSet::new();
        for n in &section.lines {
            let tight = re!(r"\(.*?\)|\W").sub("", &text::lower(by_line(text, *n).unwrap_or("")))?;
            if tight.chars().count() > 3 {
                where_.entry(tight.clone()).or_default().insert(k);
                words.insert(tight);
            }
        }
        own.push(words);
    }
    let energy = |s: &Section| s.energy.filter(|e| *e != 0.0).unwrap_or(0.5);
    let mut worth = Vec::new();
    for (k, (section, words)) in sections.iter().zip(own).enumerate() {
        let again: usize = words.iter().filter_map(|word| where_.get(word)).map(|rows| rows.len().saturating_sub(1)).sum();
        if !words.is_empty() && again as f64 >= 0.5 * words.len() as f64 {
            worth.push((k, again as f64 / words.len() as f64 + 1.2 * energy(section)));
        }
    }
    if let Some(best) = worth.iter().map(|(_, w)| *w).reduce(f64::max) {
        return Ok(worth.into_iter().filter(|(_, w)| *w >= best * 0.72).map(|(k, _)| k).collect());
    }
    let Some(loudest) = sections.iter().skip(1).map(energy).reduce(f64::max) else { return Ok(vec![0]) };
    Ok(sections.iter().enumerate().skip(1).filter(|(_, s)| energy(s) >= loudest - 0.05).map(|(k, _)| k).collect())
}

pub fn scenes_of(sections: &[Section], text: &Text, lyrics: &[Lyric]) -> Result<Vec<Scene>> {
    use std::collections::BTreeMap;
    let known = sections.iter().filter_map(|s| s.energy);
    let (low, high) = (known.clone().reduce(f64::min).unwrap_or(0.0), known.reduce(f64::max).unwrap_or(1.0));
    let middle = hooks(sections, text)?;
    let mut out: Vec<Scene> = Vec::new();
    for (k, s) in sections.iter().enumerate() {
        let Some(start) = s.start.as_ref().ok_or(Fault::Missing("start"))?.0 else { continue };
        let end = s.end.as_ref().ok_or(Fault::Missing("end"))?.0.filter(|e| *e != 0.0).unwrap_or(start + 20.0);
        let loud = s.energy.filter(|_| high - low >= 0.05).map_or(0.5, |e| (e - low) / (high - low));
        let one = Scene {
            t: Some(num::round_to(start, 2)?),
            end: Some(num::round_to(end, 2)?),
            hook: Some(middle.contains(&k)),
            energy: Some(num::round_to(loud, 2)?),
            lines: Some(s.lines.clone()),
            sections: Some(vec![k]),
            links: None,
        };
        if let Some(last) = out.last_mut() {
            let a = last.duration()?;
            let b = one.duration()?;
            if a < 11.0 || b < 11.0 * if one.hook != last.hook { 0.6 } else { 1.0 } {
                if a + b == 0.0 {
                    return Err(Fault::ZeroDuration);
                }
                last.end = one.end;
                last.hook = Some(last.hook == Some(true) || one.hook == Some(true));
                last.energy = Some(num::round_to((last.energy.ok_or(Fault::Missing("energy"))? * a + loud * b) / (a + b), 2)?);
                last.lines.get_or_insert_default().extend_from_slice(&s.lines);
                last.sections.get_or_insert_default().push(k);
                continue;
            }
        }
        out.push(one);
    }
    let mut sung = BTreeMap::new();
    for l in lyrics {
        let Some(t) = l.t else { continue };
        let end = l.chars.as_ref().and_then(|chars| chars.last().copied()).or(l.end.filter(|e| *e != 0.0)).unwrap_or(t + 3.0);
        sung.insert(l.n.ok_or(Fault::Missing("n"))?, (t, end));
    }
    let mut scenes = out.iter_mut().peekable();
    while let Some(one) = scenes.next() {
        let Some(after) = scenes.peek() else { break };
        let end = one.end.ok_or(Fault::Missing("end"))?;
        let last = one.lines.iter().flatten().filter_map(|n| sung.get(n).map(|&(_, end)| end)).reduce(f64::max).unwrap_or(end - 9.0);
        let mut from = last.max(end - 2.5);
        let mut first = None;
        let mut most = f64::NEG_INFINITY;
        for &(start, end) in after.lines.iter().flatten().filter_map(|n| sung.get(n)) {
            let rest = start - from;
            first.get_or_insert(rest);
            most = most.max(rest);
            from = end;
        }
        let rest = after.end.ok_or(Fault::Missing("end"))? - 3.0 - from;
        let mut links = vec!["into".to_owned(), "onto".to_owned()];
        if first.unwrap_or(rest) >= 2.6 {
            links.extend(["under".to_owned(), "out".to_owned()]);
        }
        if most.max(rest) >= 2.6 {
            links.push("lift".to_owned());
        }
        one.links = Some(links);
    }
    Ok(out)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Look {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shade: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub day: Option<bool>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

pub fn _spans(looks: &[Look]) -> Vec<(usize, usize, Look)> {
    let mut out: Vec<(usize, usize, Look)> = Vec::new();
    for (k, look) in looks.iter().enumerate() {
        if let Some((_, end, previous)) = out.last_mut()
            && previous == look
        {
            *end = k;
        } else {
            out.push((k, k, look.clone()));
        }
    }
    out
}

#[derive(Debug, Deserialize)]
pub struct Seen {
    pub times: Option<String>,
    pub scenes: Option<Vec<(usize, String)>>,
    pub turn: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fn scene_lines(scene: &Scene, text: &Text) -> Result<String> {
    let rows = scene
        .lines
        .as_ref()
        .ok_or(Fault::Missing("lines"))?
        .iter()
        .filter_map(|n| by_line(text, *n).map(|line| format!("{n}: {line}")))
        .collect::<Vec<_>>();
    Ok(if rows.is_empty() { "nobody sings".to_owned() } else { rows.join(" / ") })
}

#[allow(clippy::too_many_arguments, reason = "the director's prompt has eight independent inputs")]
pub fn journey_prompt(
    song: &str,
    scenes: &[Scene],
    text: &Text,
    sheet: &Sheet,
    seen: Option<&Seen>,
    past: &[String],
    wishes: &str,
    looks: &[Look],
) -> Result<String> {
    let mut rows = vec![song.to_owned()];
    if !sheet.is_empty() {
        rows.push("What is known of its world:".to_owned());
        rows.extend(
            "PALETTE INK COLOURS IDEA ABOUT STORY PLAY SIGNS PLACES SPACE LIGHT SHAPE THINGS MOOD NEVER TAKEN STYLE"
                .split_ascii_whitespace()
                .filter_map(|key| sheet.get(key).map(|value| format!("{key}: {value}"))),
        );
        rows.push("It is a new work of this release: its colours, never a scene that is TAKEN.".to_owned());
    }
    if let Some(seen) = seen
        && (seen.times.is_some() || seen.scenes.is_some() || seen.turn.is_some() || !seen.extra.is_empty())
    {
        let times = seen.times.as_deref().ok_or(Fault::Missing("times"))?;
        rows.push(format!("Its official video, scene by scene ({times}). Take its mood from there, its light, colours, weight, rhythm and above all where it turns; never its people, its sets or its shots:"));
        let video = if scenes.is_empty() { &[][..] } else { seen.scenes.as_deref().ok_or(Fault::Missing("scenes"))? };
        for k in 0..scenes.len() {
            if let Some((_, row)) = video.iter().rev().find(|(idx, _)| *idx == k) {
                rows.push(format!("S{k}: {row}"));
            }
        }
        if let Some(turn) = seen.turn.as_deref().filter(|s| !s.is_empty()) {
            rows.push(format!("TURN: {turn}"));
        }
    }
    if !looks.is_empty() {
        let mut settled = Vec::new();
        for (a, z, look) in _spans(looks) {
            let shade = look.shade.ok_or(Fault::Missing("shade"))?;
            let light = look.light.ok_or(Fault::Missing("light"))?;
            let other = look.other.ok_or(Fault::Missing("other"))?;
            let when = if look.day.ok_or(Fault::Missing("day"))? { "by day" } else { "by night" };
            settled.push(format!("S{a}-S{z} {shade} {light} {other} ({when})"));
        }
        rows.push(format!("COLOURS is settled, copy it: {}", settled.join("; ")));
    }
    if !past.is_empty() {
        rows.push(format!("The last songs were these journeys; this one is another in rule, world and links:\n- {}", past.join("\n- ")));
    }
    if !wishes.is_empty() {
        rows.push(wishes.to_owned());
    }
    rows.push("The scenes of the take:".to_owned());
    for (k, scene) in scenes.iter().enumerate() {
        let hook = if scene.hook.ok_or(Fault::Missing("hook"))? { " (hook)" } else { "" };
        let secs = num::fixed(scene.duration()?, 0);
        let energy = num::round(scene.energy.ok_or(Fault::Missing("energy"))? * 10.0)?;
        let links =
            scene.links.as_ref().filter(|v| !v.is_empty()).map_or_else(String::new, |v| format!(", possible links {}", v.join(", ")));
        rows.push(format!("S{k}{hook}, {secs} s, energy {energy}{links}: {}", scene_lines(scene, text)?));
    }
    Ok(rows.join("\n"))
}

use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matter: Option<String>,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub w: f64,
    pub h: f64,
    pub d: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tilt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leaf: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Matter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glow: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shine: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tile: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// The forms of a scene by name, in the order in which they came: the page lays each a little higher than the one before.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Forms(#[serde(with = "ordered")] Vec<(String, Vec<Part>)>);

impl Forms {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn get(&self, name: &str) -> Option<&Vec<Part>> {
        lookup(&self.0, name)
    }
    pub fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
    pub fn values(&self) -> impl Iterator<Item = &Vec<Part>> {
        self.0.iter().map(|(_, parts)| parts)
    }
    /// What is there already keeps its place.
    pub fn insert(&mut self, name: String, parts: Vec<Part>) {
        match self.0.iter_mut().find(|(known, _)| *known == name) {
            Some((_, old)) => *old = parts,
            None => self.0.push((name, parts)),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Matters(#[serde(with = "ordered")] pub Vec<(String, Matter)>);

mod ordered {
    use serde::{
        Deserialize, Deserializer, Serialize, Serializer,
        de::{MapAccess, Visitor},
        ser::SerializeMap,
    };

    pub(super) fn serialize<T: Serialize, S: Serializer>(rows: &[(String, T)], serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(rows.len()))?;
        for (name, one) in rows {
            map.serialize_entry(name, one)?;
        }
        map.end()
    }

    pub(super) fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<(String, T)>, D::Error> {
        struct Rows<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Rows<T> {
            type Value = Vec<(String, T)>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("things by name")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut rows = Vec::new();
                while let Some(row) = map.next_entry()? {
                    rows.push(row);
                }
                Ok(rows)
            }
        }
        deserializer.deserialize_map(Rows(std::marker::PhantomData))
    }
}

impl Matters {
    pub fn get(&self, name: &str) -> Option<&Matter> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, m)| m)
    }
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Matter> {
        self.0.iter_mut().find(|(n, _)| n == name).map(|(_, m)| m)
    }
    pub fn set(&mut self, name: &str, matter: Matter) {
        if let Some(m) = self.get_mut(name) {
            *m = matter;
        } else {
            self.0.push((name.to_owned(), matter));
        }
    }
}

pub fn _matter(word: &str, matters: &Matters) -> Result<Option<String>> {
    let name = _word(word)?;
    if !name.is_empty() && matters.get(&name).is_some() {
        return Ok(Some(name));
    }
    let word = text::lower(word);
    for (name, m) in &matters.0 {
        if m.kind.as_deref().ok_or(Fault::Missing("kind"))? == word || name.contains(&word) {
            return Ok(Some(name.clone()));
        }
    }
    Ok(None)
}

const NUMBER: &str = r"-?\d*\.?\d+";

fn float(value: &str) -> Result<f64> {
    Ok(num::float_of(value)?)
}

pub fn _named(value: &str, name: &str, low: f64, high: f64, usual: f64) -> Result<f64> {
    if name.starts_with(['*', '+', '?']) {
        return Err(Fault::UserPattern { error: ReError { pos: 3, msg: "nothing to repeat".into() }, source: format!(r"\b{name}") });
    }
    let re = compile_user_pattern(&format!(r"\b{}\s*[:=]?\s*({NUMBER})", escaped_spaces(name)), Flags::EMPTY)?;
    let Some(m) = re.search(value)? else { return Ok(usual) };
    let got = float(m.group(1).ok_or(Fault::InvalidNumber)?)?;
    Ok(high.min(low.max(got)))
}

pub const PARTS: &str = "block post cone ball dome arch ring stair sheet rope gable tree rock crystal disc tube tuft leafs bell bottle cup drop wheel figure umbrella shade horn bulb coil truss row keys dart beam heart star moon cloud bolt crown wing hand flame fish bird butterfly gear arrow guitar car wave whale cat sail ridge";

fn includes(choices: &str, value: &str) -> bool {
    choices.split_ascii_whitespace().any(|word| word == value)
}

pub fn part(value: &str, matters: &Matters) -> Result<Option<Part>> {
    let fixed = re!(r"(?i)\b(?:x|y|z|w|h|d|width|height|depth)\s*[=:]?\s*(?=-?\.?\d)").sub(" ", &value.replace(',', " "))?;
    let words = text::split(&fixed);
    let [kind, role, ..] = words.as_slice() else { return Ok(None) };
    let kind = text::lower(kind);
    let hole = kind == "hole";
    if words.len() < 5 || (!hole && !includes(PARTS, &kind)) {
        return Ok(None);
    }
    let matter = if hole {
        String::new()
    } else if let Some(matter) = _matter(role, matters)? {
        matter
    } else {
        return Ok(None);
    };
    let mut n = Vec::new();
    for word in words.iter().skip(if hole { 1 } else { 2 }) {
        if re!(NUMBER).fullmatch(word)?.is_none() {
            break;
        }
        n.push(float(word)?);
    }
    let [x, y, z, w, ..] = n.as_slice() else { return Ok(None) };
    let shape = hole.then(|| {
        words.iter().find(|word| includes("round square arch keyhole", &text::lower(word))).copied().unwrap_or("round").to_owned()
    });
    let leaf = re!(r"\bleaf\s+([\w-]+)").search(value)?.and_then(|m| m.group(1)).map(|role| _matter(role, matters)).transpose()?.flatten();
    Ok(Some(Part {
        kind,
        matter: Some(matter),
        x: x.clamp(-40.0, 40.0),
        y: y.clamp(-40.0, 40.0),
        z: z.clamp(-40.0, 40.0),
        w: w.abs().clamp(0.02, 60.0),
        h: n.get(4).unwrap_or(w).abs().clamp(0.02, 60.0),
        d: n.get(5).unwrap_or(w).abs().clamp(0.02, 60.0),
        turn: Some(_named(value, "turn", -360.0, 360.0, n.get(6).copied().unwrap_or(0.0))?),
        tilt: Some(_named(value, "tilt", -90.0, 90.0, n.get(7).copied().unwrap_or(0.0).clamp(-90.0, 90.0))?),
        shape,
        leaf,
        extra: BTreeMap::new(),
    }))
}

pub fn _centred(parts: &mut [Part]) -> Result<()> {
    fn middle(parts: &[Part], span: impl Fn(&Part) -> (f64, f64)) -> Result<f64> {
        let low = parts
            .iter()
            .map(|p| {
                let (axis, size) = span(p);
                axis - size / 2.0
            })
            .reduce(f64::min)
            .ok_or(Fault::EmptySelection)?;
        let high = parts
            .iter()
            .map(|p| {
                let (axis, size) = span(p);
                axis + size / 2.0
            })
            .reduce(f64::max)
            .ok_or(Fault::EmptySelection)?;
        Ok((low + high) / 2.0)
    }
    let x = middle(parts, |p| (p.x, p.w))?;
    let z = middle(parts, |p| (p.z, p.d))?;
    let y = parts.iter().map(|p| p.y).reduce(f64::min).ok_or(Fault::EmptySelection)?;
    for p in parts {
        p.x = num::round_to(p.x - x, 3)?;
        p.z = num::round_to(p.z - z, 3)?;
        if y < -4.0 {
            p.y -= y;
        }
    }
    Ok(())
}

pub fn _measure(parts: &[Part]) -> (f64, f64) {
    let solid = |p: &Part| !matches!(p.kind.as_str(), "hole" | "beam" | "rope");
    let has_solid = parts.iter().any(solid);
    parts
        .iter()
        .filter(|p| !has_solid || solid(p))
        .fold((0.2_f64, 0.2_f64), |(h, w), p| (h.max(p.y + p.h), w.max(p.x.abs() + p.w / 2.0).max(p.z.abs() + p.d.min(p.w) / 2.0)))
}

fn rgb_channels(color: &str) -> Result<[f64; 3]> {
    let channel = |start: i64, end: i64| {
        let digits = text::slice_chars(color, Some(start), Some(end));
        let digits = digits.trim_matches(char::is_whitespace);
        let digits: String = digits.chars().map(|c| text::decimal_digit(c).and_then(|d| char::from_digit(d, 10)).unwrap_or(c)).collect();
        i32::from_str_radix(&digits, 16).map(f64::from).map_err(|_| Fault::InvalidNumber)
    };
    Ok([channel(1, 3)?, channel(3, 5)?, channel(5, 7)?])
}

fn rgb(color: &str) -> Result<[f64; 3]> {
    Ok(rgb_channels(color)?.map(|v| v / 255.0))
}

pub fn light_of(color: &str) -> Result<f64> {
    let [r, g, b] = rgb(color)?;
    let channels = [(0.2126, r), (0.7152, g), (0.0722, b)];
    if let Some(first) = channels.iter().position(|&(_, v)| v < 0.0) {
        let real = sum(channels.iter().take(first).map(|&(k, v)| k * v.powf(2.2)));
        let mut complex = channels.into_iter().skip(first).map(|(k, v)| {
            if v < 0.0 {
                let magnitude = (-v).powf(2.2);
                let angle = std::f64::consts::PI * 2.2;
                [k * (magnitude * angle.cos()), k * (magnitude * angle.sin())]
            } else {
                [k * v.powf(2.2), 0.0]
            }
        });
        // Python finishes the float sum before adding the first complex term.
        let [head, imag] = complex.next().ok_or(Fault::IndexOutside)?;
        let real = sum(std::iter::once(real + head).chain(complex.clone().map(|[r, _]| r)));
        let imag = sum(std::iter::once(imag).chain(complex.map(|[_, i]| i)));
        return Err(Fault::ComplexLuminance([real, imag]));
    }
    Ok(sum([0.2126 * r.powf(2.2), 0.7152 * g.powf(2.2), 0.0722 * b.powf(2.2)]))
}

pub fn _hls(color: &str) -> Result<(f64, f64, f64)> {
    let [r, g, b] = rgb(color)?;
    let high = r.max(g).max(b);
    let low = r.min(g).min(b);
    let sum = high + low;
    let l = sum / 2.0;
    let range = high - low;
    if range == 0.0 {
        return Ok((0.0, l, 0.0));
    }
    let div = if l <= 0.5 { sum } else { 2.0 - high - low };
    if div == 0.0 {
        return Err(Fault::ZeroDuration);
    }
    let rc = (high - r) / range;
    let gc = (high - g) / range;
    let bc = (high - b) / range;
    let h = if r == high {
        bc - gc
    } else if g == high {
        2.0 + rc - bc
    } else {
        4.0 + gc - rc
    };
    Ok(((h / 6.0).rem_euclid(1.0), l, range / div))
}

pub fn _chroma(color: &str) -> Result<f64> {
    let (_, l, s) = _hls(color)?;
    Ok(s * (1.0 - (2.0 * l - 1.0).abs()))
}

pub fn _apart(a: f64, b: f64) -> f64 {
    ((a - b + 0.5).rem_euclid(1.0) - 0.5).abs()
}

fn hls_to_hex(h: f64, l: f64, s: f64) -> Result<String> {
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let m1 = 2.0 * l - m2;
    let value = |h: f64| {
        let h = h.rem_euclid(1.0);
        if s == 0.0 {
            l
        } else if h < 1.0 / 6.0 {
            m1 + (m2 - m1) * h * 6.0
        } else if h < 0.5 {
            m2
        } else if h < 2.0 / 3.0 {
            m1 + (m2 - m1) * (2.0 / 3.0 - h) * 6.0
        } else {
            m1
        }
    };
    let mut out = String::from("#");
    for channel in [value(h + 1.0 / 3.0), value(h), value(h - 1.0 / 3.0)] {
        out.push_str(&signed_hex(num::round(channel * 255.0)?));
    }
    Ok(out)
}

fn signed_hex(n: i128) -> String {
    if n < 0 { format!("-{:x}", n.unsigned_abs()) } else { format!("{n:02x}") }
}

pub fn _hue(h: f64, l: f64, s: f64) -> Result<String> {
    hls_to_hex(h.rem_euclid(1.0), l, s)
}

pub fn _against(color: &str) -> Result<String> {
    let (h, _, _) = _hls(color)?;
    _hue(h + 0.52, 0.45, 0.4)
}

pub fn _towards(color: &str, dark: bool) -> Result<String> {
    let (h, l, s) = _hls(color)?;
    hls_to_hex(h, if dark { l.clamp(0.17, 0.24) } else { l.max(0.86) }, s.min(0.35))
}

fn darkest(palette: &[String]) -> Result<&str> {
    let mut best = None;
    for c in palette {
        let light = light_of(c)?;
        if best.is_none_or(|(_, old)| light < old) {
            best = Some((c.as_str(), light));
        }
    }
    best.map(|(color, _)| color).ok_or(Fault::EmptySelection)
}

pub fn _ink(ink: &str, low: &str, palette: &[String]) -> Result<String> {
    if light_of(low)? > 0.2 {
        if light_of(ink)? < 0.05 { Ok(ink.to_owned()) } else { _towards(darkest(palette)?, true) }
    } else {
        Ok(if light_of(ink)? > 0.45 { ink } else { "#f6f2ea" }.to_owned())
    }
}

pub fn _mixed(color: &str, own: &str, much: f64, light: f64) -> Result<String> {
    let mut mixed = String::from("#");
    for (c, o) in rgb_channels(color)?.into_iter().zip(rgb_channels(own)?) {
        mixed.push_str(&signed_hex(num::round(c * (1.0 - much) + o * much)?));
    }
    let (h, _, s) = _hls(&mixed)?;
    _hue(h, light, s)
}

pub fn colours(sheet: &Sheet, seed: &[u8]) -> Result<(String, Vec<String>)> {
    let h = f64::from(*seed.get(1).ok_or(Fault::IndexOutside)?) / 255.0;
    let mut palette: Vec<_> = sheet.get("PALETTE").into_iter().flat_map(|value| text::split(value)).map(text::lower).collect();
    if palette.is_empty() {
        palette = vec![_hue(h, 0.12, 0.4)?, _hue(h, 0.3, 0.45)?, _hue(h + 0.08, 0.55, 0.5)?, _hue(h + 0.5, 0.6, 0.6)?, _hue(h, 0.86, 0.3)?];
    }
    Ok((text::lower(sheet.get("INK").map_or("#f4f1ea", String::as_str)), palette))
}

const LINKS: &[&str] = &["into", "out", "onto", "lift", "under"];
const LIVELY: &str = "turning swinging floating beating toppling rising growing shrinking";
const DEEDS: &str = "on push before behind above inside";
const INDOORS: &str = "theatre ballroom room library school concert club tunnel studio tabletop toybox circuit";

#[derive(Debug, Deserialize)]
struct Place {
    #[serde(rename = "is")]
    description: String,
    ground: (String, f64, f64),
    set: String,
    back: String,
    extra: Vec<String>,
    words: String,
    heroes: String,
    calls: String,
    #[serde(default)]
    sea: bool,
}

#[derive(Debug, Deserialize)]
struct Mood {
    #[serde(rename = "is")]
    description: String,
    day: bool,
    top: (usize, f64, f64),
    low: (usize, f64, f64),
    sun: (usize, f64, f64),
    from: f64,
    height: f64,
    strong: f64,
    fill: f64,
    haze: f64,
    clouds: f64,
    stars: Option<f64>,
    disc: Option<bool>,
    air: Option<String>,
    lamp: Option<f64>,
}

#[derive(Debug)]
struct Stock {
    things: Vec<(String, (String, String))>,
    roles: Vec<(String, String)>,
    places: Vec<(String, Place)>,
    lights: Vec<(String, Mood)>,
    tops: Vec<(String, (f64, f64))>,
    styles: Vec<(String, String)>,
    lives: Vec<(String, String)>,
    holes: Vec<String>,
    alone: Vec<String>,
    scenery: std::collections::BTreeSet<String>,
    patterns: BTreeMap<String, Re>,
    aliases: BTreeMap<String, Re>,
}

/// What of the store the director is told (`song_stock.py` `PLACES`, `THINGS`, `HOLES`, `TOPS`, `LIGHTS`), in its order.
pub struct StoreWords {
    /// Name and what can be seen of it.
    pub places: Vec<(&'static str, &'static str)>,
    /// Those that a word calls for, and those that are no scenery of a place.
    pub things: Vec<&'static str>,
    pub holes: Vec<&'static str>,
    pub tops: Vec<&'static str>,
    /// Name, what it looks like, and whether it is a light of the day.
    pub lights: Vec<(&'static str, &'static str, bool)>,
}

pub fn store_words() -> Result<StoreWords> {
    let stock = stock()?;
    Ok(StoreWords {
        places: stock.places.iter().map(|(name, place)| (name.as_str(), place.description.as_str())).collect(),
        things: stock
            .things
            .iter()
            .filter(|(name, (_, words))| !words.is_empty() || !stock.scenery.contains(name))
            .map(|(name, _)| name.as_str())
            .collect(),
        holes: stock.holes.iter().map(String::as_str).collect(),
        tops: stock.tops.iter().map(|(name, _)| name.as_str()).collect(),
        lights: stock.lights.iter().map(|(name, mood)| (name.as_str(), mood.description.as_str(), mood.day)).collect(),
    })
}

/// Whether the light of this name is one of the day; none when there is no such light.
pub fn light_day(name: &str) -> Result<Option<bool>> {
    Ok(lookup(&stock()?.lights, name).map(|mood| mood.day))
}

fn lookup<'a, T>(rows: &'a [(String, T)], name: &str) -> Option<&'a T> {
    rows.iter().find(|(key, _)| key == name).map(|(_, value)| value)
}

impl Stock {
    fn load() -> Result<Self> {
        let things: Vec<(String, (String, String))> = stock_table("THINGS")?;
        let places: Vec<(String, Place)> = stock_table("PLACES")?;
        let holes = things.iter().filter(|(_, (parts, _))| parts.contains("hole ")).map(|(n, _)| n.clone()).collect();
        let scenery = places
            .iter()
            .flat_map(|(_, p)| p.set.split(';').chain(p.extra.iter().map(String::as_str)))
            .filter_map(|s| s.split_ascii_whitespace().next())
            .chain(places.iter().flat_map(|(_, p)| p.back.split_ascii_whitespace()))
            .map(str::to_owned)
            .collect();
        let moods: Vec<(String, String)> = stock_table("MOODS")?;
        let patterns = things
            .iter()
            .map(|(_, (_, p))| p)
            .chain(places.iter().map(|(_, p)| &p.calls))
            .chain(moods.iter().map(|(_, p)| p))
            .filter(|p| !p.is_empty())
            .map(|p| Ok((p.clone(), Re::new(p, Flags::IGNORECASE)?)))
            .collect::<Result<_>>()?;
        let aliases = things
            .iter()
            .filter(|(_, (_, p))| !p.is_empty())
            .map(|(n, (_, p))| Ok((n.clone(), Re::new(p, Flags::EMPTY)?)))
            .collect::<Result<_>>()?;
        Ok(Self {
            things,
            places,
            holes,
            scenery,
            patterns,
            aliases,
            alone: serde_json::from_str(include_str!("song_space_text/alone.json")).map_err(|_| Fault::Missing("ALONE"))?,
            roles: stock_table("ROLES")?,
            lights: stock_table("LIGHTS")?,
            tops: stock_table("TOPS")?,
            styles: stock_table("STYLES")?,
            lives: stock_table("LIVES")?,
        })
    }

    fn place(&self, name: &str) -> Result<&Place> {
        lookup(&self.places, name).ok_or(Fault::Missing("place"))
    }
    fn mood(&self, name: &str) -> Result<&Mood> {
        lookup(&self.lights, name).ok_or(Fault::Missing("mood"))
    }
}

fn stock_table<T: serde::de::DeserializeOwned>(name: &'static str) -> Result<Vec<(String, T)>> {
    let data = match name {
        "THINGS" => include_str!("song_space_text/things.json"),
        "PLACES" => include_str!("song_space_text/places.json"),
        "ROLES" => include_str!("song_space_text/roles.json"),
        "LIGHTS" => include_str!("song_space_text/lights.json"),
        "TOPS" => include_str!("song_space_text/tops.json"),
        "STYLES" => include_str!("song_space_text/styles.json"),
        "LIVES" => include_str!("song_space_text/lives.json"),
        "MOODS" => include_str!("song_space_text/moods.json"),
        "KINDS_OF_MUSIC" => include_str!("song_space_text/kinds_of_music.json"),
        "NATURAL" => include_str!("song_space_text/natural.json"),
        "FLOORS" => include_str!("song_space_text/floors.json"),
        _ => return Err(Fault::Missing(name)),
    };
    serde_json::from_str(data).map_err(|_| Fault::Missing(name))
}

fn stock() -> Result<&'static Stock> {
    static STOCK_DATA: LazyLock<Result<Stock>> = LazyLock::new(Stock::load);
    STOCK_DATA.as_ref().map_err(|e| match e {
        Fault::Missing(name) => Fault::Missing(name),
        Fault::Pattern(error) => Fault::Pattern(ReError { pos: error.pos, msg: error.msg.clone() }),
        _ => Fault::Missing("stock"),
    })
}

fn called<'a>(name: &str, among: impl IntoIterator<Item = &'a str> + Clone) -> Result<Option<String>> {
    let name = _word(name)?;
    if among.clone().into_iter().any(|n| n == name) {
        return Ok(Some(name));
    }
    let padded = format!("-{name}-");
    if let Some(n) = among.clone().into_iter().filter(|n| padded.contains(&format!("-{n}-"))).min_by_key(|n| std::cmp::Reverse(n.len())) {
        return Ok(Some(n.into()));
    }
    for w in name.rsplit('-').filter(|w| {
        w.len() > 2
            && !includes(
                "the giant huge tiny small big old one red white black gold golden glass light paper lit single strip brass great",
                w,
            )
    }) {
        for one in [w, w.strip_suffix('s').unwrap_or(w), w.strip_suffix("es").unwrap_or(w)] {
            if let Some(n) =
                among.clone().into_iter().filter(|n| n.split('-').any(|part| part == one) || one.ends_with(n)).min_by_key(|n| n.len())
            {
                return Ok(Some(n.into()));
            }
        }
    }
    let said = name.replace('-', " ");
    let stock = stock()?;
    for n in among {
        if let Some(re) = stock.aliases.get(n)
            && re.search(&said)?.is_some()
        {
            return Ok(Some(n.into()));
        }
    }
    Ok(None)
}

fn any_thing(name: &str) -> Result<Option<String>> {
    called(name, stock()?.things.iter().map(|(n, _)| n.as_str()))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Set {
    pub form: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub how: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub every: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub off: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moves: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fn line_number(s: &str) -> Result<i64> {
    i64::try_from(num::int_of(s)?).map_err(|_| Fault::NumberTooLarge)
}

pub fn _sets(value: &str, forms: &Forms) -> Result<Vec<Set>> {
    let stock = stock()?;
    let mut out = Vec::new();
    for one in value.split(';') {
        let clean = one.replace(',', " ");
        let words = text::split(&clean);
        let mut form = None;
        for w in &words {
            let w = _word(w)?;
            if forms.contains_key(&w) || lookup(&stock.things, &w).is_some() {
                form = Some(w);
                break;
            }
        }
        let how = words.iter().map(|w| text::lower(w)).find(|w| includes("one ring both left right over scatter far cross", w));
        let (Some(form), Some(how)) = (form.filter(|form| !form.is_empty()), how) else { continue };
        let mut n = Vec::new();
        let mut size = None;
        for w in &words {
            if re!(NUMBER).fullmatch(w)?.is_some() {
                let v = float(w)?;
                if v >= 0.0 {
                    n.push(v);
                }
            }
            if size.is_none()
                && let Some(m) = re!(r"x(\d*\.?\d+)").fullmatch(w)?
            {
                size = m.group(1).map(float).transpose()?;
            }
        }
        let (every, off) = if one.contains("every") || one.contains("distance") {
            (_named(one, "every", 0.0, 80.0, 0.0)?, _named(one, "distance", 0.0, 90.0, 0.0)?)
        } else {
            (n.first().copied().unwrap_or(0.0), n.get(1).copied().unwrap_or(0.0))
        };
        let moves = words.into_iter().find(|w| includes(LIVELY, w)).map(str::to_owned);
        let at = re!(r"\bL(\d+)\b").search(one)?.and_then(|m| m.group(1)).map(line_number).transpose()?;
        out.push(Set {
            form,
            how: Some(how),
            every: Some(every.min(80.0)),
            off: Some(off.min(90.0)),
            size: Some(size.unwrap_or(1.0).clamp(0.3, 3.0)),
            moves,
            at,
            extra: BTreeMap::new(),
        });
    }
    Ok(out)
}

pub fn _thing_in(value: &str, own: &Forms) -> Result<Option<String>> {
    let stock = stock()?;
    let mut words = Vec::new();
    for word in re!(r"[\s,;]+").split(value)?.into_iter().flatten() {
        let word = _word(&word)?;
        if word.is_empty() {
            continue;
        }
        if own.contains_key(&word) || lookup(&stock.things, &word).is_some() {
            return Ok(Some(word));
        }
        if !includes(LIVELY, &word) && re!(r"[xl]?\d+").fullmatch(&word)?.is_none() {
            words.push(word);
        }
    }
    any_thing(&words.join(" "))
}

pub fn _rows(value: &str) -> Result<Vec<(String, String, String)>> {
    let mut out = Vec::new();
    let re = re!(r"[\s*`#-]*([A-Z]+\d*)[ \t]*([\w -]*?)[*`]*\s*:\s*(.+)$");
    for line in text::splitlines(value) {
        if let Some(m) = re.match_(&line)? {
            out.push((
                m.group(1).unwrap_or("").to_owned(),
                text::strip(m.group(2).unwrap_or("")).to_owned(),
                text::strip(m.group(3).unwrap_or("")).to_owned(),
            ));
        }
    }
    Ok(out)
}

pub fn _part(kind: &str, matter: &str, position: [f64; 3], size: [f64; 3]) -> Part {
    let [x, y, z] = position;
    let [w, h, d] = size;
    Part { kind: kind.to_owned(), matter: Some(matter.to_owned()), x, y, z, w, h, d, turn: Some(0.0), tilt: Some(0.0), ..Part::default() }
}

/// Whether the store has a thing of this name; any other was drawn for its song.
pub fn in_store(name: &str) -> bool {
    stock().is_ok_and(|stock| lookup(&stock.things, name).is_some())
}

fn thing(name: &str) -> Result<Vec<Part>> {
    let stock = stock()?;
    let (parts, _) = lookup(&stock.things, name).ok_or(Fault::Missing("thing"))?;
    let mut out = Vec::new();
    for one in parts.split(';') {
        let words = text::split(one);
        let [kind, role, fields @ ..] = words.as_slice() else { return Err(Fault::Missing("stock part")) };
        let leaf = fields.iter().position(|w| *w == "leaf");
        let numbers =
            fields.get(..leaf.unwrap_or(fields.len())).ok_or(Fault::IndexOutside)?.iter().map(|s| float(s)).collect::<Result<Vec<_>>>()?;
        let [x, y, z, w, h, d, ..] = numbers.as_slice() else { return Err(Fault::Missing("stock dimensions")) };
        let hole = *kind == "hole";
        let matter = if hole { "" } else { lookup(&stock.roles, role).ok_or(Fault::Missing("role"))? };
        let mut part = _part(kind, matter, [*x, *y, *z], [*w, *h, *d]);
        part.turn = Some(numbers.get(6).copied().unwrap_or(0.0));
        part.tilt = Some(numbers.get(7).copied().unwrap_or(0.0));
        part.shape = hole.then(|| (*role).to_owned());
        if leaf.is_some() {
            part.leaf = Some(lookup(&stock.roles, fields.last().ok_or(Fault::Missing("leaf"))?).ok_or(Fault::Missing("role"))?.clone());
        }
        out.push(part);
    }
    Ok(out)
}

macro_rules! fields {
    ($name:ident { $($field:ident: $ty:ty),* $(,)? } $(; $extra:ident)?) => {
        #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
        pub struct $name {
            $(#[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")] pub $field: Option<$ty>,)*
            $(#[serde(flatten)] pub $extra: BTreeMap<String, serde_json::Value>,)?
        }
    };
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(de: D) -> Result<Option<T>, D::Error> {
    T::deserialize(de).map(Some)
}

fields!(Weather { kind: String, shape: String, heading: f64, force: f64, intent: String, peak: f64 }; extra);
fields!(Sky { top: String, low: String, stars: f64, clouds: f64, disc: bool }; extra);
fields!(Light { color: String, from: f64, height: f64, strong: f64, fill: f64 }; extra);
fields!(Ground { matter: String, wet: f64, relief: f64, sea: String }; extra);
fields!(Line { on: String, act: String }; extra);
fields!(Back { forms: Vec<Set>, close: bool, off: f64, giant: Set }; extra);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Deed {
    pub act: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fields!(Plan {
    place: String, mood: String, hero: Set, set: Vec<Set>, forms: Forms, lines: BTreeMap<String, Line>,
    idea: String, stunt: String, accent: f64, weather: Nullable<Weather>, atmosphere: Weather, patterns: BTreeMap<String, String>,
    r#move: String, she: Vec<Deed>, words: Vec<String>, sky: Sky, light: Light, haze: f64, air: String,
    matters: Matters, ground: Ground, letters: String, back: Back, ink: String, palette: Vec<String>, behind: f64, board: String,
    t: f64, end: f64, hook: bool, energy: f64, link: Nullable<String>, way: String, thing: Nullable<String>, entry: Nullable<String>, told: String,
}; extra);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Nullable<T>(pub Option<T>);

impl Plan {
    /// `{**told, **{key: value for key, value in more.items() if value}}` for what [`read_scene`] writes: whatever somebody
    /// has said about the scene takes the place of what the director's line told.
    pub fn dressed_by(&mut self, more: Self) {
        fn take<T>(into: &mut Option<T>, from: Option<T>, says: impl FnOnce(&T) -> bool) {
            if from.as_ref().is_some_and(says) {
                *into = from;
            }
        }
        take(&mut self.forms, more.forms, |v| !v.is_empty());
        take(&mut self.lines, more.lines, |v| !v.is_empty());
        take(&mut self.idea, more.idea, |v| !v.is_empty());
        take(&mut self.stunt, more.stunt, |v| !v.is_empty());
        take(&mut self.accent, more.accent, |v| *v != 0.0);
        take(&mut self.weather, more.weather, |v| v.0.is_some());
        take(&mut self.patterns, more.patterns, |v| !v.is_empty());
        take(&mut self.r#move, more.r#move, |v| !v.is_empty());
        take(&mut self.hero, more.hero, |_| true);
        take(&mut self.set, more.set, |v| !v.is_empty());
        take(&mut self.she, more.she, |v| !v.is_empty());
        take(&mut self.words, more.words, |v| !v.is_empty());
    }

    fn set_stunt(&mut self, stunt: Stunt) {
        self.stunt = Some(stunt.stunt);
        self.accent = Some(stunt.accent);
    }
}

pub const BOARDS: &str = "stand wall hang wrap float door scatter shadow road";
pub const ACTS: &str = "drop stack push swing float magnet blow throw shatter melt merge ribbon inflate jamo brush stretch echo";
pub const MOVES: &str = "walk glide low rise sink high fly push still orbit";
const SURFACE_ROLES: [&str; 4] = ["floor", "body", "trim", "cloth"];

fn first_word(value: &str, choices: &str) -> Result<Option<String>> {
    Ok(matches(re!(r"[a-z]+"), value)?.into_iter().find(|s| includes(choices, s)).map(str::to_owned))
}

pub fn read_scene(value: &str) -> Result<Plan> {
    let rows = _rows(value)?;
    let mut forms = Forms::new();
    let roles =
        Matters(stock()?.roles.iter().map(|(_, role)| (role.clone(), Matter { kind: Some(role.clone()), ..Matter::default() })).collect());
    for (key, name, value) in &rows {
        if key == "FORM" && !name.is_empty() && forms.len() < 2 {
            let mut parts = Vec::new();
            for row in value.split(';').take(14) {
                if let Some(p) = part(row, &roles)? {
                    parts.push(p);
                }
            }
            if parts.len() > 2 {
                _centred(&mut parts)?;
                forms.insert(_word(name)?, parts);
            }
        }
    }
    let mut plan = Plan::default();
    let mut lines = BTreeMap::new();
    for (key, name, value) in rows {
        let low = text::lower(&value);
        match key.as_str() {
            "IDEA" => plan.idea = Some(text::slice_chars(&value, None, Some(300))),
            "STUNT" => {
                if let Some(s) = _stunt(&low)? {
                    plan.set_stunt(s);
                }
            }
            "WEATHER" => {
                if let Some(e) = atmosphere::read(&low)? {
                    plan.weather = Some(Nullable(Some(e)));
                }
            }
            "TEXTURE" => {
                let name = text::lower(&name);
                if SURFACE_ROLES.contains(&name.as_str()) && re!(r"[a-z]{2,18}(?:-[a-z]{2,18}){0,4}").fullmatch(&low)?.is_some() {
                    plan.patterns.get_or_insert_default().insert(name, low);
                }
            }
            "MOVE" => plan.r#move = Some(first_word(&low, MOVES)?.unwrap_or_else(|| "glide".into())),
            "HERO" => {
                if let Some(form) = _thing_in(&low, &forms)? {
                    plan.hero = Some(Set {
                        form,
                        moves: first_word(&low, LIVELY)?,
                        at: re!(r"\bl(\d+)\b").search(&low)?.and_then(|m| m.group(1)).map(line_number).transpose()?,
                        ..Set::default()
                    });
                }
            }
            "SET" => {
                let sets = plan.set.get_or_insert_default();
                sets.extend(
                    _sets(&value, &forms)?.into_iter().filter(|s| s.how.as_deref() != Some("one")).take(3usize.saturating_sub(sets.len())),
                );
            }
            "SHE" => {
                let mut she = Vec::new();
                for m in re!(r"\b(on|push|before|behind|above|inside)\b[^;]*?(?:\bL(\d+)|;|$)").finditer(&value)?.into_iter().take(4) {
                    she.push(Deed {
                        act: m.group(1).unwrap_or("").to_owned(),
                        at: m.group(2).map(line_number).transpose()?,
                        extra: BTreeMap::new(),
                    });
                }
                plan.she = Some(she);
            }
            "WORDS" => {
                plan.words = Some(matches(re!(r"[a-z]+"), &low)?.into_iter().filter(|w| includes(BOARDS, w)).map(str::to_owned).collect())
            }
            _ => {
                if let Some(m) = re!(r"L(\d+)").fullmatch(&key)?
                    && lines.len() < 6
                {
                    let said = Line { on: first_word(&low, BOARDS)?, act: first_word(&low, ACTS)?, extra: BTreeMap::new() };
                    if said.on.is_some() || said.act.is_some() {
                        lines.insert(line_number(m.group(1).unwrap_or(""))?.to_string(), said);
                    }
                }
            }
        }
    }
    plan.forms = Some(forms);
    plan.lines = Some(lines);
    Ok(plan)
}

pub fn _opened(scene: &mut Plan, name: &str, where_: &str) -> Result<String> {
    let name = called(name, stock()?.holes.iter().map(String::as_str))?.unwrap_or_else(|| "door".to_owned());
    let key = format!("{name}-{where_}");
    scene.forms.as_mut().ok_or(Fault::Missing("forms"))?.insert(key.clone(), thing(&name)?);
    Ok(key)
}

pub fn _flat(scene: &mut Plan, name: &str, where_: &str) -> Result<String> {
    let tops = &stock()?.tops;
    let name = called(name, tops.iter().map(|(n, _)| n.as_str()))?.unwrap_or_else(|| "table".to_owned());
    let &(y, r) = lookup(tops, &name).ok_or(Fault::Missing("top"))?;
    let up = (0.7 - y).max(0.0);
    let mut parts = Vec::new();
    if up > 0.1 {
        parts.push(_part("disc", "trim", [0.0; 3], [r, 0.06, r]));
        parts.push(_part("post", "trim", [0.0, 0.06, 0.0], [r * 0.3, up - 0.06, r * 0.3]));
    }
    parts.extend(thing(&name)?.into_iter().filter(|p| p.y + p.h <= y + 0.01 && p.kind != "hole").map(|mut p| {
        p.y += up;
        p
    }));
    parts.push(_part("disc", "pale", [0.0, y + up, 0.0], [2.0 * r, 0.02, 2.0 * r]));
    let key = format!("{name}-{where_}");
    scene.forms.as_mut().ok_or(Fault::Missing("forms"))?.insert(key.clone(), parts);
    Ok(key)
}

fields!(Journey { rule: String, world: String, stuff: String, colours: String, scenes: Vec<Told> });
fields!(Told {
    told: String, link: Nullable<String>, thing: String, place: String, light: String, hero: String, moves: Nullable<String>,
    at: Nullable<i64>, with: Vec<String>, idea: String, she: Vec<String>, stunt: String, accent: f64, look: Look,
}; extra);

fn linked(q: &Told) -> Option<&str> {
    q.link.as_ref().and_then(|v| v.0.as_deref())
}
fn set_link(q: &mut Told, link: Option<String>) {
    q.link = Some(Nullable(link));
}

fn links(scene: &Scene) -> Vec<&str> {
    scene.links.as_ref().filter(|v| !v.is_empty()).map_or_else(|| LINKS.to_vec(), |v| v.iter().map(String::as_str).collect())
}

pub fn read_journey(value: &str, scenes: &[Scene]) -> Result<Option<Journey>> {
    const FIELDS: [&str; 8] = ["PLACE", "LIGHT", "HERO", "WITH", "IDEA", "SHE", "LINK", "STUNT"];
    let stock = stock()?;
    let field = |name: &str| -> Result<Option<String>> {
        Ok(Re::new(&format!(r"^\W*{name}\W*:\s*(.+)$"), Flags::MULTILINE)?
            .search(value)?
            .and_then(|m| m.group(1))
            .map(|s| text::slice_chars(text::strip(s), None, Some(600))))
    };
    let mut journey =
        Journey { rule: field("RULE")?, world: field("WORLD")?, stuff: field("STUFF")?, colours: field("COLOURS")?, scenes: None };
    let mut rows =
        vec![Told { told: Some(String::new()), link: Some(Nullable(None)), thing: Some(String::new()), ..Told::default() }; scenes.len()];
    for m in re!(r"(?m)^\W*S(\d+)\W*:\s*(.+(?:\n(?!\W*S\d+\W*:).+)*)").finditer(value)? {
        let k = usize::try_from(line_number(m.group(1).unwrap_or(""))?).unwrap_or(usize::MAX);
        let Some(q) = rows.get_mut(k) else { continue };
        let told = text::slice_chars(text::strip(&re!(r"\s*\n\s*").sub(" ", m.group(2).unwrap_or(""))?), None, Some(900));
        let mut fields = BTreeMap::new();
        for (n, one) in told.split('|').enumerate() {
            let label = re!(r"[\s*]*(PLACE|LIGHT|HERO|WITH|IDEA|SHE|LINK|STUNT)\b[\s*:]*(.*)").match_(one)?;
            let fallback = if n > 4 && re!(r"\s*(into|out|onto|lift|under)\b").match_(one)?.is_some() {
                "LINK"
            } else {
                FIELDS.get(n).copied().unwrap_or("STUNT")
            };
            let key = label.as_ref().and_then(|m| m.group(1)).unwrap_or(fallback);
            let raw = label.as_ref().and_then(|m| m.group(2)).unwrap_or(one);
            fields.entry(key).or_insert(text::strip_of(raw, " .*"));
        }
        let get = |key| fields.get(key).copied().unwrap_or("");
        let link = get("LINK").replace(':', " ");
        let (kind, thing) = link.split_once(' ').unwrap_or((&link, ""));
        let kind = text::lower(kind);
        let thing = _word(&re!(r"(?i)^(the|a|an)\s+").sub("", text::strip(thing))?)?;
        let moves = first_word(&text::lower(get("HERO")), LIVELY)?;
        let references = format!("{} {} {}", get("HERO"), get("SHE"), get("IDEA"));
        let at = re!(r"(?i)\bL(?:INE)?\s?(\d+)").search(&references)?.and_then(|m| m.group(1)).map(line_number).transpose()?;
        let hero =
            _word(&re!(r"\b(turning|swinging|floating|beating|toppling|rising|growing|shrinking|L\d+|x[\d.]+)\b").sub("", get("HERO"))?)?;
        let with = get("WITH").split(',').filter(|s| !text::strip(s).is_empty()).map(_word).collect::<Result<Vec<_>>>()?;
        let mut she = Vec::new();
        for act in DEEDS.split_ascii_whitespace() {
            if Re::new(&format!(r"\b{act}\b"), Flags::EMPTY)?.search(get("SHE"))?.is_some() {
                she.push(act.to_owned());
                break;
            }
        }
        let place = _word_parts(get("PLACE"))?.into_iter().find(|s| lookup(&stock.places, s).is_some()).unwrap_or_default();
        let light = _word_parts(get("LIGHT"))?.into_iter().find(|s| lookup(&stock.lights, s).is_some()).unwrap_or_default();
        let idea = text::slice_chars(get("IDEA"), None, Some(300));
        let stunt = _stunt(get("STUNT"))?;
        *q = Told {
            told: Some(told),
            link: Some(Nullable(LINKS.contains(&kind.as_str()).then_some(kind))),
            thing: Some(text::slice_chars(&thing, None, Some(30))),
            place: Some(place),
            light: Some(light),
            hero: Some(hero),
            moves: Some(Nullable(moves)),
            at: Some(Nullable(at)),
            with: Some(with),
            idea: Some(idea),
            she: Some(she),
            stunt: stunt.as_ref().map(|s| s.stunt.clone()),
            accent: stunt.map(|s| s.accent),
            look: None,
            extra: BTreeMap::new(),
        };
    }
    for m in re!(r"S(\d+)(?:\s*[-\u2013]\s*S?(\d+))?\W*?(#[0-9a-fA-F]{6})\W+(#[0-9a-fA-F]{6})(?:\W+(#[0-9a-fA-F]{6}))?")
        .finditer(journey.colours.as_deref().unwrap_or(""))?
    {
        let first = usize::try_from(line_number(m.group(1).unwrap_or(""))?).unwrap_or(usize::MAX);
        let last = m.group(2).map(line_number).transpose()?.map_or(first, |n| usize::try_from(n).unwrap_or(usize::MAX));
        let light = m.group(4).unwrap_or("");
        let look = Look {
            shade: m.group(3).map(text::lower),
            light: Some(text::lower(light)),
            other: Some(text::lower(m.group(5).unwrap_or(light))),
            day: None,
            extra: BTreeMap::new(),
        };
        for q in rows.iter_mut().skip(first).take(last.saturating_add(1).saturating_sub(first)) {
            q.look = Some(look.clone());
        }
    }
    if (rows.iter().filter(|q| q.told.as_ref().is_some_and(|s| !s.is_empty())).count() as f64) < 1.0_f64.max(rows.len() as f64 * 0.7) {
        return Ok(None);
    }
    let tops: Vec<_> = stock.tops.iter().map(|(n, _)| n.as_str()).collect();
    let holes: Vec<_> = stock.holes.iter().map(String::as_str).collect();
    let count = rows.len();
    let mut previous = None;
    for (k, scene) in scenes.iter().enumerate().take(count.saturating_sub(1)) {
        let next = rows.get(k.saturating_add(1)).ok_or(Fault::IndexOutside)?.clone();
        let q = rows.get_mut(k).ok_or(Fault::IndexOutside)?;
        let able = links(scene);
        let first = *able.first().ok_or(Fault::EmptySelection)?;
        let current = linked(q);
        let chosen = if let Some(n) = current.filter(|n| able.contains(n) && Some(*n) != previous.as_deref()) {
            n.to_owned()
        } else {
            able.iter()
                .skip(k.checked_rem(able.len()).ok_or(Fault::EmptySelection)?)
                .chain(&able)
                .copied()
                .find(|n| Some(*n) != previous.as_deref() && Some(*n) != linked(&next))
                .unwrap_or(first)
                .to_owned()
        };
        let fit = match chosen.as_str() {
            "into" | "out" => &holes,
            "onto" | "lift" => &tops,
            _ => {
                q.thing = Some("opening".into());
                set_link(q, Some(chosen.clone()));
                previous = Some(chosen);
                continue;
            }
        };
        let thing = called(q.thing.as_deref().unwrap_or(""), fit.iter().copied())?;
        let thing = if let Some(name) = thing {
            name
        } else {
            let offset = k.saturating_mul(5).saturating_add(count).checked_rem(fit.len()).ok_or(Fault::EmptySelection)?;
            let fallback = *fit.get(offset).ok_or(Fault::IndexOutside)?;
            q.hero
                .iter()
                .chain(next.hero.iter())
                .chain(q.with.iter().flatten())
                .find(|s| fit.contains(&s.as_str()))
                .map_or_else(|| fallback.to_owned(), Clone::clone)
        };
        q.thing = Some(thing);
        set_link(q, Some(chosen.clone()));
        previous = Some(chosen);
    }
    if let Some(last) = rows.last_mut() {
        set_link(last, None);
    }
    journey.scenes = Some(rows);
    Ok(Some(journey))
}

pub fn scene_prompt(journey: &Journey, k: i64, one: &Scene, text: &Text, wishes: &str, library: &str, matters: &Matters) -> Result<String> {
    let scenes = journey.scenes.as_deref().ok_or(Fault::Missing("scenes"))?;
    let index = |i| num::index(i, scenes.len());
    let told = |i| scenes.get(index(i).ok_or(Fault::IndexOutside)?).and_then(|q| q.told.as_deref()).ok_or(Fault::Missing("told"));
    let mut rows = Vec::new();
    for (name, val) in [("RULE", &journey.rule), ("WORLD", &journey.world)] {
        if let Some(val) = val {
            rows.push(format!("{name}: {val}"));
        }
    }
    let roles = SURFACE_ROLES
        .iter()
        .map(|&role| {
            let kind = matters.get(role).and_then(|m| m.kind.as_deref()).ok_or(Fault::Missing("surface kind"))?;
            Ok(format!("{role} is {kind}"))
        })
        .collect::<Result<Vec<_>>>()?;
    rows.push(format!("Surfaces: {}", roles.join(", ")));
    rows.push(format!("Texture library (use only the names, not the descriptions in parentheses): {library}"));
    let i = index(k).ok_or(Fault::IndexOutside)?;
    if let Some(name) = scenes.get(i).and_then(|q| q.place.as_deref())
        && let Some(place) = lookup(&stock()?.places, name)
    {
        let weather = if includes(INDOORS, name) { "indoors: no weather" } else { "outdoors" };
        rows.push(format!("Location: {} ({weather}).", place.description));
    }
    if k != 0 {
        rows.push(format!("The scene before: {}", told(k.saturating_sub(1))?));
    }
    let hook = if one.hook.ok_or(Fault::Missing("hook"))? { ", the hook: the largest and brightest of all" } else { "" };
    rows.push(format!(
        "YOUR SCENE, S{k}, {} s, energy {} of 10{hook}: {}",
        num::fixed(one.duration()?, 0),
        num::round(one.energy.ok_or(Fault::Missing("energy"))? * 10.0)?,
        told(k)?
    ));
    rows.push(format!("Its lines: {}", scene_lines(one, text)?));
    let next = k.saturating_add(1);
    if next < i64::try_from(scenes.len()).unwrap_or(i64::MAX) {
        rows.push(format!("The scene after it: {}", text::slice_chars(told(next)?, None, Some(300))));
    }
    let mut heroes = Vec::new();
    for (j, q) in scenes.iter().enumerate() {
        if j != i
            && let Some(n) = q.hero.as_deref().filter(|s| !s.is_empty())
            && !heroes.contains(&n)
        {
            heroes.push(n);
        }
    }
    rows.push(format!("Heroes of the other scenes, which are not yours: {}", heroes.join(", ")));
    if !wishes.is_empty() {
        rows.push(wishes.to_owned());
    }
    Ok(rows.join("\n"))
}

pub fn _turned(links: &mut [Told], looks: &[Look], scenes: &[Scene]) -> Result<()> {
    for (q, (now, after)) in links.iter_mut().zip(looks.iter().zip(looks.iter().skip(1))) {
        if linked(Some(&*q).filter(|q| q.link.is_some()).ok_or(Fault::Missing("link"))?) == Some("onto") && now != after {
            let name = q.thing.as_deref().ok_or(Fault::Missing("thing"))?;
            q.thing = Some(called(name, stock()?.holes.iter().map(String::as_str))?.unwrap_or_else(|| "door".into()));
            set_link(q, Some("into".into()));
        }
    }
    for k in 1..links.len() {
        let prev = k.saturating_sub(1);
        if linked(links.get(prev).filter(|q| q.link.is_some()).ok_or(Fault::Missing("link"))?) == Some("out")
            && linked(links.get(k).filter(|q| q.link.is_some()).ok_or(Fault::Missing("link"))?) == Some("into")
            && scenes.get(k).ok_or(Fault::IndexOutside)?.duration()? < 16.0
        {
            let lift = k > 1 && links.get(k.saturating_sub(2)).and_then(linked) == Some("under");
            let q = links.get_mut(prev).ok_or(Fault::IndexOutside)?;
            set_link(q, Some(if lift { "lift" } else { "under" }.into()));
            q.thing = Some(if lift { stock()?.tops.first().ok_or(Fault::EmptySelection)?.0.clone() } else { "opening".into() });
        }
    }
    Ok(())
}

pub fn _dry(scene: &mut Plan, before: &[f64]) -> Result<()> {
    let ground = scene.ground.as_mut().ok_or(Fault::Missing("ground"))?;
    let matter = scene.matters.as_mut().and_then(|m| m.get_mut(ground.matter.as_deref()?)).ok_or(Fault::Missing("floor matter"))?;
    let kind = matter.kind.as_deref().ok_or(Fault::Missing("kind"))?;
    if kind == "water"
        || scene.link.as_ref().ok_or(Fault::Missing("link"))?.0.as_deref() == Some("under")
        || scene.atmosphere.as_ref().and_then(|a| a.kind.as_deref()) == Some("rain")
        || ground.wet.ok_or(Fault::Missing("wet"))? > 0.6 && before.iter().copied().reduce(f64::max).unwrap_or(0.0) < 0.3
    {
        return Ok(());
    }
    ground.wet = Some(0.0);
    if kind == "lacquer" {
        matter.kind = Some("concrete".into());
    }
    Ok(())
}

pub fn _under_the_sky_of(scene: &mut Plan, before: &Plan) -> Result<()> {
    let stock = stock()?;
    let mut floor = scene.matters.as_ref().and_then(|m| m.get("floor")).ok_or(Fault::Missing("floor"))?.clone();
    let mut matters = before.matters.clone().ok_or(Fault::Missing("matters"))?;
    let old = stock.mood(before.mood.as_deref().ok_or(Fault::Missing("mood"))?)?.day;
    if stock.mood(scene.mood.as_deref().ok_or(Fault::Missing("mood"))?)?.day != old {
        floor.color = Some(matters.get("floor").and_then(|m| m.color.clone()).ok_or(Fault::Missing("floor color"))?);
        if !old && scene.atmosphere.as_ref().and_then(|a| a.kind.as_deref()) == Some("sun") {
            scene.atmosphere = None;
        }
    }
    scene.sky = Some(before.sky.clone().ok_or(Fault::Missing("sky"))?);
    scene.light = Some(before.light.clone().ok_or(Fault::Missing("light"))?);
    scene.haze = Some(before.haze.ok_or(Fault::Missing("haze"))?);
    scene.ink = Some(before.ink.clone().ok_or(Fault::Missing("ink"))?);
    scene.mood.clone_from(&before.mood);
    matters.set("floor", floor);
    scene.matters = Some(matters);
    Ok(())
}

pub fn _looks_by_sheet(scenes: &[Scene], sheet: &Sheet, palette: &[String], seed: &[u8]) -> Result<Vec<Look>> {
    let get = |key| sheet.get(key).map_or("", String::as_str);
    let told = format!("{} {}", get("LIGHT"), get("COLOURS"));
    let night = _call("night|midnight|dark|neon|dusk|black|moon|dim", &told)?;
    let bright = _call(r"noon|\bday|morning|overcast|dawn|bright|white|sun|pastel", &told)?;
    let day = if night != 0 || bright != 0 { bright > night } else { seed.get(3).ok_or(Fault::IndexOutside)? % 2 != 0 };
    let last = palette.last().ok_or(Fault::IndexOutside)?;
    let mut main = last;
    for c in palette {
        if _chroma(c)? > 0.07 || day && _hls(c)?.1 > 0.6 {
            main = c;
            break;
        }
    }
    let mut strong = palette.iter().map(|c| Ok((c, _chroma(c)?))).collect::<Result<Vec<_>>>()?;
    strong.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (h, _, s) = _hls(main)?;
    let mut other = None;
    for &(c, chroma) in &strong {
        if c != main && (_apart(_hls(c)?.0, h) > 0.07 || s < 0.15) && chroma > 0.12 {
            other = Some(c.clone());
            break;
        }
    }
    let other = match other {
        Some(c) => c,
        None => _against(main)?,
    };
    let third = strong.iter().map(|&(c, _)| c).find(|c| *c != main && **c != other).unwrap_or(main);
    let dark = darkest(palette)?;
    let mut turn = scenes.len();
    for (k, scene) in scenes.iter().enumerate().skip(2) {
        if scene.t.ok_or(Fault::Missing("t"))? > 0.6 * scenes.last().and_then(|s| s.end).ok_or(Fault::Missing("end"))? {
            turn = k;
            break;
        }
    }
    let separate = _chroma(third)? > 0.2 && third != main && *third != other;
    let first = look(dark, main, &other, day);
    let second = if separate { look(&other, third, &other, !day) } else { look(&other, &other, main, !day) };
    Ok((0..scenes.len()).map(|k| if k < turn { first.clone() } else { second.clone() }).collect())
}

fn look(shade: &str, light: &str, other: &str, day: bool) -> Look {
    Look { shade: Some(shade.into()), light: Some(light.into()), other: Some(other.into()), day: Some(day), extra: BTreeMap::new() }
}

#[derive(Clone)]
struct Shade {
    color: String,
    h: f64,
    l: f64,
    chroma: f64,
    weight: f64,
}

impl Shade {
    fn new(color: &str, rank: Option<usize>) -> Result<Self> {
        let (h, l, sat) = _hls(color)?;
        let chroma = sat * (1.0 - (2.0 * l - 1.0).abs());
        let weight = rank.map_or(chroma, |i| {
            sat * 1.0_f64.min(4.0 * l).min(4.0 * (1.0 - l))
                * if i == 0 { 5.0 } else { 1.0 }
                * if h > 0.02 && h < 0.12 && sat < 0.62 { 0.4 } else { 1.0 }
        });
        Ok(Self { color: color.into(), h, l, chroma, weight })
    }
}

fn winning(colors: &[&Shade]) -> Option<String> {
    let mut best = None;
    for q in colors {
        let worth = sum(colors.iter().filter(|c| _apart(c.h, q.h) < 0.07).map(|c| c.weight)) + 0.3 * q.weight;
        if best.is_none_or(|(_, w)| worth > w) {
            best = Some((*q, worth));
        }
    }
    best.map(|(c, _)| c.color.clone())
}

fn smoothed(v: &[f64; 12]) -> [f64; 12] {
    std::array::from_fn(|i| {
        (v.get(i.saturating_add(11) % 12).copied().unwrap_or_default()
            + 2.0 * v.get(i).copied().unwrap_or_default()
            + v.get(i.saturating_add(1) % 12).copied().unwrap_or_default())
            / 4.0
    })
}

pub fn _looks_by_video(scenes: &[Scene], seen: Option<&Seen>, palette: &[String], sheet: &Sheet) -> Result<Option<Vec<Look>>> {
    let n = scenes.len();
    let shown = seen.and_then(|s| s.scenes.as_ref());
    let rows: Vec<_> = (0..n).map(|k| shown.and_then(|v| v.iter().rev().find(|(j, _)| *j == k)).map_or("", |(_, s)| s.as_str())).collect();
    let mut known = Vec::new();
    let night = if re!(r"midnight|black sky").search(sheet.get("LIGHT").map_or("", String::as_str))?.is_some() { 0.35 } else { 0.04 };
    for (k, row) in rows.iter().enumerate() {
        let mut shades = Vec::new();
        for (j, c) in matches(re!(r"\b[0-9a-fA-F]{6}\b"), row)?.into_iter().enumerate() {
            shades.push(Shade::new(&format!("#{}", text::lower(c)), Some(j))?);
        }
        if shades.is_empty() {
            continue;
        }
        let bright = sum(shades.iter().take(2).map(|c| c.l)) / shades.len().min(2) as f64 - 0.5
            + 0.16 * matches(re!(r"daylight|\bsun|bright|high-key|creamy|airy"), row)?.len() as f64
            - 0.12 * matches(re!(r"dark|night|deep|dim\b|black|shadow"), row)?.len() as f64;
        let mut weight = [0.02; 12];
        for c in &shades {
            let bin = usize::try_from(num::trunc(c.h * 12.0 + 0.5)?).map_err(|_| Fault::IndexOutside)?;
            if let Some(w) = weight.get_mut(bin % 12) {
                *w += c.weight;
            }
        }
        let total = sum(weight);
        let mark = weight.map(|w| w / total);
        known.push((k, shades, bright, mark, smoothed(&mark)));
    }
    if (known.len() as f64) < 0.7 * n as f64 || n > 2 && rows.windows(2).all(|w| matches!(w,[a,b] if a == b)) {
        return Ok(None);
    }
    if n == 0 {
        return Err(Fault::ZeroDuration);
    }
    let nearest =
        (0..n).map(|k| known.iter().min_by_key(|(i, ..)| i.abs_diff(k)).ok_or(Fault::EmptySelection)).collect::<Result<Vec<_>>>()?;
    let spread = |a: usize, z: usize| -> Result<f64> {
        let rows = nearest.get(a..z).ok_or(Fault::IndexOutside)?;
        let len = rows.len() as f64;
        let mean = std::array::from_fn(|i| sum(rows.iter().filter_map(|v| v.3.get(i).copied())) / len);
        let near = smoothed(&mean);
        let day = rows.iter().filter(|v| v.2 > night).count() as f64 / len;
        Ok(sum(rows
            .iter()
            .map(|v| sum(near.into_iter().zip(v.4).map(|(a, b)| (a - b).abs())) / 2.0 + 0.9 * (day - f64::from(v.2 > night)).abs())))
    };
    let mut best = vec![0, n];
    let mut cost = spread(0, n)? + 0.9;
    for a in 2..n.saturating_sub(1) {
        let w = spread(0, a)? + spread(a, n)? + 0.45 * 3.0;
        if w < cost {
            best = vec![0, a, n];
            cost = w;
        }
    }
    for a in 2..n.saturating_sub(3) {
        for z in a.saturating_add(2)..n.saturating_sub(1) {
            let w = sum([spread(0, a)?, spread(a, z)?, spread(z, n)?]) + 0.45 * 4.0;
            if w < cost {
                best = vec![0, a, z, n];
                cost = w;
            }
        }
    }
    let palette = palette.iter().map(|c| Shade::new(c, None)).collect::<Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for cut in best.windows(2) {
        let [a, z] = cut else { continue };
        let rows = nearest.get(*a..*z).ok_or(Fault::IndexOutside)?;
        let colors: Vec<_> = rows.iter().flat_map(|v| &v.1).collect();
        let first = winning(&colors).ok_or(Fault::EmptySelection)?;
        let h = _hls(&first)?.0;
        let rest: Vec<_> = colors.iter().copied().chain(&palette).filter(|c| _apart(c.h, h) > 0.11 && c.weight > 0.12).collect();
        let other = match winning(&rest) {
            Some(c) => c,
            None => _against(&first)?,
        };
        let mut dark = None;
        for c in colors {
            let l = light_of(&c.color)?;
            if dark.is_none_or(|(_, w)| l < w) {
                dark = Some((c, l));
            }
        }
        let shade = dark.map(|(c, _)| c).filter(|c| c.chroma > 0.1).map_or(first.as_str(), |c| c.color.as_str());
        let day = sum(rows.iter().map(|v| v.2)) / rows.len() as f64 > night;
        out.extend(std::iter::repeat_n(look(shade, &first, &other, day), rows.len()));
    }
    Ok(Some(out))
}

pub fn looks_of(scenes: &[Scene], seen: Option<&Seen>, sheet: &Sheet, palette: &[String], seed: &[u8]) -> Result<Vec<Look>> {
    let mut looks = match _looks_by_video(scenes, seen, palette, sheet)? {
        Some(v) if !v.is_empty() => v,
        _ => _looks_by_sheet(scenes, sheet, palette, seed)?,
    };
    if re!(r"matter=\W*neon").search(sheet.get("LETTERS").map_or("", String::as_str))?.is_some() {
        for look in &mut looks {
            look.day = Some(false);
        }
    }
    Ok(looks)
}

pub const STUFF: &str = "plaster stone concrete marble wood metal cloth brick tile lacquer paper ice rust glitter stripes checker planks velvet dots feather plastic";

pub fn _letters(sheet: &Sheet) -> Result<String> {
    let mut matter = "paper";
    for m in re!(r"(\w+)\s*=\s*(.*?)(?=\s+\w+\s*=|$)").finditer(sheet.get("LETTERS").map_or("", String::as_str))? {
        if m.group(1).is_some_and(|s| text::lower(s) == "matter") {
            let value = text::strip_of(m.group(2).unwrap_or(""), " ;,");
            matter = if includes("paper ink neon clay metal water chalk glass print", &text::lower(value)) { value } else { "paper" };
        }
    }
    Ok(matter.into())
}

fn slot<T>(values: &[T], seed: i64) -> Result<&T> {
    if values.is_empty() {
        return Err(Fault::ZeroDuration);
    }
    num::cyclic(values, seed).ok_or(Fault::IndexOutside)
}
fn byte(seed: &[u8], i: usize) -> Result<i64> {
    seed.get(i).copied().map(i64::from).ok_or(Fault::IndexOutside)
}

pub fn stuff_of(said: &str, genre: Option<&str>, seed: &[u8]) -> Result<Vec<String>> {
    let styles = &stock()?.styles;
    let usual = &slot(styles, byte(seed, 12)?)?.1;
    let usual = lookup(styles, genre.unwrap_or("")).unwrap_or(usual);
    let lower = text::lower(said);
    let mut words: Vec<_> = matches(re!(r"[a-z]+"), &lower)?.into_iter().filter(|w| includes(STUFF, w)).collect();
    if words.len() >= 5 {
        words.clear();
    }
    Ok(words.iter().copied().take(3).chain(text::split(usual).into_iter().skip(words.len())).map(str::to_owned).collect())
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Track {
    pub title: Option<String>,
    pub artist: Option<String>,
}

fn genre_places(genre: &str) -> Result<Option<String>> {
    let kinds: Vec<(String, String)> = stock_table("KINDS_OF_MUSIC")?;
    Ok(lookup(&kinds, genre).cloned())
}

pub fn _song_places(track: &Track, text: &Text, sheet: &Sheet, genre: Option<&str>, seed: &[u8]) -> Result<Vec<String>> {
    let stock = stock()?;
    let told = ["PLACES", "STORY", "SPACE", "THINGS"].map(|k| sheet.get(k).map_or("", String::as_str)).join(" ");
    let said = format!("{} {}", track.title.as_deref().unwrap_or(""), all_text(text));
    let mut worth = Vec::new();
    for (name, p) in &stock.places {
        let score = stock_call(stock, &p.calls, &told)?.min(3).saturating_mul(3).saturating_add(stock_call(stock, &p.calls, &said)?.min(6));
        worth.push((name, score));
    }
    worth.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    let mut out: Vec<_> = worth.into_iter().filter(|(_, score)| *score > 1).take(4).map(|(n, _)| n.clone()).collect();
    let usual = if let Some(places) = genre_places(genre.unwrap_or(""))? {
        text::split(&places).into_iter().map(str::to_owned).collect()
    } else {
        let start = byte(seed, 0)?;
        [0_i64, 7, 14].into_iter().map(|n| slot(&stock.places, start.saturating_add(n)).map(|p| p.0.clone())).collect::<Result<Vec<_>>>()?
    };
    for p in usual {
        if !out.contains(&p) && out.len() < 6 {
            out.push(p);
        }
    }
    Ok(out)
}

fn all_text(value: &Text) -> String {
    value.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>().join(" ")
}

fn stock_call(stock: &Stock, pattern: &str, words: &str) -> Result<usize> {
    if pattern.is_empty() {
        return Ok(0);
    }
    Ok(stock.patterns.get(pattern).ok_or(Fault::Missing("stock pattern"))?.finditer(words)?.len())
}

pub fn _hero(words: &str, everywhere: &str, place: &str, used: &[String], seed: i64) -> Result<String> {
    let stock = stock()?;
    let own = &stock.place(place)?.heroes;
    let mut best = None;
    for (name, (_, pattern)) in &stock.things {
        let n = stock_call(stock, pattern, words)?;
        if n == 0 || used.contains(name) || _measure(&thing(name)?).0 <= 0.8 {
            continue;
        }
        let score =
            n.min(3) as f64 / (stock_call(stock, pattern, everywhere)?.max(1) as f64).powf(0.6) + 0.1 * f64::from(own.contains(name));
        if best.is_none_or(|(_, s)| score > s) {
            best = Some((name, score));
        }
    }
    if let Some((name, _)) = best {
        return Ok(name.clone());
    }
    let unused = |s: &str| !used.iter().any(|u| u == s);
    let mut options: Vec<_> = text::split(own).into_iter().filter(|s| unused(s)).collect();
    if options.is_empty() {
        options.extend(stock.things.iter().map(|(n, _)| n.as_str()).filter(|s| unused(s) && !stock.scenery.contains(*s)));
    }
    Ok((*slot(&options, seed)?).to_owned())
}

pub fn _mood(wanted: &str, look: &Look, one: &Scene, place: &str, words: &str, used: &[String], seed: i64) -> Result<String> {
    let day = look.day.ok_or(Fault::Missing("day"))?;
    let stock = stock()?;
    let before = used.last().map(String::as_str);
    if lookup(&stock.lights, wanted).is_some_and(|l| l.day == day) && before != Some(wanted) {
        return Ok(wanted.into());
    }
    let listing: Vec<(String, String)> = stock_table("MOODS")?;
    let loud = one.hook.ok_or(Fault::Missing("hook"))? || one.energy.ok_or(Fault::Missing("energy"))? > 0.7;
    let indoors = includes(INDOORS, place);
    let mut best = None;
    for (name, mood) in &stock.lights {
        if mood.day != day {
            continue;
        }
        let clue = lookup(&listing, name).ok_or(Fault::Missing("mood pattern"))?;
        let n = name.as_str();
        let mut worth = 0.9 * stock_call(stock, clue, words)?.min(2) as f64
            + if includes("golden noon white neon stage fire", n) == loud { 1.2 } else { 0.0 }
            - 0.8 * used.iter().filter(|u| *u == name).count() as f64
            - if before == Some(n) { 9.0 } else { 0.0 };
        worth += match n {
            "stage" => {
                if includes("concert theatre club", place) {
                    1.5
                } else {
                    -1.5
                }
            }
            "white" => {
                if place == "studio" {
                    2.0
                } else {
                    -1.2
                }
            }
            "fire" => {
                if includes("bunker desert", place) {
                    1.2
                } else {
                    -0.8
                }
            }
            "storm" => {
                if indoors {
                    -3.0
                } else {
                    -0.3
                }
            }
            "moon" => {
                if indoors {
                    -2.0
                } else {
                    0.4
                }
            }
            "lamps" if indoors => 0.8,
            _ => 0.0,
        };
        let length = i64::try_from(n.len() % 10).map_err(|_| Fault::NumberTooLarge)?;
        let tie = seed.rem_euclid(10).saturating_mul(7).saturating_add(length.saturating_mul(31)).rem_euclid(10);
        worth += f64::from(u8::try_from(tie).map_err(|_| Fault::NumberTooLarge)?) / 20.0;
        if best.is_none_or(|(_, old)| worth > old) {
            best = Some((name, worth));
        }
    }
    best.map(|(n, _)| n.clone()).ok_or(Fault::EmptySelection)
}

pub fn _dressed(plan: &mut Plan, look: &Look, stuff: &[String], hook: bool) -> Result<()> {
    let stock = stock()?;
    let place_name = plan.place.as_deref().ok_or(Fault::Missing("place"))?;
    let mood_name = plan.mood.as_deref().ok_or(Fault::Missing("mood"))?;
    let mood = stock.mood(mood_name)?;
    let place = stock.place(place_name)?;
    let day = mood.day;
    let indoors = includes(INDOORS, place_name);
    let mut shade = look.shade.as_deref().ok_or(Fault::Missing("shade"))?;
    let mut light = look.light.as_deref().ok_or(Fault::Missing("light"))?;
    let mut other = look.other.as_deref().ok_or(Fault::Missing("other"))?;
    if hook && mood_name != "fire" && _chroma(light)?.min(_chroma(other)?) > 0.2 {
        std::mem::swap(&mut light, &mut other);
    }
    if !day {
        let (h, _, s) = _hls(shade)?;
        if (h > 0.03 && h < 0.17) || (_chroma(shade)? < 0.12 && s > 0.1) {
            shade = "#2a3a78";
            for c in [light, other] {
                let h = _hls(c)?.0;
                if !(h > 0.0 && h < 0.17) && _chroma(c)? > 0.2 {
                    shade = c;
                    break;
                }
            }
        }
    }
    let colors = [shade, light, other];
    let tone = |which: usize, l, s: f64| {
        let (h, _, sat) = _hls(colors.get(which).ok_or(Fault::IndexOutside)?)?;
        _hue(h, l, s.min(sat * 1.35))
    };
    let [a, b, d] = stuff else { return Err(Fault::InvalidNumber) };
    let lamp = mood.lamp.unwrap_or(1.0);
    let roles = [
        ("body", a.as_str(), if day { tone(2, 0.6, 0.42)? } else { tone(1, 0.42, 0.24)? }),
        ("trim", b.as_str(), if day { tone(1, 0.5, 0.6)? } else { tone(2, 0.44, 0.55)? }),
        ("dark", "lacquer", tone(0, if day { 0.2 } else { 0.13 }, 0.35)?),
        ("cloth", d.as_str(), if day { tone(1, 0.46, 0.75)? } else { tone(1, 0.42, 0.7)? }),
        ("accent", "lacquer", tone(2, 0.52, 0.9)?),
        ("pale", "paper", if day { tone(1, 0.86, 0.4)? } else { tone(1, 0.82, 0.3)? }),
        ("lamp", "light", tone(1, 0.8, 0.9)?),
        ("neon", "light", tone(2, 0.6, 0.95)?),
        ("facade", "windows", if day { tone(0, 0.5, 0.35)? } else { tone(0, 0.17, 0.4)? }),
        ("leaf", "leaf", if day { tone(2, 0.46, 0.55)? } else { tone(2, 0.38, 0.45)? }),
        ("grass", "grass", if day { tone(1, 0.56, 0.5)? } else { tone(1, 0.34, 0.45)? }),
        ("metal", "metal", tone(1, 0.76, 0.2)?),
        ("glass", "glass", tone(1, 0.74, 0.5)?),
        ("screen", "led", tone(2, 0.6, 0.95)?),
        ("flame", "light", "#ff8a1e".into()),
        ("stripe", "stripes", tone(2, 0.5, 0.85)?),
        ("feather", "feather", tone(1, 0.9, 0.3)?),
        ("glitter", "glitter", tone(1, 0.76, 0.5)?),
        ("rust", "rust", tone(2, 0.4, 0.5)?),
        ("water", "water", tone(1, if day { 0.5 } else { 0.34 }, 0.6)?),
    ];
    let natural = color_table("NATURAL")?;
    let floors = color_table("FLOORS")?;
    let mut matters = Matters::default();
    for (name, kind, mut color) in roles {
        if let Some((own, much)) = lookup(&natural, name) {
            color = _mixed(&color, own, *much, _hls(&color)?.1)?;
        }
        let glow = match name {
            "lamp" => {
                if day {
                    0.55
                } else {
                    2.1 * lamp
                }
            }
            "neon" => {
                if day {
                    0.5
                } else {
                    1.8 * lamp
                }
            }
            "screen" => {
                if day {
                    0.6
                } else {
                    1.7
                }
            }
            "flame" => {
                if day {
                    0.9
                } else {
                    1.25
                }
            }
            _ => 0.0,
        };
        matters.set(name, make_matter(kind, color, num::round_to(glow, 2)?));
    }
    let (kind, wet, relief) = &place.ground;
    let (day_l, night_l) = match kind.as_str() {
        "sand" => (0.7, 0.4),
        "snow" => (0.93, 0.7),
        "grass" => (0.58, 0.32),
        "water" => (0.45, 0.24),
        "stone" => (0.66, 0.34),
        "planks" => (0.56, 0.34),
        "dots" => (0.62, 0.36),
        "tile" => (0.72, 0.34),
        "checker" => (0.7, 0.5),
        "squares" => (0.6, 0.5),
        "lacquer" => (0.62, 0.16),
        _ => (0.6, 0.26),
    };
    let wet = if mood_name == "storm" && place_name != "sky" && !indoors && !matches!(kind.as_str(), "snow" | "grass" | "sand") {
        1.0
    } else {
        wet * if day { 0.6 } else { 1.0 }
    };
    let mut floor = tone(
        usize::from(!matches!(kind.as_str(), "asphalt" | "concrete")),
        (if day { day_l } else { night_l }) * if mood_name == "white" { 0.8 } else { 1.0 },
        0.3,
    )?;
    if let Some((own, much)) = lookup(&floors, kind) {
        floor = _mixed(&floor, own, *much, _hls(&floor)?.1)?;
    }
    matters.set("floor", make_matter(kind, floor, if kind == "squares" { 0.9 } else { 0.0 }));
    let (which, l, s) = mood.top;
    let top = tone(which, l, s)?;
    let (which, l, s) = mood.low;
    let mut low = tone(which, l, s)?;
    if !day {
        let h = _hls(&low)?.0;
        if h > 0.09 && h < 0.22 {
            low = tone(0, l, s)?;
        }
    }
    let (which, l, s) = mood.sun;
    let sun = tone(which, l, s)?;
    plan.sky = Some(Sky {
        top: Some(top),
        low: Some(low),
        stars: Some(if indoors { 0.0 } else { mood.stars.unwrap_or(0.0) }),
        clouds: Some(if indoors { 0.0 } else { mood.clouds }),
        disc: Some(!indoors && mood.disc.unwrap_or(false)),
        extra: BTreeMap::new(),
    });
    plan.light = Some(Light {
        color: Some(sun),
        from: Some(mood.from),
        height: Some(mood.height),
        strong: Some(mood.strong),
        fill: Some(mood.fill),
        extra: BTreeMap::new(),
    });
    plan.haze = Some(mood.haze);
    plan.air = Some(
        match place_name {
            "snow" => "snow",
            "blossom-lane" => "petals",
            _ if indoors => "dust",
            _ => mood.air.as_deref().unwrap_or("dust"),
        }
        .into(),
    );
    plan.matters = Some(matters);
    plan.ground = Some(Ground {
        matter: Some("floor".into()),
        wet: Some(num::round_to(wet, 2)?),
        relief: Some(*relief),
        sea: place.sea.then(|| "water".into()),
        extra: BTreeMap::new(),
    });
    Ok(())
}

fn color_table(name: &'static str) -> Result<Vec<(String, (String, f64))>> {
    stock_table(name)
}

fn make_matter(kind: &str, color: String, glow: f64) -> Matter {
    Matter { kind: Some(kind.into()), color: Some(color), glow: Some(glow), shine: Some(0.0), tile: None, ..Matter::default() }
}

pub fn whole(plan: &mut Plan, ink: &str, palette: &[String], look: &Look, stuff: &[String], one: &Scene, seed: i64) -> Result<()> {
    if plan.stunt.as_deref() == Some("reef") {
        plan.place = Some("reef".into());
    }
    if matches!(plan.stunt.as_deref(), Some("fall" | "flight")) && includes(INDOORS, plan.place.as_deref().ok_or(Fault::Missing("place"))?)
    {
        plan.place = Some("sky".into());
    }
    _dressed(plan, look, stuff, one.hook.ok_or(Fault::Missing("hook"))?)?;
    let place_name = plan.place.clone().ok_or(Fault::Missing("place"))?;
    let indoor = includes(INDOORS, &place_name);
    let stock = stock()?;
    let day = stock.mood(plan.mood.as_deref().ok_or(Fault::Missing("mood"))?)?.day;
    atmosphere::light(plan, day, indoor, seed)?;
    if place_name == "reef" {
        plan.atmosphere = None;
        plan.air = Some("bubbles".into());
        plan.haze = Some(0.64);
        plan.sky = Some(Sky {
            top: Some("#4ecbc3".into()),
            low: Some("#092955".into()),
            stars: Some(0.0),
            clouds: Some(0.0),
            disc: Some(false),
            extra: BTreeMap::new(),
        });
        let light = plan.light.as_mut().ok_or(Fault::Missing("light"))?;
        light.color = Some("#b4ffef".into());
        light.height = Some(72.0);
        light.strong = Some(0.89);
        light.fill = Some(0.72);
        let matters = plan.matters.as_mut().ok_or(Fault::Missing("matters"))?;
        for (role, color) in [("floor", "#486f86"), ("accent", "#fc7867"), ("trim", "#197e91"), ("grass", "#199689")] {
            let m = matters.get_mut(role).ok_or(Fault::Missing("reef matter"))?;
            m.color = Some(color.into());
            if role == "accent" {
                m.glow = Some(0.32);
            }
        }
        plan.words = Some(vec!["float".into(), "hang".into()]);
    }
    let place = stock.place(&place_name)?;
    let hero = plan.hero.take().ok_or(Fault::Missing("hero"))?;
    let own: Vec<_> = plan.set.take().unwrap_or_default().into_iter().filter(|q| q.form != hero.form).map(set_defaults).collect();
    let around = if place.extra.is_empty() { place.set.clone() } else { format!("{}; {}", place.set, slot(&place.extra, seed)?) };
    let around = _sets(&around, &Forms::new())?;
    let mut first = set_defaults(hero.clone());
    if first.how.is_none() {
        first.how = Some("one".into());
    }
    let mut sets: Vec<_> = std::iter::once(first)
        .chain(own.iter().cloned())
        .chain(around.into_iter().filter(|q| q.form != hero.form && !own.iter().any(|o| o.form == q.form)))
        .take(10)
        .collect();
    let mut forms = Forms::new();
    for q in &sets {
        if lookup(&stock.things, &q.form).is_some() && !forms.contains_key(&q.form) {
            forms.insert(q.form.clone(), thing(&q.form)?);
        }
    }
    for (name, parts) in plan.forms.take().unwrap_or_default().0 {
        forms.insert(name, parts);
    }
    sets.retain(|q| forms.contains_key(&q.form));
    let mut back = Vec::new();
    for n in text::split(&place.back) {
        forms.insert(n.into(), thing(n)?);
        back.push(Set { form: n.into(), size: Some(1.0), ..Set::default() });
    }
    let (high, wide) = _measure(forms.get(&hero.form).ok_or(Fault::Missing("hero form"))?);
    let alone = stock.alone.contains(&hero.form);
    let giant = if !alone && !back.iter().any(|p| p.form == hero.form) {
        Some(Set {
            form: hero.form.clone(),
            size: Some(num::round_to((21.0 / high).min(13.0 / wide) * if indoor { 0.62 } else { 1.0 }, 2)?),
            ..Set::default()
        })
    } else {
        None
    };
    let size = num::round_to(((11.0 + 5.0 * one.energy.ok_or(Fault::Missing("energy"))?) / high).min(9.5 / wide), 2)?;
    sets.first_mut().ok_or(Fault::IndexOutside)?.size = Some(size);
    if !alone {
        sets.insert(
            1,
            Set {
                form: hero.form,
                how: Some("both".into()),
                every: Some(num::round_to((wide * size).max(13.0), 1)?),
                off: Some(0.0),
                size: Some(num::round_to((size * 0.32).max(0.3), 2)?),
                moves: hero.moves.filter(|s| s == "toppling"),
                at: None,
                extra: BTreeMap::new(),
            },
        );
    }
    for (i, q) in own.iter().enumerate() {
        let (high, wide) = _measure(forms.get(&q.form).ok_or(Fault::Missing("set form"))?);
        let how = q.how.as_deref().ok_or(Fault::Missing("how"))?;
        if high < 1.6
            && !matches!(how, "over" | "cross")
            && let Some(set) = sets.get_mut(i.saturating_add(if alone { 1 } else { 2 }))
        {
            set.size = Some(q.size.unwrap_or(1.0).max(num::round_to((2.2 / high).min(2.0 / wide), 2)?));
        }
    }
    plan.set = Some(sets);
    plan.forms = Some(forms);
    plan.back =
        Some(Back { forms: Some(back), off: Some(if indoor { 19.0 } else { 33.0 }), close: Some(indoor), giant, extra: BTreeMap::new() });
    plan.r#move.get_or_insert_with(|| "glide".into());
    if plan.words.as_ref().is_none_or(Vec::is_empty) {
        plan.words = Some(text::split(&place.words).into_iter().map(str::to_owned).collect());
    }
    plan.lines.get_or_insert_default();
    plan.palette = Some(palette.to_vec());
    let sky = plan.sky.as_mut().ok_or(Fault::Missing("sky"))?;
    let low = sky.low.as_mut().ok_or(Fault::Missing("low"))?;
    let ink = _ink(ink, low, palette)?;
    let (h, mut l, sat) = _hls(low)?;
    while !day && light_of(low)? > 0.085 {
        l *= 0.95;
        *low = _hue(h, l, sat)?;
    }
    while light_of(low)? < 0.03 {
        l += 0.01;
        *low = _hue(h, l, sat)?;
    }
    let dark = light_of(&ink)? > 0.3;
    let letters = plan.letters.take();
    plan.behind = Some(if dark {
        match letters.as_deref() {
            Some("neon") => 0.27,
            Some("paper" | "print") => 0.12,
            Some("metal") => 0.06,
            _ => 0.09,
        }
    } else {
        -0.22
    });
    let matters = plan.matters.as_mut().ok_or(Fault::Missing("matters"))?;
    let board = if dark {
        _towards(low, true)?
    } else {
        let pale = matters.get("pale").and_then(|p| p.color.as_deref()).ok_or(Fault::Missing("pale"))?;
        let (h, _, s) = _hls(pale)?;
        _hue(h, 0.74, s.min(0.3))?
    };
    matters.set("board", make_matter("plaster", board, 0.0));
    plan.board = Some("board".into());
    plan.ink = Some(ink);
    Ok(())
}

fn set_defaults(mut q: Set) -> Set {
    q.every.get_or_insert(0.0);
    q.off.get_or_insert(0.0);
    q.size.get_or_insert(1.0);
    q
}

fn words_of(one: &Scene, lines: &Text) -> Result<String> {
    Ok(one.lines.as_ref().ok_or(Fault::Missing("lines"))?.iter().map(|n| by_line(lines, *n).unwrap_or("")).collect::<Vec<_>>().join(" "))
}

fn deed(seed: &[u8], k: usize) -> Result<Deed> {
    let deeds: Vec<_> = DEEDS.split_ascii_whitespace().collect();
    let k = i64::try_from(k).map_err(|_| Fault::NumberTooLarge)?;
    Ok(Deed { act: (*slot(&deeds, byte(seed, 8)?.saturating_add(k))?).into(), at: None, extra: BTreeMap::new() })
}

pub fn _from_journey(journey: &Journey, scenes: &[Scene], lines: &Text, looks: &[Look], seed: &[u8]) -> Result<Vec<Plan>> {
    let stock = stock()?;
    let journey = journey.scenes.as_ref().ok_or(Fault::Missing("scenes"))?;
    let wanted = journey.iter().map(|q| any_thing(q.hero.as_deref().unwrap_or(""))).collect::<Result<Vec<_>>>()?;
    let everywhere = all_text(lines);
    let (mut heroes, mut moods, mut places, mut out) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (k, (one, told)) in scenes.iter().zip(journey).enumerate() {
        let words = words_of(one, lines)?;
        let told_words = told.told.as_deref().ok_or(Fault::Missing("told"))?;
        let place = [told.place.as_deref().unwrap_or(""), "street", "club", "sky"]
            .into_iter()
            .find(|p| lookup(&stock.places, p).is_some() && places.last().copied() != Some(*p))
            .unwrap_or("street");
        let hero = match wanted.get(k).and_then(Option::as_ref) {
            Some(name)
                if !heroes.contains(name)
                    && (lookup(&stock.things, name).is_some_and(|(_, p)| !p.is_empty()) || !stock.scenery.contains(name)) =>
            {
                name.clone()
            }
            _ => {
                let used = heroes.iter().chain(wanted.iter().skip(k.saturating_add(1)).flatten()).cloned().collect::<Vec<_>>();
                _hero(&format!("{} {words}", told.hero.as_deref().unwrap_or("")), &everywhere, place, &used, byte(seed, k % 20)?)?
            }
        };
        let mood = _mood(
            told.light.as_deref().unwrap_or(""),
            looks.get(k).ok_or(Fault::IndexOutside)?,
            one,
            place,
            &format!("{told_words} {words}"),
            &moods,
            byte(seed, k.saturating_add(3) % 20)?,
        )?;
        let mut sets = Vec::new();
        for w in told.with.iter().flatten() {
            if let Some(n) = any_thing(w)?
                && n != hero
            {
                let i = sets.len();
                let off = num::round_to(_measure(&thing(&n)?).1 + 3.2, 1)?;
                sets.push(Set {
                    form: n,
                    how: Some(if i.saturating_add(k) % 2 == 0 { "left" } else { "right" }.into()),
                    every: Some(12.0 + 3.0 * i as f64),
                    off: Some(off),
                    size: Some(1.0),
                    ..Set::default()
                });
                if sets.len() == 2 {
                    break;
                }
            }
        }
        let moves =
            told.moves.as_ref().and_then(|m| m.0.clone()).filter(|s| !s.is_empty()).or_else(|| lookup(&stock.lives, &hero).cloned());
        let at = told.at.as_ref().and_then(|n| n.0);
        let mut she: Vec<_> = told.she.iter().flatten().map(|act| Deed { act: act.clone(), at, extra: BTreeMap::new() }).collect();
        if she.is_empty() {
            she.push(deed(seed, k)?);
        }
        let base_move = if one.hook.ok_or(Fault::Missing("hook"))? && k % 2 != 0 {
            "rise"
        } else {
            let offset = i64::try_from(k).map_err(|_| Fault::NumberTooLarge)?;
            *slot(&["glide", "walk", "push", "low", "sink"], byte(seed, 9)?.saturating_add(offset))?
        };
        let energy = one.energy.ok_or(Fault::Missing("energy"))?;
        let mut plan = Plan {
            place: Some(place.into()),
            mood: Some(mood.clone()),
            hero: Some(Set { form: hero.clone(), at: at.filter(|_| moves.is_some()), moves, ..Set::default() }),
            idea: Some(told.idea.clone().unwrap_or_default()),
            set: Some(sets),
            she: Some(she),
            r#move: Some(base_move.into()),
            weather: Some(Nullable(atmosphere::theme(&format!("{words} {told_words}"), byte(seed, k.saturating_add(13) % 20)?, energy)?)),
            ..Plan::default()
        };
        if let Some(kind) = &told.stunt {
            plan.set_stunt(Stunt { stunt: kind.clone(), accent: told.accent.ok_or(Fault::Missing("accent"))? });
        } else if let Some(stunt) = _moment(&format!("{words} {}", told.idea.as_deref().unwrap_or("")), place, energy)? {
            plan.set_stunt(stunt);
        }
        places.push(place);
        heroes.push(hero);
        moods.push(mood);
        out.push(plan);
    }
    Ok(out)
}

pub fn by_rule(
    track: &Track,
    scenes: &[Scene],
    sheet: &Sheet,
    genre: Option<&str>,
    lines: &Text,
    seed: &[u8; 20],
) -> Result<(Journey, Vec<Plan>)> {
    let stock = stock()?;
    let (ink, palette) = colours(sheet, seed)?;
    let looks = looks_of(scenes, None, sheet, &palette, seed)?;
    let places = _song_places(track, lines, sheet, genre, seed)?;
    let everywhere = all_text(lines);
    let (mut out, mut journey, mut heroes, mut moods, mut been) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let title = track.title.as_deref().unwrap_or("");
    for (k, (one, look)) in scenes.iter().zip(&looks).enumerate() {
        let words = words_of(one, lines)?;
        let mut best = None;
        for (i, p) in places.iter().enumerate() {
            if been.last() == Some(p) {
                continue;
            }
            let score = 1.5 * stock_call(stock, &stock.place(p)?.calls, &words)?.min(2) as f64
                - 1.3 * been.iter().filter(|v| *v == p).count() as f64
                - 0.2 * i as f64;
            if best.is_none_or(|(_, w)| score > w) {
                best = Some((p, score));
            }
        }
        let place = best.map(|(p, _)| p).ok_or(Fault::EmptySelection)?;
        let hero = _hero(&words, &everywhere, place, &heroes, byte(seed, k % 20)?)?;
        let mood = _mood("", look, one, place, &words, &moods, byte(seed, k.saturating_add(3) % 20)?)?;
        let able = links(one);
        let before = journey.last().and_then(linked);
        let link = if k.saturating_add(1) < scenes.len() {
            let byte = usize::try_from(byte(seed, 7)?).map_err(|_| Fault::IndexOutside)?;
            let from = byte.saturating_add(k).checked_rem(able.len()).ok_or(Fault::EmptySelection)?;
            Some(
                able.iter()
                    .skip(from)
                    .chain(&able)
                    .copied()
                    .find(|n| Some(*n) != before)
                    .or_else(|| able.first().copied())
                    .ok_or(Fault::EmptySelection)?,
            )
        } else {
            None
        };
        let thing = if let Some(link) = link {
            let fit: Vec<_> =
                if matches!(link, "out" | "into") { stock.holes.iter().collect() } else { stock.tops.iter().map(|(n, _)| n).collect() };
            let offset = i64::try_from(k).map_err(|_| Fault::NumberTooLarge)?;
            (*slot(&fit, byte(seed, k.saturating_add(9) % 20)?.saturating_add(offset))?).clone()
        } else {
            String::new()
        };
        journey.push(Told {
            link: Some(Nullable(link.map(str::to_owned))),
            thing: Some(thing),
            told: Some(String::new()),
            ..Told::default()
        });
        let mut boards = text::split(&stock.place(place)?.words);
        let from = k.checked_rem(boards.len()).ok_or(Fault::EmptySelection)?;
        boards.rotate_left(from);
        let base_move = if one.hook.ok_or(Fault::Missing("hook"))? && k as f64 > scenes.len() as f64 / 2.0 {
            "rise"
        } else {
            let offset = i64::try_from(k).map_err(|_| Fault::NumberTooLarge)?;
            *slot(&["glide", "walk", "low", "push", "sink"], byte(seed, 9)?.saturating_add(offset))?
        };
        let energy = one.energy.ok_or(Fault::Missing("energy"))?;
        let mut plan = Plan {
            place: Some(place.clone()),
            mood: Some(mood.clone()),
            letters: Some(_letters(sheet)?),
            hero: Some(Set { form: hero.clone(), moves: lookup(&stock.lives, &hero).cloned(), ..Set::default() }),
            words: Some(boards.into_iter().map(str::to_owned).collect()),
            she: Some(vec![deed(seed, k)?]),
            r#move: Some(base_move.into()),
            ..Plan::default()
        };
        if let Some(stunt) = _moment(if words.is_empty() { title } else { &words }, place, energy)? {
            plan.set_stunt(stunt);
        }
        if plan.stunt.is_none() && re!(r"(?i)뛰어넘|\b(?:jump over|leap over|hurdle)\b").search(&words)?.is_some() {
            plan.set = Some(_sets(if hero == "suitcase" { "books cross x0.4" } else { "suitcase cross x0.3" }, &Forms::new())?);
        }
        plan.weather = Some(Nullable(atmosphere::theme(
            &format!("{words} {title} {}", sheet.get("LIGHT").map_or("", String::as_str)),
            byte(seed, k.saturating_add(13) % 20)?,
            energy,
        )?));
        whole(&mut plan, &ink, &palette, look, &stuff_of("", genre, seed)?, one, byte(seed, k.saturating_add(5) % 20)?)?;
        out.push(plan);
        heroes.push(hero);
        moods.push(mood);
        been.push(place.clone());
    }
    _turned(&mut journey, &looks, scenes)?;
    Ok((Journey { scenes: Some(journey), ..Journey::default() }, out))
}

fn linked_on(scene: &Plan) -> Result<Option<&str>> {
    Ok(scene.link.as_ref().ok_or(Fault::Missing("link"))?.0.as_deref())
}

/// The scenes of a song, linked (`chain`): the thing through which one leaves a scene stands in it, or in the next one if
/// one comes out of it. `kept`: the first of them as they are, which stay so, also in how the last of them is left.
/// `coming`: its time and energy, what the journey says of it, what was written about it. `dress` gives a scene its
/// surfaces.
pub fn chain<E: From<Fault>>(
    kept: Vec<Plan>,
    coming: Vec<(Scene, Told, Plan)>,
    mut dress: impl FnMut(&mut Plan) -> std::result::Result<(), E>,
) -> std::result::Result<Vec<Plan>, E> {
    let mut out = kept;
    out.reserve(coming.len());
    for (one, told, mut scene) in coming {
        scene.t = Some(one.t.ok_or(Fault::Missing("t"))?);
        scene.end = Some(one.end.ok_or(Fault::Missing("end"))?);
        scene.hook = Some(one.hook.ok_or(Fault::Missing("hook"))?);
        scene.energy = Some(one.energy.ok_or(Fault::Missing("energy"))?);
        scene.link = Some(told.link.ok_or(Fault::Missing("link"))?);
        scene.way = Some(told.thing.ok_or(Fault::Missing("thing"))?);
        scene.thing = Some(Nullable(None));
        scene.entry = Some(Nullable(None));
        scene.told = Some(told.told.ok_or(Fault::Missing("told"))?);
        let before = out.last();
        if scene.stunt.as_deref().is_none_or(|stunt| stunt == "still") || before.is_some_and(|q| q.stunt == scene.stunt) {
            (scene.stunt, scene.accent) = (None, None);
        }
        if let Some(before) = before
            && let Some(link @ ("out" | "lift")) = linked_on(before)?
        {
            let way = before.way.as_deref().ok_or(Fault::Missing("way"))?;
            let entry = if link == "out" { _opened(&mut scene, way, "entry") } else { _flat(&mut scene, way, "entry") };
            scene.entry = Some(Nullable(Some(entry?)));
        }
        if let Some(link @ ("into" | "onto")) = linked_on(&scene)? {
            let into = link == "into";
            let way = scene.way.clone().unwrap_or_default();
            let thing = if into { _opened(&mut scene, &way, "exit") } else { _flat(&mut scene, &way, "exit") };
            scene.thing = Some(Nullable(Some(thing?)));
        }
        if let Some(before) = out.last()
            && linked_on(before)? == Some("onto")
        {
            _under_the_sky_of(&mut scene, before)?;
        }
        let wet = out
            .iter()
            .skip(out.len().saturating_sub(2))
            .map(|q| q.ground.as_ref().and_then(|ground| ground.wet).ok_or(Fault::Missing("wet")))
            .collect::<Result<Vec<_>, _>>()?;
        _dry(&mut scene, &wet)?;
        dress(&mut scene)?;
        out.push(scene);
    }
    Ok(out)
}

pub fn track_seed(track: &Track) -> [u8; 20] {
    sha1(format!("{}{}", track.title.as_deref().unwrap_or("None"), track.artist.as_deref().unwrap_or("None")).as_bytes())
}

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut msg = data.to_vec();
    let bits = u64::try_from(data.len()).unwrap_or(u64::MAX).wrapping_mul(8);
    msg.push(0x80);
    let padding = 56_usize.wrapping_sub(msg.len() % 64) % 64;
    msg.resize(msg.len().saturating_add(padding), 0);
    msg.extend(bits.to_be_bytes());
    let mut state = [0x67452301_u32, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    for block in msg.as_chunks::<64>().0 {
        let mut schedule = [0_u32; 80];
        for (w, b) in schedule.iter_mut().zip(block.as_chunks::<4>().0) {
            *w = u32::from_be_bytes(*b);
        }
        for i in 16_usize..80 {
            if let Some((before, [word, ..])) = schedule.split_at_mut_checked(i)
                && let Some([w16, _, w14, _, _, _, _, _, w8, _, _, _, _, w3, _, _]) = before.last_chunk::<16>()
            {
                *word = (w3 ^ w8 ^ w14 ^ w16).rotate_left(1);
            }
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (i, w) in schedule.into_iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5a827999),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let next = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(w);
            [a, b, c, d, e] = [next, a, b.rotate_left(30), c, d];
        }
        for (s, v) in state.iter_mut().zip([a, b, c, d, e]) {
            *s = s.wrapping_add(v);
        }
    }
    let mut out = [0; 20];
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        bytes.copy_from_slice(&word.to_be_bytes());
    }
    out
}
