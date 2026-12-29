//! The cues of `backend/stage/cues.py`, matched with `crate::py::re`.

use crate::py::num;
use crate::py::re::{Flags, Re, ReError};
use crate::py::text;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeSet;

pub const MAX_CUE: usize = 24000;

const INLINE: &[&str] = &[
    "a", "abbr", "b", "cite", "code", "data", "dfn", "em", "font", "i", "kbd", "label", "mark", "nobr", "q", "s", "samp", "small", "span",
    "strong", "sub", "sup", "time", "u", "var", "wbr",
];
const DRAWINGS: &[&str] = &["canvas", "embed", "figure", "iframe", "object", "svg", "video"];
const ENDS: &[&str] = &["br", "hr"];
const BARE: &[&str] = &["area", "base", "col", "img", "input", "link", "meta", "param", "source", "track"];

fn re(pattern: &str, flags: Flags) -> Result<Re, String> {
    Re::new(pattern, flags).map_err(|e| e.to_string())
}

fn match_at(pattern: &Re, text: &str, at: usize) -> Result<Option<(String, usize)>, ReError> {
    let Some(rest) = text.get(at..) else {
        return Ok(None);
    };
    let Some(found) = pattern.match_(rest)? else {
        return Ok(None);
    };
    let Some((_, end)) = found.byte_span(0) else {
        return Ok(None);
    };
    Ok(found.group(0).map(|matched| (matched.to_owned(), at.saturating_add(end))))
}

pub struct Patterns {
    cue_open: Re,
    cue_close: Re,
    tag: Re,
    mark: Re,
    attr: Re,
    style: Re,
    named: Re,
    open_tag: Re,
    split: Re,
    material: Re,
    control: Re,
    ws: Re,
    script: Re,
}

impl Patterns {
    pub fn load() -> Result<Self, String> {
        let tag = r#"<[a-z](?:[^>=]|=\s*+(?:"[^"]*"|'[^']*'|(?!["'])))*+>"#;
        Ok(Self {
            cue_open: re(r"<cue\b", Flags::IGNORECASE)?,
            cue_close: re(r"</cue>", Flags::IGNORECASE)?,
            tag: re(tag, Flags::IGNORECASE)?,
            mark: re(&tag.replace("<[a-z]", "<[/!a-z]"), Flags::IGNORECASE)?,
            attr: re(r#"([^\s"'>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?"#, Flags::EMPTY)?,
            style: re(r"<style\b.*?(?:</style>|$)", Flags { ignorecase: true, dotall: true, ..Flags::EMPTY })?,
            named: re(r"</?([\w-]+)", Flags::EMPTY)?,
            open_tag: re(r"<[a-z]", Flags::IGNORECASE)?,
            split: re(r"[\s,]+", Flags::EMPTY)?,
            material: re(r#"data-material="([\w.-]+)""#, Flags::EMPTY)?,
            control: re(r"<button data-do=.*?</button>", Flags::DOTALL)?,
            ws: re(r"\s+", Flags::EMPTY)?,
            script: re(r"<script\b.*?(</script\s*>|$)", Flags { ignorecase: true, dotall: true, ..Flags::EMPTY })?,
        })
    }
}

impl Patterns {
    /// `TAG.sub("", cue, 1)`: the cue without its first tag.
    pub(crate) fn without_first_tag<'a>(&self, cue: &'a str) -> Result<Cow<'a, str>, ReError> {
        let Some((start, end)) = self.tag.search(cue)?.and_then(|found| found.byte_span(0)) else {
            return Ok(Cow::Borrowed(cue));
        };
        Ok(Cow::Owned([cue.get(..start).unwrap_or_default(), cue.get(end..).unwrap_or_default()].concat()))
    }
}

/// A place on the screen, `(x, y, w, h)`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Box(pub f64, pub f64, pub f64, pub f64);

pub const FULL: Box = Box(0.0, 0.0, 1.0, 1.0);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CueParser {
    pub buf: String,
}

impl CueParser {
    pub fn new() -> Self {
        Self { buf: String::new() }
    }

