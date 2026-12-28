//! The rules of `backend/stage/glyphs.py`: which file of a typeface has a letter, and how its outline is made into the parts a
//! syllable is built of. Reading the typefaces belongs to the caller.
//!
//! Units of a shape are thousandths of an em, x to the right, y down, 0 on the baseline. A letter is `{"w": advance, "p": parts}`;
//! a part is `{"c": pieces, "h": hulls}`; a piece is one outline with its holes, each a flat list of x, y; a hull is the convex
//! body around a piece, for whatever collides with it. A Korean syllable has one part for each of its jamo, in the order they are
//! written.

use crate::py::re::{Flags, Re, ReError};
use crate::py::{num, text};
use serde::Serialize;
use std::sync::LazyLock;

/// Goes up when letters are cut another way, so that nothing old is used.
pub const MAKE: i64 = 7;
/// Straight pieces for one curve at most.
const STEPS: f64 = 6.0;
/// How far a straight piece may be from its curve.
const FINE: f64 = 1.6;
/// Corners of a hull.
const HULL: usize = 8;
/// Vowels that stand beside the consonant.
const TALL: &str = "ㅏㅐㅑㅒㅓㅔㅕㅖㅣ";
/// Those that lie under it.
const FLAT: &str = "ㅗㅛㅜㅠㅡ";
const VOWELS: &str = "ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ";

pub type Point = (f64, f64);
pub type Contour = Vec<Point>;

/// One step of the pen over an outline, in the units of the typeface with y up, as a font gives it.
pub enum Stroke {
    Move(Point),
    Line(Point),
    /// Points off the curve and the point on it where the piece ends.
    Quad(Vec<Point>),
    /// A round thing without a corner: points off the curve alone.
    Round(Vec<Point>),
    Cubic(Vec<Point>),
}

// ------------------------------------------------------------------ finding the outline

/// A file of a typeface, the weights and the characters it holds.
#[derive(Debug)]
pub struct Face {
    pub weights: (i64, i64),
    pub file: String,
    /// Empty: all of them.
    pub ranges: Vec<(u64, u64)>,
}

impl Face {
    pub fn holds(&self, weight: i64, code: char) -> bool {
        let code = u64::from(code);
        (self.weights.0..=self.weights.1).contains(&weight)
            && (self.ranges.is_empty() || self.ranges.iter().any(|&(x, y)| (x..=y).contains(&code)))
    }
}

/// family -> its files, in the order of `fonts.css`.
pub type Faces = Vec<(String, Vec<Face>)>;

/// A face of `fonts.css` that names no file: Python fails with `TypeError` on it.
#[derive(Debug)]
pub enum CssError {
    NoFile,
    Pattern(ReError),
}

impl From<ReError> for CssError {
    fn from(error: ReError) -> Self {
        Self::Pattern(error)
    }
}

struct Css {
    face: Re,
    family: Re,
    weight: Re,
    src: Re,
    unicode: Re,
    digits: Re,
    range: Re,
    url: Re,
}

static CSS: LazyLock<Result<Css, ReError>> = LazyLock::new(|| {
    let re = |pattern: &str| Re::new(pattern, Flags::EMPTY);
    let of = |name: &str| re(&format!(r"{name}:\s*([^;]+)"));
    Ok(Css {
        face: re(r"@font-face\s*\{([^}]*)\}")?,
        family: of("font-family")?,
        weight: of("font-weight")?,
        src: of("src")?,
        unicode: of("unicode-range")?,
        digits: re(r"\d+")?,
        range: re(r"U\+([0-9a-fA-F]+)(?:-([0-9a-fA-F]+))?")?,
        url: re(r#"url\(['"]?([^)'"]+)"#)?,
    })
});

fn of<'a>(pattern: &Re, body: &'a str) -> Result<&'a str, ReError> {
    Ok(pattern.search(body)?.and_then(|m| m.group(1)).map_or("", text::strip))
}

fn hex(digits: &str) -> u64 {
    u64::from_str_radix(digits, 16).unwrap_or(u64::MAX)
}

