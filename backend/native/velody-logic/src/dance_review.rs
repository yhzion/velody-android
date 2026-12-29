//! Compare two rehearsals on the recording clock, not a video picked for solo learning (`backend/stage/dance_review.py`).
//!
//! The reference is a reviewed stage score, not the result being tested. It is evidence, and evidence can be missing or
//! contradict itself: then the answer is `incomplete` (or `review`), never a fault of the rendering. What must hold for any
//! rendering, such as a protected hand in view or a planted foot that stays put, is judged on the rendering alone.
//!
//! Clock: both are sampled at 30 Hz from zero. A frame is 33.3 ms; frames are integers and spans are half open. An event
//! (landing, entrance, cut) carries the number of the first frame that shows the new state. It belongs to the section of the
//! reference's event, also when the rendering has it a frame or two on the other side of the border.
//!
//! Units: positions, heights and camera ranges are standing heights, on one fixed stage origin with fixed axes, not a
//! similarity transform fitted to each dancer or each frame. Feet are x, height above the floor, z. The camera rail is azimuth,
//! elevation and roll in degrees and the range, relative to the stage mark, not to a moving performer's box. Framing is centre x,
//! centre y and height in shares of the viewport. Clearance is signed, in any unit: below zero the landmark is hidden, after
//! depth, lyrics and controls. Samples have to be finite numbers everywhere; those of a dancer who is off or not observed are not read.
//!
//! Cuts: a cut may be off by the limit of `cut_ms`. The frames between the two cuts show two different shots, so framing, focus,
//! clearance and path are not compared there, and nothing that needs neighbouring frames reaches over a cut: a foot that stands on
//! both sides of one has not landed again, but how far it slid is reckoned anew in every shot. A section border that is not a cut
//! hides nothing: contacts, camera movement and jitter are followed across it.
//!
//! Screens: what the feet do is judged on every screen by itself, for a slide on one of them cannot be told from the feet of
//! another. `actors[who]["views"][view]` has `{"feet", "planted", "seen"}` for all of `VIEWS`; `seen` is false where the dancer was
//! not in that picture, and its feet are not read there. Measurements made by hand may have one `"feet"` and `"planted"` per dancer.
//!
//! Statistics: a key section and every event or contact is judged by its worst sample. An ordinary section is judged by the 95th
//! percentile, so that single bad frames are forgiven, with two exceptions: an error that lasts `LASTING` frames counts in full
//! however long the section is, and one sample beyond twice the review limit is a redo.
//!
//! Timing and shape are separate faults: a pose that is right but early or late within the limit of `hit_ms` is no wrong pose.
//! Positions on the floor are compared at the same frame.

use crate::answer::reader::Json;
use crate::py::{num, text};
use crate::series::{self, V3, argmax, dot, maximum, norm, sub};
use serde::Serialize;

pub const RULESET: u32 = 2;
const FPS: f64 = 30.0;
/// The screens a rehearsal is measured on.
pub const VIEWS: [&str; 4] = ["475x751", "751x475", "821x1088", "1088x821"];
const LANDMARKS: [&str; 6] = ["head", "torso", "hands", "feet", "fingers", "face"];
const WAVE: [&str; 4] = ["chest", "back", "waist", "hips"];
/// `motion.BONES`: the directions of a pose, in this order.
const BONES: [&str; 18] = [
    "face",
    "pelvis",
    "chest",
    "neck",
    "shoulders",
    "hips",
    "upperL",
    "foreL",
    "handL",
    "upperR",
    "foreR",
    "handR",
    "thighL",
    "shinL",
    "footL",
    "thighR",
    "shinR",
    "footR",
];

/// Frames; what is shorter may be an outlier of an ordinary section or a glance at something else.
const LASTING: usize = 5;
/// Frames; two events farther apart are one that is missing and another that is too many.
const SAME_EVENT: usize = 6;
/// Standing heights by which two dancers must be apart, on either side, to have changed places.
const CROSSED: f64 = 0.12;
/// Standing heights in one frame, 12 m/s: nobody runs so fast, the tracks were mixed up.
const JUMP: f64 = 0.25;

/// Which protected landmarks show a gesture of this bone; a limb is followed to its end.
fn shown_by(bone: &str) -> &'static [&'static str] {
    match bone {
        "face" | "neck" => &["head", "face"],
        "pelvis" | "chest" | "shoulders" | "hips" => &["torso"],
        "handL" | "handR" => &["hands", "fingers"],
        "upperL" | "upperR" | "foreL" | "foreR" => &["hands"],
        _ => &["feet"],
    }
}

/// A limit as it is written: whole milliseconds stay whole numbers in the report.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(untagged)]
pub enum Bound {
    Whole(u32),
    Share(f64),
}

impl Bound {
    fn value(self) -> f64 {
        match self {
            Bound::Whole(n) => f64::from(n),
            Bound::Share(x) => x,
        }
    }
}

/// Inclusive pass limit, inclusive review limit. First pair: signature; second: ordinary.
/// Errors only. Review never means permission to play a group.
struct Limit {
    axis: &'static str,
    rule: &'static str,
    marks: [Bound; 4],
}

const fn ms(axis: &'static str, rule: &'static str, [a, b, c, d]: [u32; 4]) -> Limit {
    Limit { axis, rule, marks: [Bound::Whole(a), Bound::Whole(b), Bound::Whole(c), Bound::Whole(d)] }
}

const fn share(axis: &'static str, rule: &'static str, [a, b, c, d]: [f64; 4]) -> Limit {
    Limit { axis, rule, marks: [Bound::Share(a), Bound::Share(b), Bound::Share(c), Bound::Share(d)] }
}

const HIT_MS: Limit = ms("dance", "hit_ms", [67, 100, 100, 133]);
const DIRECTION_DEG: Limit = ms("dance", "direction_deg", [18, 30, 25, 40]);
const HOLD_DEG: Limit = ms("dance", "hold_deg", [6, 10, 10, 16]);
const WAVE_MS: Limit = ms("dance", "wave_ms", [67, 100, 100, 133]);
const WAVE_LOSS: Limit = share("dance", "wave_loss", [0.20, 0.35, 0.30, 0.45]);
const LANDING_MS: Limit = ms("dance", "landing_ms", [67, 100, 100, 133]);
const ENTRY_MS: Limit = ms("formation", "entry_ms", [67, 100, 100, 133]);
const PATH: Limit = share("formation", "path", [0.10, 0.17, 0.16, 0.25]);
const SPACING: Limit = share("formation", "spacing", [0.12, 0.20, 0.20, 0.30]);
const SLIDE: Limit = share("formation", "slide", [0.035, 0.06, 0.05, 0.09]);
const GROUND: Limit = share("formation", "ground", [0.025, 0.05, 0.04, 0.075]);
const CUT_MS: Limit = ms("camera", "cut_ms", [67, 100, 100, 133]);
const AXIS_DEG: Limit = ms("camera", "axis_deg", [6, 10, 10, 16]);
const DISTANCE_FRACTION: Limit = share("camera", "distance_fraction", [0.08, 0.14, 0.12, 0.20]);
const SCREEN_OFFSET: Limit = share("camera", "screen_offset", [0.05, 0.09, 0.08, 0.13]);
const HEIGHT_FRACTION: Limit = share("camera", "height_fraction", [0.10, 0.17, 0.15, 0.24]);
const WOBBLE_DEG: Limit = share("camera", "wobble_deg", [0.35, 0.8, 0.55, 1.1]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Pass,
    Review,
    Redo,
    Incomplete,
}

/// Something in the input is absent or cannot be what it is said to be; the text tells where.
#[derive(Debug, PartialEq, Eq)]
pub struct Unusable(pub String);

fn unusable(at: &str, key: &str) -> Unusable {
    Unusable(format!("{at}.{key}"))
}

