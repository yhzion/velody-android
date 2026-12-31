//! Where every line and letter of a song's words is sung (`backend/stage/align.py`), from how likely every letter is at
//! every step of the recording and from the loudness of the voice in it. The models that hear those stay in their native
//! library; what is reckoned from them is here, to the Python's numbers.

mod ctc;
mod sounds;

use crate::py::num;
use crate::py::re::{Flags, Re};
use crate::py::text;
use crate::py::value;
use crate::series::{self, Fault, py_max, py_min};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::LazyLock;

pub use ctc::{Span, forced_align, mean, merge_tokens};

/// Mean certainty of right words in a clear recording is 0.31 to 0.57, of wrong ones 0.17 to 0.27.
pub const SURE: f64 = 0.3;
/// How much better right words fit than the same words in another order.
pub const ORDER: f64 = 1.2;
/// Is enough for words that two hands have written alike.
pub const AGREED: f64 = 1.15;
/// Steps per second of the voice envelope used for word ends.
pub const FINE: usize = 100;
const FINE_F: f64 = 100.0;
/// So loud, of this recording's loudest voice, somebody sings.
const SUNG: f64 = 0.06;
/// A rest in the singing shorter than this belongs to a line, in seconds.
const REST: f64 = 0.3;
/// Shorter than this is no word.
const STINT: f64 = 0.2;
const GLIDE_S: f64 = 0.2;
const GLIDE_LETTER: f64 = 0.015;
const GLIDE_REST: f64 = 0.5;
const GLIDE_GAP: f64 = 1.5;
const GLIDE_PACE: f64 = 0.6;
const GLIDE_HOLD: f64 = 6.0;

/// `MMS_FA.get_dict()`: the place of every letter the aligner knows; 0 is the blank, `*` stands for anything else.
const LETTERS: &str = "-aienoutsrmkldghybpwcvjzf'qx*";
const STAR: usize = 28;

/// Hangul letters as the aligner's alphabet writes them.
const FIRST: [&str; 19] = ["g", "gg", "n", "d", "dd", "r", "m", "b", "bb", "s", "ss", "", "j", "jj", "c", "k", "t", "p", "h"];
const VOWEL: [&str; 21] =
    ["a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "weo", "we", "wi", "yu", "eu", "yi", "i"];
const LAST: [&str; 28] = [
    "", "g", "gg", "gs", "n", "nj", "nh", "d", "l", "lg", "lm", "lb", "ls", "lt", "lp", "lh", "m", "b", "bs", "s", "ss", "ng", "j", "c",
    "k", "t", "p", "h",
];

/// Words written beside the sung ones.
static NOTE: LazyLock<Option<Re>> = LazyLock::new(|| {
    Re::new(r"[\[<].*[\]>]$|(작사|작곡|편곡|노래|lyrics?|music|composed|written|produced)\s*(by)?\s*:", Flags::IGNORECASE).ok()
});

/// Calls `write` with how one character sounds in Latin letters; with nothing when nobody can tell from the character alone.
fn spell_into(ch: char, mut write: impl FnMut(char)) {
    let code = u32::from(ch);
    if let Some(k) = code.checked_sub(0xac00).filter(|k| *k < 11172).and_then(|k| usize::try_from(k).ok()) {
        for part in [FIRST.get(k.div_euclid(588)), VOWEL.get((k % 588).div_euclid(28)), LAST.get(k % 28)] {
            part.copied().unwrap_or_default().chars().for_each(&mut write);
        }
    } else if ch.is_ascii() {
        if ch.is_ascii_alphabetic() {
            write(ch.to_ascii_lowercase());
        }
    } else if let Ok(at) = sounds::SOUNDS.binary_search_by_key(&ch, |(c, _)| *c) {
        sounds::SOUNDS.get(at).map_or("", |(_, sound)| sound).chars().for_each(write);
    }
}

/// How one character sounds, in Latin letters.
#[must_use]
pub fn spell(ch: char) -> String {
    let mut out = String::new();
    spell_into(ch, |c| out.push(c));
    out
}

fn spelled(ch: char) -> bool {
    let mut any = false;
    spell_into(ch, |_| any = true);
    any
}

fn tight_chars(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars().filter(|c| !text::is_space(*c))
}

/// The text without white space.
#[must_use]
pub fn tight(s: &str) -> String {
    tight_chars(s).collect()
}

fn tight_len(s: &str) -> usize {
    tight_chars(s).count()
}

/// How likely every letter is at every step: `frames` rows of `width` log-likelihoods, the same as probabilities (taken by
/// the same kernel as the Python's), and the probability of the unlikely letters after the recording's end.
#[derive(Clone, Copy)]
pub struct Emission<'a> {
    log: &'a [f32],
    prob: &'a [f32],
    width: usize,
    /// `exp(-7)`.
    unlikely: f32,
    /// Whether the path is found as the card does it (`forced_align`).
    cuda: bool,
}

impl<'a> Emission<'a> {
    /// # Errors
    /// [`Fault::Value`] where the two are not tables of the same size.
    pub fn new(log: &'a [f32], prob: &'a [f32], width: usize, unlikely: f32, cuda: bool) -> Result<Self, Fault> {
        if width <= STAR || log.len() != prob.len() || !log.len().is_multiple_of(width) {
            return Err(Fault::Value);
        }
        Ok(Self { log, prob, width, unlikely, cuda })
    }

    #[must_use]
    pub fn frames(&self) -> usize {
        self.log.chunks_exact(self.width).len()
    }

