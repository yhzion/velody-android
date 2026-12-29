//! The numbers of `point_dance.py`: the counts of a song, the phrases that may be its point, what the other videos add to the
//! best one, and what the page is told to dance. numpy's order of adding up is kept where a decision hangs on the last digit.

use super::{Line, Phrase, hooks};
use crate::motion::{self, Dance, FINE, Points, SEEN, UNSEEN};
use crate::py::{
    num,
    re::{Flags, Re, ReError},
    text, value,
};
use crate::series::{self, Fault, V3};
use crate::skeleton::{self, Body, Lengths, POINTS, SHORT, Seen, Turns};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::{Arc, LazyLock};

/// A longer part that nobody was seen in is looked for in another video.
pub const MISSING_S: f64 = 3.0;
/// Of the same part of the song are read from a second video, to see that both are in time.
pub const PROOF_S: f64 = 20.0;
/// Videos whose sound is laid over the song, that are looked at, that one dance is read from.
pub const HEARD_OF: usize = 7;
pub const SEEN_OF: usize = 4;
pub const READ_OF: usize = 3;
/// Looks at different moments at a hand, and at the rows.
pub const VOTES: usize = 3;
/// The shapes a hand can have; the first is what a doubtful one is.
pub const SHAPES: [&str; 9] = ["soft", "open", "fist", "point", "gun", "vee", "thumb", "flat", "pinch"];
const SEEN_JOINTS: usize = 9;
/// Numbers of a picture that two phrases are compared by.
pub type Shape = [f64; 3 * SEEN_JOINTS];

/// Why a numeric rule cannot go on: what numpy or Python raise there.
#[derive(Debug)]
pub enum Wrong {
    Fault(Fault),
    Pattern(ReError),
    Key(&'static str),
}

impl Wrong {
    /// The name of Python's exception.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Fault(fault) => fault.name(),
            Self::Pattern(_) => "error",
            Self::Key(_) => "KeyError",
        }
    }
}

impl From<Fault> for Wrong {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

impl From<ReError> for Wrong {
    fn from(why: ReError) -> Self {
        Self::Pattern(why)
    }
}

type Result<T, E = Wrong> = std::result::Result<T, E>;

struct Patterns {
    signs: Re,
    bracket: Re,
    answer: Re,
    digits: Re,
    digit: Re,
    hand: Re,
    name: Re,
}

static PATTERNS: LazyLock<std::result::Result<Patterns, ReError>> = LazyLock::new(|| {
    Ok(Patterns {
        signs: Re::new(r"[\W_]+", Flags::EMPTY)?,
        bracket: Re::new(r"[(\[].*?[)\]]", Flags::EMPTY)?,
        answer: Re::new(r"^\W*(ROW|SURE|NAME|SAYS|LONG)\W*:\s*(.+)$", Flags::MULTILINE)?,
        digits: Re::new(r"\d+", Flags::EMPTY)?,
        digit: Re::new(r"\d", Flags::EMPTY)?,
        hand: Re::new(r"^\W*(UPPER|LOWER)\W*:\s*(\w+)\s+(\d)", Flags::MULTILINE)?,
        name: Re::new(r"[^a-z0-9]+", Flags::EMPTY)?,
    })
});

fn patterns() -> Result<&'static Patterns> {
    PATTERNS.as_ref().map_err(|why| Wrong::Pattern(why.clone()))
}

/// Without signs, in small letters.
fn bare(words: &str) -> Result<String> {
    Ok(text::lower(&patterns()?.signs.sub("", words)?))
}

fn place(count: i64) -> Result<usize> {
    usize::try_from(count).map_err(|_negative| Wrong::Fault(Fault::Index))
}

fn get(values: &[f64], at: usize) -> Result<f64> {
    values.get(at).copied().ok_or(Wrong::Fault(Fault::Index))
}

/// `at[min(count + long, len(at) - 1)]`.
fn end_of(at: &[f64], count: i64, long: i64) -> Result<f64> {
    let last = at.len().checked_sub(1).ok_or(Fault::Index)?;
    get(at, place(count.saturating_add(long))?.min(last))
}

/// `int(x)` of a number of seconds or counts; no analysis gives one that is none.
fn truncated(x: f64) -> Result<i64> {
    num::trunc(x).ok().and_then(|x| i64::try_from(x).ok()).ok_or(Wrong::Fault(Fault::Value))
}

/// `np.arange(from, to, step)`.
fn arange(from: f64, to: f64, step: f64) -> Result<Vec<f64>> {
    let long = ((to - from) / step).ceil();
    if long.is_nan() {
        return Err(Fault::Value.into());
    }
    let long = if long <= 0.0 { 0 } else { usize::try_from(truncated(long)?).map_err(|_wrong| Fault::Overflow)? };
    if long > 1 << 24 {
        return Err(Fault::Value.into());
    }
    Ok((0..long).map(|i| from + i as f64 * step).collect())
}

fn counting(long: usize) -> Vec<f64> {
    (0..long).map(|i| i as f64).collect()
}

// ------------------------------------------------------------------ the counts and the point

/// What the ear for the beat says of a song, as far as the dance needs it.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct SongBeats {
    pub beats: Vec<f64>,
    #[serde(deserialize_with = "nothing_is_empty")]
    pub downbeats: Vec<i64>,
    #[serde(rename = "downbeatPhase", deserialize_with = "nothing_is_zero")]
    pub phase: i64,
    pub sections: Vec<f64>,
    pub duration: f64,
    pub fps: f64,
    pub energy: Vec<f64>,
}

fn nothing_is_empty<'de, D: serde::Deserializer<'de>>(of: D) -> std::result::Result<Vec<i64>, D::Error> {
    Ok(Option::deserialize(of)?.unwrap_or_default())
}

fn nothing_is_zero<'de, D: serde::Deserializer<'de>>(of: D) -> std::result::Result<i64, D::Error> {
    Ok(Option::deserialize(of)?.unwrap_or_default())
}