#[derive(Clone, Debug, Serialize)]
pub struct Found {
    state: State,
    axis: &'static str,
    rule: String,
    section: String,
    frame: usize,
    member: String,
    view: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Measure {
    axis: &'static str,
    rule: &'static str,
    section: String,
    member: String,
    view: &'static str,
    frame: usize,
    statistic: &'static str,
    value: f64,
    worst: f64,
    limit: Bound,
    review_limit: Bound,
    state: State,
    samples: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum Issue {
    Found(Found),
    Measured(Measure),
}

/// What has been found so far, and the section that is being looked at.
#[derive(Default, Serialize)]
pub struct Report {
    issues: Vec<Issue>,
    measures: Vec<Measure>,
    name: String,
    key: bool,
    start: usize,
}

/// The verdict is the gravest of the issues: redo (the rendering is wrong), incomplete (it cannot be told), review (somebody
/// has to look), pass.
#[derive(Serialize)]
pub struct Judgement {
    ruleset: u32,
    verdict: State,
    issues: Vec<Issue>,
    measures: Vec<Measure>,
}

impl Report {
    fn at(&mut self, section: Option<&Section>) {
        self.name.clear();
        self.name.push_str(section.map_or("", |s| s.name));
        self.key = section.is_some_and(|s| s.key);
        self.start = section.map_or(0, |s| s.lo);
    }

    fn marks(&self, limit: &Limit) -> (Bound, Bound) {
        let [a, b, c, d] = limit.marks;
        if self.key { (a, b) } else { (c, d) }
    }

    /// The frames by which an event may be off and still pass.
    fn slack(&self, limit: &Limit) -> usize {
        count(num::round_half_even(self.marks(limit).0.value() * FPS / 1000.0))
    }

    fn push(&mut self, state: State, axis: &'static str, rule: impl Into<String>, frame: usize, member: &str, view: &'static str) {
        let (section, member) = (self.name.clone(), member.to_owned());
        self.issues.push(Issue::Found(Found { state, axis, rule: rule.into(), section, frame, member, view, detail: None }));
    }

    /// An issue at the start of the section that is being looked at.
    fn here(&mut self, state: State, axis: &'static str, rule: &str, member: &str) {
        self.push(state, axis, rule, self.start, member, "");
    }

    fn gap(&mut self, gap: Unusable) {
        self.here(State::Incomplete, "evidence", "missing_or_invalid_measurement", "");
        if let Some(Issue::Found(found)) = self.issues.last_mut() {
            found.detail = Some(gap.0);
        }
    }

    /// `frames` says which frame every error belongs to; it is as long as `errors`, and neither is empty.
    fn measure(
        &mut self,
        limit: &Limit,
        errors: &[f64],
        frames: &[usize],
        who: &str,
        view: &'static str,
        peak: bool,
    ) -> Result<(), Unusable> {
        if !errors.iter().all(|x| x.is_finite()) {
            return Err(Unusable(text::strip(&format!("{} {who}", limit.rule)).to_owned()));
        }
        let (good, review) = self.marks(limit);
        let mut i = argmax(errors).unwrap_or(0);
        let worst = errors.get(i).copied().unwrap_or(f64::NAN);
        let (mut statistic, mut value) = ("max", worst);
        if !(self.key || peak) {
            statistic = "p95";
            value = series::percentile(&mut errors.to_vec(), 95.0).unwrap_or(worst);
            let held: Vec<f64> = errors
                .windows(LASTING)
                .enumerate()
                .map(|(k, run)| {
                    let last = k.saturating_add(LASTING - 1);
                    let neighbours = get(frames, last).checked_sub(get(frames, k)) == Some(LASTING - 1);
                    if neighbours { run.iter().copied().fold(f64::INFINITY, f64::min) } else { 0.0 }
                })
                .collect();
            if let Some((k, &held)) = argmax(&held).and_then(|k| Some((k, held.get(k)?)))
                && held > value
            {
                (statistic, value, i) = ("sustained", held, k);
            }
        }
        let mut state = if value <= good.value() + 1e-8 {
            State::Pass
        } else if value <= review.value() + 1e-8 {
            State::Review
        } else {
            State::Redo
        };
        // Even a single frame of gross error must survive the ordinary-phrase percentile.
        if worst > 2.0 * review.value() + 1e-8 {
            (state, i) = (State::Redo, argmax(errors).unwrap_or(0));
        }
        let rounded = |x| num::round_to(x, 5).unwrap_or(x);
        let entry = Measure {
            axis: limit.axis,
            rule: limit.rule,
            section: self.name.clone(),
            member: who.to_owned(),
            view,
            frame: get(frames, i),
            statistic,
            value: rounded(value),
            worst: rounded(worst),
            limit: good,
            review_limit: review,
            state,
            samples: errors.len(),
        };
        if state != State::Pass {
            self.issues.push(Issue::Measured(entry.clone()));
        }
        self.measures.push(entry);
        Ok(())
    }

    fn times(&mut self, limit: &Limit, events: &Events, lo: usize, hi: usize, who: &str, view: &'static str) -> Result<(), Unusable> {
        if let Some(&lone) = events.lone.iter().find(|&&t| t >= lo && t < hi) {
            self.push(State::Redo, limit.axis, format!("{}_count", limit.rule), lone, who, view);
        }
        let here = events.pairs.iter().filter(|(a, _)| *a >= lo && *a < hi);
        let (frames, errors): (Vec<usize>, Vec<f64>) = here.map(|&(a, b)| (a, a.abs_diff(b) as f64 * (1000.0 / FPS))).unzip();
        if frames.is_empty() {
            return Ok(());
        }
        self.measure(limit, &errors, &frames, who, view, true)
    }

    fn finish(self) -> Judgement {
        let has = |state| {
            self.issues.iter().any(|issue| match issue {
                Issue::Found(x) => x.state == state,
                Issue::Measured(x) => x.state == state,
            })
        };
        let verdict = [State::Redo, State::Incomplete, State::Review].into_iter().find(|&state| has(state)).unwrap_or(State::Pass);
        Judgement { ruleset: RULESET, verdict, issues: self.issues, measures: self.measures }
    }
}

// ------------------------------------------------------------------ numbers

/// A count that no list is long enough to pass stays the largest one.
fn count(n: i128) -> usize {
    usize::try_from(n.max(0)).unwrap_or(usize::MAX)
}

/// The element at `i`; every caller has made sure that there is one.
fn get<T: Copy + Default>(v: &[T], i: usize) -> T {
    v.get(i).copied().unwrap_or_default()
}

/// `v[lo:hi]`
fn span<T>(v: &[T], lo: usize, hi: usize) -> &[T] {
    v.get(lo..hi.min(v.len())).unwrap_or(&[])
}

/// The first frame of `lo..hi` at which `of` holds.
fn first(lo: usize, hi: usize, of: impl Fn(usize) -> bool) -> Option<usize> {
    (lo..hi).find(|&i| of(i))
}

/// The first of the smallest.
fn argmin(v: impl Iterator<Item = f64>) -> usize {
    v.enumerate().fold((0, f64::INFINITY), |best, (i, x)| if x < best.1 { (i, x) } else { best }).0
}

fn peak<const N: usize>(row: [f64; N]) -> f64 {
    row.into_iter().fold(f64::NEG_INFINITY, maximum)
}

/// Degrees between unit vectors.
///
/// The arccos is the one of the C library. numpy takes its own (SVML on AVX-512), which is other by a unit in the last place for
/// some inputs: where two frames or two bones have errors that are equal up to 1e-12, the other one of them may be named as the
/// worst. Which one is named changes nothing in the verdict.
fn angle(a: V3, b: V3) -> f64 {
    series::clip(dot(a, b), -1.0, 1.0).acos().to_degrees()
}

fn angles(a: &[V3; 18], b: &[V3; 18]) -> [f64; 18] {
    let mut out = [0.0; 18];
    out.iter_mut().zip(a.iter().zip(b)).for_each(|(out, (a, b))| *out = angle(*a, *b));
    out
}

fn turn(degrees: f64) -> f64 {
    num::float_divmod(degrees + 180.0, 360.0).1 - 180.0
}

/// The spans in which the flags are up.
fn runs(flags: impl Iterator<Item = bool>) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut begun = None;
    let mut n = 0;
    for (i, up) in flags.enumerate() {
        n = i.saturating_add(1);
        match (begun, up) {
            (None, true) => begun = Some(i),
            (Some(start), false) => {
                out.push((start, i));
                begun = None;
            }
            _ => {}
        }
    }
    out.extend(begun.map(|start| (start, n)));
    out
}

/// What two rows of times share, and what only one of them has.
#[derive(Default)]
struct Events {
    pairs: Vec<(usize, usize)>,
    lone: Vec<usize>,
}

impl Events {
    /// Rising times a of the reference and b of the rendering, one to one: pairs, and what has no counterpart on either side.
    fn add(&mut self, a: &[usize], b: &[usize]) {
        let (mut i, mut j) = (0_usize, 0_usize);
        while let (Some(&x), Some(&y)) = (a.get(i), b.get(j)) {
            if x.abs_diff(y) <= SAME_EVENT {
                self.pairs.push((x, y));
                (i, j) = (i.saturating_add(1), j.saturating_add(1));
            } else if x < y {
                self.lone.push(x);
                i = i.saturating_add(1);
            } else {
                self.lone.push(y);
                j = j.saturating_add(1);
            }
        }
        self.lone.extend(a.iter().skip(i).chain(b.iter().skip(j)));
        self.lone.sort_unstable();
    }
}

/// The beginnings and the ends of two rows of flags, matched each with its own kind. What lasts to the end of the song ends at n.
fn changes(a: impl Iterator<Item = bool>, b: impl Iterator<Item = bool>) -> Events {
    let (a, b) = (runs(a), runs(b));
    let mut out = Events::default();
    out.add(&a.iter().map(|r| r.0).collect::<Vec<_>>(), &b.iter().map(|r| r.0).collect::<Vec<_>>());
    out.add(&a.iter().map(|r| r.1).collect::<Vec<_>>(), &b.iter().map(|r| r.1).collect::<Vec<_>>());
    out
}

// ------------------------------------------------------------------ the measurements as they come

fn field<'a>(holder: &'a Json, key: &str, at: &str) -> Result<&'a Json, Unusable> {
    member(holder, key).ok_or_else(|| unusable(at, key))
}