pub fn faces(css: &str) -> Result<Faces, CssError> {
    let p = CSS.as_ref().map_err(|error| CssError::Pattern(error.clone()))?;
    let mut faces: Faces = Vec::new();
    for body in p.face.finditer(css)? {
        let body = body.group(1).unwrap_or("");
        let mut weights = Vec::new();
        for m in p.digits.finditer(of(&p.weight, body)?)? {
            let number = m.group(0).map(num::int_of).and_then(Result::ok).and_then(|n| i64::try_from(n).ok());
            weights.push(number.unwrap_or(i64::MAX));
        }
        let weights = (weights.first().copied().unwrap_or(400), weights.last().copied().unwrap_or(400));
        let mut ranges = Vec::new();
        for m in p.range.finditer(of(&p.unicode, body)?)? {
            let from = m.group(1).unwrap_or("");
            ranges.push((hex(from), hex(m.group(2).unwrap_or(from))));
        }
        let family = text::strip_of(of(&p.family, body)?, "'\"");
        let file = p.url.search(of(&p.src, body)?)?.and_then(|m| m.group(1)).ok_or(CssError::NoFile)?;
        let face = Face { weights, file: file.to_owned(), ranges };
        match faces.iter_mut().find(|(name, _)| name == family) {
            Some((_, files)) => files.push(face),
            None => faces.push((family.to_owned(), vec![face])),
        }
    }
    Ok(faces)
}

/// The slots of a CPython `set` of pairs of whole numbers, in the order it is walked: of two weights that are as near, Python
/// takes the one that comes first there.
fn as_python_set(pairs: impl Iterator<Item = (i64, i64)>) -> Vec<(i64, i64)> {
    fn hash((a, z): (i64, i64)) -> u64 {
        const P1: u64 = 11_400_714_785_074_694_791;
        const P2: u64 = 14_029_467_366_897_019_727;
        const P5: u64 = 2_870_177_450_012_600_261;
        let mut acc = P5;
        for lane in [a, z] {
            let lane = if lane == -1 { -2 } else { lane };
            acc = acc.wrapping_add(lane.cast_unsigned().wrapping_mul(P2)).rotate_left(31).wrapping_mul(P1);
        }
        acc.wrapping_add(2 ^ (P5 ^ 3_527_539))
    }
    fn insert(table: &mut [Option<(i64, i64)>], key: (i64, i64)) {
        let Some(mask) = table.len().checked_sub(1) else { return };
        let hashed = hash(key);
        let mut perturb = hashed;
        let slot = |value: u64| usize::try_from(value & u64::try_from(mask).unwrap_or(u64::MAX)).unwrap_or(0);
        let mut at = slot(hashed);
        loop {
            let linear = if at.saturating_add(9) <= mask { 9 } else { 0 };
            for next in at..=at.saturating_add(linear) {
                match table.get_mut(next) {
                    Some(free @ None) => {
                        *free = Some(key);
                        return;
                    }
                    Some(Some(held)) if *held == key => return,
                    Some(Some(_)) | None => {}
                }
            }
            perturb >>= 5;
            at = slot(u64::try_from(at).unwrap_or(0).wrapping_mul(5).wrapping_add(1).wrapping_add(perturb));
        }
    }
    let mut table = vec![None; 8];
    let mut used = 0_usize;
    for pair in pairs {
        if table.iter().flatten().any(|&held| held == pair) {
            continue;
        }
        insert(&mut table, pair);
        used = used.saturating_add(1);
        // CPython grows the table when it is three fifths full.
        if used.saturating_mul(5) >= table.len().saturating_sub(1).saturating_mul(3) {
            let size = used.saturating_mul(4).saturating_add(1).next_power_of_two().max(8);
            let old = std::mem::replace(&mut table, vec![None; size]);
            for pair in old.into_iter().flatten() {
                insert(&mut table, pair);
            }
        }
    }
    table.into_iter().flatten().collect()
}

/// The weight nearest to it that the typeface has.
pub fn weight_of(faces: &[Face], wanted: i64) -> i64 {
    as_python_set(faces.iter().map(|face| face.weights))
        .into_iter()
        .map(|(a, z)| wanted.max(a).min(z))
        .min_by_key(|weight| weight.abs_diff(wanted))
        .unwrap_or(400)
}