impl SongBeats {
    /// The second of every count, and how many beats one takes, as `countsOf()` in `web/dance.js` has them.
    pub fn grid(&self) -> Result<(Vec<f64>, f64)> {
        let b = &self.beats;
        let down = &self.downbeats;
        let mut steps: Vec<f64> = b.windows(2).map(|w| if let &[x, y] = w { y - x } else { f64::NAN }).collect();
        let beat = series::median(&mut steps);
        let mut bars: Vec<i64> =
            if down.len() > 4 { down.windows(2).map(|w| if let &[x, y] = w { y.saturating_sub(x) } else { 0 }).collect() } else { vec![4] };
        bars.sort_unstable();
        let three = matches!(bars.get(bars.len() >> 1), Some(3 | 6));
        let per = if three {
            if beat < 0.27 { 3.0 } else { 1.0 }
        } else if beat < 0.375 {
            2.0
        } else if beat > 0.95 {
            0.5
        } else {
            1.0
        };
        let mut first = down.first().copied().unwrap_or(self.phase);
        if per > 1.0 && !three {
            first = first.rem_euclid(4 * 2);
        }
        let long = b.len().checked_sub(1).map_or(-1.0, |n| n as f64);
        let counts = arange(0.0, (long - first as f64) / per, 1.0)?;
        if b.is_empty() && !counts.is_empty() {
            return Err(Fault::Value.into()); // `np.interp` of nothing
        }
        let places = counting(b.len());
        Ok((counts.iter().map(|at| series::interp(first as f64 + at * per, &places, b)).collect(), per))
    }

    /// The mean loudness from `a` to `z`, 0 where there is none.
    #[must_use]
    pub fn level(&self, a: f64, z: f64) -> f64 {
        let frame = |second: f64| num::trunc(second * self.fps).unwrap_or(0);
        let loud = value::slice(&self.energy, frame(a), frame(z));
        if loud.is_empty() { 0.0 } else { series::mean(loud) }
    }

    /// The parts that come back and are loud, as `hooks` finds them.
    pub fn hooks(&self, lines: &[Line]) -> Result<Vec<(f64, f64)>> {
        let beats = super::Beats { sections: self.sections.clone(), duration: self.duration, fps: self.fps, energy: self.energy.clone() };
        Ok(hooks(&beats, lines)?)
    }
}

/// A body in the time of a song.
#[derive(Clone, Default)]
pub struct Dancer {
    pub t: Vec<f64>,
    pub body: Body,
}

impl Dancer {
    /// As the rules of motion take it.
    #[must_use]
    pub fn dance(&self) -> Dance<'_> {
        Dance { t: &self.t, way: &self.body.way, turns: &self.body.turns, sure: &self.body.sure, hands: &self.body.hands }
    }
}

/// The joints by which two phrases are compared, at the times `t`, the way towards us counting little.
fn shape(dancer: &Dancer, t: &[f64]) -> Result<Vec<Shape>> {
    let body = &dancer.body;
    let places = skeleton::places(&body.turns, &body.way, &body.lengths);
    if places.is_empty() || places.len() != dancer.t.len() {
        return Err(Fault::Value.into());
    }
    let rows: Vec<Shape> = places
        .iter()
        .map(|at| {
            let [l, r] = &at.side;
            let joints: [V3; SEEN_JOINTS] = [l.elbow, r.elbow, l.wrist, r.wrist, l.knee, r.knee, l.ankle, r.ankle, at.head];
            let mut row = [0.0; 3 * SEEN_JOINTS];
            for (slots, joint) in row.as_chunks_mut::<3>().0.iter_mut().zip(joints) {
                let [x, y, z] = series::sub(joint, at.hips);
                *slots = [x, y, z * 0.3];
            }
            row
        })
        .collect();
    let mut out = vec![[0.0; 3 * SEEN_JOINTS]; t.len()];
    for c in 0..3 * SEEN_JOINTS {
        for (row, &x) in out.iter_mut().zip(t) {
            let v = series::interp_by(x, &dancer.t, |i| rows.get(i).and_then(|r| r.get(c)).copied().unwrap_or(f64::NAN));
            if let Some(slot) = row.get_mut(c) {
                *slot = v;
            }
        }
    }
    Ok(out)
}

/// `float(np.sqrt(((a - b) ** 2).sum(1)).mean())`
fn distance(rows: impl Iterator<Item = (Shape, Shape)>) -> f64 {
    let far: Vec<f64> = rows.map(|(a, b)| series::norm(series::sub(a, b))).collect();
    series::mean(&far)
}

/// How much a phrase moves: how far its pictures lie from their middle.
fn moving(rows: &[Shape]) -> f64 {
    let mut middle = [0.0; 3 * SEEN_JOINTS];
    for row in rows {
        middle.iter_mut().zip(row).for_each(|(sum, v)| *sum += v);
    }
    let long = rows.len() as f64;
    middle.iter_mut().for_each(|sum| *sum /= long);
    distance(rows.iter().map(|row| (*row, middle)))
}

/// How far the next picture is at every picture: a hole in what was seen.
fn gaps(t: &[f64]) -> Vec<f64> {
    let mut out: Vec<f64> = t.windows(2).map(|w| if let &[a, b] = w { b - a } else { f64::NAN }).collect();
    out.push(0.0);
    out
}

/// Seconds of the song, and how often they are watched again.
pub type Heat = (Vec<f64>, Vec<f64>);

/// What one video says people watch again: the second of it at which the song begins, and (from, to, how often).
pub type Told<'a> = (f64, &'a [(f64, f64, f64)]);