    pub fn feed(&mut self, patterns: &Patterns, text: &str) -> Result<Vec<String>, ReError> {
        let mut buf = std::mem::take(&mut self.buf);
        buf.push_str(text);
        let mut out = Vec::new();
        loop {
            let Some(m) = patterns.cue_open.search(&buf)? else {
                self.buf = text::slice_chars(&buf, Some(-8), None);
                return Ok(out);
            };
            let (start_byte, open_end_byte) = m.byte_span(0).unwrap_or((0, 0));
            let start_char = usize::try_from(m.start(0)).unwrap_or(0);
            let tag = match_at(&patterns.tag, &buf, start_byte)?;
            match tag {
                Some((tag_text, tag_end)) if tag_text.ends_with("/>") => {
                    out.push(format!("{}></cue>", text::rstrip(&text::slice_chars(&tag_text, None, Some(-2)))));
                    buf = buf.get(tag_end..).unwrap_or("").to_owned();
                }
                Some((_tag_text, tag_end)) => match patterns.cue_close.search_at(&buf, tag_end)? {
                    Some(close) => {
                        let close_end = close.byte_span(0).map(|(_, end)| end).unwrap_or(tag_end);
                        out.push(buf.get(start_byte..close_end).unwrap_or("").to_owned());
                        buf = buf.get(close_end..).unwrap_or("").to_owned();
                    }
                    None => {
                        if text::len_chars(&buf).saturating_sub(start_char) > MAX_CUE {
                            buf = buf.get(open_end_byte..).unwrap_or("").to_owned();
                        } else {
                            self.buf = buf.get(start_byte..).unwrap_or("").to_owned();
                            return Ok(out);
                        }
                    }
                },
                None => {
                    if text::len_chars(&buf).saturating_sub(start_char) > MAX_CUE {
                        buf = buf.get(open_end_byte..).unwrap_or("").to_owned();
                    } else {
                        self.buf = buf.get(start_byte..).unwrap_or("").to_owned();
                        return Ok(out);
                    }
                }
            }
        }
    }
}

pub fn attr(patterns: &Patterns, cue: &str, name: &str) -> Result<Option<String>, ReError> {
    let Some(head) = patterns.tag.match_(cue)? else {
        return Ok(None);
    };
    let Some(tag_text) = head.group(0) else {
        return Ok(None);
    };
    for found in patterns.attr.finditer(tag_text)? {
        if found.group(1) == Some(name) {
            return Ok(found.group(2).or_else(|| found.group(3)).or_else(|| found.group(4)).map(str::to_owned));
        }
    }
    Ok(None)
}

pub fn with_attr(patterns: &Patterns, cue: &str, name: &str, value: &str) -> Result<Option<String>, ReError> {
    let Some(head) = patterns.tag.match_(cue)? else {
        return Ok(None);
    };
    let Some(head_text) = head.group(0) else {
        return Ok(None);
    };
    let bare = patterns.attr.sub_with(head_text, |found, _| {
        Ok(if found.group(1) == Some(name) { String::new() } else { found.group(0).unwrap_or("").to_owned() })
    })?;
    let value = value.replace('"', "&quot;");
    Ok(Some(format!(
        "{} {name}=\"{value}\"{}{}",
        text::slice_chars(&bare, Some(0), Some(4)),
        text::slice_chars(&bare, Some(4), None),
        text::slice_chars(cue, Some(i64::try_from(text::len_chars(head_text)).unwrap_or(i64::MAX)), None)
    )))
}

/// The first part of `clean`: the cue without anything that runs; `None`: it is too long, or a script began inside its own
/// tag. The caller then has its pictures and drawings ordered.
pub fn scrub(patterns: &Patterns, cue: &str) -> Result<Option<String>, ReError> {
    if text::len_chars(cue) > MAX_CUE {
        return Ok(None);
    }
    // a space in place of what is taken out, so that the pieces around it cannot join into something new
    let without = patterns.script.sub(" ", cue)?;
    let clean = patterns.tag.sub_with(&without, |found, _| {
        patterns.attr.sub_with(found.group(0).unwrap_or(""), |attribute, _| {
            let handler = attribute.group(1).is_some_and(|name| text::lower(name).starts_with("on"));
            Ok(if handler { " ".to_owned() } else { attribute.group(0).unwrap_or("").to_owned() })
        })
    })?;
    let still_a_tag = patterns.tag.match_(&clean)?.is_some();
    Ok(still_a_tag.then_some(clean))
}