fn mix(t: f64, p: Point, q: Point) -> Point {
    ((1.0 - t) * p.0 + t * q.0, (1.0 - t) * p.1 + t * q.1)
}

fn middle(p: Point, q: Point) -> Point {
    ((p.0 + q.0) / 2.0, (p.1 + q.1) / 2.0)
}

/// One Bezier curve of any degree from where the pen is.
fn curve(out: &mut Contour, at: &mut Point, controls: &[Point]) {
    let mut points = Vec::with_capacity(controls.len().saturating_add(1));
    points.push(*at);
    points.extend_from_slice(controls);
    let mut bend = 0.0_f64;
    let mut first = true;
    for ((a, b), c) in points.iter().zip(points.iter().skip(1)).zip(points.iter().skip(2)) {
        let this = (a.0 - 2.0 * b.0 + c.0).abs() + (a.1 - 2.0 * b.1 + c.1).abs();
        if first || this > bend {
            bend = this;
        }
        first = false;
    }
    let steps = ((bend / (4.0 * FINE)).powf(0.5) + 0.5).round_ties_even().clamp(1.0, STEPS);
    let mut level = Vec::with_capacity(points.len());
    let mut i = 1.0;
    while i <= steps {
        let t = i / steps;
        level.clear();
        level.extend_from_slice(&points);
        while level.len() > 1 {
            for k in 1..level.len() {
                let (Some(&p), Some(&q)) = (level.get(k.saturating_sub(1)), level.get(k)) else { break };
                if let Some(slot) = level.get_mut(k.saturating_sub(1)) {
                    *slot = mix(t, p, q);
                }
            }
            level.pop();
        }
        out.extend(level.first());
        i += 1.0;
    }
    if let Some(&last) = controls.last() {
        *at = last;
    }
}

/// Curves as short straight pieces, no more of them than the eye needs.
pub fn flat(strokes: &[Stroke], k: f64) -> Vec<Contour> {
    let turned = |p: &Point| (p.0 * k, -p.1 * k);
    let mut out: Vec<Contour> = Vec::new();
    let mut at = (0.0, 0.0);
    for stroke in strokes {
        match stroke {
            Stroke::Move(p) => {
                at = turned(p);
                out.push(vec![at]);
            }
            Stroke::Line(p) => {
                at = turned(p);
                if let Some(contour) = out.last_mut() {
                    contour.push(at);
                }
            }
            Stroke::Quad(points) | Stroke::Round(points) => {
                let mut args: Vec<Point> = points.clone();
                if matches!(stroke, Stroke::Round(_)) {
                    // it begins half way between two of its points
                    let (Some(&a), Some(&b)) = (args.last(), args.first()) else { continue };
                    let begin = middle(a, b);
                    args.push(begin);
                    at = turned(&begin);
                    out.push(vec![at]);
                }
                for p in &mut args {
                    *p = turned(p);
                }
                let Some(contour) = out.last_mut() else { continue };
                for i in 0..args.len().saturating_sub(1) {
                    let (Some(&p), Some(&q)) = (args.get(i), args.get(i.saturating_add(1))) else { break };
                    let end = if i == args.len().saturating_sub(2) { q } else { middle(p, q) };
                    curve(contour, &mut at, &[p, end]);
                }
            }
            Stroke::Cubic(points) => {
                let args: Vec<Point> = points.iter().map(turned).collect();
                if let Some(contour) = out.last_mut() {
                    curve(contour, &mut at, &args);
                }
            }
        }
    }
    out.into_iter().map(clean).filter(|c| c.len() > 2).collect()
}

/// The pairs of a ring: each point with the one after it.
fn ring(c: &[Point]) -> impl Iterator<Item = (Point, Point)> {
    c.iter().copied().zip(c.iter().copied().cycle().skip(1))
}

fn clean(c: Contour) -> Contour {
    let before = c.last().into_iter().chain(c.iter());
    c.iter().zip(before).filter(|(p, q)| (p.0 - q.0).abs() + (p.1 - q.1).abs() > 0.5).map(|(p, _)| *p).collect()
}

// ------------------------------------------------------------------ what belongs together

fn area(c: &[Point]) -> f64 {
    num::sum(ring(c).map(|(a, b)| a.0 * b.1 - b.0 * a.1)) / 2.0
}