    /// `p[from:to]` as Python cuts it: from the end where below 0.
    #[must_use]
    pub fn slice(&self, from: i64, to: i64) -> Self {
        let frames = self.frames();
        let bound = |at: i64| {
            let n = i64::try_from(frames).unwrap_or(i64::MAX);
            usize::try_from(if at < 0 { at.saturating_add(n) } else { at }.clamp(0, n)).unwrap_or(0)
        };
        let (a, b) = (bound(from), bound(to));
        let (a, b) = (a.saturating_mul(self.width), b.max(a).saturating_mul(self.width));
        Self { log: self.log.get(a..b).unwrap_or_default(), prob: self.prob.get(a..b).unwrap_or_default(), ..*self }
    }
}

/// What the path found of one text: the time of every character, and how certain it is.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Found {
    pub chars: Vec<f64>,
    pub sure: f64,
}

/// A line of the words as asked for.
#[derive(Clone, Debug)]
pub struct Line {
    pub n: Value,
    /// The time that came with it.
    pub t: Option<f64>,
    pub text: String,
}

/// A line placed in the recording.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sung {
    /// A transcribed line has none until all are numbered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n: Option<Value>,
    pub t: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    pub text: String,
    pub chars: Vec<f64>,
}

/// Of one text: the first time of every character that was heard, and the certainty of all its letters.
type Heard = (Vec<(usize, f64)>, Vec<f64>);

/// The time of every character of these consecutive texts. `unsung`: the last ones may not be in the recording.
///
/// # Errors
/// What torch or numpy would refuse.
pub fn place(p: &Emission, step: f64, texts: &[&str], unsung: bool) -> Result<Vec<Option<Found>>, Fault> {
    let mut ids = vec![STAR];
    let mut own: Vec<Option<(usize, usize)>> = vec![None];
    for (i, one) in texts.iter().enumerate() {
        for (j, ch) in tight_chars(one).enumerate() {
            spell_into(ch, |c| {
                if let Some(at) = LETTERS.find(c) {
                    ids.push(at);
                    own.push(Some((i, j)));
                }
            });
        }
        ids.push(STAR);
        own.push(None);
    }
    let real = p.frames();
    let room = ids.len().checked_mul(2).and_then(|n| n.checked_add(2)).ok_or(Fault::Overflow)?;
    let extra = if unsung || real < room { room } else { 0 };
    let frames = real.checked_add(extra).ok_or(Fault::Overflow)?;
    let tail = |of: f32, edge: f32| {
        let mut row = vec![of; p.width];
        if let Some(first) = row.first_mut() {
            *first = edge;
        }
        if let Some(last) = row.last_mut() {
            *last = edge;
        }
        row
    };
    let (tail_log, tail_prob) = (tail(-7.0, 0.0), tail(p.unlikely, 1.0));
    let row = |t| p.log.chunks_exact(p.width).nth(t).unwrap_or(&tail_log);
    let path = forced_align(frames, row, &ids, p.cuda)?;
    let scores: Vec<f32> = path
        .iter()
        .zip(p.prob.chunks_exact(p.width).chain(std::iter::repeat(tail_prob.as_slice())))
        .map(|(&token, row)| row.get(token).copied().unwrap_or(f32::NAN))
        .collect();
    let mut heard: Vec<Heard> = texts.iter().map(|_| (Vec::new(), Vec::new())).collect();
    for (span, o) in merge_tokens(&path, &scores).into_iter().zip(&own) {
        let Some((i, j)) = *o else { continue };
        let Some((chars, sure)) = heard.get_mut(i) else { return Err(Fault::Index) };
        if chars.last().is_none_or(|&(last, _)| last != j) {
            chars.push((j, span.start as f64 * step));
        }
        sure.push(f64::from(span.score));
    }
    let end = real as f64 * step;
    Ok(texts
        .iter()
        .zip(heard)
        .map(|(one, (chars, sure))| {
            if chars.is_empty() || chars.iter().map(|&(_, at)| at).fold(f64::INFINITY, py_min) >= end {
                return None;
            }
            let (known, times): (Vec<f64>, Vec<f64>) = chars.iter().map(|&(j, at)| (j as f64, at)).unzip();
            let at = (0..tight_len(one)).map(|k| series::interp(k as f64, &known, &times)).collect();
            Some(Found { chars: at, sure: series::mean(&sure) })
        })
        .collect())
}

/// How certain the path is of what was found.
#[must_use]
pub fn certainty(found: &[Option<Found>]) -> f64 {
    let sung: Vec<f64> = found.iter().flatten().map(|f| f.sure).collect();
    if sung.is_empty() { 0.0 } else { series::mean(&sung) }
}

/// Python's `random.Random(1).shuffle` (MT19937 seeded with `[1]`).
fn shuffle<T>(items: &mut [T]) {
    let mut mt = [0_u32; 624];
    let mut before = 19_650_218_u32;
    for (i, slot) in (0_u32..).zip(mt.iter_mut()) {
        if i > 0 {
            before = 1_812_433_253_u32.wrapping_mul(before ^ (before >> 30)).wrapping_add(i);
        }
        *slot = before;
    }
    // init_by_array with the one-word key 1
    for (round, i) in (1_usize..624).cycle().take(624 + 623).enumerate() {
        let prev = mt.get(i.saturating_sub(1)).copied().unwrap_or_default();
        let mixed = prev ^ (prev >> 30);
        if let Some(x) = mt.get_mut(i) {
            *x = if round < 624 {
                (*x ^ mixed.wrapping_mul(1_664_525)).wrapping_add(1)
            } else {
                (*x ^ mixed.wrapping_mul(1_566_083_941)).wrapping_sub(u32::try_from(i).unwrap_or(0))
            };
        }
        if i == 623 {
            mt[0] = mt.last().copied().unwrap_or_default();
        }
    }
    mt[0] = 0x8000_0000;
    let mut next = 624_usize;
    let mut word = move || {
        if next >= 624 {
            for k in 0_usize..624 {
                let at = |k: usize| mt.get(k % 624).copied().unwrap_or_default();
                let y = (at(k) & 0x8000_0000) | (at(k.saturating_add(1)) & 0x7fff_ffff);
                let new = at(k.saturating_add(397)) ^ (y >> 1) ^ if y & 1 == 1 { 0x9908_b0df } else { 0 };
                if let Some(x) = mt.get_mut(k) {
                    *x = new;
                }
            }
            next = 0;
        }
        let mut y = mt.get(next).copied().unwrap_or_default();
        next = next.saturating_add(1);
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    };
    for i in (1..items.len()).rev() {
        let n = u32::try_from(i.saturating_add(1)).unwrap_or(u32::MAX);
        let shift = n.leading_zeros();
        let j = loop {
            let r = word() >> shift;
            if r < n {
                break r;
            }
        };
        items.swap(i, usize::try_from(j).unwrap_or(0));
    }
}