fn member<'a>(holder: &'a Json, key: &str) -> Option<&'a Json> {
    match holder {
        Json::Object(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, value)| value),
        _ => None,
    }
}

fn table<'a>(holder: &'a Json, key: &str, at: &str) -> Result<&'a Json, Unusable> {
    let value = field(holder, key, at)?;
    if matches!(value, Json::Object(_)) { Ok(value) } else { Err(unusable(at, key)) }
}

/// The numbers of nested lists of exactly this shape, row by row, as `np.asarray` takes them: all finite and not all flags,
/// or all flags (`True` is 1).
fn numbers(value: &Json, shape: &[usize], flags: bool) -> Option<Vec<f64>> {
    fn walk(value: &Json, shape: &[usize], flags: bool, out: &mut Vec<f64>, counted: &mut bool) -> Option<()> {
        let Some((&n, rest)) = shape.split_first() else {
            let x = match value {
                Json::Bool(is) => f64::from(*is),
                _ if flags => return None,
                Json::Int(x) => *x as f64,
                Json::Float(x) => *x,
                // as far as an unsigned 64 bits reach, numpy still has a number for it
                Json::Big(x) => x.parse::<u64>().ok()? as f64,
                _ => return None,
            };
            *counted |= !matches!(value, Json::Bool(_));
            out.push(x);
            return x.is_finite().then_some(());
        };
        let Json::List(items) = value else { return None };
        (items.len() == n).then_some(())?;
        items.iter().try_for_each(|item| walk(item, rest, flags, out, counted))
    }
    let (mut out, mut counted) = (Vec::new(), false);
    walk(value, shape, flags, &mut out, &mut counted)?;
    (flags || counted || out.is_empty()).then_some(out)
}

fn array(holder: &Json, key: &str, shape: &[usize], at: &str) -> Result<Vec<f64>, Unusable> {
    numbers(field(holder, key, at)?, shape, false).ok_or_else(|| unusable(at, key))
}

fn rows<const N: usize>(holder: &Json, key: &str, shape: &[usize], at: &str) -> Result<Vec<[f64; N]>, Unusable> {
    Ok(array(holder, key, shape, at)?.as_chunks::<N>().0.to_vec())
}

fn flags(holder: &Json, key: &str, shape: &[usize], at: &str) -> Result<Vec<bool>, Unusable> {
    let found = numbers(field(holder, key, at)?, shape, true).ok_or_else(|| unusable(at, key))?;
    Ok(found.into_iter().map(|x| x != 0.0).collect())
}

fn truthy(value: &Json) -> bool {
    match value {
        Json::Null => false,
        Json::Bool(is) => *is,
        Json::Int(x) => *x != 0,
        Json::Float(x) => *x != 0.0,
        Json::Text(x) => !x.is_empty(),
        Json::List(x) => !x.is_empty(),
        Json::Object(x) => !x.is_empty(),
        Json::Big(_) => true,
    }
}

/// Python's `==` of two values of JSON: `1 == 1.0 == True`, and the order of a dict does not count.
fn equal(a: &Json, b: &Json) -> bool {
    let whole = |x: &Json| match x {
        Json::Bool(is) => Some(i64::from(*is)),
        Json::Int(x) => Some(*x),
        _ => None,
    };
    match (a, b) {
        (Json::Float(x), Json::Float(y)) => x == y,
        (Json::Float(x), other) | (other, Json::Float(x)) => match other {
            Json::Big(big) => x.fract() == 0.0 && format!("{x:.0}") == *big,
            _ => whole(other).is_some_and(|n| *x == n as f64 && num::round(*x).is_ok_and(|x| x == i128::from(n))),
        },
        (Json::Null, Json::Null) => true,
        (Json::Text(x), Json::Text(y)) | (Json::Big(x), Json::Big(y)) => x == y,
        (Json::List(x), Json::List(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| equal(x, y)),
        (Json::Object(x), Json::Object(y)) => x.len() == y.len() && x.iter().all(|(k, x)| member(b, k).is_some_and(|y| equal(x, y))),
        _ => whole(a).is_some() && whole(a) == whole(b),
    }
}

/// A whole number that is not a flag.
fn frame(value: &Json) -> Option<i64> {
    match value {
        Json::Int(x) => Some(*x),
        Json::Big(x) => Some(if x.starts_with('-') { i64::MIN } else { i64::MAX }),
        _ => None,
    }
}

fn texts(value: &Json) -> Option<Vec<&str>> {
    let Json::List(items) = value else { return None };
    items.iter().map(|x| if let Json::Text(x) = x { Some(x.as_str()) } else { None }).collect()
}

// ------------------------------------------------------------------ the score

enum Gesture {
    Wave,
    Hold { joint: usize },
    Hit { joint: usize, axis: V3 },
}

struct Cue<'a> {
    member: &'a str,
    lo: usize,
    hi: usize,
    gesture: Gesture,
}

struct Section<'a> {
    name: &'a str,
    key: bool,
    lo: usize,
    hi: usize,
    /// Who has to be seen, with what of him, the landmarks sorted.
    protect: Vec<(&'a str, Vec<&'a str>)>,
    gestures: Vec<Cue<'a>>,
}

impl Section<'_> {
    fn protects(&self, who: &str) -> bool {
        self.protect.iter().any(|(name, _)| *name == who)
    }
}

/// Length, members, sections and cuts of a reference whose sections are known to be sound.
pub struct Score<'a> {
    pub frames: usize,
    pub members: Vec<&'a str>,
    sections: Vec<Section<'a>>,
    pub cuts: Vec<usize>,
}