/// What people watch again, in the time of the song, over all videos that say it.
pub fn heat(told: &[Told<'_>], end: f64) -> Result<Option<Heat>> {
    let t = arange(0.0, end, 0.5)?;
    let mut rows: Vec<Vec<f64>> = Vec::new();
    for &(offset, spans) in told {
        if spans.len() <= 20 {
            continue;
        }
        let at: Vec<f64> = spans.iter().map(|(a, b, _)| (a + b) / 2.0).collect();
        let often: Vec<f64> = spans.iter().map(|(_, _, w)| *w).collect();
        let (first, last) = (get(&at, 0)?, get(&at, at.len().saturating_sub(1))?);
        let mut x: Vec<f64> = t
            .iter()
            .map(|t| {
                let second = t + offset;
                if second < first || second > last { 0.0 } else { series::interp(second, &at, &often) }
            })
            .collect();
        if x.is_empty() {
            return Err(Fault::Value.into()); // `x.max()` of nothing
        }
        let median = series::median(&mut x.clone());
        for (x, &t) in x.iter_mut().zip(&t) {
            if t < 6.0 {
                *x = series::minimum(*x, median); // everybody sees the beginning
            }
        }
        let top = x.iter().copied().fold(f64::NEG_INFINITY, series::maximum);
        let top = series::py_max(top, 1e-6);
        x.iter_mut().for_each(|x| *x /= top);
        rows.push(x);
    }
    if rows.is_empty() {
        return Ok(None);
    }
    let count = rows.len() as f64;
    let mut mean = vec![0.0; t.len()];
    for row in &rows {
        mean.iter_mut().zip(row).for_each(|(sum, v)| *sum += v);
    }
    mean.iter_mut().for_each(|sum| *sum /= count);
    Ok(Some((t, mean)))
}

/// The mean of how often a part is watched again, of its eight most watched half seconds: the order in which the hooks are tried
/// when people tell.
#[must_use]
pub fn hottest(heat: &Heat, (a, z): (f64, f64)) -> f64 {
    let mut often: Vec<f64> = heat.0.iter().zip(&heat.1).filter(|(t, _)| **t >= a - 1.0 && **t < z).map(|(_, w)| *w).collect();
    series::sort(&mut often);
    let top = often.get(often.len().saturating_sub(8)..).unwrap_or_default();
    series::mean(top)
}

/// What the phrases are judged by, besides the body.
pub struct Judging<'a> {
    pub lines: &'a [Line],
    pub title: &'a str,
    pub long: i64,
    pub loud: &'a [(f64, f64)],
    pub heat: Option<&'a Heat>,
    pub sections: &'a [f64],
}

/// The phrases that begin on a one, those that come back most exactly, move most and are sung to the hook first.
pub fn phrases(dancer: &Dancer, at: &[f64], by: &Judging) -> Result<Vec<Phrase>> {
    let long = by.long;
    let n = i64::try_from(at.len()).unwrap_or(i64::MAX).saturating_sub(long);
    let counts = counting(at.len());
    let fine_at = arange(0.0, at.len() as f64 - 1.0, 0.25)?;
    if at.is_empty() && !fine_at.is_empty() {
        return Err(Fault::Value.into());
    }
    let fine: Vec<f64> = fine_at.iter().map(|x| series::interp(*x, &counts, at)).collect();
    let shape = shape(dancer, &fine)?;
    let gap = gaps(&dancer.t);
    let sure: Vec<f64> = fine
        .iter()
        .map(|&x| {
            let known = series::interp(x, &dancer.t, &dancer.body.sure);
            let holed = series::interp(x, &dancer.t, &gap);
            known * if holed < 0.2 { 1.0 } else { 0.0 }
        })
        .collect();
    let w = place(long.saturating_mul(4))?;
    let part = |c: i64| -> Result<&[Shape]> {
        let from = place(c.saturating_mul(4))?;
        Ok(shape.get(from..from.saturating_add(w).min(shape.len())).unwrap_or_default())
    };
    let surely = |c: i64| -> Result<&[f64]> {
        let from = place(c.saturating_mul(4))?;
        Ok(sure.get(from..from.saturating_add(w).min(sure.len())).unwrap_or_default())
    };
    let mut good = Vec::new();
    for c in 0..n {
        let seen = surely(c)?;
        if seen.iter().filter(|s| **s > 0.45).count() as f64 / seen.len() as f64 > 0.85 {
            good.push(c);
        }
    }
    let amounts = good.iter().map(|&c| Ok(moving(part(c)?))).collect::<Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for (&c, &amount) in good.iter().zip(&amounts) {
        if c.rem_euclid(4) != 0 || amount < 0.12 {
            continue;
        }
        let here = part(c)?;
        let mut others = Vec::new();
        for (&o, &other) in good.iter().zip(&amounts) {
            if o.saturating_sub(c).saturating_abs() >= long {
                let there = part(o)?;
                others.push((distance(here.iter().copied().zip(there.iter().copied())) / ((amount + other) / 2.0), o));
            }
        }
        others.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
        let far = others.first().map_or(9.0, |other| other.0);
        let mut again: Vec<i64> = Vec::new();
        for &(d, o) in &others {
            if d < series::py_min(1.05, far + 0.35) && again.iter().all(|&x| o.saturating_sub(x).saturating_abs() >= long) {
                again.push(o);
            }
        }
        again.sort_unstable();
        let (a, z) = (get(at, place(c)?)?, end_of(at, c, long)?);
        let said: Vec<&str> = by.lines.iter().filter(|line| a - 0.8 <= line.t && line.t < z - 0.5).map(|line| line.text.as_str()).collect();
        out.push(Phrase {
            count: c,
            again,
            far: rounded(far),
            moves: rounded(amount),
            seen: rounded(series::mean(surely(c)?)),
            lines: said.join(" / "),
            heat: 0.0,
            worth: 0.0,
        });
    }
    judge(&mut out, at, by)?;
    Ok(out)
}

/// `round(x, 2)`; what cannot be rounded stays.
fn rounded(x: f64) -> f64 {
    num::round_to(x, 2).unwrap_or(x)
}

/// What every phrase is worth, and the best first.
fn judge(out: &mut [Phrase], at: &[f64], by: &Judging) -> Result<()> {
    let p = patterns()?;
    let named = bare(&p.bracket.sub("", by.title)?)?;
    let counts = counting(at.len());
    let begins = by
        .sections
        .iter()
        .map(|s| {
            if at.is_empty() {
                return Err(Wrong::Fault(Fault::Value));
            }
            truncated(series::interp(*s, at, &counts).round_ties_even())
        })
        .collect::<Result<Vec<_>>>()?;
    for phrase in out.iter_mut() {
        // a dance is counted in eights from where its part begins
        let eights = begins.iter().rev().find(|&&b| b <= phrase.count.saturating_add(1));
        let in_step = match eights {
            Some(&e) => {
                let step = phrase.count.saturating_sub(e).saturating_add(1);
                step.checked_rem_euclid(by.long).ok_or(Fault::ZeroDivision)? <= 2
            }
            None => false,
        };
        let begin = get(at, place(phrase.count)?)?;
        let hook = by.loud.iter().any(|(a, z)| a - 1.0 <= begin && begin < *z);
        phrase.heat = match by.heat {
            // they go back to where it begins
            Some((t, often)) => {
                let near: Vec<f64> =
                    t.iter().zip(often).filter(|(t, _)| **t >= begin - 1.5 && **t < begin + 2.5).map(|(_, w)| *w).collect();
                rounded(series::mean(&near))
            }
            None => 0.0,
        };
        let sung = !named.is_empty() && bare(&phrase.lines)?.contains(&named);
        let worth = 3.0 * (phrase.heat * phrase.heat)
            + (1.4 - series::py_min(phrase.far, 1.4)) * 1.5
            + series::py_min(phrase.moves, 0.6)
            + if hook { 0.5 } else { 0.0 }
            + if in_step { 0.6 } else { 0.0 }
            + if sung { 0.5 } else { 0.0 };
        phrase.worth = rounded(worth);
    }
    out.sort_by(|a, b| b.worth.partial_cmp(&a.worth).unwrap_or(std::cmp::Ordering::Equal));
    Ok(())
}