/// The words in the orders that the same sounds would make of another song.
fn others(texts: &[&str]) -> [Vec<String>; 2] {
    let words: Vec<Vec<&str>> = texts.iter().map(|t| text::split(t)).collect();
    let mut mixed: Vec<&str> = words.iter().flatten().copied().collect();
    shuffle(&mut mixed);
    let mut rest = mixed.into_iter();
    let backwards = words.iter().rev().map(|line| line.iter().rev().copied().collect::<Vec<_>>().join(" ")).collect();
    let shuffled = words.iter().map(|line| rest.by_ref().take(line.len()).collect::<Vec<_>>().join(" ")).collect();
    [backwards, shuffled]
}

/// Known words, found in the voice; how certain they are, and how much better they fit than in another order (`None`: they
/// are in letters whose sound cannot be told).
///
/// # Errors
/// What Python would raise.
pub fn follow(p: &Emission, step: f64, lines: &[Line], env: &[f32], bar: f64) -> Result<(Vec<Sung>, f64, Option<f64>), Fault> {
    let (mut all, mut known) = (0_usize, 0_usize);
    for line in lines {
        for ch in tight_chars(&line.text) {
            all = all.saturating_add(1);
            known = known.saturating_add(usize::from(spelled(ch)));
        }
    }
    if (known as f64) < 0.3 * all as f64 {
        return Ok((Vec::new(), 0.0, None));
    }
    let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    let mut found = place(p, step, &texts, true)?;
    let matched = certainty(&found);
    let mut against = [0.0; 2];
    for (slot, other) in against.iter_mut().zip(others(&texts)) {
        let other: Vec<&str> = other.iter().map(String::as_str).collect();
        *slot = certainty(&place(p, step, &other, true)?);
    }
    let order = matched / py_max(0.01, series::mean(&against));
    let near = if lines.iter().all(|l| l.t.is_some()) { near(p, step, lines, &found, env)? } else { None };
    match near {
        Some(near) if !near.is_empty() => found = near,
        _ if matched < SURE && order < bar => return Ok((Vec::new(), matched, Some(order))),
        _ => {}
    }
    let mut out: Vec<Sung> = Vec::new();
    for (f, line) in found.into_iter().zip(lines) {
        let Some(f) = f else { continue };
        if f.sure < 0.06 {
            continue;
        }
        let first = *f.chars.first().ok_or(Fault::Index)?;
        if out.last().is_some_and(|last| first <= last.t + 0.2) {
            continue; // not sung in this recording, or not where the song goes on
        }
        out.push(Sung { n: Some(line.n.clone()), t: first, end: None, text: line.text.clone(), chars: f.chars });
    }
    Ok((out, matched, Some(order)))
}

/// `int(x)` of a time.
fn whole(x: f64) -> Result<i64, Fault> {
    let n = num::trunc(x).map_err(|e| if matches!(e, num::NumError::Overflow) { Fault::Overflow } else { Fault::Value })?;
    i64::try_from(n).map_err(|_| Fault::Overflow)
}

/// `env[from:to]`.
fn cut(env: &[f32], from: i64, to: i64) -> &[f32] {
    value::slice(env, i128::from(from), i128::from(to))
}

/// `a.max()` of float32: a NaN stays one.
fn highest(v: &[f32]) -> Result<f32, Fault> {
    let (&first, rest) = v.split_first().ok_or(Fault::Value)?;
    Ok(rest.iter().fold(first, |high, &x| if x > high || x.is_nan() { x } else { high }))
}