fn cue<'a>(cue: &'a Json, lo: usize, hi: usize, members: &[&'a str], at: &str) -> Result<Cue<'a>, Unusable> {
    let [kind, who, start, stop] = ["kind", "member", "from", "till"].map(|k| field(cue, k, at));
    let (kind, who, start, stop) = (kind?, who?, start?, stop?);
    let (Json::Text(kind), Json::Text(who)) = (kind, who) else { return Err(unusable(at, "kind")) };
    let member = members.iter().find(|m| **m == who.as_str()).copied();
    let (Some(member), "wave" | "hold" | "hit") = (member, kind.as_str()) else { return Err(unusable(at, "kind")) };
    let in_section = |x: i64| usize::try_from(x).ok().filter(|x| (lo..=hi).contains(x));
    let (Some(start), Some(stop)) = (frame(start).and_then(in_section), frame(stop).and_then(in_section)) else {
        return Err(unusable(at, "from"));
    };
    if start >= stop {
        return Err(unusable(at, "from"));
    }
    let gesture = if kind == "wave" {
        Gesture::Wave
    } else {
        let bone = field(cue, "bone", at)?;
        let joint = if let Json::Text(bone) = bone { BONES.iter().position(|b| b == bone) } else { None };
        let joint = joint.ok_or_else(|| unusable(at, "bone"))?;
        if kind == "hold" {
            Gesture::Hold { joint }
        } else {
            let axis: V3 = rows::<3>(cue, "axis", &[3], at)?.first().copied().unwrap_or_default();
            let [x, y, z] = axis;
            // `np.linalg.norm` of a line goes through BLAS, which fuses each product with the sum.
            if (z.mul_add(z, y.mul_add(y, x * x)).sqrt() - 1.0).abs() > 0.01 {
                return Err(unusable(at, "axis"));
            }
            Gesture::Hit { joint, axis }
        }
    };
    Ok(Cue { member, lo: start, hi: stop, gesture })
}

fn section<'a>(
    report: &mut Report,
    told: &'a Json,
    previous: usize,
    n: usize,
    members: &[&'a str],
    at: &str,
) -> Result<Section<'a>, Unusable> {
    let [name, key, lo, hi] = ["name", "key", "from", "till"].map(|k| field(told, k, at));
    let (name, key, lo, hi) = (name?, key?, lo?, hi?);
    let (Json::Text(name), &Json::Bool(key)) = (name, key) else { return Err(unusable(at, "name")) };
    if name.is_empty() {
        return Err(unusable(at, "name"));
    }
    let lo = frame(lo).and_then(|x| usize::try_from(x).ok()).filter(|&x| x == previous);
    let (Some(lo), Some(hi)) = (lo, frame(hi).and_then(|x| usize::try_from(x).ok())) else { return Err(unusable(at, "from")) };
    if hi <= lo || hi > n {
        return Err(unusable(at, "from"));
    }
    let mut section = Section { name, key, lo, hi, protect: Vec::new(), gestures: Vec::new() };
    report.at(Some(&section));
    let protect = table(told, "protect", at)?;
    let gestures = field(told, "gestures", at)?;
    let Json::Object(protect) = protect else { return Err(unusable(at, "protect")) };
    if protect.is_empty() || !protect.iter().all(|(who, _)| members.contains(&who.as_str())) {
        return Err(unusable(at, "protect"));
    }
    for (who, parts) in protect {
        let mut parts = texts(parts)
            .filter(|parts| !parts.is_empty() && parts.iter().all(|p| LANDMARKS.contains(p)))
            .ok_or_else(|| unusable(at, "protect"))?;
        parts.sort_unstable();
        section.protect.push((who, parts));
    }
    let Json::List(gestures) = gestures else { return Err(unusable(at, "gestures")) };
    if key && gestures.is_empty() {
        report.push(State::Incomplete, "dance", "unmarked_accent", lo, "", "");
    }
    for (i, told) in gestures.iter().enumerate() {
        let cue = cue(told, lo, hi, members, &format!("{at}.gestures[{i}]"))?;
        // A signature gesture that nobody has to see could be cut off without anyone noticing.
        let shows: &[&str] = match cue.gesture {
            Gesture::Wave => &["torso"],
            Gesture::Hold { joint } | Gesture::Hit { joint, .. } => shown_by(BONES.get(joint).copied().unwrap_or_default()),
        };
        let shown = section.protect.iter().any(|(who, parts)| *who == cue.member && shows.iter().any(|s| parts.contains(s)));
        if key && !shown {
            report.push(State::Incomplete, "camera", "unprotected_gesture", cue.lo, cue.member, "");
        }
        section.gestures.push(cue);
    }
    Ok(section)
}

fn cuts(camera: &Json, n: usize, at: &str) -> Result<Vec<usize>, Unusable> {
    let shot = array(camera, "shot", &[n], at)?;
    Ok(shot.iter().zip(shot.iter().skip(1)).enumerate().filter(|(_, (a, b))| *b - *a != 0.0).map(|(i, _)| i.saturating_add(1)).collect())
}

/// Length, members and cuts of the reference, once its sections are known to be sound; `None` if there is nothing to compare.
///
/// # Errors
/// When the reference is not what a score has to be.
pub fn score<'a>(report: &mut Report, reference: &'a Json, rendered: &Json) -> Result<Option<Score<'a>>, Unusable> {
    for key in ["recording", "edition", "frames"] {
        let told = field(reference, key, "reference")?;
        if !truthy(told) || !equal(told, field(rendered, key, "rendered")?) {
            report.here(State::Incomplete, "evidence", "wrong_edition", "");
            return Ok(None);
        }
    }
    let n = field(reference, "frames", "reference")?;
    let members = field(reference, "members", "reference")?;
    let sections = field(reference, "sections", "reference")?;
    let n = frame(n).filter(|&n| n >= 3).ok_or_else(|| unusable("reference", "frames"))?;
    let n = usize::try_from(n).unwrap_or(usize::MAX);
    let members = texts(members)
        .filter(|m| m.len() >= 2 && m.iter().enumerate().all(|(i, who)| !who.is_empty() && !m.iter().take(i).any(|x| x == who)))
        .ok_or_else(|| unusable("reference", "members"))?;
    let Json::List(told) = sections else { return Err(unusable("reference", "sections")) };
    let mut sections = Vec::with_capacity(told.len());
    let mut previous = 0;
    for (i, told) in told.iter().enumerate() {
        let one = section(report, told, previous, n, &members, &format!("reference.sections[{i}]"))?;
        previous = one.hi;
        sections.push(one);
    }
    report.at(None);
    if previous != n || !sections.iter().any(|s| s.key) {
        report.here(State::Incomplete, "evidence", "missing_sections", "");
    }
    let cuts = cuts(table(reference, "camera", "reference")?, n, "reference.camera")?;
    Ok(Some(Score { frames: n, members, sections, cuts }))
}

// ------------------------------------------------------------------ dance and formation

/// The feet on one screen, or all that is known of them. Who is off is not missed.
struct Soles {
    view: &'static str,
    feet: Vec<[V3; 2]>,
    seen: Vec<bool>,
    contact: Vec<[bool; 2]>,
}

struct Actor {
    track: Vec<f64>,
    on: Vec<bool>,
    seen: Vec<bool>,
    bones: Vec<[V3; 18]>,
    root: Vec<[f64; 2]>,
    screens: Vec<Soles>,
    /// Empty for who has no wave to show.
    wave: Vec<[f64; 4]>,
}

fn soles(raw: &Json, n: usize, at: &str, view: &'static str, on: &[bool], seen: &[bool]) -> Result<Soles, Unusable> {
    let feet = array(raw, "feet", &[n, 2, 3], at)?;
    let feet = feet.as_chunks::<3>().0.as_chunks::<2>().0.to_vec();
    let planted = flags(raw, "planted", &[n, 2], at)?;
    let contact = planted.as_chunks::<2>().0.iter().zip(on.iter().zip(seen)).map(|(p, (&on, &seen))| p.map(|p| p && on && seen)).collect();
    Ok(Soles { view, feet, seen: seen.iter().zip(on).map(|(&seen, &on)| seen || !on).collect(), contact })
}

fn actor(raw: &Json, n: usize, at: &str, source: bool, waves: bool, screened: bool) -> Result<Actor, Unusable> {
    let track = array(raw, "track", &[n], at)?;
    if track.iter().any(|&t| t < 0.0 || t != t.floor()) {
        return Err(unusable(at, "track"));
    }
    let on: Vec<bool> = track.iter().map(|&t| t > 0.0).collect();
    let seen: Vec<bool> =
        if source { flags(raw, "observed", &[n], at)?.iter().zip(&on).map(|(&seen, &on)| seen && on).collect() } else { on.clone() };
    let told = array(raw, "bones", &[n, BONES.len(), 3], at)?;
    let mut bones = Vec::with_capacity(n);
    for (row, &seen) in told.as_chunks::<3>().0.as_chunks::<18>().0.iter().zip(&seen) {
        let long = row.map(norm);
        if seen && long.iter().any(|&long| long < 1e-5) {
            return Err(unusable(at, "bones"));
        }
        let mut unit = *row;
        unit.iter_mut().zip(long).for_each(|(v, long)| *v = v.map(|x| x / maximum(long, 1e-5)));
        bones.push(unit);
    }
    let root = rows::<2>(raw, "root", &[n, 2], at)?;
    let mut screens = Vec::new();
    if screened {
        let views = table(raw, "views", at)?;
        let there = format!("{at}.views");
        for view in VIEWS {
            let screen = table(views, view, &there)?;
            let at = format!("{there}.{view}");
            let shown = flags(screen, "seen", &[n], &at)?;
            screens.push(soles(screen, n, &at, view, &on, &shown)?);
        }
    } else {
        screens.push(soles(raw, n, at, "", &on, &vec![true; n])?);
    }
    let wave = if waves { rows::<4>(raw, "wave", &[n, WAVE.len()], at)? } else { Vec::new() };
    Ok(Actor { track, on, seen, bones, root, screens, wave })
}

/// An identity is continuous even when the dancer has gone off and comes back later, and it is nobody else's.
fn check_cast(report: &mut Report, members: &[&str], actors: &[Actor], source: bool) {
    let graver = if source { State::Incomplete } else { State::Redo };
    let own: Vec<Option<f64>> = actors.iter().map(|p| p.track.iter().zip(&p.on).find(|(_, on)| **on).map(|(&t, _)| t)).collect();
    for (i, (who, p)) in members.iter().zip(actors).enumerate() {
        let Some(&Some(mine)) = own.get(i) else {
            report.here(graver, "formation", "absent", who);
            continue;
        };
        let others: Vec<f64> = own.iter().enumerate().filter(|(j, _)| *j != i).filter_map(|(_, &t)| t).collect();
        if let Some(wrong) = p.track.iter().zip(&p.on).position(|(t, &on)| on && (*t != mine || others.contains(t))) {
            report.push(if source { State::Review } else { State::Redo }, "formation", "identity", wrong, who, "");
        }
        if !p.screens.iter().any(|screen| screen.contact.iter().any(|c| c[0] || c[1])) {
            report.here(graver, "dance", "no_contact", who);
        }
    }
}