/// Counts at which the same words come back; the dance does, too, wherever the video did not show it.
pub fn sung_again(count: i64, long: i64, at: &[f64], lines: &[Line]) -> Result<Vec<i64>> {
    let words = lines.iter().map(|line| bare(&line.text)).collect::<Result<Vec<_>>>()?;
    let (a, z) = (get(at, place(count)?)?, end_of(at, count, long)?);
    let mut out = Vec::new();
    for (i, (line, said)) in lines.iter().zip(&words).enumerate() {
        if said.is_empty() || !(a - 0.8 <= line.t && line.t < z - 0.5) {
            continue;
        }
        for (j, (other, theirs)) in lines.iter().zip(&words).enumerate() {
            if j != i && theirs == said {
                let second = other.t - (line.t - a);
                let c = i64::try_from(nearest(at, second).ok_or(Fault::Value)?).unwrap_or(i64::MAX);
                if c.saturating_sub(count).rem_euclid(4) == 0 && c != count && !out.contains(&c) {
                    out.push(c);
                }
            }
        }
        break;
    }
    Ok(out)
}

/// `np.abs(values - x).argmin()`: the first of the closest.
fn nearest(values: &[f64], x: f64) -> Option<usize> {
    values
        .iter()
        .map(|v| (v - x).abs())
        .enumerate()
        .reduce(|best, next| if !best.1.is_nan() && (next.1 < best.1 || next.1.is_nan()) { next } else { best })
        .map(|(i, _)| i)
}

/// Those that come back, danced or sung: a point is there with every hook. All of them when none does.
pub fn returning(rows: Vec<Phrase>, at: &[f64], lines: &[Line], long: i64) -> Result<Vec<Phrase>> {
    let mut back = Vec::with_capacity(rows.len());
    for row in &rows {
        back.push(!row.again.is_empty() || !sung_again(row.count, long, at, lines)?.is_empty());
    }
    if !back.iter().any(|b| *b) {
        return Ok(rows);
    }
    Ok(rows.into_iter().zip(back).filter_map(|(row, back)| back.then_some(row)).collect())
}

/// Whether the same is danced at both counts; so it is taken to be where nobody was seen.
pub fn alike(dancer: &Dancer, at: &[f64], one: i64, other: i64, long: i64) -> Result<bool> {
    if usize::try_from(other.saturating_add(long)).is_ok_and(|end| end >= at.len()) {
        return Ok(false);
    }
    let counts = counting(at.len());
    let times = |c: i64| -> Result<Vec<f64>> {
        if at.is_empty() {
            return Err(Fault::Value.into());
        }
        Ok(arange(c as f64, c.saturating_add(long) as f64, 0.25)?.iter().map(|x| series::interp(*x, &counts, at)).collect())
    };
    let (one, other) = (times(one)?, times(other)?);
    let gap = gaps(&dancer.t);
    let holes = other.iter().filter(|&&x| series::interp(x, &dancer.t, &gap) > 0.2).count() as f64 / other.len() as f64;
    let (first, last) = (get(&dancer.t, 0)?, get(&dancer.t, dancer.t.len().saturating_sub(1))?);
    if get(&other, 0)? < first || get(&other, other.len().saturating_sub(1))? > last || holes > 0.2 {
        return Ok(true);
    }
    let (a, b) = (shape(dancer, &one)?, shape(dancer, &other)?);
    let moves = num::sum([moving(&a), moving(&b)]);
    Ok(distance(a.into_iter().zip(b)) < 1.1 * moves / 2.0)
}

/// What is told of the move that was chosen (`about` of `choose`, with its hands).
pub struct About<'a> {
    pub name: &'a str,
    pub says: &'a str,
    pub sure: i64,
    pub long: i64,
    pub by: &'a str,
    pub hands: &'a [&'a str],
    pub hands_sure: &'a [f64],
}

/// The point with every place at which it is danced, or sung again.
pub fn parts(dancer: &Dancer, point: &Phrase, about: &About, at: &[f64], song: &SongBeats, lines: &[Line], title: &str) -> Result<Value> {
    let again = phrases(dancer, at, &Judging { lines, title, long: 8, loud: &[], heat: None, sections: &[] })?;
    let same = again.iter().find(|p| p.count == point.count).map_or(&point.again, |p| &p.again);
    let mut places: Vec<(i64, &str)> = vec![(point.count, "seen")];
    for &c in same {
        if !places.iter().any(|(o, _)| *o == c) {
            places.push((c, "seen"));
        }
    }
    // Where the words return the dance does, too, unless the dancers are seen to do something else there. A hook in which they
    // do keeps the point all the same: it is what the song is known for.
    let loud = song.hooks(lines)?;
    let mean = series::mean(&song.energy);
    let second = |c: i64| get(at, place(c)?);
    for c in sung_again(point.count, about.long, at, lines)? {
        if places.iter().any(|(o, _)| c.saturating_sub(*o).saturating_abs() < about.long) {
            continue;
        }
        let here = second(c)?;
        let part = loud.iter().copied().find(|(a, z)| a - 1.0 <= here && here < *z);
        let alone = match part {
            Some((a, z)) if song.level(a, z) >= mean => {
                let mut inside = false;
                for (o, _) in &places {
                    let t = second(*o)?;
                    inside |= a - 1.0 <= t && t < z;
                }
                !inside
            }
            Some(_) | None => false,
        };
        if alike(dancer, at, point.count, c, about.long)? || alone {
            places.push((c, "sung"));
        }
    }
    places.sort_unstable();
    let places = places
        .iter()
        .map(|(c, why)| Ok(json!({"at": num::round_to(second(*c)?, 3).unwrap_or(0.0), "why": why})))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!([{"name": about.name, "says": about.says, "hands": about.hands, "hands_sure": about.hands_sure, "sure": about.sure,
        "by": about.by, "counts": about.long, "like": point.far, "places": places}]))
}