fn inside(p: Point, c: &[Point]) -> bool {
    let (x, y) = p;
    let mut odd = false;
    for ((ax, ay), (bx, by)) in ring(c) {
        if (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax {
            odd = !odd;
        }
    }
    odd
}

/// The first of the largest, as Python's `max` finds it.
fn max_at<T>(items: &[T], key: impl Fn(&T) -> f64) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (at, item) in items.iter().enumerate() {
        let value = key(item);
        if best.is_none_or(|(_, most)| value > most) {
            best = Some((at, value));
        }
    }
    best.map(|(at, _)| at)
}

fn min_at<T>(items: &[T], key: impl Fn(&T) -> f64) -> Option<usize> {
    max_at(items, |item| -key(item))
}

/// What Python's `min` raises over nothing, which a cut that leaves no stroke runs into.
#[derive(Debug, PartialEq, Eq)]
pub struct NothingLeft;

#[derive(Clone, Copy)]
enum Axis {
    X,
    Y,
}

/// One outline with its holes.
struct Blob {
    contours: Vec<Contour>,
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
    w: f64,
    h: f64,
    x: f64,
    y: f64,
}

impl Blob {
    fn new(outer: Contour, holes: Vec<Contour>) -> Self {
        let bounds = |values: &mut dyn Iterator<Item = f64>| {
            let first = values.next().unwrap_or(0.0);
            values.fold((first, first), |(low, high), v| (if v < low { v } else { low }, if v > high { v } else { high }))
        };
        let (x0, x1) = bounds(&mut outer.iter().map(|p| p.0));
        let (y0, y1) = bounds(&mut outer.iter().map(|p| p.1));
        let mut contours = vec![outer];
        contours.extend(holes);
        Self { contours, x0, x1, y0, y1, w: x1 - x0, h: y1 - y0, x: (x0 + x1) / 2.0, y: (y0 + y1) / 2.0 }
    }

    /// What lies on one side of a line across it.
    fn cut(&self, along: Axis, at: f64, side: f64) -> Option<Self> {
        let of = |p: Point| match along {
            Axis::X => p.0,
            Axis::Y => p.1,
        };
        let mut kept = self.contours.iter().filter_map(|c| {
            let mut out = Vec::new();
            for (p, q) in ring(c) {
                let (a, b) = ((of(p) - at) * side, (of(q) - at) * side);
                if a >= 0.0 {
                    out.push(p);
                }
                if a * b < 0.0 {
                    let t = a / (a - b);
                    out.push((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t));
                }
            }
            (out.len() > 2 && area(&out).abs() > 60.0).then_some(out)
        });
        let outer = kept.next()?;
        Some(Self::new(outer, kept.collect()))
    }
}

fn blobs(contours: Vec<Contour>) -> Vec<Blob> {
    let areas: Vec<f64> = contours.iter().map(|c| area(c)).collect();
    let Some(largest) = max_at(&areas, |a| a.abs()) else { return Vec::new() };
    let outside = areas.get(largest).is_some_and(|&a| a > 0.0);
    let mut outer: Vec<(Contour, Vec<Contour>)> = Vec::new();
    let mut inner = Vec::new();
    for (c, a) in contours.into_iter().zip(areas) {
        if (a > 0.0) == outside {
            outer.push((c, Vec::new()));
        } else {
            inner.push(c);
        }
    }
    for mut hole in inner {
        let Some(&first) = hole.first() else { continue };
        let around: Vec<usize> = outer.iter().enumerate().filter(|(_, (c, _))| inside(first, c)).map(|(i, _)| i).collect();
        let smallest = min_at(&around, |&i| outer.get(i).map_or(0.0, |(c, _)| area(c).abs()));
        match smallest.and_then(|at| around.get(at)).and_then(|&i| outer.get_mut(i)) {
            Some((_, holes)) => holes.push(hole),
            // drawn the other way round, but no hole in anything
            None => {
                hole.reverse();
                outer.push((hole, Vec::new()));
            }
        }
    }
    outer.into_iter().filter(|(c, _)| area(c).abs() > 40.0).map(|(c, holes)| Blob::new(c, holes)).collect()
}

