//! Timing and notation for the audience's turn at the microphone.
use crate::py::{
    num,
    num::index,
    re::{Flags, Re, ReError},
    text,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(Debug)]
pub enum Fault {
    Pattern(ReError),
    Missing(&'static str),
    MissingAttribute(&'static str),
    Bounds,
    InvalidNumber,
    Overflow,
    MissingTag,
    Lettering(crate::song_space::Fault),
}
impl From<ReError> for Fault {
    fn from(error: ReError) -> Self {
        Self::Pattern(error)
    }
}
impl From<num::NumError> for Fault {
    fn from(error: num::NumError) -> Self {
        match error {
            num::NumError::Value => Self::InvalidNumber,
            num::NumError::Overflow => Self::Overflow,
        }
    }
}
type Result<T, E = Fault> = std::result::Result<T, E>;
macro_rules! re {
    ($pattern:expr) => {{
        static RE: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new($pattern, Flags::EMPTY));
        RE.as_ref().map_err(|e| ReError { pos: e.pos, msg: e.msg.clone() })?
    }};
}
const VOICE_S: f64 = 0.3;
const REST_S: f64 = 0.55;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Line {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chars: Option<Vec<f64>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}
impl Line {
    fn text(&self) -> Result<&str> {
        self.text.as_deref().ok_or(Fault::Missing("text"))
    }
    fn chars(&self) -> Result<&[f64]> {
        self.chars.as_deref().ok_or(Fault::Missing("chars"))
    }
}
pub fn bare(value: &str) -> Result<String> {
    Ok(re!(r"[\W_]").sub("", &text::lower(value))?)
}
pub fn _letters(line: &Line) -> Result<Option<Vec<(char, bool)>>> {
    let mut out = Vec::new();
    let mut deep = 0usize;
    for c in line.text()?.chars() {
        if c == '(' {
            deep = deep.saturating_add(1);
        }
        if !text::is_space(c) {
            out.push((c, deep > 0));
        }
        if c == ')' {
            deep = deep.saturating_sub(1);
        }
    }
    Ok((out.len() == line.chars()?.len()).then_some(out))
}
pub fn _voices(line: &Line) -> Result<Vec<(f64, f64)>> {
    let Some(letters) = _letters(line)? else {
        let whole = text::strip(line.text()?);
        if whole.starts_with('(') && whole.ends_with(')') && whole.matches('(').count() == 1 {
            return Ok(Vec::new());
        }
        let times = line.chars()?;
        return Ok(vec![(*times.first().ok_or(Fault::Bounds)?, *times.last().ok_or(Fault::Bounds)? + VOICE_S)]);
    };
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (&t, (_, aside)) in line.chars()?.iter().zip(letters) {
        if aside {
            continue;
        }
        if let Some(last) = out.last_mut()
            && t - last.1 < REST_S
        {
            last.1 = t + VOICE_S;
        } else {
            out.push((t, t + VOICE_S));
        }
    }
    Ok(out)
}
fn slice_index(n: i128, size: usize) -> usize {
    if n < 0 {
        usize::try_from(n.unsigned_abs()).map_or(0, |back| size.saturating_sub(back))
    } else {
        usize::try_from(n).unwrap_or(usize::MAX).min(size)
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Sample {
    Integer(i64),
    Float(f64),
}

impl Sample {
    pub(crate) fn value(self) -> f64 {
        match self {
            Self::Integer(n) => n as f64,
            Self::Float(v) => v,
        }
    }
}

pub(crate) fn sum(values: &[Sample]) -> f64 {
    let mut integers = 0_i128;
    let mut remaining = values.iter().copied();
    let mut high = loop {
        match remaining.next() {
            Some(Sample::Integer(n)) => integers = integers.saturating_add(i128::from(n)),
            Some(Sample::Float(v)) => break integers as f64 + v,
            None => return integers as f64,
        }
    };
    // The first float is added to the integer subtotal before accumulation is compensated.
    let mut low = 0.0;
    for sample in remaining {
        let v = sample.value();
        let next = high + v;
        low += if high.abs() >= v.abs() { (high - next) + v } else { (v - next) + high };
        high = next;
    }
    if low.is_finite() && low != 0.0 { high + low } else { high }
}
pub fn _mean(values: &[Sample], fps: f64, a: f64, z: f64) -> Result<f64> {
    let start = num::trunc(a.max(0.0) * fps)?;
    let end = num::trunc(z * fps)?.saturating_add(1);
    let part = values.get(slice_index(start, values.len())..slice_index(end, values.len())).unwrap_or(&[]);
    Ok(if part.is_empty() { 0.0 } else { sum(part) / part.len() as f64 })
}
pub fn need(call: &str) -> Result<f64> {
    Ok(0.15 + 0.11 * re!(r"[가-힣]|[aeiouy]+").finditer(&text::lower(call))?.len().max(1) as f64)
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Beats {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub energy: Option<Vec<Sample>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vocal: Option<Vec<Sample>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beats: Option<Vec<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tempo: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sections: Option<Vec<f64>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Ground {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<Line>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub b: Option<Beats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beats: Option<Vec<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spans: Option<Vec<(f64, f64)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voices: Option<Vec<(f64, f64)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usual: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sections: Option<Vec<(f64, f64, f64)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top: Option<f64>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Ground {
    pub fn new(lines: Vec<Line>, mut b: Beats) -> Result<Self> {
        let lines: Vec<_> = lines.into_iter().filter(|l| l.chars.as_ref().is_some_and(|v| !v.is_empty())).collect();
        let beats = b.beats.clone().unwrap_or_default();
        let duration = b.duration.ok_or(Fault::Missing("duration"))?;
        let mut spans = Vec::new();
        let mut voices = Vec::new();
        for line in &lines {
            let chars = line.chars()?;
            spans.push((*chars.first().ok_or(Fault::Bounds)?, *chars.last().ok_or(Fault::Bounds)? + VOICE_S));
            voices.extend(_voices(line)?);
        }
        voices.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
        let energy = b.energy.get_or_insert_default();
        let fps = b.fps.ok_or(Fault::Missing("fps"))?;
        let mut sorted = energy.clone();
        sorted.sort_by(|a, b| a.value().total_cmp(&b.value()));
        let usual = sorted.get(sorted.len().checked_div(2).unwrap_or_default()).copied().map_or(1.0, Sample::value);
        let starts = b.sections.as_ref().ok_or(Fault::Missing("sections"))?;
        let sections = starts
            .iter()
            .copied()
            .zip(starts.iter().copied().skip(1).chain([duration]))
            .map(|(a, z)| Ok((a, z, _mean(energy, fps, a, z)?)))
            .collect::<Result<Vec<_>>>()?;
        let top = sections.iter().map(|v| v.2).reduce(f64::max).unwrap_or(1.0);
        Ok(Self {
            lines: Some(lines),
            b: Some(b),
            beats: Some(beats),
            duration: Some(duration),
            spans: Some(spans),
            voices: Some(voices),
            usual: Some(usual),
            sections: Some(sections),
            top: Some(top),
            extra: BTreeMap::new(),
        })
    }

    fn b(&self) -> Result<&Beats> {
        self.b.as_ref().ok_or(Fault::MissingAttribute("b"))
    }
    fn lines(&self) -> Result<&[Line]> {
        self.lines.as_deref().ok_or(Fault::MissingAttribute("lines"))
    }
    fn spans(&self) -> Result<&[(f64, f64)]> {
        self.spans.as_deref().ok_or(Fault::MissingAttribute("spans"))
    }
    fn duration(&self) -> Result<f64> {
        self.duration.ok_or(Fault::MissingAttribute("duration"))
    }

    pub fn loud(&self, a: f64, z: f64) -> Result<bool> {
        let b = self.b()?;
        let energy = b.energy.as_deref().ok_or(Fault::Missing("energy"))?;
        let fps = b.fps.ok_or(Fault::Missing("fps"))?;
        Ok(_mean(energy, fps, a - 2.0, z + 2.0)? >= 0.85 * self.top.ok_or(Fault::MissingAttribute("top"))?
            && _mean(energy, fps, a, z)? >= 0.9 * self.usual.ok_or(Fault::MissingAttribute("usual"))?)
    }

    pub fn voiced(&self, a: f64, z: f64) -> Result<bool> {
        let b = self.b()?;
        let Some(vocal) = b.vocal.as_deref().filter(|x| !x.is_empty()) else {
            return Ok(true);
        };
        Ok(_mean(vocal, b.fps.ok_or(Fault::Missing("fps"))?, a, z)? > 0.15)
    }

    pub fn before(&self, t: f64) -> Result<f64> {
        Ok(self
            .voices
            .as_deref()
            .ok_or(Fault::MissingAttribute("voices"))?
            .iter()
            .filter(|(a, _)| *a < t - 1e-6)
            .map(|&(_, z)| z.min(t))
            .reduce(f64::max)
            .unwrap_or(0.0))
    }

    pub fn after(&self, t: f64) -> Result<f64> {
        let duration = self.duration()?;
        Ok(self
            .voices
            .as_deref()
            .ok_or(Fault::MissingAttribute("voices"))?
            .iter()
            .filter(|(_, z)| *z > t + 0.05)
            .map(|&(a, _)| a.max(t))
            .reduce(f64::min)
            .unwrap_or(duration))
    }

    pub fn on(&self, a: f64, z: f64) -> Result<&[f64]> {
        fn left(values: &[f64], v: f64) -> usize {
            let (mut lo, mut hi) = (0usize, values.len());
            while lo < hi {
                let mid = lo.midpoint(hi);
                if values.get(mid).is_some_and(|x| *x < v) {
                    lo = mid.saturating_add(1);
                } else {
                    hi = mid;
                }
            }
            lo
        }
        let beats = self.beats.as_deref().ok_or(Fault::MissingAttribute("beats"))?;
        Ok(beats.get(left(beats, a)..left(beats, z + 1e-6)).unwrap_or(&[]))
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Choice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ear: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub praise: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub times: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

pub fn read(value: &str) -> Result<Option<Choice>> {
    let mut fields = BTreeMap::new();
    for m in re!(r"(?im)^[\s*`-]*(SING|LINE|WORDS|CALL|EAR|PRAISE|TIMES|WHY)\s*\**\s*:\s*\**\s*(.+)$").finditer(value)? {
        fields.insert(text::upper(m.group(1).unwrap_or("")), text::strip_of(text::strip(m.group(2).unwrap_or("")), "\"'“”`*"));
    }
    let Some(sing) = fields.get("SING") else { return Ok(None) };
    let get = |k| fields.get(k).copied().unwrap_or("");
    let why = Some(text::slice_chars(get("WHY"), None, Some(120)));
    if !text::lower(sing).starts_with('y') {
        return Ok(Some(Choice { sing: Some(false), why, ..Choice::default() }));
    }
    let integer = |k| -> Result<Option<i128>> { Ok(re!(r"\d+").search(get(k))?.and_then(|m| m.group(0)).map(num::int_of).transpose()?) };
    let line = integer("LINE")?;
    let times = i64::try_from(integer("TIMES")?.unwrap_or(1).clamp(1, 3)).map_err(|_| Fault::Overflow)?;
    let Some(line) = line.filter(|_| !get("CALL").is_empty()) else { return Ok(None) };
    let call = |k| -> Result<Option<String>> {
        let word = re!(r"[^0-9A-Za-z가-힣\s!?~.,']").sub("", get(k))?;
        let word = text::strip(&word);
        Ok(Some(if (1..=12).contains(&bare(word)?.chars().count()) { word.to_owned() } else { String::new() }))
    };
    Ok(Some(Choice {
        sing: Some(true),
        line: Some(i64::try_from(line).map_err(|_| Fault::Overflow)?),
        words: Some(get("WORDS").into()),
        call: call("CALL")?,
        ear: call("EAR")?,
        praise: call("PRAISE")?,
        times: Some(times),
        why,
    }))
}

pub fn _part(line: &Line, words: &str) -> Result<Option<(i64, i64)>> {
    let letters: Vec<_> = line.text()?.chars().filter(|c| !text::is_space(*c)).collect();
    let chars = line.chars()?;
    let mut kept = Vec::new();
    let mut compact = String::new();
    for (i, c) in letters.iter().enumerate() {
        let word = bare(c.encode_utf8(&mut [0; 4]))?;
        if !word.is_empty() {
            kept.push(i64::try_from(i).map_err(|_| Fault::Overflow)?);
            compact.push_str(&word);
        }
    }
    let words = bare(words)?;
    let Some(at) = compact.find(&words).filter(|_| !words.is_empty()) else { return Ok(None) };
    if letters.len() != chars.len() || compact.chars().count() != kept.len() {
        return Ok(Some((0, i64::try_from(chars.len()).map_err(|_| Fault::Overflow)?.saturating_sub(1))));
    }
    let at = compact.get(..at).ok_or(Fault::Bounds)?.chars().count();
    Ok(Some((
        *kept.get(at).ok_or(Fault::Bounds)?,
        *kept.get(at.saturating_add(words.chars().count().saturating_sub(1))).ok_or(Fault::Bounds)?,
    )))
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Turn {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub k: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chars: Option<(i64, i64)>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

pub fn _turn(ground: &Ground, k: i64, words: &str) -> Result<Option<Turn>> {
    let lines = ground.lines()?;
    let line = lines.get(index(k, lines.len()).ok_or(Fault::Bounds)?).ok_or(Fault::Bounds)?;
    let Some((first, last)) = _part(line, words)? else { return Ok(None) };
    let times = line.chars()?;
    let time = |i| times.get(index(i, times.len()).ok_or(Fault::Bounds)?).copied().ok_or(Fault::Bounds);
    let (a, z) = (time(first)?, time(last)? + VOICE_S);
    if !(0.45..=7.0).contains(&(z - a)) || !ground.voiced(a, z)? {
        return Ok(None);
    }
    Ok(Some(Turn {
        k: Some(k),
        n: Some(line.n.ok_or(Fault::Missing("n"))?),
        t: Some(a),
        end: Some(z),
        chars: Some((first, last)),
        ..Turn::default()
    }))
}

pub fn _between(ground: &Ground, a: f64, z: f64, call: &str, late: bool) -> Result<Option<(f64, f64)>> {
    if call.is_empty() {
        return Ok(None);
    }
    let beats = ground.on(a, z)?;
    if beats.is_empty() {
        return Ok(None);
    }
    let duration = need(call)?;
    let mut fits = beats.iter().copied().filter(|b| b + duration <= z + 0.03);
    Ok((if late { fits.next_back() } else { fits.next() }).map(|at| (at, at + duration)))
}

pub fn _with_rests(line: &Line) -> Result<String> {
    let chars = line.chars()?;
    if _letters(line)?.is_none() {
        return Ok(line.text()?.to_owned());
    }
    let mut out = String::new();
    let mut previous = None;
    let mut times = chars.iter();
    for c in line.text()?.chars() {
        if !text::is_space(c)
            && let Some(&t) = times.next()
        {
            if let Some(p) = previous {
                let rest = t - p - VOICE_S;
                if rest >= REST_S {
                    out.push_str(&format!("({} s) ", num::fixed(rest, 1)));
                }
            }
            previous = Some(t);
        }
        out.push(c);
    }
    Ok(out)
}

pub fn _roomy(ground: &Ground, k: i64) -> Result<bool> {
    let spans = ground.spans()?;
    let &(a, z) = spans.get(index(k, spans.len()).ok_or(Fault::Bounds)?).ok_or(Fault::Bounds)?;
    let lines = ground.lines()?;
    let line = lines.get(index(k, lines.len()).ok_or(Fault::Bounds)?).ok_or(Fault::Bounds)?;
    let voices = _voices(line)?;
    if !ground.loud(a, z)? {
        return Ok(false);
    }
    for t in std::iter::once(a).chain(voices.into_iter().skip(1).map(|(t, _)| t)) {
        if _between(ground, ground.before(t)?, t, "Say!", true)?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Call {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Step {
    pub t: f64,
    pub r#do: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Moment {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub till: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turns: Option<Vec<Turn>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<Step>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls: Option<Vec<Call>>,
}

fn step(t: f64, action: &str) -> Step {
    Step { t, r#do: action.into() }
}

fn microphone(ground: &Ground, turn: &Turn, least: f64, steps: &mut Vec<Step>) -> Result<bool> {
    let t = turn.t.ok_or(Fault::Missing("t"))?;
    let at = match ground.on(least, t - 0.2)?.last().copied() {
        Some(t) => Some(t),
        None => ground.on(least, t + 0.45)?.first().copied(),
    };
    if let Some(t) = at {
        steps.push(step(t, "out"));
    }
    Ok(at.is_some())
}

pub fn _moment(ground: &Ground, chosen: &Choice, first: Turn) -> Result<Option<Moment>> {
    let t = first.t.ok_or(Fault::Missing("t"))?;
    let before = ground.before(t)?;
    let ask = chosen.call.as_deref().ok_or(Fault::Missing("call"))?;
    let Some((a, z)) = _between(ground, before, t, ask, true)? else { return Ok(None) };
    let mut calls = vec![(a, z, ask)];
    let mut turns = vec![first.clone()];
    let mut steps = vec![step(a, "call")];
    if !microphone(ground, &first, a + 0.3, &mut steps)? {
        return Ok(None);
    }
    loop {
        let last = turns.last().ok_or(Fault::Bounds)?;
        let mut again = None;
        if i64::try_from(turns.len()).map_err(|_| Fault::Overflow)? < chosen.times.ok_or(Fault::Missing("times"))? {
            let k = last.k.ok_or(Fault::Missing("k"))?.saturating_add(1);
            let lines = ground.lines()?;
            for k in k..i64::try_from(lines.len()).map_err(|_| Fault::Overflow)? {
                let spans = ground.spans()?;
                let span = spans.get(index(k, spans.len()).ok_or(Fault::Bounds)?).ok_or(Fault::Bounds)?;
                if span.0 <= last.end.ok_or(Fault::Missing("end"))? + 8.0
                    && let Some(turn) = _turn(ground, k, chosen.words.as_deref().ok_or(Fault::Missing("words"))?)?
                    && ground.loud(turn.t.ok_or(Fault::Missing("t"))?, turn.end.ok_or(Fault::Missing("end"))?)?
                {
                    if turn.end.ok_or(Fault::Missing("end"))? - a <= 24.0 {
                        again = Some(turn);
                    }
                    break;
                }
            }
        }
        let end = last.end.ok_or(Fault::Missing("end"))?;
        if again.is_some() || turns.len() == 1 {
            let free = ground.after(end)?;
            let ear = chosen.ear.as_deref().ok_or(Fault::Missing("ear"))?;
            if let Some((t, z)) = _between(ground, end, if again.is_some() { free } else { free - 1.6 }, ear, false)? {
                calls.push((t, z, ear));
                steps.push(step(t, "ear"));
            }
        }
        let Some(again) = again else { break };
        let next = again.t.ok_or(Fault::Missing("t"))?;
        if steps.last().is_some_and(|s| s.r#do == "out")
            && next - end > 2.5
            && let Some(&rest) = ground.on(end - 0.05, next - 1.2)?.first()
        {
            steps.push(step(rest, "front"));
        }
        let least = (steps.last().ok_or(Fault::Bounds)?.t + 0.3).max(end - 0.1);
        if !microphone(ground, &again, least, &mut steps)? {
            break;
        }
        turns.push(again);
    }
    let last = turns.last().ok_or(Fault::Bounds)?;
    let end = last.end.ok_or(Fault::Missing("end"))?;
    let asked = steps.last().is_some_and(|s| s.r#do == "ear");
    let from = if asked { calls.last().ok_or(Fault::Bounds)?.1 + 1.6 - 0.3 } else { end - 0.05 };
    let duration = ground.duration()?;
    let Some(&glad) = ground.on(from, duration)?.first() else { return Ok(None) };
    steps.push(step(glad, "joy"));
    let praise = chosen.praise.as_deref().ok_or(Fault::Missing("praise"))?;
    if !praise.is_empty() && glad >= end - 0.06 {
        let z = glad + need(praise)?;
        if z <= ground.after(glad)? + 0.03 {
            calls.push((glad, z, praise));
        }
    }
    let beat = 60.0 / ground.b()?.tempo.filter(|v| *v != 0.0).unwrap_or(110.0);
    let rest = ground.on(glad + 1.1_f64.max(2.0 * beat) - 0.05, duration)?.first().copied();
    let comes = ground.on(a - 1.5_f64.max(2.0 * beat) - 0.1, a - 0.5)?.first().copied();
    let (Some(from), Some(till)) = (comes, rest) else { return Ok(None) };
    steps.insert(0, step(from, "front"));
    steps.push(step(till, "back"));
    for turn in &mut turns {
        turn.t = Some(num::round_to(turn.t.ok_or(Fault::Missing("t"))?, 3)?);
        turn.end = Some(num::round_to(turn.end.ok_or(Fault::Missing("end"))?, 3)?);
    }
    let calls = calls
        .into_iter()
        .enumerate()
        .map(|(i, (t, z, text))| {
            let i = i64::try_from(i).map_err(|_| Fault::Overflow)?;
            Ok(Call { n: Some((-10i64).saturating_sub(i)), t: Some(t), end: Some(num::round_to(z, 3)?), text: Some(text.into()) })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(Moment {
        from: Some(from),
        till: Some(till),
        words: Some(chosen.words.clone().ok_or(Fault::Missing("words"))?),
        turns: Some(turns),
        steps: Some(steps),
        calls: Some(calls),
    }))
}

pub fn fit(chosen: Option<&Choice>, lines: Vec<Line>, beats: Beats) -> Result<Option<Moment>> {
    let Some(chosen) = chosen.filter(|c| c.sing == Some(true)) else { return Ok(None) };
    let Some(call) = chosen.call.as_deref().filter(|c| !c.is_empty()) else { return Ok(None) };
    if beats.energy.as_ref().is_none_or(Vec::is_empty) {
        return Ok(None);
    }
    let ground = Ground::new(lines, beats)?;
    if ground.beats.as_ref().ok_or(Fault::MissingAttribute("beats"))?.len() < 32 {
        return Ok(None);
    }
    let lines = ground.lines()?;
    let mut named = None;
    for (k, line) in lines.iter().enumerate() {
        if line.n.ok_or(Fault::Missing("n"))? == chosen.line.ok_or(Fault::Missing("line"))? {
            named = Some(k);
            break;
        }
    }
    let Some(named) = named else { return Ok(None) };
    let words = chosen.words.as_deref().ok_or(Fault::Missing("words"))?;
    if _part(lines.get(named).ok_or(Fault::Bounds)?, words)?.is_none() || bare(words)?.contains(&bare(call)?) {
        return Ok(None);
    }
    let mut best = None;
    let mut most = 0.0;
    for k in 0..lines.len() {
        let Some(turn) = _turn(&ground, i64::try_from(k).map_err(|_| Fault::Overflow)?, words)? else { continue };
        let t = turn.t.ok_or(Fault::Missing("t"))?;
        if t < (2.0 / 3.0) * ground.duration()? || !ground.loud(t, turn.end.ok_or(Fault::Missing("end"))?)? {
            continue;
        }
        if let Some(moment) = _moment(&ground, chosen, turn)? {
            let calls = moment.calls.as_ref().map_or(0, Vec::len) as f64;
            let turns = i64::try_from(moment.turns.as_ref().map_or(0, Vec::len)).map_err(|_| Fault::Overflow)?;
            let worth =
                2.0 * calls + 1.5 * turns.min(chosen.times.ok_or(Fault::Missing("times"))?) as f64 + if k == named { 0.8 } else { 0.0 }
                    - 0.01 * k.abs_diff(named) as f64;
            if worth > most {
                most = worth;
                best = Some(moment);
            }
        }
    }
    Ok(best)
}

#[derive(Debug, Default, Deserialize)]
pub struct Track {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub taste: Option<Taste>,
}
#[derive(Debug, Default, Deserialize)]
pub struct Taste {
    pub genre: Option<Vec<(String, f64)>>,
}
pub type Sheet = crate::song_space::Sheet;
pub type Text = crate::song_space::Text;

pub fn question(track: &Track, ground: &Ground, sheet: Option<&Sheet>) -> Result<String> {
    let get = |k| sheet.and_then(|s| s.get(k)).filter(|s| !s.is_empty());
    let mut said = Vec::new();
    for (name, value) in [("title", track.title.as_ref()), ("artist", track.artist.as_ref())] {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            said.push((name, serde_json::Value::from(value.as_str())));
        }
    }
    let tempo = num::round(ground.b()?.tempo.unwrap_or(0.0))?;
    if tempo != 0 {
        said.push(("tempo", serde_json::json!(tempo)));
    }
    let genres: Vec<_> = track.taste.iter().flat_map(|t| t.genre.iter().flatten()).take(2).map(|(s, _)| s).collect();
    if !genres.is_empty() {
        said.push(("kind", serde_json::json!(genres)));
    } else if let Some(v) = get("GENRE") {
        said.push(("kind", serde_json::Value::from(v.as_str())));
    }
    for (name, key) in [("about", "ABOUT"), ("mood", "MOOD")] {
        if let Some(v) = get(key) {
            said.push((name, serde_json::Value::from(v.as_str())));
        }
    }
    let duration = ground.duration()?;
    let seconds = num::round(duration)?;
    if seconds != 0 {
        said.push(("seconds", serde_json::json!(seconds)));
    }
    let serialize = |v| num::json_dumps(v, false, false, false);
    let header = said.iter().map(|(k, v)| format!("\"{k}\": {}", serialize(v))).collect::<Vec<_>>().join(", ");
    let lines = ground.lines()?;
    let all = lines.iter().map(|l| bare(l.text()?)).collect::<Result<Vec<_>>>()?;
    let mut rows = vec![format!("{{{header}}}"), String::new(), "The lines of the last third:".into()];
    for (k, (line, mine)) in lines.iter().zip(&all).enumerate() {
        let &(a, z) = ground.spans()?.get(k).ok_or(Fault::Bounds)?;
        if a < (2.0 / 3.0) * duration {
            continue;
        }
        let before = a - ground.before(a)?;
        let after = ground.after(z)? - z;
        let again = all
            .iter()
            .enumerate()
            .skip(k.saturating_add(1))
            .find(|(_, s)| *s == mine)
            .map(|(j, _)| ground.spans()?.get(j).map(|v| v.0 - z).ok_or(Fault::Bounds))
            .transpose()?;
        let soon = again.filter(|d| *d < 16.0).map_or_else(String::new, |v| format!(", again in {} s", num::fixed(v, 1)));
        let room = if _roomy(ground, i64::try_from(k).map_err(|_| Fault::Overflow)?)? { "ROOM " } else { "" };
        rows.push(format!(
            "{} {room}| rest {} s before, {} s after | {} s | {}x{soon} | {}",
            line.n.ok_or(Fault::Missing("n"))?,
            num::fixed(before, 1),
            num::fixed(after, 1),
            num::fixed(z - a, 1),
            all.iter().filter(|s| *s == mine).count(),
            _with_rests(line)?
        ));
    }
    Ok(rows.join("\n"))
}

pub fn cues(moment: &Moment, sheet: Option<&Sheet>) -> Result<BTreeMap<String, String>> {
    let empty = Sheet::new();
    let sheet = sheet.unwrap_or(&empty);
    let matter = crate::song_space::_letters(sheet).map_err(Fault::Lettering)?;
    let kind = ["TYPE", "STYLE"]
        .into_iter()
        .filter_map(|k| sheet.get(k).map(String::as_str).filter(|s| !s.is_empty()))
        .collect::<Vec<_>>()
        .join(" ");
    let hand = re!(r"(?i)brush|calligra|ink|raw|grunge").search(&kind)?.is_none()
        && re!(r"(?i)hand|script|diary|pencil|marker").search(&kind)?.is_some();
    let mut out = BTreeMap::new();
    for (i, call) in moment.calls.as_ref().ok_or(Fault::Missing("calls"))?.iter().enumerate() {
        let words = call.text.as_deref().ok_or(Fault::Missing("text"))?;
        let latin = re!(r"[^\x00-\u024f\u2000-\u206f]").search(words)?.is_none();
        let font = if !hand {
            "Nanum Pen Script"
        } else if latin {
            "Bagel Fat One"
        } else {
            "Jua"
        };
        let angle = if i % 2 == 0 { -7 } else { 5 };
        let words = text::split(words)
            .into_iter()
            .map(|w| format!("<b turn=\"{angle}\">{}</b>", text::html_escape(w)))
            .collect::<Vec<_>>()
            .join(" ");
        out.insert(format!("call{i}"),format!("<cue layer=\"letters\" line=\"{}\" font=\"{font}\" weight=\"400\" matter=\"{matter}\" set=\"fill\" color=\"2\" in=\"\" hold=\"\" out=\"\">{words}</cue>",call.n.ok_or(Fault::Missing("n"))?));
    }
    Ok(out)
}

pub fn asked(cue: &str, value: &str, turn: &Turn) -> Result<String> {
    let (first, last) = turn.chars.ok_or(Fault::Missing("chars"))?;
    let value = re!(r"(?<=[\u3041-\u309f])(?=[\u30a1-\u30fa\u4e00-\u9fff])").sub(" ", value)?;
    let pair = re!(r"((?:[^-]+-){2})(?=[^-]+-)");
    let value = re!(r"\S{13,}").sub_with(&value, |m, _| pair.sub(r"\1 ", m.group(0).unwrap_or("")))?;
    let mut i = 0i64;
    let mut rows = Vec::new();
    for word in text::split(&value) {
        let end = i.saturating_add(i64::try_from(word.chars().count()).map_err(|_| Fault::Overflow)?);
        let style = if i <= last && end > first { "size=\"1\" color=\"2\"" } else { "size=\"0.42\"" };
        rows.push(format!("<b {style}>{}</b>", text::html_escape(word)));
        i = end;
    }
    let start = re!(r#"(?i)<[a-z](?:[^>=]|=\s*+(?:"[^"]*"|'[^']*'|(?!["'])))*+>"#)
        .match_(cue)?
        .and_then(|m| m.group(0))
        .ok_or(Fault::MissingTag)?;
    Ok(format!("{start}{}</cue>", rows.join(" ")))
}

#[derive(Debug, Serialize)]
pub struct Told {
    pub from: f64,
    pub till: f64,
    pub words: String,
    pub lines: Vec<String>,
    pub calls: Vec<String>,
}

pub fn told(moment: &Moment, text: &Text) -> Result<Told> {
    let from = moment.from.ok_or(Fault::Missing("from"))?;
    let till = moment.till.ok_or(Fault::Missing("till"))?;
    let words = moment.words.clone().ok_or(Fault::Missing("words"))?;
    let mut lines = Vec::new();
    for turn in moment.turns.as_ref().ok_or(Fault::Missing("turns"))? {
        let n = turn.n.ok_or(Fault::Missing("n"))?;
        let (_, line) = text.iter().rev().find(|(k, _)| *k == n).ok_or(Fault::Missing("line text"))?;
        if !lines.contains(line) {
            lines.push(line.clone());
        }
    }
    let calls = moment
        .calls
        .as_ref()
        .ok_or(Fault::Missing("calls"))?
        .iter()
        .map(|c| c.text.clone().ok_or(Fault::Missing("text")))
        .collect::<Result<_>>()?;
    Ok(Told { from, till, words, lines, calls })
}