// ------------------------------------------------------------------ the windows of the watcher

/// What the watcher saw in one window of a video (the arrays of its file).
#[derive(Clone, Default)]
pub struct Window {
    pub t: Vec<f64>,
    pub xy: Vec<[[f32; 2]; POINTS]>,
    pub z: Vec<[f32; POINTS]>,
    pub score: Vec<[f32; POINTS]>,
    pub boxes: Vec<[f32; 4]>,
    pub who: Vec<i64>,
    /// Lines and columns of the pictures.
    pub size: [i64; 2],
}

fn picked<T: Copy>(values: &[T], at: &[usize]) -> Vec<T> {
    at.iter().filter_map(|&i| values.get(i)).copied().collect()
}

impl Window {
    /// Whether all its arrays are as long as `t`.
    #[must_use]
    pub fn whole(&self) -> bool {
        let n = self.t.len();
        [self.xy.len(), self.z.len(), self.score.len(), self.boxes.len(), self.who.len()].iter().all(|l| *l == n)
    }

    /// The pictures at these places.
    #[must_use]
    pub fn only(&self, at: &[usize]) -> Self {
        Self {
            t: picked(&self.t, at),
            xy: picked(&self.xy, at),
            z: picked(&self.z, at),
            score: picked(&self.score, at),
            boxes: picked(&self.boxes, at),
            who: picked(&self.who, at),
            size: self.size,
        }
    }

    /// What a mirror showed, as it was (`skeleton.turned`); in float32, as the watcher's numbers are.
    #[must_use]
    pub fn turned(&self) -> Self {
        let wide = num::to_f32(self.size[1] as f64);
        Self {
            t: self.t.clone(),
            xy: self.xy.iter().map(|row| skeleton::swapped(row).map(|[x, y]| [wide - x, y])).collect(),
            z: self.z.iter().map(skeleton::swapped).collect(),
            score: self.score.iter().map(skeleton::swapped).collect(),
            boxes: self.boxes.iter().map(|[a, b, c, d]| [wide - c, *b, wide - a, *d]).collect(),
            who: self.who.clone(),
            size: self.size,
        }
    }

    /// The pieces of at least `SHORT` pictures of one dancer (`skeleton.pieces`).
    pub fn pieces(&self) -> Result<Vec<Self>> {
        let short = i64::try_from(SHORT).unwrap_or(i64::MAX);
        Ok(skeleton::pieces(&self.who, &self.t, short)?.into_iter().map(|(a, b)| self.only(&(a..b).collect::<Vec<_>>())).collect())
    }

    fn body(&self) -> Result<Body> {
        let wide = |row: &[f32; POINTS]| row.map(f64::from);
        let xy: Vec<[[f64; 2]; POINTS]> = self.xy.iter().map(|row| row.map(|p| p.map(f64::from))).collect();
        let z: Vec<[f64; POINTS]> = self.z.iter().map(wide).collect();
        let score: Vec<[f64; POINTS]> = self.score.iter().map(wide).collect();
        let boxes: Vec<[f64; 4]> = self.boxes.iter().map(|b| b.map(f64::from)).collect();
        Ok(skeleton::body(&Seen { xy: &xy, z: &z, score: &score, boxes: &boxes })?)
    }
}

/// One body from all windows, each with the second of its video at which the song begins, in the time of the song; `None` when
/// nobody is in them.
pub fn body(seen: &[(f64, &Window)]) -> Result<Option<Dancer>> {
    let mut parts: Vec<(Vec<f64>, Body)> = Vec::new();
    for &(offset, window) in seen {
        for piece in window.pieces()? {
            parts.push((piece.t.iter().map(|t| t - offset).collect(), piece.body()?));
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let refs: Vec<(&[f64], &Body)> = parts.iter().map(|(t, body)| (t.as_slice(), body)).collect();
    let (t, body) = skeleton::joined(&refs)?;
    Ok(Some(Dancer { t, body }))
}

/// `np.median(piece["score"][:, :17])`, in float32.
fn surely_seen(piece: &Window) -> bool {
    let mut scores: Vec<f32> = piece.score.iter().flat_map(|row| row.iter().take(17).copied()).collect();
    scores.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or_else(|| a.is_nan().cmp(&b.is_nan())));
    let half = scores.len() >> 1;
    let upper = scores.get(half).copied().unwrap_or(f32::NAN);
    let median = if scores.last().is_none_or(|x| x.is_nan()) {
        f32::NAN
    } else if scores.len() & 1 == 1 {
        upper
    } else {
        (scores.get(half.saturating_sub(1)).copied().unwrap_or(f32::NAN) + upper) / 2.0
    };
    // one that is no number is not less: it is taken
    median.partial_cmp(&num::to_f32(SEEN)) != Some(std::cmp::Ordering::Less)
}

/// `seen` with what `other` shows between two seconds of the song, instead of the little that was seen there. Each window goes with
/// its video, and `offset` says at which second of it the song begins.
pub fn filled<V: Copy>(
    seen: &[(V, Arc<Window>)],
    other: &[(V, Arc<Window>)],
    offset: impl Fn(V) -> f64,
    a: f64,
    z: f64,
) -> Result<Vec<(V, Arc<Window>)>> {
    let mut out: Vec<(V, Arc<Window>)> = seen.to_vec();
    let mut new = Vec::new();
    for (video, window) in other {
        let at = offset(*video);
        let inside: Vec<usize> = window.t.iter().enumerate().filter(|(_, t)| **t - at > a && **t - at < z).map(|(i, _)| i).collect();
        for piece in window.only(&inside).pieces()? {
            if !surely_seen(&piece) {
                continue;
            }
            let (Some(&first), Some(&last)) = (piece.t.first(), piece.t.last()) else { continue };
            let (begin, end) = (first - at, last - at);
            new.push((*video, Arc::new(piece)));
            for (their, held) in &mut out {
                let from = offset(*their);
                let outside: Vec<usize> =
                    held.t.iter().enumerate().filter(|(_, t)| **t - from < begin || **t - from > end).map(|(i, _)| i).collect();
                if outside.len() < held.t.len() {
                    *held = Arc::new(held.only(&outside));
                }
            }
        }
    }
    out.retain(|(_, w)| !w.t.is_empty());
    out.extend(new);
    Ok(out)
}

/// From when to when the dancer is seen, holes of a moment aside.
#[must_use]
pub fn shown(dancer: &Dancer) -> Vec<(f64, f64)> {
    let t: Vec<f64> = dancer.t.iter().zip(&dancer.body.sure).filter(|(_, s)| **s >= SEEN).map(|(t, _)| *t).collect();
    let mut out: Vec<(f64, f64)> = Vec::new();
    for &t in &t {
        match out.last_mut() {
            Some((_, z)) if t - *z <= 0.5 => *z = t,
            Some(_) | None => out.push((t, t)),
        }
    }
    out
}

/// The parts of the song, from its first count to its last, in which nobody was seen for longer than `MISSING_S`.
pub fn missing(dancer: &Dancer, at: &[f64]) -> Result<Vec<(f64, f64)>> {
    let mut ends = vec![get(at, 0)?];
    for (a, z) in shown(dancer) {
        ends.extend([a, z]);
    }
    ends.push(get(at, at.len().saturating_sub(1))?);
    Ok(ends.as_chunks::<2>().0.iter().filter(|[a, z]| z - a > MISSING_S).map(|[a, z]| (*a, *z)).collect())
}

/// Whether all of it is in time, by the music (`heard["says"]`) and by those who dance the same elsewhere.
#[must_use]
pub fn in_time(by_others: i64, music: &str) -> &'static str {
    if by_others > 0 || (by_others == 0 && music == "in time") {
        "in time"
    } else if (by_others < 0 && music != "in time") || music == "out of time" {
        "out of time"
    } else {
        "unproven"
    }
}