// ------------------------------------------------------------------ syllables

/// Number of the first consonant, the vowel, and whether there is a last consonant.
pub fn jamo(code: char) -> Option<(u32, char, bool)> {
    let n = u32::from(code).checked_sub(0xAC00).filter(|&n| n < 11172)?;
    let vowel = VOWELS.chars().nth(usize::try_from(n.checked_rem(588)?.checked_div(28)?).ok()?)?;
    Some((n.checked_div(588)?, vowel, n.checked_rem(28)? > 0))
}

/// The middle of the widest gap between the values within the bounds.
fn gap(values: impl Iterator<Item = f64>, low: f64, high: f64, usual: f64) -> f64 {
    let mut inside = vec![low, high];
    inside.extend(values.filter(|&v| low < v && v < high));
    inside.sort_by(f64::total_cmp);
    let gaps: Vec<(f64, f64)> = inside.iter().copied().zip(inside.iter().copied().skip(1)).collect();
    let widest = max_at(&gaps, |&(a, b)| b - a - 0.4 * ((a + b) / 2.0 - usual).abs());
    widest.and_then(|at| gaps.get(at)).map_or(usual, |&(a, b)| (a + b) / 2.0)
}

fn cut_all(blobs: &[Blob], along: Axis, at: f64, side: f64) -> Vec<Blob> {
    blobs.iter().filter_map(|b| b.cut(along, at, side)).collect()
}

fn extent(blobs: &[Blob], low: impl Fn(&Blob) -> f64, high: impl Fn(&Blob) -> f64) -> Result<(f64, f64), NothingLeft> {
    let lowest = min_at(blobs, &low).and_then(|at| blobs.get(at)).ok_or(NothingLeft)?;
    let highest = max_at(blobs, &high).and_then(|at| blobs.get(at)).ok_or(NothingLeft)?;
    Ok((low(lowest), high(highest)))
}

/// The pieces of a syllable, sorted into its jamo by where they stand in it. Strokes that have grown together are cut.
fn jamo_parts(mut blobs: Vec<Blob>, vowel: char, last: bool) -> Result<Vec<Vec<Blob>>, NothingLeft> {
    let (x0, x1) = extent(&blobs, |b| b.x0, |b| b.x1)?;
    let (y0, y1) = extent(&blobs, |b| b.y0, |b| b.y1)?;
    let w = if 1.0 > x1 - x0 { 1.0 } else { x1 - x0 };
    let h = if 1.0 > y1 - y0 { 1.0 } else { y1 - y0 };
    let across = |x: f64| (x - x0) / w;
    let down = |y: f64| (y - y0) / h;
    let (tall, flat) = (TALL.contains(vowel), FLAT.contains(vowel));
    let mut end: Vec<Blob> = Vec::new();
    if last {
        let line = gap(blobs.iter().map(|b| down(b.y0)), 0.4, 0.78, 0.62);
        let under = blobs.iter().filter(|b| down(b.y0) >= line).count();
        if under == 0 || under == blobs.len() {
            // grown together
            let at = y0 + 0.62 * h;
            end = cut_all(&blobs, Axis::Y, at, 1.0);
            blobs = cut_all(&blobs, Axis::Y, at, -1.0);
        } else {
            (end, blobs) = blobs.into_iter().partition(|b| down(b.y0) >= line);
            // a vowel that lies low
            if flat
                && end.len() > 1
                && let Some(high) = min_at(&end, |b| b.y0)
                && end.get(high).is_some_and(|b| b.w > 0.7 * w && b.h < 0.25 * h)
                && !blobs.iter().any(|b| b.w > 0.7 * w && down(b.y) > 0.4)
            {
                blobs.push(end.remove(high));
            }
        }
    }
    let (top, bottom) = extent(&blobs, |b| b.y0, |b| b.y1)?;
    let (first, second, cut);
    if tall {
        let line = gap(blobs.iter().map(|b| across(b.x)), 0.42, 0.86, 0.66);
        (second, first) = blobs.into_iter().partition(|b| across(b.x) >= line);
        cut = (Axis::X, x0 + 0.62 * w);
    } else if flat {
        let bar = max_at(&blobs, |b| b.w - b.h + 0.4 * b.y).ok_or(NothingLeft)?;
        let bar = blobs.remove(bar);
        let mut rest = blobs;
        if last {
            // a last consonant drawn in several strokes
            let below: Vec<Blob>;
            (below, rest) = rest.into_iter().partition(|b| b.y0 > bar.y0 && b.y > bar.y);
            end.extend(below);
        }
        second = vec![bar];
        first = rest;
        cut = (Axis::Y, top + (if last { 0.6 } else { 0.55 }) * (bottom - top));
    } else {
        // it lies under the consonant and stands beside it
        let tall_enough = 0.4 * (bottom - top);
        let (mut beside, mut rest): (Vec<Blob>, Vec<Blob>) =
            blobs.into_iter().partition(|b| across(b.x) > 0.6 && b.h > tall_enough || across(b.x1) > 0.9);
        if rest.len() > 1
            && let Some(under) = max_at(&rest, |b| b.y + 0.3 * b.w)
        {
            beside.push(rest.remove(under));
        }
        second = beside;
        first = rest;
        cut = (Axis::X, x0 + 0.62 * w);
    }
    let (first, second) = if first.is_empty() || second.is_empty() {
        let (along, at) = cut;
        let whole = if first.is_empty() { second } else { first };
        (cut_all(&whole, along, at, -1.0), cut_all(&whole, along, at, 1.0))
    } else {
        (first, second)
    };
    Ok([first, second, end].into_iter().filter(|p| !p.is_empty()).collect())
}