/// The same lines looked for again around the times they came with; `None` when those times are wrong for this recording.
///
/// # Errors
/// What Python would raise.
pub fn near(p: &Emission, step: f64, lines: &[Line], found: &[Option<Found>], env: &[f32]) -> Result<Option<Vec<Option<Found>>>, Fault> {
    let came = |i: usize| lines.get(i).and_then(|l| l.t).ok_or(Fault::Value);
    let mut clear = Vec::new();
    for (i, f) in found.iter().enumerate() {
        if let Some(f) = f.as_ref().filter(|f| f.sure > 0.2) {
            clear.push((i, f.chars.first().ok_or(Fault::Index)? - came(i)?));
        }
    }
    if clear.len() < 4 {
        return Ok(None);
    }
    let mut usual = (0.0, 0);
    for (k, &(_, x)) in clear.iter().enumerate() {
        let agree = clear.iter().filter(|(_, late)| (late - x).abs() < 0.8).count();
        if k == 0 || agree > usual.1 {
            usual = (x, agree);
        }
    }
    clear.retain(|&(_, late)| (late - usual.0).abs() < 3.0);
    let length = p.frames() as f64 * step;
    let mut out: Vec<Option<Found>> = Vec::with_capacity(lines.len());
    let mut off = Vec::new();
    let mut closest = clear.clone();
    for (i, line) in lines.iter().enumerate() {
        closest.copy_from_slice(&clear);
        closest.sort_by_key(|c| c.0.abs_diff(i));
        let mut lates: Vec<f64> = closest.iter().take(5).map(|c| c.1).collect();
        let t = came(i)? + series::median(&mut lates);
        let next = i.saturating_add(1);
        let after = t + if next < lines.len() { came(next)? - came(i)? } else { 6.0 };
        if t < -0.5 || t > length - 0.5 {
            out.push(None);
            continue;
        }
        let a = py_max(0.0, t - 0.9);
        let window = p.slice(whole(a / step)?, whole(py_min(after + 0.4, t + 14.0) / step)?);
        let heard = place(&window, step, &[&line.text], false)?.pop().flatten().filter(|f| f.sure > 0.1);
        let f = if let Some(mut f) = heard {
            f.chars.iter_mut().for_each(|c| *c += a);
            off.push((f.chars.first().ok_or(Fault::Index)? - t).abs());
            f
        } else {
            // buried in the mix: from where the voice comes in, evenly
            let t = rise(env, py_max(0.0, t))?;
            let n = tight_len(&line.text);
            let each = py_min(0.2, py_max(0.5, after - t) * 0.9 / n as f64);
            Found { chars: (0..n).map(|k| t + k as f64 * each).collect(), sure: 0.1 }
        };
        out.push(Some(f));
    }
    if off.len() as f64 <= lines.len() as f64 * 0.4 || series::median(&mut off) >= 0.5 {
        return Ok(None);
    }
    for i in 0..out.len().saturating_sub(1) {
        let next = i.saturating_add(1);
        let (Some(Some(f)), Some(Some(g))) = (out.get(i), out.get(next)) else { continue };
        let (Some(&f0), Some(&f_last), Some(&g0), Some(&g_last)) = (f.chars.first(), f.chars.last(), g.chars.first(), g.chars.last())
        else {
            return Err(Fault::Index);
        };
        if f_last < g0 - 0.1 {
            continue; // each was looked for alone; two that run into each other are placed again, one after the other
        }
        let (a, b) = (py_min(f0, g0), g_last + 0.3);
        let pair: [&str; 2] =
            [lines.get(i).map(|l| l.text.as_str()).ok_or(Fault::Index)?, lines.get(next).map(|l| l.text.as_str()).ok_or(Fault::Index)?];
        let both = place(&p.slice(whole(a / step)?, whole(b / step)?), step, &pair, false)?;
        let [Some(first), Some(second)] = both.as_slice() else { continue };
        if first.chars.last().ok_or(Fault::Index)? < second.chars.first().ok_or(Fault::Index)? {
            for (old, new) in out.iter_mut().skip(i).zip([first, second]) {
                if let Some(old) = old {
                    old.chars = new.chars.iter().map(|c| c + a).collect();
                }
            }
        }
    }
    Ok(Some(out))
}

/// The clearest entry of the voice within a third of a second of t.
///
/// # Errors
/// Where `t` is no number.
pub fn rise(env: &[f32], t: f64) -> Result<f64, Fault> {
    let (from, to) = (whole((t - 0.35) * FINE_F)?, whole((t + 0.35) * FINE_F)?);
    let last = i64::try_from(env.len()).unwrap_or(i64::MAX).saturating_sub(8);
    // the mean of eight float32, added as numpy adds them
    let mean8 = |at: usize| match env.get(at..at.saturating_add(8)) {
        Some(&[a, b, c, d, e, f, g, h]) => (((a + b) + (c + d)) + ((e + f) + (g + h))) / 8.0,
        _ => f32::NAN,
    };
    let mut best: Option<(i64, f32)> = None;
    for k in from.max(8)..to.min(last) {
        let at = usize::try_from(k).map_err(|_| Fault::Index)?;
        let penalty = num::to_f32(0.3 * (k as f64 / FINE_F - t).abs());
        let gain = mean8(at) - mean8(at.saturating_sub(8)) - penalty;
        if best.is_none_or(|(_, high)| gain > high) {
            best = Some((k, gain));
        }
    }
    Ok(best.filter(|&(_, gain)| gain > 0.12).map_or(t, |(k, _)| k as f64 / FINE_F))
}

/// The mean of `n` steps around every step (`np.convolve(env, np.ones(n) / n, "same")`).
fn smoothed(env: &[f32], n: usize) -> Result<Vec<f64>, Fault> {
    let env: Vec<f64> = env.iter().map(|&x| f64::from(x)).collect();
    series::convolve_same(&env, &vec![1.0 / n as f64; n])
}

/// The starts and ends of the stretches where `on` holds.
fn stints(on: &[bool]) -> Vec<(usize, usize)> {
    let mut at = 0_usize;
    let mut out = Vec::new();
    for run in on.chunk_by(|a, b| a == b) {
        let end = at.saturating_add(run.len());
        if run.first() == Some(&true) {
            out.push((at, end));
        }
        at = end;
    }
    out
}

/// Where the voice sings, in steps of 10 ms: loud, with rests shorter than `REST` closed and stints shorter than `STINT`
/// dropped.
///
/// # Errors
/// Where there is no envelope.
pub fn singing(env: &[f32]) -> Result<Vec<bool>, Fault> {
    let mut on: Vec<bool> = smoothed(env, 3)?.iter().map(|&x| x > SUNG).collect();
    let mut held: Vec<(usize, usize)> = Vec::new();
    for (a, b) in stints(&on) {
        match held.last_mut() {
            Some((_, end)) if a.saturating_sub(*end) as f64 / FINE_F < REST => *end = b,
            _ => held.push((a, b)),
        }
    }
    on.fill(false);
    for (a, b) in held {
        if b.saturating_sub(a) as f64 / FINE_F >= STINT
            && let Some(stretch) = on.get_mut(a..b)
        {
            stretch.fill(true);
        }
    }
    Ok(on)
}