struct Drift {
    slide: Vec<[f64; 2]>,
    height: Vec<[f64; 2]>,
}

/// How far each foot has slid since it came down or since the last cut, and how far it is from the floor; it means nothing
/// while the foot is up.
fn drift(feet: &[[V3; 2]], down: &[[bool; 2]], cuts: &[usize]) -> Drift {
    let mut since = [0_usize; 2];
    let slide = (0..feet.len())
        .map(|i| {
            let cut = cuts.binary_search(&i).is_ok();
            [0, 1].map(|foot| {
                let stands = get(down, i).get(foot) == Some(&true);
                let stood = i > 0 && get(down, i.saturating_sub(1)).get(foot) == Some(&true);
                let begun = stands && (cut || !stood);
                let since = since.get_mut(foot).map_or(0, |since| {
                    if begun {
                        *since = i;
                    }
                    *since
                });
                let flat = |at: usize| get(feet, at).get(foot).map_or([0.0; 2], |p| [p[0], p[2]]);
                norm(sub(flat(i), flat(since)))
            })
        })
        .collect();
    Drift { slide, height: feet.iter().map(|row| row.map(|p| p[1].abs())).collect() }
}

/// What the rendering shows on one screen.
struct Shown<'a> {
    soles: &'a Soles,
    landings: [Events; 2],
    stands: [Vec<(usize, usize)>; 2],
    drift: Drift,
}

/// What is known about one dancer in both rehearsals over the whole song, reckoned once. Each side has its own cuts.
struct Together<'a> {
    blind: Vec<bool>,
    lost: Vec<bool>,
    entries: Events,
    contradiction: Vec<bool>,
    doubt: Vec<[bool; 2]>,
    jump: Vec<bool>,
    shot: Vec<usize>,
    screens: Vec<Shown<'a>>,
    unshown: Vec<bool>,
}

fn together<'a>(a: &Actor, b: &'a Actor, cuts: &[usize], shown_cuts: &[usize]) -> Together<'a> {
    let n = a.on.len();
    let blind: Vec<bool> = a.on.iter().zip(&a.seen).map(|(&on, &seen)| on && !seen).collect();
    let mut lost = vec![false; n];
    for (start, stop) in runs(blind.iter().copied()) {
        let long = stop.saturating_sub(start) >= LASTING;
        lost.get_mut(start..stop).unwrap_or_default().fill(long);
    }
    // The reference has one pair of feet for every dancer.
    let planned = a.screens.first();
    let contact = planned.map_or(&[][..], |p| &p.contact);
    // A foot that is said to stand while it travels: the score contradicts itself, and nobody can dance it right in that shot.
    let down: Vec<[bool; 2]> = contact.iter().zip(&a.seen).map(|(c, &seen)| c.map(|c| c && seen)).collect();
    let Drift { slide, height } = drift(planned.map_or(&[][..], |p| &p.feet), &down, cuts);
    let (far, high) = (SLIDE.marks[3].value(), GROUND.marks[3].value());
    let contradiction: Vec<[bool; 2]> = down
        .iter()
        .zip(slide.iter().zip(&height))
        .map(|(down, (slide, height))| [0, 1].map(|f| get(down, f) && (get(slide, f) > far || get(height, f) > high)))
        .collect();
    let shot: Vec<usize> = (0..n).map(|i| cuts.partition_point(|&cut| cut <= i)).collect();
    let mut doubt = vec![[false; 2]; n];
    for foot in 0..2 {
        for (start, stop) in runs(down.iter().map(|d| get(d, foot))) {
            let wrong: Vec<usize> = (start..stop).filter(|&i| get(&get(&contradiction, i), foot)).map(|i| get(&shot, i)).collect();
            for i in start..stop {
                // the shots of `wrong` rise with the frames
                if let Some(doubt) = doubt.get_mut(i).and_then(|d| d.get_mut(foot)) {
                    *doubt = wrong.binary_search(&get(&shot, i)).is_ok();
                }
            }
        }
    }
    let mut jump: Vec<bool> = (0..n)
        .map(|i| {
            let before = i.saturating_sub(1);
            i > 0 && get(&a.seen, i) && get(&a.seen, before) && norm(sub(get(&a.root, i), get(&a.root, before))) > JUMP
        })
        .collect();
    // between two shots everybody may have taken another place
    for &cut in cuts {
        if let Some(jump) = jump.get_mut(cut) {
            *jump = false;
        }
    }
    // `np.convolve(.., "same")` answers as long as the longer of the two: a song of three frames is shorter than the five
    // that are looked at, which then lie one frame earlier.
    let (back, ahead) = if n < 4 { (3, 2) } else { (2, 3) };
    let screens: Vec<Shown> = b
        .screens
        .iter()
        .map(|screen| {
            // A landing next to frames that nobody saw can be neither confirmed nor denied.
            let near = |t: usize| (t.saturating_sub(back)..n.min(t.saturating_add(ahead))).any(|i| get(&blind, i) || !get(&screen.seen, i));
            let landings = [0, 1].map(|foot| {
                let mut events = changes(contact.iter().map(|c| get(c, foot)), screen.contact.iter().map(|c| get(c, foot)));
                events.pairs.retain(|&(t, _)| !near(t));
                events.lone.retain(|&t| !near(t));
                events
            });
            let stands = [0, 1].map(|foot| runs(contact.iter().zip(&screen.seen).map(|(c, &seen)| get(c, foot) && seen)));
            Shown { soles: screen, landings, stands, drift: drift(&screen.feet, &screen.contact, shown_cuts) }
        })
        .collect();
    let unshown = (0..n).map(|i| !screens.iter().any(|s| get(&s.soles.seen, i))).collect();
    Together {
        entries: changes(a.on.iter().copied(), b.on.iter().copied()),
        contradiction: contradiction.iter().map(|c| c[0] || c[1]).collect(),
        blind,
        lost,
        doubt,
        jump,
        shot,
        screens,
        unshown,
    }
}

/// Where a section is, and where the events that are its own end: the last one has those at the end of the song.
#[derive(Clone, Copy)]
struct Part {
    lo: usize,
    hi: usize,
    end: usize,
}

fn feet(report: &mut Report, who: &str, a: &Actor, b: &Actor, both: &Together, part: Part) -> Result<(), Unusable> {
    let Part { lo, hi, end } = part;
    for screen in &both.screens {
        let Shown { soles, landings, stands, drift } = screen;
        for (foot, side) in ["L", "R"].into_iter().enumerate() {
            let name = format!("{who}/foot{side}");
            let view = soles.view;
            let (Some(landing), Some(stands)) = (landings.get(foot), stands.get(foot)) else { continue };
            report.times(&LANDING_MS, landing, lo, end, &name, view)?;
            let down = |i: usize| get(&get(&soles.contact, i), foot);
            for &(start, stop) in stands.iter().filter(|(start, stop)| *start >= lo && *start < hi && stop.saturating_sub(*start) >= 3) {
                if stop.saturating_sub(start) < SAME_EVENT
                    && !span(&soles.seen, start.saturating_sub(1), stop.saturating_add(1)).iter().all(|&s| s)
                {
                    continue; // only a glimpse of a longer stand, too short to tell it
                }
                if span(&a.seen, start, stop).iter().all(|&s| s)
                    && span(&b.on, start, stop).iter().any(|&on| on)
                    && !(start..stop).any(down)
                {
                    report.push(State::Redo, "dance", "support", start, &name, view);
                }
            }
            // Anchored where the rendered foot came down or its shot began, not at the start of each new phrase.
            let keep: Vec<usize> = (lo..hi).filter(|&i| down(i) && !get(&get(&both.doubt, i), foot)).collect();
            if !keep.is_empty() {
                let at = |rows: &[[f64; 2]]| -> Vec<f64> { keep.iter().map(|&i| get(&get(rows, i), foot)).collect() };
                report.measure(&GROUND, &at(&drift.height), &keep, &name, view, true)?;
                report.measure(&SLIDE, &at(&drift.slide), &keep, &name, view, true)?;
            }
        }
    }
    Ok(())
}

