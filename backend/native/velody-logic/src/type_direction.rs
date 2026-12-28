//! Pure typography cue helpers from `backend/stage/type_direction.py`.

use crate::cues;
use crate::py::re::{Flags, Re};
use crate::py::{num, text};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;

mod words;

use words::{ACTS, FACES, MATTERS, SMALL, USUAL};

pub type Face = (&'static str, i64);
pub type FacePair = (Face, Face);

struct Patterns {
    kv: Re,
    ascii_word: Re,
    faces: Vec<(Re, FacePair)>,
    non_latin: Re,
    cues: cues::Patterns,
    tag: Re,
    marks: Re,
    remove: Re,
    attributes: Re,
    own: Re,
    allowed: Re,
    safe: Re,
    expression: Re,
    br: Re,
    open_b: Re,
    close_b: Re,
    nonword: Re,
    kana: Re,
    long: Re,
    sounds: Re,
}

static PATTERNS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);

fn re(pattern: &str, flags: Flags) -> Result<Re, String> {
    Re::new(pattern, flags).map_err(|e| e.to_string())
}

impl Patterns {
    fn load() -> Result<Self, String> {
        let faces = FACES.iter().map(|&(pattern, pair)| Ok((re(pattern, Flags::IGNORECASE)?, pair))).collect::<Result<_, String>>()?;
        let tag = r#"<[a-z](?:[^>=]|=\s*+(?:"[^"]*"|'[^']*'|(?!["'])))*+>"#;
        Ok(Self {
            kv: re(r"(\w+)\s*=\s*(.*?)(?=\s+\w+\s*=|$)", Flags::EMPTY)?,
            ascii_word: re(r"[a-z]+", Flags::EMPTY)?,
            faces,
            non_latin: re(r"[^\x00-\u024f\u2000-\u206f]", Flags::EMPTY)?,
            cues: cues::Patterns::load()?,
            tag: re(tag, Flags::IGNORECASE)?,
            marks: re(&format!("({})", tag.replace("<[a-z]", "<[/!a-z]")), Flags::IGNORECASE)?,
            remove: re(r"(?is)<(style|script|svg|figure)\b.*?</\1\s*>|</cue\s*>$", Flags::EMPTY)?,
            attributes: re(r#"([\w-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')"#, Flags::EMPTY)?,
            own: re(r"(size|at|turn|as|color|in|hold|out)$", Flags::EMPTY)?,
            allowed: re(r"(id|line|place|at|until|font|weight|set|align|path|matter|color|in|hold|out)$", Flags::EMPTY)?,
            safe: re(r"[\w\s.,:;>=#()+|/-]*$", Flags::EMPTY)?,
            expression: re(r"\S*[()/|+]\S*", Flags::EMPTY)?,
            br: re(r"<br\b", Flags::IGNORECASE)?,
            open_b: re(r"<b[\s>]", Flags::IGNORECASE)?,
            close_b: re(r"</b\s*>", Flags::IGNORECASE)?,
            nonword: re(r"\W", Flags::EMPTY)?,
            kana: re(r"(?<=[\u3041-\u309f])(?=[\u30a1-\u30fa\u4e00-\u9fff])", Flags::EMPTY)?,
            long: re(r"\S{13,}", Flags::EMPTY)?,
            sounds: re(r"((?:[^-]+-){2})(?=[^-]+-)", Flags::EMPTY)?,
        })
    }
}

pub fn letters_line(sheet: Option<&Sheet>) -> Result<BTreeMap<String, String>, TypeError> {
    let value = sheet.and_then(|s| s.get("LETTERS")).map(String::as_str).unwrap_or("");
    let p = patterns()?;
    let mut found = BTreeMap::new();
    for m in p.kv.finditer(value)? {
        if let (Some(k), Some(v)) = (m.group(1), m.group(2)) {
            found.insert(text::lower(k), text::strip_of(v, " ;,").to_owned());
        }
    }
    if !found.get("matter").is_some_and(|m| MATTERS.contains(&text::lower(m).as_str())) {
        found.remove("matter");
    }
    let acts = found.get("acts").map(|s| text::lower(s)).unwrap_or_default();
    let acts = p.ascii_word.finditer(&acts)?.iter().filter_map(|m| m.group(0)).filter(|a| ACTS.contains(a)).collect::<Vec<_>>().join(" ");
    found.insert("acts".to_owned(), acts);
    Ok(found)
}

pub fn faces(kind: &str) -> Result<FacePair, TypeError> {
    let p = patterns()?;
    for (pat, pair) in &p.faces {
        if pat.search(kind)?.is_some() {
            return Ok(*pair);
        }
    }
    Ok(USUAL)
}

pub fn below(korean: &str) -> String {
    format!(r#"<cue layer="letters" font="Noto Sans KR" weight="500" set="even" in="" hold="" out="">{}</cue>"#, text::html_escape(korean))
}

/// Typefaces that have nearly every letter there is, for a word whose own one lacks a letter.
const ANY: [Face; 2] = [("Noto Sans KR", 700), ("Noto Serif KR", 700)];

/// What a cue asks of the shapes of its letters.
pub struct Lettering {
    pub words: String,
    /// The `font` of the cue, empty when it names none.
    pub font: String,
    pub weight: i64,
}

impl Lettering {
    /// The typefaces to try, the one the cue names first: the first that can draw all of it is taken.
    pub fn families(&self) -> impl Iterator<Item = (&str, i64)> {
        let named = self.font.split('|').next().unwrap_or("");
        let mut any = ANY;
        if ["erif", "Batang", "yeong"].iter().any(|part| self.font.contains(part)) {
            any.reverse();
        }
        std::iter::once((named, self.weight)).chain(any).filter(|(family, _)| !family.is_empty())
    }
}

pub fn lettering(cue: &str) -> Result<Lettering, TypeError> {
    let p = patterns()?;
    let words = text::html_unescape(&p.marks.sub(" ", cue)?);
    let font = cues::attr(&p.cues, cue, "font")?.unwrap_or_default();
    let weight = cues::attr(&p.cues, cue, "weight")?.unwrap_or_default();
    let digits: String = weight.chars().filter(|&c| text::decimal_digit(c).is_some()).collect();
    let weight = match digits.as_str() {
        "" => 600,
        digits => num::int_of(digits).ok().and_then(|n| i64::try_from(n).ok()).unwrap_or(i64::MAX),
    };
    Ok(Lettering { words, font, weight })
}

/// The cue with the typeface whose outlines go before it.
pub fn set_in(cue: &str, font: &str) -> Result<String, TypeError> {
    cues::with_attr(&patterns()?.cues, cue, "font", font)?.ok_or(TypeError::Type)
}

/// The name under which the page keeps the shapes of a cue.
pub fn shapes_key(cue: &str) -> Result<String, TypeError> {
    let id = cues::attr(&patterns()?.cues, cue, "id")?;
    Ok(format!("glyphs {}", id.as_deref().unwrap_or("None")))
}

/// Whether a cue has letters whose shapes the page needs.
pub fn wants_shapes(cue: &str) -> Result<bool, TypeError> {
    Ok(is_typed(cue)? && cues::attr(&patterns()?.cues, cue, "op")?.as_deref() != Some("remove"))
}

pub fn _latin(s: &str) -> Result<bool, TypeError> {
    Ok(patterns()?.non_latin.search(s)?.is_none())
}

#[derive(Debug)]
pub enum TypeError {
    Key,
    Pattern(String),
    Attribute,
    Type,
    Value,
}

impl TypeError {
    pub fn py_exception(&self) -> &'static str {
        match self {
            Self::Pattern(_) => "PatternError",
            Self::Attribute => "AttributeError",
            Self::Type => "TypeError",
            Self::Value => "ValueError",
            Self::Key => "KeyError",
        }
    }
}

impl From<crate::py::re::ReError> for TypeError {
    fn from(error: crate::py::re::ReError) -> Self {
        Self::Pattern(error.to_string())
    }
}

fn patterns() -> Result<&'static Patterns, TypeError> {
    PATTERNS.as_ref().map_err(|error| TypeError::Pattern(error.clone()))
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub enum Allowed {
    #[serde(rename = "(size|at|turn|as|color|in|hold|out)$")]
    Own,
    #[serde(rename = "(id|line|place|at|until|font|weight|set|align|path|matter|color|in|hold|out)$")]
    Cue,
}

pub fn is_typed(cue: &str) -> Result<bool, TypeError> {
    Ok(cues::attr(&patterns()?.cues, cue, "layer")?.as_deref() == Some("letters"))
}

pub fn _attributes(tag: &str, allowed: Allowed) -> Result<String, TypeError> {
    let p = patterns()?;
    let allowed = match allowed {
        Allowed::Own => &p.own,
        Allowed::Cue => &p.allowed,
    };
    let mut kept: Vec<(String, &str)> = Vec::new();
    for m in p.attributes.finditer(tag)? {
        let Some(name) = m.group(1) else { continue };
        let name = text::lower(name);
        if allowed.match_(&name)?.is_none() {
            continue;
        }
        let value = text::strip(m.group(2).filter(|s| !s.is_empty()).or_else(|| m.group(3)).unwrap_or(""));
        if let Some((_, old)) = kept.iter_mut().find(|(n, _)| *n == name) {
            *old = value;
        } else {
            kept.push((name, value));
        }
    }
    let mut result = String::new();
    for (name, value) in kept {
        let clean;
        let value = if matches!(name.as_str(), "in" | "hold" | "out") {
            clean = text::split(&p.expression.sub(" ", value)?).join(" ");
            clean.as_str()
        } else {
            value
        };
        if value.chars().count() < 1700 && p.safe.match_(value)?.is_some() {
            result.push_str(&format!(" {name}=\"{value}\""));
        }
    }
    Ok(result)
}

pub fn typed(cue: &str) -> Result<String, TypeError> {
    let p = patterns()?;
    let head = p.tag.match_(cue)?.and_then(|m| m.group(0)).ok_or(TypeError::Attribute)?;
    let body = p.remove.sub("", cue.strip_prefix(head).ok_or(TypeError::Attribute)?)?;
    let mut out = String::new();
    let mut depth = 0usize;
    for part in p.marks.split(&body)?.into_iter().flatten() {
        if !part.starts_with('<') {
            out.push_str(&part);
        } else if p.br.match_(&part)?.is_some() {
            out.push_str("<br>");
        } else if p.close_b.match_(&part)?.is_some() {
            if depth != 0 {
                out.push_str("</b>");
                depth = depth.saturating_sub(1);
            }
        } else if p.open_b.match_(&part)?.is_some() {
            out.push_str(&format!("<b{}>", _attributes(&part, Allowed::Own)?));
            depth = depth.saturating_add(1);
        }
    }
    for _ in 0..depth {
        out.push_str("</b>");
    }
    Ok(format!("<cue layer=\"letters\"{}>{}</cue>", _attributes(head, Allowed::Cue)?, text::strip(&out)))
}

pub fn as_text(cue: &str) -> Result<String, TypeError> {
    let p = patterns()?;
    let head = p.tag.match_(cue)?.and_then(|m| m.group(0)).ok_or(TypeError::Type)?;
    let body = p.marks.sub_with(cue.strip_prefix(head).ok_or(TypeError::Type)?, |m, _| {
        Ok(if m.group(0) == Some("<br>") { "<br>".to_owned() } else { String::new() })
    })?;
    let cue = format!(r#"{head}<p class="v1" style="margin:0">{body}</p></cue>"#);
    let cue = cues::with_attr(&p.cues, &cue, "layer", "text")?.ok_or(TypeError::Type)?;
    cues::with_attr(&p.cues, &cue, "split", "words")?.ok_or(TypeError::Type)
}

pub fn key_word(words: &[String], known: &BTreeMap<String, i64>) -> Result<usize, TypeError> {
    key_word_with_default(words, known, None)
}

fn key_word_with_default(words: &[String], known: &BTreeMap<String, i64>, default: Option<i64>) -> Result<usize, TypeError> {
    let p = patterns()?;
    let mut best = None;
    for (k, word) in words.iter().enumerate() {
        let word = p.nonword.sub("", &text::lower(word))?;
        let weight = if word.is_empty() || SMALL.contains(&word.as_str()) {
            0.0
        } else {
            let count = known.get(&word).copied().or(default).ok_or(TypeError::Key)?.saturating_sub(1).min(3);
            word.chars().count().min(6) as f64 + 1.5 * count as f64 + 0.4 * k as f64 / words.len() as f64
        };
        if best.is_none_or(|(_, high)| weight > high) {
            best = Some((k, weight));
        }
    }
    best.map(|(k, _)| k).ok_or(TypeError::Value)
}

pub fn phrases(text: &str) -> Result<Vec<String>, TypeError> {
    let p = patterns()?;
    let split = p.kana.sub(" ", text)?;
    let split = p.long.sub_with(&split, |m, _| p.sounds.sub(r"\1 ", m.group(0).unwrap_or("")))?;
    Ok(crate::py::text::split(&split).into_iter().map(str::to_owned).collect())
}

type Sheet = BTreeMap<String, String>;

fn description(sheet: Option<&Sheet>) -> String {
    ["TYPE", "STYLE"]
        .into_iter()
        .filter_map(|key| sheet.and_then(|s| s.get(key)))
        .filter(|value| !value.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ")
}

fn face(kind: &str, words: &str) -> Result<Face, TypeError> {
    let (korean, latin) = faces(kind)?;
    Ok(if _latin(words)? { latin } else { korean })
}

pub fn verse(
    _n: i64,
    words: &str,
    sheet: Option<&Sheet>,
    loud: Option<f64>,
    act: Option<&str>,
    song: Option<&[(i64, String)]>,
) -> Result<String, TypeError> {
    let law = letters_line(sheet)?;
    let matter = law.get("matter").map(String::as_str).unwrap_or("paper");
    let loud = loud.unwrap_or(0.5);
    let size = if loud < 0.45 {
        "1.35"
    } else if loud < 0.75 {
        "1.7"
    } else {
        "2.0"
    };
    let nonword = &patterns()?.nonword;
    let mut known = BTreeMap::<String, i64>::new();
    let mut unique = std::collections::BTreeSet::new();
    let lines: Vec<&str> = match song.filter(|s| !s.is_empty()) {
        Some(song) => song.iter().map(|(_, line)| line.as_str()).collect(),
        None => vec![words],
    };
    for line in lines.into_iter().filter(|line| unique.insert(*line)) {
        for word in text::split(line) {
            let w = nonword.sub("", &text::lower(word))?;
            let count = known.entry(w).or_default();
            *count = count.saturating_add(1);
        }
    }
    let (font, weight) = face(&description(sheet), words)?;
    let words = phrases(words)?;
    let mut k = key_word_with_default(&words, &known, Some(0))?;
    let mut depth = 0usize;
    let aside: Vec<bool> = words
        .iter()
        .map(|word| {
            depth = depth.saturating_add(word.matches('(').count());
            let aside = depth != 0;
            depth = depth.saturating_sub(word.matches(')').count());
            aside
        })
        .collect();
    let all_aside = aside.iter().all(|yes| *yes);
    if !all_aside {
        k = key_word_with_default(
            &words.iter().zip(&aside).map(|(w, a)| if *a { String::new() } else { w.clone() }).collect::<Vec<_>>(),
            &known,
            Some(0),
        )?;
    }
    let accent = if matches!(matter, "neon" | "clay" | "metal" | "print") { " color=\"3\"" } else { "" };
    let body: Vec<String> = words
        .iter()
        .zip(aside)
        .enumerate()
        .map(|(i, (w, aside))| {
            let w = text::html_escape(w);
            if i == k && words.len() > 1 {
                format!("<b size=\"{size}\"{accent}>{w}</b>")
            } else if aside && !all_aside {
                format!("<b size=\".5\">{w}</b>")
            } else {
                w
            }
        })
        .collect();
    let act = act.unwrap_or("");
    let gravity = match law.get("gravity").map(String::as_str) {
        Some("up") => " g:0,-.25",
        Some("none") => " g:0,0",
        Some("left") => " g:-.6,.1",
        Some("right") => " g:.6,.1",
        _ => "",
    };
    let gravity = if matches!(act, "" | "still" | "echo" | "brush" | "melt") { "" } else { gravity };
    let color = if matter == "neon" { " color=\"1\"" } else { "" };
    Ok(format!(
        r#"<cue layer="letters" font="{font}" weight="{weight}" matter="{matter}" set="fill"{color} in="{act}" hold="{act}" out="{act}{gravity}">{}</cue>"#,
        body.join(" ")
    ))
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct SongTitle {
    pub title: String,
    pub artist: String,
}

pub fn title(song: &SongTitle, sheet: Option<&Sheet>) -> Result<String, TypeError> {
    let (font, weight) = face(&description(sheet), &format!("{} {}", song.title, song.artist))?;
    let artist = if song.artist.is_empty() { String::new() } else { format!("<br><b size=\".5\">{}</b>", text::html_escape(&song.artist)) };
    let law = letters_line(sheet)?;
    let matter = law.get("matter").map(String::as_str).unwrap_or("paper");
    Ok(format!(
        r#"<cue layer="letters" font="{font}" weight="{weight}" matter="{matter}" set="fill" in="" hold="" out="">{}{artist}</cue>"#,
        text::html_escape(&song.title)
    ))
}