/// The windows of the hooks that are read first, in the time of the song: the parts of each that the video has, those that lie
/// over one another as one. `first` are the hooks in the order of the song; `None`: heat tells of no second of a hook.
#[must_use]
pub fn first_windows(first: &[(f64, f64)], heat: Option<&Heat>, spans: &[(f64, f64)]) -> Option<Vec<(f64, f64)>> {
    let pairs: Option<Vec<(f64, f64)>> = heat.map(|(t, often)| t.iter().copied().zip(often.iter().copied()).collect());
    let mut wanted = Vec::new();
    for &(a, z) in first {
        let (a, z) = super::middle(a - 1.5, z + 6.0, pairs.as_deref())?;
        wanted.extend(super::within(a, z, spans, 4.0));
    }
    wanted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (a, z) in wanted {
        match out.last_mut() {
            Some((_, end)) if a <= *end => *end = series::py_max(z, *end),
            Some(_) | None => out.push((a, z)),
        }
    }
    Some(out)
}

// ------------------------------------------------------------------ what the pictures and the model say

/// What three small pictures of a video tell: the boxes of the people in each.
#[must_use]
pub fn preview_worth(boxes: &[[f64; 4]]) -> f64 {
    let tallest = boxes.iter().map(|b| b[3] - b[1]).fold(f64::NEG_INFINITY, f64::max);
    let first = boxes.iter().copied().reduce(|best, next| if next[3] - next[1] > best[3] - best[1] { next } else { best });
    let many = boxes.iter().filter(|b| b[3] - b[1] > 0.45 * tallest).count();
    let whole = first.is_some_and(|[x0, y0, x1, y1]| y1 < 0.97 && y0 > 0.02 && y1 - y0 > 1.4 * (x1 - x0) * 480.0 / 360.0 * 0.6);
    if many == 0 {
        return -0.5;
    }
    let number = match many {
        1 => 1.8,
        2 => 0.8,
        _ => 0.3,
    };
    number + if whole { 0.8 } else { -0.4 }
}

/// What one look of the model says of the rows.
pub struct Look {
    /// The place of the row, from 0.
    pub row: usize,
    pub name: String,
    pub says: String,
    pub sure: i64,
    pub long: i64,
}

/// What the model says in the lines that were asked for; `None` when it names no row there is.
pub fn look(said: &str, rows: usize) -> Result<Option<Look>> {
    let p = patterns()?;
    let mut got: [Option<&str>; 5] = [None; 5];
    for found in p.answer.finditer(said)? {
        let slot = match found.group(1) {
            Some("ROW") => 0,
            Some("SURE") => 1,
            Some("NAME") => 2,
            Some("SAYS") => 3,
            Some("LONG") => 4,
            Some(_) | None => continue,
        };
        if let Some(slot) = got.get_mut(slot) {
            *slot = found.group(2).map(text::strip);
        }
    }
    let [row, sure, name, says, long] = got.map(Option::unwrap_or_default);
    let Some(number) = p.digits.search(row)? else { return Ok(None) };
    // `int` of more digits than i128 holds is still no row
    let number = num::int_of(number.group(0).unwrap_or_default()).unwrap_or(i128::MAX);
    let Some(row) = usize::try_from(number).ok().and_then(|n| n.checked_sub(1)).filter(|row| *row < rows) else {
        return Ok(None);
    };
    let sure = match p.digit.search(sure)? {
        Some(found) => i64::try_from(num::int_of(found.group(0).unwrap_or_default()).unwrap_or(5)).unwrap_or(5),
        None => 5,
    };
    Ok(Some(Look {
        row,
        name: name.chars().take(60).collect(),
        says: says.chars().take(240).collect(),
        sure,
        long: if long.contains("16") { 16 } else { 8 },
    }))
}