/// Degrees by which every bone is off. A frame that is off is held against the frames around it in the same shot of the
/// reference as well, all bones against the same one: a quick arm two frames late is late, which the timing rules judge, and
/// not wrong.
fn directions(a: &Actor, b: &Actor, indices: &[usize], slack: usize, good: f64, shot: &[usize]) -> Vec<[f64; 18]> {
    let none = [[0.0; 3]; 18];
    let bones = |p: &Actor, i: usize| *p.bones.get(i).unwrap_or(&none);
    let mut errors: Vec<[f64; 18]> = indices.iter().map(|&i| angles(&bones(a, i), &bones(b, i))).collect();
    let off: Vec<usize> = errors.iter().enumerate().filter(|(_, e)| peak(**e) > good).map(|(k, _)| k).collect();
    for shift in 0..=slack.saturating_mul(2) {
        for &k in &off {
            let index = get(indices, k);
            let Some(at) = index.checked_add(shift).and_then(|at| at.checked_sub(slack)) else { continue };
            if get(&a.seen, at)
                && get(shot, at) == get(shot, index)
                && let Some(error) = errors.get_mut(k)
            {
                let other = angles(&bones(a, at), &bones(b, index));
                if peak(other) < peak(*error) {
                    *error = other;
                }
            }
        }
    }
    errors
}

fn gesture(report: &mut Report, who: &str, a: &Actor, b: &Actor, cue: &Cue) -> Result<(), Unusable> {
    let &Cue { lo, hi, ref gesture, .. } = cue;
    let long = hi.saturating_sub(lo);
    if long < 3 || !span(&a.seen, lo, hi).iter().all(|&s| s) {
        report.push(State::Incomplete, "dance", "gesture_samples", lo, who, "");
        return Ok(());
    }
    // A cue may begin with the entrance or the arrival itself, which may be off by the limit of its own rule.
    let trim = report.slack(&HIT_MS).min(long.saturating_sub(3) >> 1);
    let inner: Vec<usize> = (lo.saturating_add(trim)..hi.saturating_sub(trim)).collect();
    if let Some(&gone) = inner.iter().find(|&&i| !get(&b.on, i)) {
        report.push(State::Redo, "dance", "gesture_absent", gone, who, "");
        return Ok(());
    }
    let bone = |p: &Actor, i: usize, joint: usize| get(&p.bones.get(i).map_or([[0.0; 3]; 18], |row| *row), joint);
    match *gesture {
        // Signed displacements of the actual contour, in standing heights. A uniform bounce has no ordered crest.
        Gesture::Wave => wave(report, who, span(&a.wave, lo, hi), span(&b.wave, lo, hi), lo)?,
        Gesture::Hold { joint } => {
            let target = bone(a, lo, joint);
            if (lo..hi).map(|i| angle(bone(a, i, joint), target)).any(|x| x > HOLD_DEG.marks[0].value()) {
                // What the score itself does not hold is judged by its directions only.
                report.push(State::Review, "dance", "uncertain_hold", lo, who, "");
            } else {
                let first = bone(b, get(&inner, 0), joint);
                let errors: Vec<f64> = inner.iter().map(|&i| angle(bone(b, i, joint), first)).collect();
                report.measure(&HOLD_DEG, &errors, &inner, who, "", true)?;
            }
        }
        // The signed extent of the named limb along the marked axis, not its speed or the nearest beat. It hits when it first
        // has nine tenths of its way: the highest sample of an arm that arrives and stays there is anywhere.
        Gesture::Hit { joint, axis } => {
            let reach = |p: &Actor| {
                // as numpy's matrix product adds them up, so that a sample on the edge of the nine tenths is the same one
                let extents: Vec<f64> = (lo..hi)
                    .map(|i| {
                        let v = bone(p, i, joint);
                        v[2].mul_add(axis[2], v[0].mul_add(axis[0], v[1] * axis[1]))
                    })
                    .collect();
                let low = extents.iter().copied().fold(f64::INFINITY, f64::min);
                let way = extents.iter().copied().fold(f64::NEG_INFINITY, f64::max) - low;
                (way, extents.iter().position(|&e| e >= low + 0.9 * way).unwrap_or(0))
            };
            let ((planned, first), (made, second)) = (reach(a), reach(b));
            if planned < 0.12 || first == 0 {
                // no accent, or it was there before the cue began
                report.push(State::Incomplete, "dance", "unclear_hit", lo, who, "");
            } else if made < 0.5 * planned {
                report.push(State::Redo, "dance", "lost_hit", lo.saturating_add(first), who, "");
            } else {
                let off = first.abs_diff(second) as f64 * (1000.0 / FPS);
                report.measure(&HIT_MS, &[off], &[lo.saturating_add(first)], who, "", true)?;
            }
        }
    }
    Ok(())
}

fn wave(report: &mut Report, who: &str, planned: &[[f64; 4]], made: &[[f64; 4]], lo: usize) -> Result<(), Unusable> {
    // The crest of every part of the body: when, and how far the part goes.
    let crests = |rows: &[[f64; 4]]| {
        [0, 1, 2, 3].map(|part| {
            let column = series::column(rows, part);
            let low = column.iter().copied().fold(f64::INFINITY, f64::min);
            let high = column.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            (argmax(&column).unwrap_or(0).saturating_add(lo), high - low)
        })
    };
    let (a, b) = (crests(planned), crests(made));
    let first = a.map(|c| c.0);
    let second = b.map(|c| c.0);
    let down = first[3].cmp(&first[0]); // down the body or up
    let after = |x: [usize; 4]| [(0, 1), (1, 2), (2, 3)].map(|(i, next)| down.is_ne() && get(&x, next).cmp(&get(&x, i)) == down);
    let top = lo.saturating_add(planned.len()).saturating_sub(1);
    // A crest on the edge of the cue may really be outside it.
    if a.iter().any(|c| c.1 < 0.02) || after(first).contains(&false) || first.iter().min() == Some(&lo) || first.iter().max() == Some(&top)
    {
        report.push(State::Incomplete, "dance", "wave_evidence", lo, who, "");
        return Ok(());
    }
    if let Some(wrong) = after(second).iter().position(|&ordered| !ordered) {
        let wrong = wrong.saturating_add(1);
        let part = WAVE.get(wrong).copied().unwrap_or_default();
        report.push(State::Redo, "dance", format!("wave_order:{part}"), get(&second, wrong), who, "");
    }
    let off: Vec<f64> = first.iter().zip(second).map(|(&x, y)| x.abs_diff(y) as f64 * (1000.0 / FPS)).collect();
    report.measure(&WAVE_MS, &off, &first, who, "", true)?;
    let loss: Vec<f64> = a.iter().zip(b).map(|(a, b)| (b.1 / a.1 - 1.0).abs()).collect();
    report.measure(&WAVE_LOSS, &loss, &first, who, "", true)
}

fn dancer(report: &mut Report, who: &str, a: &Actor, b: &Actor, both: &Together, part: Part) -> Result<(), Unusable> {
    let Part { lo, hi, end } = part;
    report.times(&ENTRY_MS, &both.entries, lo, end, who, "")?;
    // Who is on: a signature shows exactly its cast but for an entrance that passes, elsewhere entry_ms judges what is late or early.
    let mut wrong: Vec<bool> = (lo..hi).map(|i| get(&a.on, i) != get(&b.on, i)).collect();
    let allowed = if report.key { report.slack(&ENTRY_MS) } else { SAME_EVENT };
    if wrong.contains(&true) {
        for &(x, y) in &both.entries.pairs {
            let (start, stop) = (x.min(y), x.max(y));
            if stop.saturating_sub(start) <= allowed && start < hi && stop > lo {
                let till = stop.saturating_sub(lo).min(wrong.len());
                wrong.get_mut(start.saturating_sub(lo)..till).unwrap_or_default().fill(false);
            }
        }
    }
    let expected = span(&a.on, lo, hi).contains(&true);
    if let Some(at) = wrong.iter().position(|&w| w)
        && (report.key || !expected)
    {
        let rule = if expected { "key_cast" } else { "extra_entrance" };
        report.push(State::Redo, "formation", rule, lo.saturating_add(at), who, "");
    }
    for (rule, axis, flags) in [("reference_jump", "formation", &both.jump), ("reference_contact", "dance", &both.contradiction)] {
        if let Some(at) = first(lo, hi, |i| get(flags, i)) {
            report.push(State::Incomplete, axis, rule, at, who, "");
        }
    }
    if let Some(at) = first(lo, hi, |i| get(&both.unshown, i)) {
        report.push(State::Incomplete, "dance", "on_no_screen", at, who, "");
    }
    let blind = span(&both.blind, lo, hi);
    if let Some(at) = blind.iter().position(|&x| x) {
        let many = blind.iter().filter(|&&x| x).count() as f64 > 0.05 * span(&a.on, lo, hi).iter().filter(|&&x| x).count() as f64;
        if report.key || many || span(&both.lost, lo, hi).contains(&true) {
            report.push(State::Incomplete, "dance", "not_observed", lo.saturating_add(at), who, "");
        }
    }
    feet(report, who, a, b, both, part)?;
    let indices: Vec<usize> = (lo..hi).filter(|&i| get(&a.seen, i) && get(&b.on, i)).collect();
    if indices.is_empty() {
        if let Some(at) = first(lo, hi, |i| get(&a.seen, i)) {
            report.push(State::Redo, "formation", "absent", at, who, "");
        }
        return Ok(());
    }
    let path: Vec<f64> = indices.iter().map(|&i| norm(sub(get(&a.root, i), get(&b.root, i)))).collect();
    report.measure(&PATH, &path, &indices, who, "", false)?;
    let good = report.marks(&DIRECTION_DEG).0.value();
    let errors = directions(a, b, &indices, report.slack(&HIT_MS), good, &both.shot);
    let by_bone: Vec<f64> = (0..BONES.len()).map(|c| errors.iter().map(|row| get(row, c)).fold(f64::NEG_INFINITY, maximum)).collect();
    let worst = BONES.get(argmax(&by_bone).unwrap_or(0)).copied().unwrap_or_default();
    let largest: Vec<f64> = errors.into_iter().map(peak).collect();
    report.measure(&DIRECTION_DEG, &largest, &indices, &format!("{who}/{worst}"), "", false)
}

