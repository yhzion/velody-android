//! Everybody in a video of a group, and what the camera did meanwhile: what `backend/stage/group_watch.py` works out. The video,
//! `OpenCV` and the models are the caller's (`velody-work`, `dance/group.rs`).
//!
//! Sizes are (lines, columns) of a picture; boxes are x0 y0 x1 y1 in pixels. Who is who is told by place, pace and clothes. Faces
//! tell nothing here, and the points of their outlines are not kept. After a cut everybody is somebody new, for nothing in the
//! pictures proves who they are; so is whoever comes out from behind another one who is dressed alike when it could be either.

use crate::np::N;
use crate::py::num::to_f32;
use crate::series::{self, Fault, clip, interp, maximum, median, place_of, py_max, py_min};
use crate::watch::{self, alike, long2};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Seek, SeekFrom};

/// People in one picture, the tallest first: beyond them stands the audience.
pub const MOST: usize = 20;
/// Points of one body.
pub const POINTS: usize = 133;
/// The points of the outline of a face, from and till.
pub const FACE: (usize, usize) = (23, 91);
/// A point below this was not seen (`skeleton.py`); `float32`, as the scores are.
const CLEAR: f32 = 0.3;

// ------------------------------------------------------------------ the camera

/// Lines of the pictures the camera is read from.
pub const LINES: f64 = 360.0;
/// Rows and columns of fields; every field has one vote, however much a wall of lights glitters in it.
pub const GRID: (usize, usize) = (3, 4);
/// Points looked for in every field.
pub const OF_FIELD: usize = 20;
/// Corners weaker than this are the noise of a bare wall.
pub const BARE: f64 = 2e-4;
/// Pixels a point may be away from where the camera would have put it.
const LOOSE: f64 = 0.6;
/// Points that agree: fewer prove nothing, more prove no more.
const FEW: usize = 8;
const ENOUGH: f64 = 20.0;
/// A camera less sure than this is not told at all.
const FAINT: f64 = 0.2;
/// And one as sure as this has seen the same place in both pictures.
pub const SURE: f64 = 0.6;

/// A point of a picture as a complex number: a shift, growth and turn is then a product and a sum. Sums and quotients as `numpy`
/// does them.
#[derive(Clone, Copy, Debug, Default)]
pub struct C {
    re: f64,
    im: f64,
}

impl C {
    const ONE: C = C { re: 1.0, im: 0.0 };

    fn new(re: f64, im: f64) -> C {
        C { re, im }
    }

    fn plus(self, o: C) -> C {
        C::new(self.re + o.re, self.im + o.im)
    }

    fn minus(self, o: C) -> C {
        C::new(self.re - o.re, self.im - o.im)
    }

    fn times(self, o: C) -> C {
        C::new(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }

    /// The product as `numpy` multiplies arrays: each part with one product fused into the sum.
    fn each(self, o: C) -> C {
        C::new(self.re.mul_add(o.re, -(self.im * o.im)), self.re.mul_add(o.im, self.im * o.re))
    }

    /// Smith's way, which `numpy` takes.
    fn over(self, o: C) -> C {
        if o.re.abs() >= o.im.abs() {
            if o.re == 0.0 && o.im == 0.0 {
                return C::new(self.re / o.re.abs(), self.im / o.im.abs());
            }
            let ratio = o.im / o.re;
            let scale = 1.0 / (o.re + o.im * ratio);
            C::new((self.re + self.im * ratio) * scale, (self.im - self.re * ratio) * scale)
        } else {
            let ratio = o.re / o.im;
            let scale = 1.0 / (o.im + o.re * ratio);
            C::new((self.re * ratio + self.im) * scale, (self.im * ratio - self.re) * scale)
        }
    }

    fn long(self) -> f64 {
        self.re.hypot(self.im)
    }
}

/// `np.random.default_rng(0)`: `PCG64` as the seed 0 sets it, and `integers` below a bound that fits in 32 bits.
struct Dice {
    state: u128,
    half: Option<u32>,
}

impl Dice {
    fn new() -> Dice {
        Dice { state: 35_399_562_948_360_463_058_890_781_895_381_311_971, half: None }
    }

    fn word(&mut self) -> u32 {
        if let Some(half) = self.half.take() {
            return half;
        }
        self.state = self
            .state
            .wrapping_mul(0x2360_ed05_1fc6_5da4_4385_df64_9fcc_f645)
            .wrapping_add(87_136_372_517_582_989_555_478_159_403_783_844_777);
        let high = low64(self.state >> 64);
        let mixed = (high ^ low64(self.state)).rotate_right(low32(self.state >> 122));
        self.half = Some(low32(u128::from(mixed >> 32)));
        low32(u128::from(mixed))
    }