/// The majority of the looks: the row most name, the worthier of two that as many name; and of the looks at it the surest.
#[must_use]
pub fn elected<'a>(looks: &'a [Look], rows: &[Phrase]) -> Option<&'a Look> {
    let votes = |row: usize| looks.iter().filter(|l| l.row == row).count();
    let worth = |row: usize| rows.get(row).map_or(f64::NEG_INFINITY, |r| r.worth);
    let winner = looks
        .iter()
        .map(|l| l.row)
        .reduce(|best, next| if (votes(next), worth(next)) > (votes(best), worth(best)) { next } else { best })?;
    looks.iter().filter(|l| l.row == winner).reduce(|best, next| if next.sure > best.sure { next } else { best })
}

/// The shape and how clear it was, of each hand, of one look.
pub type Glance = [Option<(String, i64)>; 2];

pub fn glance(said: &str) -> Result<Glance> {
    let mut out: Glance = [None, None];
    for found in patterns()?.hand.finditer(said)? {
        let row = usize::from(found.group(1) == Some("LOWER"));
        let shape = text::lower(found.group(2).unwrap_or_default());
        let clear = num::int_of(found.group(3).unwrap_or_default()).ok().and_then(|n| i64::try_from(n).ok()).unwrap_or(0);
        if let Some(slot) = out.get_mut(row) {
            *slot = Some((shape, clear));
        }
    }
    Ok(out)
}

/// The shapes of her hands and how sure they are, 0 to 1, of the votes of all looks; `pictures` are those of each hand. A hand of
/// which nobody is sure is a relaxed one. Where two shapes have as many votes, Python takes whichever its set holds first; here
/// the one named first, which gives the same shape and can give another `sure`.
#[must_use]
pub fn hands(votes: &[Glance], pictures: [usize; 2]) -> (Vec<&'static str>, Vec<f64>) {
    let mut shapes = Vec::new();
    let mut sure = Vec::new();
    for (row, there) in pictures.into_iter().enumerate() {
        let said: Vec<(&'static str, i64)> = votes
            .iter()
            .filter_map(|v| {
                let (shape, clear) = v.get(row)?.as_ref()?;
                Some((SHAPES.into_iter().find(|s| s == shape)?, *clear))
            })
            .collect();
        let count = |shape: &str| said.iter().filter(|(s, _)| *s == shape).count();
        let best =
            said.iter().map(|(s, _)| *s).reduce(|best, next| if count(next) > count(best) { next } else { best }).unwrap_or(SHAPES[0]);
        let for_it: Vec<i64> = said.iter().filter(|(s, _)| *s == best).map(|(_, n)| *n).collect();
        let k = for_it.iter().sum::<i64>() as f64 / 9.0 / VOTES as f64;
        let clear = best != SHAPES[0] && there >= 6 && for_it.len() >= VOTES - 1 && k >= 0.5;
        shapes.push(if clear { best } else { SHAPES[0] });
        sure.push(rounded(k));
    }
    (shapes, sure)
}

/// The pictures of one hand that a look shows: eight of them, evenly apart, from the `n`th on. `there` are their places in order.
#[must_use]
pub fn hand_pictures(there: &[i64], n: usize) -> Vec<i64> {
    let step = there.len().checked_div(8).unwrap_or(0).max(1);
    there.iter().copied().skip(n.checked_rem(step).unwrap_or(0)).step_by(step).take(8).collect()
}

/// The pictures of a row of twelve moments: of each count the picture closest to it, by the pictures' places in hundredths of a
/// second of their video. `there` are those places, rising.
pub fn strip_pictures(there: &[i64], count: i64, long: i64, at: &[f64], offset: f64) -> Result<Vec<i64>> {
    const N: i64 = 12;
    let step = long as f64 / N as f64;
    let counts = counting(at.len());
    (0..N)
        .map(|i| {
            let c = count as f64 + i as f64 * step;
            if at.is_empty() {
                return Err(Fault::Value.into());
            }
            let t = (series::interp(c, &counts, at) + offset) * 100.0;
            let places: Vec<f64> = there.iter().map(|x| *x as f64).collect();
            let found = nearest(&places, t).ok_or(Fault::Value)?;
            there.get(found).copied().ok_or(Wrong::Fault(Fault::Value))
        })
        .collect()
}

// ------------------------------------------------------------------ what the page dances

/// The first line of a kept dance and its second, as far as a performance of it needs them.
#[derive(Deserialize)]
pub struct Head {
    pub song: Map<String, Value>,
    pub sound: Option<String>,
    #[serde(default)]
    pub lengths: Option<Lengths>,
    pub parts: Value,
}

struct Part<'a> {
    name: &'a str,
    says: &'a Value,
    sure: &'a Value,
    counts: i64,
    hands: &'a Value,
    places: Vec<(f64, bool)>,
}

fn part(parts: &Value) -> Result<Option<Part<'_>>> {
    let Some(first) = parts.as_array().and_then(|p| p.first()) else { return Ok(None) };
    let of = |key: &'static str| first.get(key).ok_or(Wrong::Key(key));
    let places = of("places")?
        .as_array()
        .ok_or(Wrong::Fault(Fault::Value))?
        .iter()
        .map(|p| {
            let at = p.get("at").ok_or(Wrong::Key("at"))?.as_f64().ok_or(Wrong::Fault(Fault::Value))?;
            let why = p.get("why").ok_or(Wrong::Key("why"))?;
            Ok((at, why.as_str() == Some("seen")))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(Part {
        name: of("name")?.as_str().ok_or(Wrong::Fault(Fault::Value))?,
        says: of("says")?,
        sure: of("sure")?,
        counts: of("counts")?.as_i64().ok_or(Wrong::Fault(Fault::Value))?,
        hands: of("hands")?,
        places,
    }))
}

fn mean_near(dancer: &Dancer, t: f64) -> f64 {
    const N: u32 = 40;
    let step = ((t + 4.0) - t) / f64::from(N - 1);
    let near: Vec<f64> = (0..N)
        .map(|i| {
            // `np.linspace` sets its last one to the end itself
            let second = if i == N - 1 { t + 4.0 } else { f64::from(i) * step + t };
            series::interp(second, &dancer.t, &dancer.body.sure)
        })
        .collect();
    series::mean(&near)
}