fn pair(report: &mut Report, names: [&str; 2], a: [&Actor; 2], b: [&Actor; 2], lo: usize, hi: usize) -> Result<(), Unusable> {
    let indices: Vec<usize> = (lo..hi).filter(|&i| a.iter().chain(&b).all(|p| get(&p.seen, i))).collect();
    if indices.is_empty() {
        return Ok(());
    }
    let name = names.join("/");
    let apart =
        |[left, right]: [&Actor; 2]| -> Vec<[f64; 2]> { indices.iter().map(|&i| sub(get(&left.root, i), get(&right.root, i))).collect() };
    let (a, b) = (apart(a), apart(b));
    let d: Vec<f64> = a.iter().map(|&v| norm(v)).collect();
    let e: Vec<f64> = b.iter().map(|&v| norm(v)).collect();
    let spacing: Vec<f64> = d.iter().zip(&e).map(|(d, e)| (d - e).abs()).collect();
    report.measure(&SPACING, &spacing, &indices, &name, "", false)?;
    let swapped = a.iter().zip(&b).position(|(a, b)| a.iter().zip(b).any(|(a, b)| a.abs() > CROSSED && b.abs() > CROSSED && a * b < 0.0));
    if let Some(at) = swapped {
        report.push(State::Redo, "formation", "order", get(&indices, at), &name, "");
    }
    if let Some(at) = d.iter().zip(&e).position(|(&d, &e)| e < 0.30 && d >= 0.35) {
        report.push(State::Redo, "formation", "collision", get(&indices, at), &name, "");
    }
    Ok(())
}

fn dance(report: &mut Report, reference: &Json, rendered: &Json, score: &Score) -> Result<(), Unusable> {
    let &Score { frames: n, ref members, ref sections, ref cuts } = score;
    let waves = |who: &str| sections.iter().flat_map(|s| &s.gestures).any(|cue| matches!(cue.gesture, Gesture::Wave) && cue.member == who);
    let mut sides = Vec::with_capacity(2);
    for (data, at, source) in [(reference, "reference", true), (rendered, "rendered", false)] {
        let actors = table(data, "actors", at)?;
        let Json::Object(told) = actors else { return Err(unusable(at, "actors")) };
        if told.len() != members.len() || !members.iter().all(|who| member(actors, who).is_some()) {
            let (state, rule) = if source { (State::Incomplete, "missing_tracks") } else { (State::Redo, "cast") };
            report.here(state, "formation", rule, "");
            return Ok(());
        }
        let screened = !source && told.iter().any(|(_, actor)| member(actor, "views").is_some()); // then all of them have it
        let side = members
            .iter()
            .map(|who| {
                let raw = member(actors, who).unwrap_or(&Json::Null);
                actor(raw, n, &format!("{at}.actors.{who}"), source, waves(who), screened)
            })
            .collect::<Result<Vec<_>, _>>()?;
        check_cast(report, members, &side, source);
        sides.push(side);
    }
    let [a, b] = sides.as_slice() else { return Ok(()) };
    // camera() says what is missing, so nothing passes by this
    let shown_cuts = table(rendered, "camera", "rendered").and_then(|camera| self::cuts(camera, n, "rendered.camera"));
    let shown_cuts = shown_cuts.as_deref().unwrap_or(cuts);
    let both: Vec<Together> = a.iter().zip(b).map(|(a, b)| together(a, b, cuts, shown_cuts)).collect();
    let find = |who: &str| members.iter().position(|m| *m == who).and_then(|i| Some((a.get(i)?, b.get(i)?)));
    for section in sections {
        report.at(Some(section));
        let &Section { lo, hi, .. } = section;
        for (who, _) in &section.protect {
            if let Some((p, _)) = find(who)
                && let Some(off) = first(lo, hi, |i| !get(&p.on, i))
            {
                report.push(State::Incomplete, "camera", "subject_off_stage", off, who, "");
            }
        }
        let part = Part { lo, hi, end: if hi == n { hi.saturating_add(1) } else { hi } };
        for (((who, a), b), both) in members.iter().zip(a).zip(b).zip(&both) {
            dancer(report, who, a, b, both, part)?;
        }
        for cue in &section.gestures {
            if let Some((a, b)) = find(cue.member) {
                gesture(report, cue.member, a, b, cue)?;
            }
        }
        for (i, ((left, a0), b0)) in members.iter().zip(a).zip(b).enumerate() {
            for ((right, a1), b1) in members.iter().zip(a).zip(b).skip(i.saturating_add(1)) {
                pair(report, [left, right], [a0, a1], [b0, b1], lo, hi)?;
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ camera

/// The protected dancers of one screen and what is seen of them there.
type Screen<'a> = (&'static str, Vec<(&'a str, Picture<'a>)>);

struct Picture<'a> {
    target: Vec<V3>,
    got: Vec<V3>,
    clear: Vec<(&'a str, Vec<f64>)>,
}

/// Per view and protected dancer: the framing that is wanted, the one that is shown, and the clearances. Who is not shown is
/// left out, and so is a view that the rendering does not have.
fn pictures<'a>(source: &Json, result: &Json, sections: &[Section<'a>], n: usize) -> Result<Vec<Screen<'a>>, Unusable> {
    let mut needs: Vec<(&str, Vec<&str>)> = Vec::new();
    for (who, parts) in sections.iter().flat_map(|s| &s.protect) {
        let i = needs.iter().position(|(name, _)| name == who).unwrap_or_else(|| {
            needs.push((who, Vec::new()));
            needs.len().saturating_sub(1)
        });
        if let Some((_, had)) = needs.get_mut(i) {
            had.extend(parts);
            had.sort_unstable();
            had.dedup();
        }
    }
    let wanted = table(source, "views", "reference.camera")?;
    let shown = table(result, "views", "rendered.camera")?;
    let mut out = Vec::new();
    for view in VIEWS {
        if member(shown, view).is_none() {
            continue;
        }
        let there = format!("reference.camera.views.{view}");
        let here = format!("rendered.camera.views.{view}");
        let targets = table(wanted, view, "reference.camera.views")?;
        let screen = table(shown, view, "rendered.camera.views")?;
        let mut of = Vec::new();
        for (who, parts) in &needs {
            let target = rows::<3>(table(targets, who, &there)?, "framing", &[n, 3], &format!("{there}.{who}"))?;
            if member(screen, who).is_none() {
                continue;
            }
            let got = table(screen, who, &here)?;
            let at = format!("{here}.{who}");
            let clear = table(got, "clearance", &at)?;
            let framing = rows::<3>(got, "framing", &[n, 3], &at)?;
            let at = format!("{at}.clearance");
            let clear = parts.iter().map(|&part| Ok((part, array(clear, part, &[n], &at)?))).collect::<Result<_, Unusable>>()?;
            of.push((*who, Picture { target, got: framing, clear }));
        }
        out.push((view, of));
    }
    Ok(out)
}