/// Lines nobody could confirm, placed all the same, by the wave of the voice (`Ear.glide`).
///
/// # Errors
/// What Python would raise.
pub fn glide(found: &[Option<Found>], lines: &[Line], env: &[f32], duration: f64) -> Result<Vec<Sung>, Fault> {
    let on = singing(env)?;
    let size: Vec<usize> = lines.iter().map(|l| tight_len(&l.text).max(2)).collect();
    let sizes = |from: usize, to: usize| size.get(from..to).map_or(0, |s| s.iter().sum::<usize>());
    let size_of = |n: usize| size.get(n).copied().ok_or(Fault::Index);
    let found_of = |n: usize| found.get(n).ok_or(Fault::Index).map(Option::as_ref);
    let mut at: Vec<Option<f64>> =
        found.iter().map(|f| f.as_ref().map(|f| f.chars.first().copied().ok_or(Fault::Index)).transpose()).collect::<Result<_, _>>()?;
    let mut order: Vec<usize> = (0..lines.len()).collect();
    let known: Vec<usize> = at.iter().enumerate().filter_map(|(n, t)| t.map(|_| n)).collect();
    if let Some(&first) = known.first() {
        order.drain(..first.min(order.len()));
        at.drain(..first); // before anything the path has nothing is sung here
        let known: Vec<usize> = known.iter().map(|k| k.saturating_sub(first)).collect();
        for n in 0..at.len() {
            if at.get(n).copied().flatten().is_some() {
                continue;
            }
            let before = known.iter().copied().filter(|&k| k < n).max();
            let after = known.iter().copied().find(|&k| k > n);
            // beyond what the path has it is not sung here
            let (Some(before), Some(after)) = (before, after) else { continue };
            let place = |k: usize| order.get(k).copied().ok_or(Fault::Index);
            let (Some(Some(a)), Some(Some(b))) = (at.get(before).copied(), at.get(after).copied()) else { return Err(Fault::Index) };
            let share = sizes(place(before)?, place(n)?) as f64 / sizes(place(before)?, place(after)?) as f64;
            if let Some(slot) = at.get_mut(n) {
                *slot = Some(a + share * (b - a));
            }
        }
    } else {
        let sung: Vec<usize> = on.iter().enumerate().filter_map(|(i, &on)| on.then_some(i)).collect();
        if lines.iter().all(|l| l.t.is_some()) {
            at = lines.iter().map(|l| l.t).collect();
        } else if sung.is_empty() {
            return Ok(Vec::new());
        } else {
            let total = sizes(0, size.len()) as f64;
            at = (0..lines.len())
                .map(|n| {
                    let k = whole(sizes(0, n) as f64 / total * sung.len() as f64)?;
                    let k = usize::try_from(k).map_err(|_| Fault::Index)?.min(sung.len().saturating_sub(1));
                    Ok(Some(*sung.get(k).ok_or(Fault::Index)? as f64 / FINE_F))
                })
                .collect::<Result<_, Fault>>()?;
        }
    }
    // beyond what the path has it is not sung here
    let at: Vec<f64> = at.into_iter().map_while(|t| t).collect();
    order.truncate(at.len());
    if at.is_empty() {
        return Ok(Vec::new());
    }
    // A line that lands in a real silence waits for the voice. None when nobody sings from there on.
    let waiting = |t: f64| -> Result<Option<f64>, Fault> {
        let i = usize::try_from(whole(t * FINE_F)?.max(0)).map_err(|_| Fault::Overflow)?;
        let Some(&here) = on.get(i) else { return Ok(None) };
        if here {
            return Ok(Some(t));
        }
        let Some(after) = on.get(i..).and_then(|rest| rest.iter().position(|&x| x)) else { return Ok(None) };
        Ok(Some(if after as f64 > GLIDE_REST * FINE_F { i.saturating_add(after) as f64 / FINE_F } else { t }))
    };
    let mut waited = Vec::with_capacity(at.len());
    for t in at {
        match waiting(t)? {
            Some(t) => waited.push(t),
            None => break, // from the first that nobody sings, nothing is sung here
        }
    }
    let at = waited;
    order.truncate(at.len());
    if at.is_empty() {
        return Ok(Vec::new());
    }
    // graceful: never two at once, nor gone faster than anybody sings
    let mut kept: Vec<usize> = Vec::new(); // the lines kept, by their place in `at`
    for (n, &begin) in at.iter().enumerate() {
        if let Some(&last) = kept.last() {
            let line = order.get(last).copied().ok_or(Fault::Index)?;
            let least = at.get(last).ok_or(Fault::Index)? + py_max(GLIDE_S, GLIDE_LETTER * size_of(line)? as f64);
            if begin < least {
                continue; // no line of what is sung here: it would only flash by
            }
        }
        kept.push(n);
    }
    let order_of = |n: usize| order.get(n).copied().ok_or(Fault::Index);
    let at_of = |n: usize| at.get(n).copied().ok_or(Fault::Index);
    // Till when the voice keeps coming back for a line that begins here, and how long it sings in between.
    let held = |begin: f64, till: f64| -> Result<(f64, f64), Fault> {
        let piece = value::slice(&on, i128::from(whole(begin * FINE_F)?), i128::from(whole(till * FINE_F)?));
        let runs = stints(piece);
        let mut end = piece.len();
        for (k, &(_, b)) in runs.iter().enumerate() {
            let (next, limit) = runs.get(k.saturating_add(1)).map_or((piece.len(), GLIDE_REST), |&(a, _)| (a, GLIDE_GAP));
            if next.saturating_sub(b) as f64 > limit * FINE_F {
                end = b; // a rest too long in between, or silence at the end
                break;
            }
        }
        let sung = piece.get(..end).map_or(0, |p| p.iter().filter(|&&x| x).count());
        Ok((begin + end as f64 / FINE_F, sung as f64 / FINE_F))
    };
    let window = |k: usize, after: Option<usize>| -> Result<(f64, f64), Fault> {
        let n = *kept.get(k).ok_or(Fault::Index)?;
        let till = match after {
            Some(a) => at_of(*kept.get(a).ok_or(Fault::Index)?)?,
            None => duration,
        };
        let line = order_of(n)?;
        let till = if found_of(line)?.is_some() { till } else { py_min(till, at_of(n)? + GLIDE_PACE * size_of(line)? as f64 + GLIDE_GAP) };
        held(at_of(n)?, till)
    };
    // The line's letters one by one as the aligner placed them, moved with the line and never spread slower than sung.
    let letters = |n: usize| -> Result<Option<Vec<f64>>, Fault> {
        let line = order_of(n)?;
        let Some(f) = found_of(line)? else { return Ok(None) };
        let (&first, &last) = (f.chars.first().ok_or(Fault::Index)?, f.chars.last().ok_or(Fault::Index)?);
        let (size, begin) = (size_of(line)?, at_of(n)?);
        let mut chars: Vec<f64> =
            f.chars.iter().copied().chain(std::iter::repeat_n(last, size)).take(size).map(|c| begin + c - first).collect();
        let long = chars.last().ok_or(Fault::Index)? - chars.first().ok_or(Fault::Index)?;
        let spare = GLIDE_PACE * size as f64 + GLIDE_GAP;
        if long > spare {
            chars.iter_mut().for_each(|c| *c = begin + (*c - begin) * spare / long);
        }
        Ok(Some(chars))
    };
    let mut stays = Vec::new();
    for k in 0..kept.len() {
        let line = order_of(*kept.get(k).ok_or(Fault::Index)?)?;
        let next = k.saturating_add(1);
        if window(k, (next < kept.len()).then_some(next))?.1 >= GLIDE_LETTER * size_of(line)? as f64 {
            stays.push(k);
        }
    }
    // where the voice hardly sings once a line has begun, no line of what is sung here is: left out
    let mut out = Vec::with_capacity(stays.len());
    for (s, &k) in stays.iter().enumerate() {
        let n = *kept.get(k).ok_or(Fault::Index)?;
        let after = stays.get(s.saturating_add(1)).copied();
        let begin = at_of(n)?;
        let till = match after {
            Some(a) => at_of(*kept.get(a).ok_or(Fault::Index)?)?,
            None => duration,
        };
        let (mut end, chars) = (window(k, after)?.0, letters(n)?);
        let line = order_of(n)?;
        let chars = if let Some(chars) = chars {
            let last = *chars.last().ok_or(Fault::Index)?;
            end = py_max(py_min(end, last + GLIDE_HOLD), begin + py_min(0.3, till - begin));
            chars
        } else {
            // in between two others: evenly over its own time
            end = py_max(end, begin + py_min(0.3, till - begin));
            let size = size_of(line)?;
            (0..size).map(|j| begin + (end - begin) * 0.85 * j as f64 / size as f64).collect()
        };
        let asked = lines.get(line).ok_or(Fault::Index)?;
        out.push(Sung { n: Some(asked.n.clone()), t: begin, end: Some(end), text: asked.text.clone(), chars });
    }
    Ok(out)
}