/// What the page needs to dance a kept dance to a recording (`move`), `late` seconds later than the kept one; `points` those kept
/// beside it, in the seconds of the kept dance. `None` when its parts say nothing of this recording.
pub fn moved(head: &Head, mut dancer: Dancer, beats: &SongBeats, late: f64, points: Option<&Points>) -> Result<Option<Value>> {
    let Some(part) = part(&head.parts)? else { return Ok(None) };
    let (at, _) = beats.grid()?;
    dancer.t.iter_mut().for_each(|t| *t += late);
    let seen: Vec<f64> = part.places.iter().filter(|(_, seen)| *seen).map(|(t, _)| t + late).collect();
    let counts = usize::try_from(part.counts).map_err(|_negative| Fault::Value)?;
    let (first_at, last_at) = (get(&at, 0)?, get(&at, at.len().saturating_sub(1))?);
    let mut ones: Vec<usize> = Vec::new();
    for &(t, _) in &part.places {
        if first_at - 0.3 <= t + late && t + late <= last_at {
            let shifted: Vec<f64> = at.iter().map(|x| x - t).collect();
            ones.push(nearest(&shifted, late).ok_or(Fault::Value)?);
        }
    }
    ones.sort_unstable();
    ones.dedup();
    ones.retain(|c| c.saturating_add(counts) <= at.len());
    if ones.is_empty() {
        return Ok(None);
    }
    let best = seen
        .iter()
        .map(|&t| (t, mean_near(&dancer, t)))
        .reduce(|best, next| if next.1 > best.1 { next } else { best })
        .ok_or(Fault::Value)?
        .0;
    let one = i64::try_from(nearest(&at, best).ok_or(Fault::Value)?).unwrap_or(i64::MAX);
    let lengths = head.lengths.unwrap_or_default();
    let dance = dancer.dance();
    let rows = motion::her(&dance, &lengths, &at, one, part.counts)?;
    let (first, every, spans) = motion::whole(&dance, &lengths, &at)?;
    let long = i64::try_from(every.len().saturating_sub(1)).unwrap_or(i64::MAX).div_euclid(FINE);
    let first_count = i64::try_from(first).unwrap_or(i64::MAX);
    let mut times = motion::moments(&at, one, part.counts)?;
    times.extend(motion::moments(&at, first_count, long)?);
    times.iter_mut().for_each(|t| *t -= late);
    let bent = motion::bends(points, &times);
    let cut = rows.len().min(bent.len());
    let (shown, whole) = bent.split_at(cut);
    let fingers = |from: i64, counts: i64| -> Result<String> {
        let keys = motion::fingers(&dance, &at, from, counts)?;
        Ok(motion::pack_bytes(keys.as_flattened().as_flattened()))
    };
    let joints = |out: &mut Map<String, Value>, bent: &[[u8; 30]]| {
        if bent.iter().any(|row| row.iter().any(|b| *b != UNSEEN)) {
            out.insert("bends".into(), Value::from(motion::pack_bytes(bent.as_flattened())));
        }
    };
    let name = patterns()?.name.sub("-", &text::lower(part.name))?;
    let name = text::strip_of(&name, "-");
    let mut out = Map::new();
    for (key, value) in [
        ("name", Value::from(if name.is_empty() { "point" } else { name })),
        ("says", part.says.clone()),
        ("kind", "real".into()),
        ("sure", part.sure.clone()),
        ("counts", part.counts.into()),
        ("keys", FINE.into()),
        ("table", motion::pack(&rows).into()),
        ("fingers", fingers(one, part.counts)?.into()),
    ] {
        out.insert(key.into(), value);
    }
    joints(&mut out, shown);
    let shown_at = ones.iter().map(|&c| Ok(num::round_to(get(&at, c)?, 3).unwrap_or(0.0))).collect::<Result<Vec<f64>>>()?;
    out.insert("at".into(), shown_at.into());
    out.insert("hands".into(), part.hands.clone());
    if !spans.is_empty() {
        let mut full = Map::new();
        for (key, value) in [
            ("from", Value::from(first)),
            ("counts", long.into()),
            ("keys", FINE.into()),
            ("table", motion::pack(&every).into()),
            ("fingers", fingers(first_count, long)?.into()),
        ] {
            full.insert(key.into(), value);
        }
        joints(&mut full, whole);
        full.insert("seen".into(), json!(spans));
        out.insert("full".into(), Value::Object(full));
    }
    Ok(Some(Value::Object(out)))
}

/// The turns of one picture, as a kept dance holds them: a joint after another.
#[must_use]
pub fn flat_turns(turns: &Turns) -> [f64; 51] {
    let mut out = [0.0; 51];
    out.iter_mut().zip(turns.iter().flatten()).for_each(|(o, v)| *o = *v);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_prefers_one_whole_dancer_and_counts_only_large_bystanders() {
        let dancer = [0.3, 0.1, 0.5, 0.9];
        assert_eq!(preview_worth(&[]), -0.5);
        assert_eq!(preview_worth(&[dancer, [0.7, 0.3, 0.9, 0.6]]), 2.6);
        assert_eq!(preview_worth(&[dancer, [0.7, 0.3, 0.9, 0.7]]), 1.6);
        assert_eq!(preview_worth(&[[0.3, 0.1, 0.5, 0.97]]), 1.4);
    }

    #[test]
    fn overlapping_hooks_merge_but_four_seconds_of_video_do_not_count() {
        let spans = [(1.0, 5.0), (6.0, 30.0), (34.0, 40.0)];
        assert_eq!(first_windows(&[(2.0, 9.0), (13.0, 19.0), (33.0, 38.0)], None, &spans), Some(vec![(6.0, 25.0), (34.0, 40.0)]));
    }

    #[test]
    fn the_model_cannot_choose_an_absent_row_or_a_hand_with_too_few_pictures() -> Result<()> {
        assert!(look("ROW: 0", 2)?.is_none());
        assert!(look("ROW: 3", 2)?.is_none());
        let selected = look("ROW: 2\nSURE: 8\nNAME: Hop\nLONG: 16", 2)?.unwrap();
        assert_eq!((selected.row, selected.sure, selected.name.as_str(), selected.long), (1, 8, "Hop", 16));
        let votes = vec![glance("UPPER: fist 9\nLOWER: vee 9")?; 3];
        assert_eq!(hands(&votes, [5, 6]), (vec!["soft", "vee"], vec![1.0, 1.0]));
        assert_eq!(hand_pictures(&(0..16).collect::<Vec<_>>(), 1), [1, 3, 5, 7, 9, 11, 13, 15]);
        Ok(())
    }
}