/// Where each shot goes: its part in this section, and all of it if it goes on, for a slow pan is small in every section.
fn movement(report: &mut Report, way: &[Vec<[f64; 4]>; 2], shots: &[(usize, usize)], lo: usize, hi: usize) {
    let here = || shots.iter().filter(move |(start, stop)| *start < hi && *stop > lo);
    let inside = here().map(|&(start, stop)| (start.clamp(lo, hi), stop.clamp(lo, hi)));
    let onward = here().copied().filter(|&(start, stop)| start >= lo && stop > hi);
    let clear = [5.0, 5.0, 4.0, 0.07];
    for (start, stop) in inside.chain(onward).filter(|(start, stop)| stop.saturating_sub(*start) >= 3) {
        let last = stop.saturating_sub(1);
        let moved = |way: &[[f64; 4]]| sub(get(way, last), get(way, start));
        let (planned, actual) = (moved(&way[0]), moved(&way[1]));
        let off = sub(actual, planned).map(f64::abs);
        let meant = |i: usize| get(&planned, i).abs() >= get(&clear, i);
        if (0..4).any(|i| meant(i) && get(&planned, i) * get(&actual, i) <= 1e-9) {
            report.push(State::Redo, "camera", "movement_direction", start, "", "");
        } else if (0..4).any(|i| get(&off, i) > if meant(i) { 0.45 * get(&planned, i).abs() } else { get(&clear, i) }) {
            report.push(State::Review, "camera", "movement_extent", start, "", "");
        }
    }
}

fn camera(report: &mut Report, reference: &Json, rendered: &Json, score: &Score) -> Result<(), Unusable> {
    let &Score { frames: n, ref members, ref sections, ref cuts } = score;
    let source = table(reference, "camera", "reference")?;
    let result = table(rendered, "camera", "rendered")?;
    let rail = |camera: &Json, at: &str| -> Result<Vec<[f64; 4]>, Unusable> {
        let rail = rows::<4>(camera, "rail", &[n, 4], at)?;
        if rail.iter().any(|r| r[3] <= 0.0) {
            return Err(unusable(at, "rail"));
        }
        Ok(rail)
    };
    let rails = [rail(source, "reference.camera")?, rail(result, "rendered.camera")?];
    let shown = self::cuts(result, n, "rendered.camera")?;
    let mut events = Events::default();
    events.add(cuts, &shown);
    let mut keep = vec![true; n];
    for &(a, b) in &events.pairs {
        keep.get_mut(a.min(b)..a.max(b)).unwrap_or_default().fill(false);
    }
    let mut jumps = vec![false; n]; // between this frame and the one before it
    for &cut in cuts.iter().chain(&shown) {
        if let Some(jump) = jumps.get_mut(cut) {
            *jump = true;
        }
    }
    let off: Vec<V3> = rails[0].iter().zip(&rails[1]).map(|(a, b)| [0, 1, 2].map(|i| turn(get(b, i) - get(a, i)))).collect();
    let ratio: Vec<f64> = rails[0].iter().zip(&rails[1]).map(|(a, b)| b[3] / a[3]).collect();
    // A step along the line of sight counts as the arc of the same length.
    let seen: Vec<[f64; 4]> = off.iter().zip(&ratio).map(|(o, r)| [o[0], o[1], o[2], r.ln().to_degrees()]).collect();
    let steps: Vec<[f64; 4]> = seen.iter().zip(seen.iter().skip(1)).map(|(a, b)| sub(*b, *a)).collect();
    let shake: Vec<f64> = steps.iter().zip(steps.iter().skip(1)).map(|(a, b)| peak(sub(*b, *a).map(f64::abs))).collect();
    let steady = |i: usize| {
        let (before, after) = (i.saturating_sub(1), i.saturating_add(1));
        i > 0 && after < n && [before, i, after].iter().all(|&i| get(&keep, i)) && !get(&jumps, i) && !get(&jumps, after)
    };
    let way = rails.each_ref().map(|rail| {
        let mut at = [0.0; 4];
        let mut way = vec![at];
        for (a, b) in rail.iter().zip(rail.iter().skip(1)) {
            let step = [turn(b[0] - a[0]), turn(b[1] - a[1]), turn(b[2] - a[2]), b[3].ln() - a[3].ln()];
            at = series::add(at, step);
            way.push(at);
        }
        way
    });
    let shots = runs(keep.iter().zip(&jumps).map(|(&keep, &jump)| keep && !jump));
    let pictures = pictures(source, result, sections, n)?;
    let focus = table(result, "focus", "rendered.camera")?;
    let focus = members
        .iter()
        .filter(|who| sections.iter().any(|s| s.protects(who)))
        .map(|&who| Ok((who, flags(focus, who, &[n], "rendered.camera.focus")?)))
        .collect::<Result<Vec<_>, Unusable>>()?;
    for section in sections {
        report.at(Some(section));
        let &Section { lo, hi, .. } = section;
        report.times(&CUT_MS, &events, lo, hi, "", "")?;
        let frames: Vec<usize> = (lo..hi).filter(|&i| get(&keep, i)).collect();
        if frames.is_empty() {
            report.here(State::Incomplete, "camera", "no_shared_shot", "");
            continue;
        }
        let axis: Vec<f64> = frames.iter().map(|&i| peak(get(&off, i).map(f64::abs))).collect();
        report.measure(&AXIS_DEG, &axis, &frames, "", "", false)?;
        let distance: Vec<f64> = frames.iter().map(|&i| (get(&ratio, i) - 1.0).abs()).collect();
        report.measure(&DISTANCE_FRACTION, &distance, &frames, "", "", false)?;
        let even: Vec<usize> = (lo..hi).filter(|&i| steady(i)).collect();
        if !even.is_empty() {
            let wobble: Vec<f64> = even.iter().map(|&i| get(&shake, i.saturating_sub(1))).collect();
            report.measure(&WOBBLE_DEG, &wobble, &even, "", "", false)?;
        }
        movement(report, &way, &shots, lo, hi);
        for (who, _) in &section.protect {
            let looks = focus.iter().find(|(name, _)| name == who);
            if let Some(&missed) = looks.and_then(|(_, looks)| frames.iter().find(|&&i| !get(looks, i))) {
                report.push(State::Redo, "camera", "wrong_focus", missed, who, "");
            }
        }
        for view in VIEWS {
            let Some((_, of)) = pictures.iter().find(|(name, _)| *name == view) else {
                report.push(State::Incomplete, "camera", "viewport", lo, "", view);
                continue;
            };
            for (who, parts) in &section.protect {
                let Some((_, picture)) = of.iter().find(|(name, _)| name == who) else {
                    report.push(State::Redo, "camera", "subject", lo, who, view);
                    continue;
                };
                framed(report, who, view, parts, picture, &frames)?;
            }
        }
    }
    Ok(())
}

/// One protected dancer on one screen, over the frames of a section that both show in the same shot.
fn framed(report: &mut Report, who: &str, view: &'static str, parts: &[&str], picture: &Picture, frames: &[usize]) -> Result<(), Unusable> {
    for part in parts {
        let Some((_, clear)) = picture.clear.iter().find(|(name, _)| name == part) else { continue };
        let margin = || frames.iter().map(|&i| get(clear, i));
        if margin().any(|m| m < 0.0) {
            report.push(State::Redo, "camera", format!("hidden:{part}"), get(frames, argmin(margin())), who, view);
        }
    }
    let x: Vec<V3> = frames.iter().map(|&i| get(&picture.target, i)).collect();
    let y: Vec<V3> = frames.iter().map(|&i| get(&picture.got, i)).collect();
    let flat = |rows: &[V3]| rows.iter().any(|r| r[2] <= 0.0).then(|| get(frames, argmin(rows.iter().map(|r| r[2]))));
    if let Some(at) = flat(&x) {
        report.push(State::Incomplete, "camera", "reference_framing", at, who, view);
    } else if let Some(at) = flat(&y) {
        report.push(State::Redo, "camera", "subject", at, who, view);
    } else {
        let offset: Vec<f64> = x.iter().zip(&y).map(|(x, y)| peak([(y[0] - x[0]).abs(), (y[1] - x[1]).abs()])).collect();
        report.measure(&SCREEN_OFFSET, &offset, frames, who, view, false)?;
        let height: Vec<f64> = x.iter().zip(&y).map(|(x, y)| (y[2] / x[2] - 1.0).abs()).collect();
        report.measure(&HEIGHT_FRACTION, &height, frames, who, view, false)?;
    }
    Ok(())
}

/// A technical verdict only. The library separately checks provenance, roles and signed-off versions. An unusable camera does
/// not keep the dance from being judged, nor the other way round.
#[must_use]
pub fn compare(reference: &Json, rendered: &Json) -> Judgement {
    let mut report = Report::default();
    match score(&mut report, reference, rendered) {
        Err(gap) => report.gap(gap),
        Ok(None) => {}
        Ok(Some(score)) => {
            for part in [dance, camera] {
                report.at(None);
                if let Err(gap) = part(&mut report, reference, rendered, &score) {
                    report.gap(gap);
                }
            }
        }
    }
    report.finish()
}