fn overlap(a: &Blob, b: &Blob) -> bool {
    let (right, left) = (if b.x1 < a.x1 { b.x1 } else { a.x1 }, if b.x0 > a.x0 { b.x0 } else { a.x0 });
    let (low, high) = (if b.y1 < a.y1 { b.y1 } else { a.y1 }, if b.y0 > a.y0 { b.y0 } else { a.y0 });
    right >= left && low >= high
}

fn parts(code: char, blobs: Vec<Blob>) -> Result<Vec<Vec<Blob>>, NothingLeft> {
    if let Some((_, vowel, last)) = jamo(code)
        && !blobs.is_empty()
    {
        return jamo_parts(blobs, vowel, last);
    }
    // outlines that lie over each other are one piece; which outlines, by their places
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (at, b) in blobs.iter().enumerate() {
        let (near, mut far): (Vec<_>, Vec<_>) =
            groups.into_iter().partition(|g| g.iter().any(|&a| blobs.get(a).is_some_and(|a| overlap(a, b))));
        far.push(std::iter::once(at).chain(near.into_iter().flatten()).collect());
        groups = far;
    }
    // the dot of an i is a thing of its own
    if (2..=3).contains(&groups.len()) && u32::from(code) < 0x2000 {
        let size = |g: &[usize]| -num::sum(g.iter().filter_map(|&a| blobs.get(a)).map(|b| b.h * b.w));
        groups.sort_by(|a, b| size(a).total_cmp(&size(b)));
        let mut left: Vec<Option<Blob>> = blobs.into_iter().map(Some).collect();
        return Ok(groups.into_iter().map(|g| g.into_iter().filter_map(|a| left.get_mut(a).and_then(Option::take)).collect()).collect());
    }
    Ok(if blobs.is_empty() { Vec::new() } else { vec![blobs] })
}

fn whole(v: f64) -> i64 {
    i64::try_from(num::round_half_even(v)).unwrap_or(0)
}