fn round2(x: f64) -> Result<f64, Fault> {
    num::round_to(x, 2).map_err(|_| Fault::Overflow)
}

/// Lets every line begin with the breath it is sung on and end where the voice lets go of it, and rounds the numbers.
///
/// # Errors
/// What Python would raise.
pub fn finish(lines: &mut [Sung], env: &[f32], duration: f64) -> Result<(), Fault> {
    let mut pairs = lines.iter_mut().peekable();
    while let Some(l) = pairs.next() {
        let Some(after) = pairs.peek().map(|line| line.t) else { break };
        let (t, last) = (l.t, *l.chars.last().ok_or(Fault::Index)?);
        let room = py_max(0.3, after - 0.12 - t);
        let long = last - t;
        if long > room {
            l.chars.iter_mut().for_each(|c| *c = t + (*c - t) * room / long); // nobody sings two lines at once
        }
    }
    let size = i64::try_from(env.len()).map_err(|_| Fault::Overflow)?;
    let mut ended = None;
    let mut lines = lines.iter_mut().peekable();
    while let Some(l) = lines.next() {
        let next = lines.peek().map_or(duration, |line| line.t);
        let k = whole(l.t * FINE_F)?;
        // never back before the line before is done
        let floor = match ended {
            Some(end) => whole(end * FINE_F)?.saturating_add(1),
            None => 0,
        };
        for j in k.saturating_sub(30).max(floor).max(12)..k.saturating_add(10) {
            // env[j: j + 4].min(initial=1) > 0.15 and env[j - 12: j].max() < 0.15
            let breath = cut(env, j, j.saturating_add(4)).iter().fold(1.0_f32, |low, &x| if x < low || x.is_nan() { x } else { low });
            let at = j as f64 / FINE_F;
            if breath > 0.15
                && highest(cut(env, j.saturating_sub(12), j))? < 0.15
                && at < *l.chars.get(1).or_else(|| l.chars.first()).ok_or(Fault::Index)?
            {
                l.t = at;
                if let Some(first) = l.chars.first_mut() {
                    *first = l.t;
                }
                break;
            }
        }
        let last = *l.chars.last().ok_or(Fault::Index)?;
        let stop = py_min(next, last + GLIDE_HOLD);
        let mut k = whole((last + 0.15) * FINE_F)?;
        while (k as f64) < stop * FINE_F && k < size && highest(cut(env, k, k.saturating_add(12)))? > 0.1 {
            k = k.saturating_add(1);
        }
        let end = round2(py_min(stop, k as f64 / FINE_F))?;
        l.end = Some(end);
        ended = Some(end);
        l.t = round2(l.t)?;
        for c in &mut l.chars {
            *c = round2(*c)?;
        }
    }
    Ok(())
}