pub fn words(patterns: &Patterns, cue: &str) -> Result<String, ReError> {
    let styled = patterns.style.sub(" ", cue)?;
    let marked = patterns.mark.sub(" ", &styled)?;
    let spaced = patterns.ws.sub(" ", &marked)?;
    Ok(text::strip(&spaced).to_owned())
}

fn flush(stack: &mut [Vec<String>], said: &mut Vec<String>) {
    let text = text::split(&said.join("")).join(" ");
    if !text.is_empty()
        && let Some(top) = stack.last_mut()
    {
        top.push(text);
    }
    said.clear();
}

pub fn lines(patterns: &Patterns, cue: &str) -> Result<Vec<String>, ReError> {
    let head = patterns.tag.match_(cue)?;
    let from = head.and_then(|m| m.byte_span(0).map(|(_, end)| end)).unwrap_or(0);
    let inner = patterns.style.sub(" ", cue.get(from..).unwrap_or(cue))?;
    let mut stack: Vec<Vec<String>> = vec![Vec::new()];
    let mut said: Vec<String> = Vec::new();
    let mut drawing: usize = 0;
    let mut at: usize = 0;
    for found in patterns.mark.finditer(&inner)? {
        let (start_byte, end_byte) = found.byte_span(0).unwrap_or((at, at));
        if drawing == 0 {
            said.push(inner.get(at..start_byte).unwrap_or("").to_owned());
        }
        at = end_byte;
        let Some(tag_text) = found.group(0).map(str::to_owned) else {
            continue;
        };
        let name = patterns.named.match_(&tag_text)?.and_then(|m| m.group(1).map(text::lower)).unwrap_or_default();
        if tag_text.starts_with("</") {
            if drawing > 0 {
                drawing = drawing.saturating_sub(1);
            } else if !INLINE.contains(&name.as_str()) {
                flush(&mut stack, &mut said);
                if stack.len() > 1 {
                    let popped = stack.pop().unwrap_or_default();
                    if let Some(top) = stack.last_mut() {
                        top.extend(popped);
                    }
                }
            }
        } else if patterns.open_tag.match_(&tag_text)?.is_some() && !tag_text.ends_with("/>") {
            if drawing > 0 || DRAWINGS.contains(&name.as_str()) {
                drawing = drawing.saturating_add(1);
                flush(&mut stack, &mut said);
            } else if ENDS.contains(&name.as_str()) {
                flush(&mut stack, &mut said);
            } else if !INLINE.contains(&name.as_str()) && !BARE.contains(&name.as_str()) {
                flush(&mut stack, &mut said);
                stack.push(Vec::new());
            }
        }
    }
    flush(&mut stack, &mut said);
    while stack.len() > 1 {
        let popped = stack.pop().unwrap_or_default();
        if let Some(top) = stack.last_mut() {
            top.extend(popped);
        }
    }
    Ok(stack.into_iter().next().unwrap_or_default())
}

fn shown(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}

/// What a cue is, in one line, so the next answer can grow out of it. Fixed controls (`data-do`) are no part of what it says.
pub fn outline(patterns: &Patterns, cue: &str) -> Result<String, ReError> {
    let op = shown(attr(patterns, cue, "op")?);
    let layer = shown(attr(patterns, cue, "layer")?);
    let kind = op.or(layer).unwrap_or_else(|| "info".to_owned());
    let mut things = BTreeSet::new();
    for found in patterns.material.finditer(cue)? {
        if let Some(material) = found.group(1) {
            things.insert(material.to_owned());
        }
    }
    let id = attr(patterns, cue, "id")?.unwrap_or_else(|| "None".to_owned());
    let place = shown(attr(patterns, cue, "place")?).unwrap_or_else(|| "full".to_owned());
    let text = format!(
        "- id=\"{id}\" {kind} place=\"{place}\" {} {}",
        things.iter().cloned().collect::<Vec<_>>().join(" "),
        text::slice_chars(&words(patterns, &patterns.control.sub(" ", cue)?)?, Some(0), Some(90))
    );
    Ok(text::rstrip(&text).to_owned())
}

pub fn box_(patterns: &Patterns, place: Option<&str>) -> Option<Box> {
    let parts = patterns.split.split(text::strip(place.unwrap_or(""))).ok()?;
    let values: Vec<f64> = parts.iter().map(|part| num::float_of(part.as_deref()?).ok()).collect::<Option<_>>()?;
    let &[x, y, w, h] = values.as_slice() else { return None };
    if ![x, y, w, h].iter().all(|v| v.is_finite()) {
        return None;
    }
    let (x, y) = (x.clamp(0.0, 0.98), y.clamp(0.0, 0.98));
    Some(Box(x, y, w.max(0.02).min(1.0 - x), h.max(0.02).min(1.0 - y)))
}