/// The convex body around an outline, with few corners.
fn hull(c: &[Point]) -> Vec<(i64, i64)> {
    let mut points: Vec<(i64, i64)> = c.iter().map(|&(x, y)| (whole(x), whole(y))).collect();
    points.sort_unstable();
    points.dedup();
    let turn = |o: (i64, i64), a: (i64, i64), p: (i64, i64)| {
        let (ax, ay) = (a.0.saturating_sub(o.0), a.1.saturating_sub(o.1));
        let (px, py) = (p.0.saturating_sub(o.0), p.1.saturating_sub(o.1));
        ax.saturating_mul(py).saturating_sub(ay.saturating_mul(px))
    };
    let mut half: Vec<(i64, i64)> = Vec::new();
    for back in [false, true] {
        let mut side: Vec<(i64, i64)> = Vec::new();
        for i in 0..points.len() {
            let at = if back { points.len().saturating_sub(1).saturating_sub(i) } else { i };
            let Some(&p) = points.get(at) else { break };
            while let [.., o, a] = side.as_slice()
                && turn(*o, *a, p) <= 0
            {
                side.pop();
            }
            side.push(p);
        }
        side.pop();
        half.extend(side);
    }
    while half.len() > HULL {
        // the corner that says least goes
        let n = half.len();
        let says = |i: usize| {
            let corner = |j: usize| half.get(j.checked_rem(n).unwrap_or(0)).map_or((0.0, 0.0), |&(x, y)| (x as f64, y as f64));
            area(&[corner(i.saturating_add(n).saturating_sub(1)), corner(i), corner(i.saturating_add(1))]).abs()
        };
        let all: Vec<f64> = (0..n).map(says).collect();
        let Some(least) = min_at(&all, |&a| a) else { break };
        half.remove(least);
    }
    half
}

// ------------------------------------------------------------------ a letter

#[derive(Debug, Serialize)]
pub struct Part {
    pub c: Vec<Vec<Vec<i64>>>,
    pub h: Vec<Vec<i64>>,
}

#[derive(Debug, Serialize)]
pub struct Shape {
    pub w: i64,
    pub p: Vec<Part>,
}

/// A letter as shapes, of its advance and its outlines.
pub fn shape(code: char, advance: f64, contours: Vec<Contour>) -> Result<Shape, NothingLeft> {
    let part = |blobs: Vec<Blob>| {
        let c = blobs
            .iter()
            .map(|b| b.contours.iter().map(|c| c.iter().flat_map(|&(x, y)| [whole(x), whole(y)]).collect()).collect())
            .collect();
        let mut largest: Vec<&Blob> = blobs.iter().collect();
        largest.sort_by(|a, b| (-a.w * a.h).total_cmp(&(-b.w * b.h)));
        let h = largest
            .into_iter()
            .take(3)
            .filter_map(|b| b.contours.first())
            .map(|outer| hull(outer).into_iter().flat_map(|(x, y)| [x, y]).collect())
            .collect();
        Part { c, h }
    };
    let p = parts(code, blobs(contours))?.into_iter().map(part).collect();
    Ok(Shape { w: whole(advance), p })
}

#[cfg(test)]
mod tests {
    use super::{Face, faces, weight_of};

    fn weights(spans: &[(i64, i64)]) -> Vec<Face> {
        spans.iter().map(|&weights| Face { weights, file: String::new(), ranges: Vec::new() }).collect()
    }

    /// Sunflower has 300, 500 and 700, and a cue without a weight wants 600: Python walks its set as 700, 300, 500.
    #[test]
    fn of_two_weights_as_near_the_one_python_finds_first_is_taken() {
        assert_eq!(weight_of(&weights(&[(300, 300), (500, 500), (700, 700)]), 600), 700);
        assert_eq!(weight_of(&weights(&[(400, 400), (700, 700)]), 550), 700);
        assert_eq!(weight_of(&weights(&[(300, 300), (500, 500), (700, 700)]), 400), 300);
        assert_eq!(weight_of(&weights(&[(100, 900)]), 950), 900);
    }

    #[test]
    fn a_stylesheet_gives_each_family_its_files_in_order() {
        let css = "@font-face { font-family: 'A B'; font-weight: 100 900; src: url(files/x.woff2) format('woff2'); unicode-range: U+41, U+AC00-D7A3; }\n@font-face{font-family:'A B';src:url('y.woff2')}";
        let Ok(found) = faces(css) else { panic!("not read") };
        let [(family, files)] = found.as_slice() else { panic!("one family") };
        assert_eq!(family, "A B");
        assert_eq!(
            files.iter().map(|f| (f.weights, f.file.as_str())).collect::<Vec<_>>(),
            [((100, 900), "files/x.woff2"), ((400, 400), "y.woff2")]
        );
        assert!(files.first().is_some_and(|f| f.holds(400, '가') && !f.holds(400, 'B')));
        assert!(faces("@font-face{font-family:x}").is_err());
    }
}