/// Where nobody sings there are no letters, whatever a guitar sounds like: `p` holds rows of `width` log-likelihoods, the
/// last of which (`*`) and the first (the blank) are left alone.
///
/// # Errors
/// Where the envelope is too short, as numpy refuses.
pub fn hush(p: &mut [f32], width: usize, step: f64, env: &[f32]) -> Result<(), Fault> {
    let reach = FINE.div_euclid(7);
    if env.is_empty() || width < 2 {
        return Err(Fault::Value);
    }
    let loudest: Vec<f32> = (0..env.len())
        .map(|i| {
            let end = i.saturating_add(reach);
            let near = env.get(i.saturating_sub(reach)..env.len().min(end.saturating_add(1))).unwrap_or_default();
            // the padding of zeros at both ends
            let start = if i < reach || end >= env.len() { 0.0 } else { f32::NEG_INFINITY };
            near.iter().fold(start, |high, &x| if x > high || x.is_nan() { x } else { high })
        })
        .collect();
    for (frame, row) in p.chunks_exact_mut(width).enumerate() {
        let at = usize::try_from(whole(frame as f64 * step * FINE_F)?).map_err(|_| Fault::Index)?.min(env.len().saturating_sub(1));
        if loudest.get(at).is_some_and(|&x| x < 0.05) {
            row.iter_mut().take(width.saturating_sub(1)).skip(1).for_each(|x| *x -= 9.0);
        }
    }
    Ok(())
}

/// The phrases of the voice, in seconds: stretches of singing, cut where it rests or has gone on long.
///
/// # Errors
/// Where there is no envelope.
pub fn phrases_of(env: &[f32]) -> Result<Vec<(f64, f64)>, Fault> {
    let loud = smoothed(env, 20)?.into_iter().map(|x| x > 0.07).chain(std::iter::repeat_n(false, FINE));
    let mut out = Vec::new();
    let (mut open, mut quiet) = (None::<usize>, 0_usize);
    for (i, on) in loud.enumerate() {
        quiet = if on { 0 } else { quiet.saturating_add(1) };
        if on && open.is_none() {
            open = Some(i);
        }
        let Some(from) = open else { continue };
        let elapsed = i.saturating_sub(from);
        let long = elapsed > FINE * 12;
        if quiet >= 60 || long && quiet >= 12 || elapsed > FINE * 26 {
            if elapsed.saturating_sub(quiet) > 40 {
                out.push((from as f64 / FINE_F, i.saturating_sub(quiet) as f64 / FINE_F));
            }
            open = None;
        }
    }
    Ok(out)
}

/// A transcribed stretch as lines of a song: broken where the singer breathes or a sentence ends.
///
/// # Errors
/// [`Fault::Index`] where there are fewer times than characters.
pub fn phrase(said: &str, chars: &[f64]) -> Result<Vec<Sung>, Fault> {
    let mut words = Vec::new();
    let mut remaining = chars;
    for w in text::split(said) {
        let (at, rest) = remaining.split_at(tight_len(w).min(remaining.len()));
        words.push((w, at));
        remaining = rest;
    }
    let mut out: Vec<Sung> = Vec::new();
    let mut line: Vec<(&str, &[f64])> = Vec::new();
    for (i, &(w, at)) in words.iter().enumerate() {
        line.push((w, at));
        let size: usize = line.iter().map(|(q, _)| q.chars().count()).sum();
        let gap = match words.get(i.saturating_add(1)) {
            Some((_, next)) => next.first().ok_or(Fault::Index)? - at.last().ok_or(Fault::Index)?,
            None => 9.0,
        };
        if gap > 1.1 || size >= 7 && (gap > 0.7 || w.ends_with(['.', ',', '!', '?'])) || size >= 20 {
            let at: Vec<f64> = line.iter().flat_map(|(_, a)| a.iter().copied()).collect();
            let joined = line.iter().map(|(q, _)| *q).collect::<Vec<_>>().join(" ");
            let joined = text::rstrip_of(&joined, ".,").to_owned();
            let t = *at.first().ok_or(Fault::Index)?;
            out.push(Sung { n: None, t, end: None, text: joined, chars: at });
            line.clear();
        }
    }
    for l in &mut out {
        let n = tight_len(&l.text);
        l.chars.truncate(n);
    }
    Ok(out)
}