pub fn spot(b: Box) -> String {
    [b.0, b.1, b.2, b.3]
        .iter()
        .map(|v| {
            let fixed = num::fixed(*v, 3);
            text::rstrip_of(text::rstrip_of(&fixed, "0"), ".").to_owned()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn into(b: Box, room: Box) -> Box {
    Box(room.0 + b.0 * room.2, room.1 + b.1 * room.3, b.2 * room.2, b.3 * room.3)
}

pub fn within(b: Box, area: Box) -> Box {
    let x = b.0.max(area.0);
    let y = b.1.max(area.1);
    let w = (b.0 + b.2).min(area.0 + area.2) - x;
    let h = (b.1 + b.3).min(area.1 + area.3) - y;
    if w > 0.0 && h > 0.0 && w * h > 0.3 * b.2 * b.3 { Box(x, y, w, h) } else { area }
}

pub fn touch(a: Box, b: Box) -> bool {
    (a.0 + a.2).min(b.0 + b.2) - a.0.max(b.0) > 0.01 && (a.1 + a.3).min(b.1 + b.3) - a.1.max(b.1) > 0.01
}

pub fn yield_room(b: Box, others: &[Box]) -> Box {
    let mut b = b;
    for other in others {
        let (bx, by, bw, bh) = (b.0, b.1, b.2, b.3);
        if !touch(b, *other) {
            continue;
        }
        let sides = [
            Box(bx, by, other.0 - bx, bh),
            Box(other.0 + other.2, by, bx + bw - other.0 - other.2, bh),
            Box(bx, by, bw, other.1 - by),
            Box(bx, other.1 + other.3, bw, by + bh - other.1 - other.3),
        ];
        let mut best = sides[0];
        for side in &sides[1..] {
            if side.2.max(0.0) * side.3.max(0.0) > best.2.max(0.0) * best.3.max(0.0) {
                best = *side;
            }
        }
        if best.2 < 0.05 || best.3 < 0.04 {
            return Box(bx, by, bw, bh);
        }
        b = best;
    }
    b
}

pub fn free_room(taken: &[Box]) -> Box {
    // 0 stands before a -0 that is equal to it, as in Python's set
    let mut xs = vec![0.0, 1.0];
    xs.extend(taken.iter().flat_map(|b| [b.0, b.0 + b.2]));
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut unique: Vec<f64> = Vec::new();
    for value in xs {
        if unique.last().is_none_or(|last: &f64| *last != value) {
            unique.push(value);
        }
    }
    let mut best = Box(0.0, 0.8, 1.0, 0.2);
    let mut size = 0.0;
    for (i, x) in unique.iter().enumerate() {
        for x2 in unique.iter().skip(i.saturating_add(1)) {
            let mut y = 0.0;
            let mut bands: Vec<(f64, f64)> = taken.iter().filter(|b| b.0 < *x2 && b.0 + b.2 > *x).map(|b| (b.1, b.1 + b.3)).collect();
            bands.sort_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            });
            bands.push((1.0, 1.0));
            for (top, bottom) in bands {
                if (x2 - x) * (top - y) > size {
                    size = (x2 - x) * (top - y);
                    best = Box(*x, y, x2 - x, top - y);
                }
                if bottom > y {
                    y = bottom;
                }
            }
        }
    }
    best
}

pub fn share(n: i64, wide: bool) -> Vec<Box> {
    if n == 1 {
        return vec![FULL];
    }
    let (across, down) = if n > 3 {
        (2, n.saturating_add(1).div_euclid(2))
    } else if wide {
        (n, 1)
    } else {
        (1, n)
    };
    let gap = 0.03;
    let w = (1.0 - gap * (across as f64 - 1.0)) / across as f64;
    let h = (1.0 - gap * (down as f64 - 1.0)) / down as f64;
    (0..n).filter_map(|i| Some(Box(i.checked_rem(across)? as f64 * (w + gap), i.checked_div(across)? as f64 * (h + gap), w, h))).collect()
}