    /// Lemire's way. `bound` is at least 1.
    fn below(&mut self, bound: u32) -> usize {
        let mut wide = u64::from(self.word()).wrapping_mul(u64::from(bound));
        if low32(u128::from(wide)) < bound {
            let least = u32::MAX.saturating_sub(bound.saturating_sub(1)).checked_rem(bound).unwrap_or(0);
            while low32(u128::from(wide)) < least {
                wide = u64::from(self.word()).wrapping_mul(u64::from(bound));
            }
        }
        usize::try_from(wide >> 32).unwrap_or(0)
    }
}

fn low64(x: u128) -> u64 {
    u64::try_from(x & u128::from(u64::MAX)).unwrap_or(0)
}

fn low32(x: u128) -> u32 {
    u32::try_from(x & u128::from(u32::MAX)).unwrap_or(0)
}

/// The field, of `count` side by side, in which `x` of `0..wide` lies; `astype(int)` of what is no number is the least there is.
fn field(x: f64, wide: f64, count: usize) -> usize {
    let at = x / wide * count as f64;
    let whole = crate::py::num::trunc(at).ok().and_then(|x| i64::try_from(x).ok()).unwrap_or(i64::MIN);
    usize::try_from(whole.max(0)).unwrap_or(0).min(count.saturating_sub(1))
}

/// The one shift, growth and turn that takes most fields of the picture from points `a` to points `b` (NaN: lost), and how sure
/// it is: `[to the right, down]` in shares of the picture at its middle, the logarithm of the growth, radians. A field whose
/// points are lost votes against it.
#[must_use]
pub fn lens(a: &[[f64; 2]], b: &[[f64; 2]], (h, w): (usize, usize)) -> ([f64; 4], f64) {
    let nothing = ([0.0; 4], 0.0);
    let (h, w) = (h as f64, w as f64);
    let there: Vec<usize> = b.iter().enumerate().filter(|(_, p)| p[0].is_finite() && p[1].is_finite()).map(|(i, _)| i).collect();
    if there.len() < FEW {
        return nothing;
    }
    let fields: Vec<usize> =
        a.iter().map(|p| field(p[1], h, GRID.0).saturating_mul(GRID.1).saturating_add(field(p[0], w, GRID.1))).collect();
    let mut count = [0_usize; GRID.0 * GRID.1];
    for &f in &fields {
        if let Some(of) = count.get_mut(f) {
            *of = of.saturating_add(1);
        }
    }
    // one or two points are no whole field
    let all: Vec<f64> = fields.iter().map(|&f| 1.0 / maximum(count.get(f).copied().unwrap_or(0) as f64, 3.0)).collect();
    let total = series::sum(&all);
    let vote: Vec<f64> = there.iter().filter_map(|&k| all.get(k).map(|v| v / total)).collect();
    let fields: Vec<usize> = there.iter().filter_map(|&k| fields.get(k).copied()).collect();
    let centred =
        |v: &[[f64; 2]]| -> Vec<C> { there.iter().filter_map(|&k| v.get(k)).map(|p| C::new(p[0] - w / 2.0, p[1] - h / 2.0)).collect() };
    let (p, q) = (centred(a), centred(b));
    let point = |v: &[C], i: usize| v.get(i).copied().unwrap_or_default();
    let mut dice = Dice::new();
    let bound = u32::try_from(p.len()).unwrap_or(u32::MAX);
    let first: Vec<usize> = (0..200).map(|_| dice.below(bound)).collect();
    let second: Vec<usize> = (0..200).map(|_| dice.below(bound)).collect();
    // the movements that two points far apart agree on, and that are sane in one picture
    let mut tried: Vec<(C, C)> = Vec::new();
    for (i, j) in first.into_iter().zip(second) {
        let apart = point(&p, i).minus(point(&p, j));
        if apart.long() > 0.1 * w {
            let s = point(&q, i).minus(point(&q, j)).over(apart);
            if (s.long() - 1.0).abs() < 0.2 && s.im.abs() < 0.2 {
                tried.push((s, point(&q, i).minus(s.each(point(&p, i)))));
            }
        }
    }
    let off = |s: C, t: C, k: usize| s.each(point(&p, k)).plus(t).minus(point(&q, k)).long();
    let mut row = vec![0.0; p.len()];
    let worth: Vec<f64> = tried
        .iter()
        .map(|&(s, t)| {
            for (k, (place, vote)) in row.iter_mut().zip(&vote).enumerate() {
                *place = maximum(0.0, 1.0 - off(s, t, k) / LOOSE) * vote;
            }
            series::sum(&row)
        })
        .collect();
    let Some(&(mut s, mut t)) = series::argmax(&worth).and_then(|best| tried.get(best)) else { return nothing };
    let mut on: Vec<usize> = Vec::new();
    for _ in 0..3 {
        on = (0..p.len()).filter(|&k| off(s, t, k) < LOOSE).collect();
        if on.len() < FEW {
            return nothing;
        }
        let v: Vec<f64> = on.iter().filter_map(|&k| vote.get(k).copied()).collect();
        let all = series::sum(&v);
        let v: Vec<f64> = v.into_iter().map(|v| v / all).collect();
        let weighed = |of: &[C]| {
            on.iter().zip(&v).fold(C::default(), |sum, (&k, &v)| {
                let z = point(of, k);
                sum.plus(C::new(v * z.re, v * z.im))
            })
        };
        let (p0, q0) = (weighed(&p), weighed(&q));
        let (mut top, mut low) = (C::default(), 0.0);
        for (&k, &v) in on.iter().zip(&v) {
            let (from, to) = (point(&p, k).minus(p0), point(&q, k).minus(q0));
            top = top.plus(C::new(v * from.re, -v * from.im).times(to));
            let long = from.long();
            low += v * (long * long);
        }
        s = top.over(C::new(low, 0.0));
        t = q0.minus(s.times(p0));
    }
    let agree = series::sum(&on.iter().filter_map(|&k| vote.get(k).copied()).collect::<Vec<_>>());
    let seen: BTreeSet<usize> = on.iter().filter_map(|&k| fields.get(k).copied()).collect();
    let score =
        clip((agree - 0.35) / 0.35, 0.0, 1.0) * py_min(1.0, on.len() as f64 / ENOUGH) * py_min(1.0, (seen.len() as f64 - 1.0) / 4.0);
    if score < FAINT {
        return nothing;
    }
    ([t.re / w, t.im / h, s.long().ln(), s.im.atan2(s.re)], score)
}

/// Where somebody is: `float32`, as the finder of people tells it.
pub type Boxed = [f32; 4];

/// One look at the people of a picture.
#[derive(Clone, Debug, Default)]
pub struct Look {
    pub frame: usize,
    pub boxes: Vec<Boxed>,
    /// What each of them wears.
    pub worn: Vec<Vec<f32>>,
}

fn middle([x0, y0, x1, y1]: [f64; 4]) -> [f64; 2] {
    [(x0 + x1) / 2.0, (y0 + y1) / 2.0]
}

fn middle32([x0, y0, x1, y1]: Boxed) -> [f32; 2] {
    [(x0 + x1) / 2.0, (y0 + y1) / 2.0]
}

fn gap(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn at<T: Copy + Default>(of: &[T], i: usize) -> T {
    of.get(i).copied().unwrap_or_default()
}

/// Where all behind them slides and two or more people stay where they are on the screen, it is a wall of lights that moves, or a
/// camera that goes along with them. The pictures do not say which, so it counts as unsure.
#[must_use]
pub fn doubted(looks: &[Look], shot: &[i32], flow: &[[f64; 4]], score: &[f64], (h, w): (usize, usize)) -> Vec<f64> {
    let mut score = score.to_vec();
    for (one, other) in looks.iter().zip(looks.iter().skip(1)) {
        let (a, b) = (one.frame, other.frame);
        if shot.get(a) != shot.get(b) || one.boxes.len().min(other.boxes.len()) < 2 {
            continue;
        }
        let since = flow.get(a.saturating_add(1)..b.saturating_add(1).min(flow.len())).unwrap_or_default();
        let moved = since.iter().fold([0.0, 0.0], |sum, f| [sum[0] + f[0], sum[1] + f[1]]);
        let slid = long2([moved[0] * w as f64, moved[1] * h as f64]);
        if slid > 0.01 * w as f64 {
            let mut went: Vec<f64> = one
                .boxes
                .iter()
                .map(|&a| {
                    let [x0, y0] = middle32(a);
                    let far = other.boxes.iter().map(|&b| {
                        let [x, y] = middle32(b);
                        let (x, y) = (x - x0, y - y0);
                        f64::from((x * x + y * y).sqrt())
                    });
                    far.fold(f64::INFINITY, series::minimum)
                })
                .collect();
            if f64::from(to_f32(median(&mut went))) < 0.3 * slid {
                let till = b.saturating_add(1).min(score.len());
                for v in score.get_mut(a.saturating_add(1)..till).unwrap_or_default() {
                    *v = series::minimum(*v, 0.35);
                }
            }
        }
    }
    score
}

// ------------------------------------------------------------------ cuts

/// How unlike two stamps are at least, on both sides of a cut; 0.56 is chance.
const CUT: f64 = 0.3;
/// NumPy compares `least` in float64, but the dissolve's `unlike` array in float32.
const DISSOLVE_CUT: f32 = 0.3;
/// Pictures on both sides that must all be unlike: a flash of up to three is no cut.
const HOLD: usize = 4;

/// `np.add.reduce` of a line of `float32`: in halves, and eight sums side by side.
fn sum32(v: &[f32]) -> f32 {
    if v.len() < 8 {
        return v.iter().fold(0.0, |sum, x| sum + x);
    }
    if v.len() > 128 {
        let (left, right) = v.split_at((v.len() >> 1) & !7);
        return sum32(left) + sum32(right);
    }
    let (eights, rest) = v.as_chunks::<8>();
    let mut sums = [0.0_f32; 8];
    for eight in eights {
        for (sum, x) in sums.iter_mut().zip(eight) {
            *sum += x;
        }
    }
    let [a, b, c, d, e, f, g, h] = sums;
    rest.iter().fold(((a + b) + (c + d)) + ((e + f) + (g + h)), |sum, x| sum + x)
}

fn mean32(v: &[f32]) -> f32 {
    sum32(v) / v.len() as f32
}

/// The number of the shot of every picture, and which pictures are two at once, where one shot melts into the next. `stamps` holds
/// the `n` stamps one after the other, three colours a point; `sure` is the camera's score: who has seen the same place in both
/// pictures has seen a light go on, not a cut. A slow change of all the light looks like melting, and is taken for it: people are
/// then somebody new without need, which is better than the other way round.
pub fn shots(stamps: &[u8], n: usize, sure: &[f64]) -> Result<(Vec<i32>, Vec<bool>), Fault> {
    // no picture cannot be shaped into points of three colours
    let wide = stamps.len().checked_div(n).ok_or(Fault::Value)?;
    let mut x: Vec<f32> = stamps.iter().map(|&v| f32::from(v)).collect();
    let mut spread = Vec::with_capacity(n);
    let mut off = vec![0.0_f32; wide];
    for stamp in x.chunks_exact_mut(wide.max(1)) {
        let points = stamp.as_chunks::<3>().0.len() as f32;
        let sums = stamp.as_chunks::<3>().0.iter().fold([0.0_f32; 3], |s, p| [s[0] + p[0], s[1] + p[1], s[2] + p[2]]);
        for p in stamp.as_chunks_mut::<3>().0 {
            p.iter_mut().zip(sums).for_each(|(v, sum)| *v -= sum / points);
        }
        let mean = mean32(stamp);
        off.iter_mut().zip(stamp.iter()).for_each(|(d, v)| *d = (v - mean) * (v - mean));
        spread.push(mean32(&off).sqrt());
    }
    let row = |i: usize| x.get(i.saturating_mul(wide)..i.saturating_add(1).saturating_mul(wide)).unwrap_or_default();
    let mut scratch = vec![0.0_f32; wide];
    let mut unlike = |lag: usize| -> Vec<f32> {
        (lag..n)
            .map(|i| {
                let before = i.saturating_sub(lag);
                scratch.iter_mut().zip(row(i).iter().zip(row(before))).for_each(|(d, (a, b))| *d = (a - b).abs());
                mean32(&scratch) / (at(&spread, i) + at(&spread, before) + 8.0)
            })
            .collect()
    };
    let far: Vec<Vec<f32>> = (1..n.min(2 * HOLD)).map(&mut unlike).collect();
    let mut least = vec![f64::INFINITY; n];
    if let Some(first) = least.first_mut() {
        *first = 0.0;
    }
    for back in 1..=HOLD {
        for on in 0..HOLD {
            // `far[lag - 1][i - back]` is how unlike `i - back` and `i + on` are.
            let Some(unlike) = back.saturating_add(on).checked_sub(1).and_then(|lag| far.get(lag)) else { continue };
            for i in back..n.saturating_sub(on) {
                if let (Some(least), Some(&v)) = (least.get_mut(i), unlike.get(i.saturating_sub(back))) {
                    *least = series::minimum(*least, f64::from(v));
                }
            }
        }
    }
    let step: Vec<f64> = std::iter::once(0.0).chain(far.first().into_iter().flatten().map(|&v| f64::from(v))).collect();
    let mut starts: Vec<usize> = Vec::new();
    for i in 0..n {
        if !(at(&least, i) > CUT && at(sure, i) < SURE) {
            continue;
        }
        let before = step.get(i.saturating_sub(8).max(1)..i).unwrap_or_default();
        let after = step.get(i.saturating_add(1)..n.min(i.saturating_add(9))).unwrap_or_default();
        let mut around: Vec<f64> = before.iter().chain(after).copied().collect();
        // in a whip of the camera all pictures are unlike
        if around.is_empty() || at(&step, i) > 2.5 * median(&mut around) {
            starts.push(i);
        }
    }
    let mut melting = vec![false; n];
    for wide_of in [1_usize, 4, 10] {
        let both = wide_of.saturating_mul(2);
        if n <= both {
            break;
        }
        let ends = unlike(both);
        let mut at_melting: Vec<usize> = Vec::new();
        let mut between = vec![0.0_f32; wide];
        let mut change = vec![0.0_f32; wide];
        let mut scratch = vec![0.0_f32; wide];
        for i in 0..n.saturating_sub(both) {
            if !(ends.get(i).is_some_and(|&v| v > DISSOLVE_CUT)) {
                continue;
            }
            let (a, m, b) = (row(i), row(i.saturating_add(wide_of)), row(i.saturating_add(both)));
            between.iter_mut().zip(m.iter().zip(a)).for_each(|(d, (m, a))| *d = m - a);
            change.iter_mut().zip(b.iter().zip(a)).for_each(|(d, (b, a))| *d = b - a);
            scratch.iter_mut().zip(&change).for_each(|(d, c)| *d = c * c);
            let whole = sum32(&scratch).max(1e-6);
            scratch.iter_mut().zip(between.iter().zip(&change)).for_each(|(d, (m, c))| *d = m * c);
            let part = sum32(&scratch) / whole;
            // what is in the middle one and in neither of the others
            scratch.iter_mut().zip(between.iter().zip(&change)).for_each(|(d, (m, c))| {
                let left = m - part * c;
                *d = left * left;
            });
            let rest = sum32(&scratch) / whole;
            if (part - 0.5).abs() < 0.2 && rest < 0.06 {
                at_melting.push(i.saturating_add(wide_of));
            }
        }
        for run in at_melting.chunk_by(|a, b| b.saturating_sub(*a) <= 1) {
            let i = at(run, run.len() >> 1);
            if starts.iter().all(|&s| i.abs_diff(s) > both) {
                starts.push(i);
            }
            let from = at(run, 0).saturating_sub(wide_of);
            let till = run.last().copied().unwrap_or(0).saturating_add(wide_of).saturating_add(1).min(n);
            melting.get_mut(from..till).unwrap_or_default().fill(true);
        }
    }
    let starts: BTreeSet<usize> = starts.into_iter().collect();
    let mut number = 0_i32;
    let shot = (0..n)
        .map(|i| {
            if starts.contains(&i) {
                number = number.saturating_add(1);
            }
            number
        })
        .collect();
    Ok((shot, melting))
}

// ------------------------------------------------------------------ who is who

/// Clothes that do not tell two people apart.
const ALIKE: f32 = 0.8;
/// Looks behind somebody after which nobody knows any more where one was going.
const LONG: usize = 5;

/// What takes the points of every picture (from its middle) to where they would be in the first of the shot: a factor and a
/// shift. An unsure camera has stood still.
#[must_use]
pub fn steady(flow: &[[f64; 4]], score: &[f64], shot: &[i32], (h, w): (usize, usize)) -> (Vec<C>, Vec<C>) {
    let (mut grow, mut shift) = (vec![C::ONE; shot.len()], vec![C::default(); shot.len()]);
    for i in 1..shot.len() {
        let before = i.saturating_sub(1);
        if shot.get(i) != shot.get(before) {
            continue;
        }
        let (mut factor, mut moved) = (at(&grow, before), at(&shift, before));
        let f = at(flow, i);
        if at(score, i) >= SURE {
            let size = f[2].exp();
            let s = C::new(size * f[3].cos(), size * f[3].sin());
            factor = factor.over(s);
            moved = moved.minus(factor.times(C::new(f[0] * w as f64, f[1] * h as f64)));
        }
        if let (Some(g), Some(m)) = (grow.get_mut(i), shift.get_mut(i)) {
            (*g, *m) = (factor, moved);
        }
    }
    (grow, shift)
}

impl C {
    /// The two numbers, `real` first.
    #[must_use]
    pub fn parts(self) -> [f64; 2] {
        [self.re, self.im]
    }
}

/// `boxes` where the camera has not moved.
#[must_use]
pub fn laid(boxes: &[Boxed], grow: C, shift: C, (h, w): (usize, usize)) -> Vec<[f64; 4]> {
    let long = grow.long();
    boxes
        .iter()
        .map(|&b| {
            let [x, y] = middle32(b).map(f64::from);
            let place = C::new(x - w as f64 / 2.0, y - h as f64 / 2.0).each(grow).plus(shift);
            let half = [(b[2] - b[0]) / 2.0, (b[3] - b[1]) / 2.0].map(|half| f64::from(half) * long);
            [place.re - half[0], place.im - half[1], place.re + half[0], place.im + half[1]]
        })
        .collect()
}

/// One person's way through the looks of a shot.
struct Way {
    at: Vec<usize>,
    boxes: Vec<[f64; 4]>,
    worn: Vec<f32>,
}

impl Way {
    fn found(&self, k: usize) -> [f64; 4] {
        at(&self.boxes, k)
    }

    fn look(&self, k: usize) -> f64 {
        at(&self.at, k) as f64
    }

    /// Where they would be at look `until` had they gone on as before look `k`.
    fn going(&self, k: usize, until: usize) -> [f64; 2] {
        let j = k.saturating_sub(3);
        let (here, before) = (middle(self.found(k)), middle(self.found(j)));
        let long = py_max(1.0, self.look(k) - self.look(j));
        let since = until as f64 - self.look(k);
        [here[0] + (here[0] - before[0]) / long * since, here[1] + (here[1] - before[1]) / long * since]
    }

    /// Where they were at look `i`, on a straight line.
    fn lay(&self, looks: &[f64], i: f64) -> [f64; 4] {
        std::array::from_fn(|c| interp(i, looks, &self.boxes.iter().map(|b| b.get(c).copied().unwrap_or_default()).collect::<Vec<_>>()))
    }
}

/// The ways of one shot, each cut in two where its owner came out from behind somebody dressed alike and it may as well be the
/// other one: both had to go on about as they went for the ways to be believed.
fn parted(own: &[Way]) -> Vec<(Vec<usize>, Vec<[f64; 4]>)> {
    let mut split: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); own.len()];
    let long = |v: [f64; 2]| long2(v);
    for (a, one) in own.iter().enumerate() {
        for k in 0..one.at.len().saturating_sub(1) {
            let next = k.saturating_add(1);
            let (gone, came) = (at(&one.at, k), at(&one.at, next));
            if came.saturating_sub(gone) <= 1 {
                continue;
            }
            for (b, other) in own.iter().enumerate() {
                let first = at(&other.at, 0);
                let last = other.at.last().copied().unwrap_or_default();
                if a == b || first > gone || last < came || alike(&one.worn, &other.worn) < ALIKE {
                    continue;
                }
                let looks: Vec<f64> = other.at.iter().map(|&i| i as f64).collect();
                let (before, after) = (other.lay(&looks, gone as f64), other.lay(&looks, came as f64));
                if watch::near(one.found(k), before) == 0.0 && watch::near(one.found(next), after) == 0.0 {
                    continue; // it was something else that hid them
                }
                let stood = place_of(&looks, gone as f64, true).saturating_sub(1);
                let (a0, b0) = (one.going(k, came), other.going(stood, came));
                let (a1, b1) = (middle(one.found(next)), middle(after));
                let keep = long(gap(a0, a1)) + long(gap(b0, b1));
                let swap = long(gap(a0, b1)) + long(gap(b0, a1));
                if came.saturating_sub(gone) > LONG || swap < 1.5 * keep {
                    if let Some(cuts) = split.get_mut(a) {
                        cuts.insert(next);
                    }
                    let resumed = place_of(&looks, came as f64, false);
                    if let Some(cuts) = split.get_mut(b) {
                        cuts.insert(resumed);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for (way, cuts) in own.iter().zip(split) {
        let mut from = 0;
        for till in cuts.into_iter().chain([way.at.len()]) {
            // Python's slice of a list: what lies outside is empty.
            let piece = from.min(way.at.len())..till.min(way.at.len()).max(from.min(way.at.len()));
            out.push((way.at.get(piece.clone()).unwrap_or_default().to_vec(), way.boxes.get(piece).unwrap_or_default().to_vec()));
            from = till;
        }
    }
    out
}

/// The sum of how far the sides of two boxes are apart.
fn astray(a: [f64; 4], b: [f64; 4]) -> f64 {
    a.iter().zip(b).fold(0.0, |sum, (a, b)| sum + (a - b).abs())
}

/// (track, box) of everybody in every picture. Between two looks one after the other they move on a straight line; beside a look
/// at which they were not seen only the very next picture is theirs.
#[must_use]
pub fn ways(looks: &[Look], shot: &[i32], flow: &[[f64; 4]], score: &[f64], size: (usize, usize)) -> BTreeMap<usize, Vec<(i64, Boxed)>> {
    let mut who: BTreeMap<usize, Vec<(i64, Boxed)>> = BTreeMap::new();
    let (grow, shift) = steady(flow, score, shot, size);
    let mut track = 0_i64;
    let shots = shot.last().copied().unwrap_or(-1);
    for s in 0..=shots {
        let here: Vec<&Look> = looks.iter().filter(|look| shot.get(look.frame) == Some(&s)).collect();
        let (Some(first), Some(last)) = (shot.iter().position(|&x| x == s), shot.iter().rposition(|&x| x == s)) else {
            continue;
        };
        if here.is_empty() {
            continue;
        }
        let still: Vec<Vec<[f64; 4]>> =
            here.iter().map(|look| laid(&look.boxes, at_or(&grow, look.frame, C::ONE), at(&shift, look.frame), size)).collect();
        let seen: Vec<watch::Seen<'_>> = still.iter().zip(&here).map(|(boxes, look)| (boxes.as_slice(), look.worn.as_slice())).collect();
        let own: Vec<Way> = watch::follow(&seen, false).into_iter().map(|t| Way { at: t.at, boxes: t.boxes, worn: t.worn }).collect();
        for (times, places) in parted(&own) {
            // seen once or twice where one could have been seen more often: a poster, a shadow
            if times.len() < here.len().min(3) {
                continue;
            }
            track = track.saturating_add(1);
            let boxes: Vec<Boxed> = times
                .iter()
                .zip(&places)
                .map(|(&i, &place)| {
                    let far: Vec<f64> = still.get(i).into_iter().flatten().map(|&b| -astray(b, place)).collect();
                    let nearest = series::argmax(&far).unwrap_or(0);
                    here.get(i).and_then(|look| look.boxes.get(nearest)).copied().unwrap_or_default()
                })
                .collect();
            for (k, (&i, &found)) in times.iter().zip(&boxes).enumerate() {
                let n = here.get(i).map_or(0, |look| look.frame);
                let came = k > 0 && times.get(k.saturating_sub(1)).copied() == i.checked_sub(1);
                let goes = times.get(k.saturating_add(1)) == Some(&i.saturating_add(1));
                let from = if came {
                    n
                } else if i == 0 {
                    first
                } else {
                    n.saturating_sub(1)
                };
                let till = if goes {
                    here.get(i.saturating_add(1)).map_or(0, |look| look.frame).saturating_sub(1)
                } else if i == here.len().saturating_sub(1) {
                    last
                } else {
                    n.saturating_add(1)
                };
                let onto = at(&boxes, k.saturating_add(1));
                for m in from..=till {
                    let mut there = found;
                    if goes && m > n {
                        let (done, all) = (m.saturating_sub(n) as f32, (till.saturating_add(1).saturating_sub(n)) as f32);
                        there.iter_mut().zip(onto).for_each(|(a, b)| *a += (b - *a) * done / all);
                    }
                    who.entry(m).or_default().push((track, there));
                }
            }
        }
    }
    who
}

fn at_or<T: Copy>(of: &[T], i: usize, or: T) -> T {
    of.get(i).copied().unwrap_or(or)
}

// ------------------------------------------------------------------ the bodies

/// The scores of all people of one picture, 0 for what is no measurement of them, and who of them was seen at all. The reader of
/// bodies takes the one in front for the one behind when their boxes lie over each other: a body read twice belongs to the box
/// that fits it.
#[must_use]
pub fn measured(
    xy: &[[[f64; 2]; POINTS]],
    score: &[[f32; POINTS]],
    boxes: &[Boxed],
    (h, w): (usize, usize),
) -> (Vec<[f32; POINTS]>, Vec<bool>) {
    let (h, w) = (h as f64, w as f64);
    let mut score: Vec<[f32; POINTS]> = score
        .iter()
        .zip(xy)
        .map(|(score, xy)| {
            let mut out = [0.0_f32; POINTS];
            for (k, ((out, &s), p)) in out.iter_mut().zip(score).zip(xy).enumerate() {
                let inside = s >= CLEAR && p[0] >= 0.0 && p[1] >= 0.0 && p[0] < w && p[1] < h;
                if inside && !(FACE.0..FACE.1).contains(&k) {
                    *out = s.min(1.0);
                }
            }
            out
        })
        .collect();
    let single = |b: Boxed| b.map(|v| N::single(f64::from(v)));
    let body = |s: &[f32; POINTS]| -> [bool; 17] { std::array::from_fn(|k| s.get(k).is_some_and(|&v| v > 0.0)) };
    let count = |seen: &[bool; 17]| seen.iter().filter(|&&v| v).count();
    let seen: Vec<[bool; 17]> = score.iter().map(body).collect();
    let mut own: Vec<bool> = seen.iter().map(|s| count(s) >= 5).collect();
    let tall: Vec<f32> = boxes.iter().map(|b| b[3] - b[1]).collect();
    let fit: Vec<f64> = (0..boxes.len())
        .map(|k| {
            if !at(&own, k) {
                return f64::INFINITY;
            }
            let (Some(points), Some(seen)) = (xy.get(k), seen.get(k)) else { return f64::INFINITY };
            let mid: [f64; 2] = std::array::from_fn(|c| {
                let mut line: Vec<f64> =
                    points.iter().zip(seen).filter(|(_, s)| **s).map(|(p, _)| p.get(c).copied().unwrap_or(f64::NAN)).collect();
                median(&mut line)
            });
            long2(gap(mid, middle32(at(boxes, k)).map(f64::from))) / f64::from(at(&tall, k))
        })
        .collect();
    for a in 0..boxes.len() {
        for b in a.saturating_add(1)..boxes.len() {
            if !(at(&own, a) && at(&own, b)) || watch::overlap(single(at(boxes, a)), single(at(boxes, b))) < 0.05 {
                continue;
            }
            let (Some(one), Some(other), Some(first), Some(second)) = (xy.get(a), xy.get(b), score.get(a), score.get(b)) else {
                continue;
            };
            let close = f64::from(0.03 * at(&tall, a).min(at(&tall, b)));
            let same: [bool; POINTS] = std::array::from_fn(|k| {
                let [x, y] = gap(at_or(one, k, [0.0; 2]), at_or(other, k, [0.0; 2]));
                (x * x + y * y).sqrt() < close && at(first, k) > 0.0 && at(second, k) > 0.0
            });
            let shared = same.iter().take(17).filter(|&&v| v).count();
            let fewer = seen.get(a).map_or(0, count).min(seen.get(b).map_or(0, count));
            if shared as f64 >= py_max(4.0, 0.5 * fewer as f64) {
                let worse = if at(&fit, a) > at(&fit, b) { a } else { b };
                if let Some(v) = own.get_mut(worse) {
                    *v = false;
                }
            } else {
                // who stands higher in the picture stands behind
                let behind = if at(boxes, a)[3] < at(boxes, b)[3] { a } else { b };
                if let Some(row) = score.get_mut(behind) {
                    row.iter_mut().zip(same).filter(|(_, same)| *same).for_each(|(v, _)| *v = 0.0);
                }
            }
        }
    }
    for (own, score) in own.iter_mut().zip(&score) {
        *own = *own && count(&body(score)) >= 5;
    }
    (score, own)
}

// ------------------------------------------------------------------ what may be opened

/// One of these begins every mp4 and mov.
const FIRST: [&[u8; 4]; 7] = [b"ftyp", b"moov", b"mdat", b"free", b"skip", b"wide", b"pnot"];
/// To the table of the files that the pictures lie in.
const LEADS: [&[u8; 4]; 5] = [b"moov", b"trak", b"mdia", b"minf", b"dinf"];

/// Why a video is not opened.
#[derive(Debug)]
pub enum Unfit {
    /// Python's `ValueError`, with its words.
    Told(&'static str),
    Read(io::Error),
}

impl From<io::Error> for Unfit {
    fn from(wrong: io::Error) -> Self {
        Self::Read(wrong)
    }
}

/// As much of `to` as there is from here on.
fn read(file: &mut impl Read, to: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while let Some(rest) = to.get_mut(got..).filter(|rest| !rest.is_empty()) {
        match file.read(rest) {
            Ok(0) => break,
            Ok(n) => got = got.saturating_add(n),
            Err(why) if why.kind() == io::ErrorKind::Interrupted => {}
            Err(why) => return Err(why),
        }
    }
    Ok(got)
}

fn number(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |all, &b| (all << 8) | u64::from(b))
}

/// A box of an mp4 or mov: its kind, where its inside begins, and where it ends.
struct Box4 {
    kind: [u8; 4],
    begin: u64,
    end: u64,
}

/// The box at `from`, of what ends at `end`.
fn box_at(file: &mut (impl Read + Seek), from: u64, end: u64) -> Result<Box4, Unfit> {
    file.seek(SeekFrom::Start(from))?;
    let mut head = [0; 16];
    let got = read(file, &mut head)?;
    let head = head.get(..got).unwrap_or_default();
    let mut long = number(head.get(..4).unwrap_or(head));
    let mut begin = from.saturating_add(8);
    if long == 1 {
        long = number(head.get(8..).unwrap_or_default());
        begin = from.saturating_add(16);
    } else if long == 0 {
        long = end.saturating_sub(from);
    }
    let till = from.checked_add(long).filter(|&till| begin <= till && till <= end);
    let till = till.ok_or(Unfit::Told("this video is broken off"))?;
    let mut kind = [0; 4];
    kind.iter_mut().zip(head.get(4..).unwrap_or_default()).for_each(|(to, &b)| *to = b);
    Ok(Box4 { kind, begin, end: till })
}

/// Goes through what lies one after the other from `at` to `end`.
fn boxes<F: Read + Seek>(
    file: &mut F,
    mut at: u64,
    end: u64,
    each: &mut impl FnMut(&mut F, Box4) -> Result<(), Unfit>,
) -> Result<(), Unfit> {
    while at.saturating_add(8) <= end {
        let found = box_at(file, at, end)?;
        at = found.end;
        each(file, found)?;
    }
    Ok(())
}

/// A `ValueError` unless this file of `size` bytes is of the kinds mp4, mov, mkv or webm and has all its pictures in itself. Its
/// content tells, not its name: `OpenCV` would follow a playlist under any name.
///
/// # Errors
/// See [`Unfit`].
pub fn contained<F: Read + Seek>(file: &mut F, size: u64) -> Result<(), Unfit> {
    let mut head = [0; 256];
    let got = read(file, &mut head)?;
    let head = head.get(..got).unwrap_or_default();
    let holds = |word: &[u8]| head.windows(word.len()).any(|w| w == word);
    if head.starts_with(b"\x1aE\xdf\xa3") && (holds(b"matroska") || holds(b"webm")) {
        return Ok(()); // its pictures always lie in it
    }
    if !head.get(4..8).is_some_and(|kind| FIRST.iter().any(|known| kind == *known)) {
        return Err(Unfit::Told("this is no video"));
    }
    let (mut film, mut todo) = (false, vec![(0, size)]);
    while let Some((at, end)) = todo.pop() {
        boxes(file, at, end, &mut |file, found| {
            if LEADS.contains(&&found.kind) {
                film |= &found.kind == b"moov";
                todo.push((found.begin, found.end));
            } else if &found.kind == b"dref" {
                boxes(file, found.begin.saturating_add(8), found.end, &mut |file, entry| {
                    file.seek(SeekFrom::Start(entry.begin))?;
                    let mut flags = [0; 4];
                    let got = read(file, &mut flags)?;
                    // 1: in this very file
                    if number(flags.get(..got).unwrap_or_default()) & 1 == 0 {
                        return Err(Unfit::Told("the pictures of this video lie in another file"));
                    }
                    Ok(())
                })?;
            } else if &found.kind == b"rmra" || &found.kind == b"cmov" {
                // a list of other films, and a table packed so that nobody sees where it leads
                return Err(Unfit::Told("this video does not say plainly where its pictures lie"));
            }
            Ok(())
        })?;
    }
    if film { Ok(()) } else { Err(Unfit::Told("this is no video")) }
}