/// Unknown words: transcribed phrase by phrase, believed only where the voice really makes these sounds. `transcribe` is
/// asked with the samples of the 16 kHz voice from and to.
///
/// # Errors
/// What `transcribe` says, or what Python would raise.
pub fn overhear<E: From<Fault>>(
    p: &Emission,
    step: f64,
    env: &[f32],
    mut transcribe: impl FnMut(usize, usize) -> Result<String, E>,
) -> Result<(Vec<Sung>, f64), E> {
    let (mut out, mut sung, mut believed): (Vec<Sung>, f64, f64) = (Vec::new(), 0.0, 0.0);
    for (a, b) in phrases_of(env)? {
        sung += b - a;
        let a = py_max(0.0, a - 0.25);
        let at = |x: f64| whole(x).map(|x| usize::try_from(x).unwrap_or(0));
        let said = transcribe(at(a * 16000.0)?, at((b + 0.25) * 16000.0)?)?;
        if tight(&said).is_empty() {
            continue;
        }
        let window = p.slice(whole(a / step)?, whole((b + 0.25) / step)?);
        let Some(f) = place(&window, step, &[&said], false)?.pop().flatten().filter(|f| f.sure >= SURE) else { continue };
        believed += b - a;
        let chars: Vec<f64> = f.chars.iter().map(|c| c + a).collect();
        out.extend(phrase(&said, &chars)?);
    }
    for (n, l) in out.iter_mut().enumerate() {
        l.n = Some(n.into());
    }
    let share = if sung > 5.0 { believed / sung } else { 0.0 };
    Ok((if share > 0.55 { out } else { Vec::new() }, share))
}

/// The WAV the transcription service is sent: 16 kHz, one channel, its loudest at 30000; in base64.
///
/// # Errors
/// [`Fault::Value`] of no samples, as numpy has no loudest of nothing.
pub fn wav_b64(x: &[f32]) -> Result<String, Fault> {
    let loudest = x.iter().map(|v| v.abs()).fold(None, |high: Option<f32>, v| match high {
        Some(high) if !(v > high || v.is_nan()) => Some(high),
        _ => Some(v),
    });
    let scale = loudest.ok_or(Fault::Value)? + 1e-6;
    let data = x.len().checked_mul(2).ok_or(Fault::Overflow)?;
    let size = u32::try_from(data).map_err(|_| Fault::Overflow)?;
    let mut out = Vec::with_capacity(data.saturating_add(44));
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36_u32.checked_add(size).ok_or(Fault::Overflow)?).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1_u16.to_le_bytes()); // one channel
    out.extend_from_slice(&16_000_u32.to_le_bytes());
    out.extend_from_slice(&32_000_u32.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&size.to_le_bytes());
    for v in x {
        let v = (v / scale).clamp(-1.0, 1.0) * 30000.0;
        out.extend_from_slice(&num::to_i16(v).to_le_bytes());
    }
    Ok(STANDARD.encode(out))
}

/// The words asked for, as a request holds them.
#[derive(Debug, Default)]
pub struct Words {
    /// `lines` of the request: text and the time it came with. Empty when there is none.
    pub lines: Vec<(String, Option<f64>)>,
    /// Two hands have written these lines alike.
    pub agreed: bool,
    /// Place them all the same, whatever the ear thinks of them.
    pub settle: bool,
    /// The recording is still growing.
    pub partial: bool,
    /// Unknown words may be transcribed.
    pub transcribe: bool,
}

/// The lines that are sung: with letters, and not written beside the words.
fn known(lines: &[(String, Option<f64>)]) -> Result<Vec<Line>, Fault> {
    let note = NOTE.as_ref().ok_or(Fault::Value)?;
    let mut out = Vec::new();
    for (n, (said, t)) in lines.iter().enumerate() {
        if tight(said).is_empty() || note.match_(text::strip(said)).map_err(|_| Fault::Value)?.is_some() {
            continue;
        }
        out.push(Line { n: n.into(), t: *t, text: said.clone() });
    }
    Ok(out)
}

/// The second answer about a recording: `{"lines", "match"}`, and for known words `"order"` and `"fits"`. `p` is hushed.
///
/// # Errors
/// What `transcribe` says, or what Python would raise.
pub fn words<E: From<Fault>>(
    p: &Emission,
    step: f64,
    env: &[f32],
    asked: &Words,
    duration: f64,
    transcribe: impl FnMut(usize, usize) -> Result<String, E>,
) -> Result<Value, E> {
    let (mut lines, mut matched, mut order) = (Vec::new(), 0.0, Some(0.0));
    let trusted = !asked.lines.is_empty();
    let bar = if asked.agreed { AGREED } else { ORDER };
    if trusted {
        let known = known(&asked.lines)?;
        (lines, matched, order) = follow(p, step, &known, env, bar)?;
        if lines.is_empty() && asked.settle {
            // to be shown all the same, late: where their letters fit the voice, by its wave
            let texts: Vec<&str> = known.iter().map(|l| l.text.as_str()).collect();
            lines = glide(&place(p, step, &texts, true)?, &known, env, duration)?;
        }
    }
    if lines.is_empty() && !trusted && !asked.partial && asked.transcribe {
        (lines, matched) = overhear(p, step, env, transcribe)?;
    }
    finish(&mut lines, env, duration)?;
    let mut out = json!({"lines": lines, "match": round2(matched)?});
    if trusted && let Some(out) = out.as_object_mut() {
        // `order and round(order, 2)` and `order and order >= bar`
        let (rounded, fits) = match order {
            None => (Value::Null, Value::Null),
            Some(o) if o == 0.0 => (json!(o), json!(o)),
            Some(o) => (json!(round2(o)?), json!(o >= bar)),
        };
        out.insert("order".to_owned(), rounded);
        out.insert("fits".to_owned(), fits);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_beside_the_words_are_left_out_and_the_rest_keep_their_numbers() {
        let asked = ["[Verse 1]", "가 나", " ", "LYRICS by: somebody", "작사: 누구", "music is here", "<간주>"];
        let lines: Vec<_> = asked.iter().map(|text| ((*text).to_owned(), None)).collect();
        let kept: Vec<_> = known(&lines).unwrap().into_iter().map(|line| (line.n, line.text)).collect();
        assert_eq!(kept, [(json!(1), "가 나".to_owned()), (json!(5), "music is here".to_owned())]);
    }
}
