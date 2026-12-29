//! The body of a dancer: joints in a tree, a rotation for each of them and the way of the pelvis, in the time of a song
//! (`backend/stage/skeleton.py`). Keeping it in files stays in Python; only the rows of those files are reckoned here.
//!
//! Space: x to the right of the picture, y up, z towards us, metres of somebody 1.65 m tall. L and R are the sides of the picture while
//! the dancer faces us: his right arm is L. At rest he faces us, arms stretched out to the sides, legs straight down.

use crate::py::num;
use crate::series::{
    self, Fault, M3, V3, add, apply, blur, clip, column, cross, dot, maximum, mean, median, minimum, mul, norm, percentile, py_max, py_min,
    scale, sub, transpose, unit,
};
use serde::{Deserialize, Serialize};

pub const FPS: f64 = 30.0;
pub const TALL: f64 = 1.65;
/// Pictures; a shorter piece of a dance tells nothing.
pub const SHORT: usize = 20;
/// The way from where one dancer stood to where the next one stands.
const SEAM_S: f64 = 1.5;
/// Points of COCO-WholeBody in one picture: 0-16 body, 17-22 feet, 23-90 face, 91-111 the dancer's left hand, 112-132 the right one.
pub const POINTS: usize = 133;

/// The rotations of one picture: pelvis, spine, chest, neck, head, then shoulder, elbow, wrist, hip, knee and ankle of L and of R.
pub type Turns = [V3; 17];

/// The point of COCO-WholeBody of each side, L then R.
pub const SHOULDER: [usize; 2] = [6, 5];
pub const ELBOW: [usize; 2] = [8, 7];
pub const WRIST: [usize; 2] = [10, 9];
pub const HIP: [usize; 2] = [12, 11];
pub const KNEE: [usize; 2] = [14, 13];
pub const ANKLE: [usize; 2] = [16, 15];
const TOE: [usize; 2] = [20, 17];
const EAR: [usize; 2] = [4, 3];
pub const HAND: [usize; 2] = [112, 91];
const NOSE: usize = 0;

/// The bones that are measured, thigh, shin, upper arm and forearm: from which point of a side to which, and how long in metres.
pub const BONES: [([usize; 2], [usize; 2], f64); 4] =
    [(HIP, KNEE, 0.40), (KNEE, ANKLE, 0.39), (SHOULDER, ELBOW, 0.28), (ELBOW, WRIST, 0.24)];

/// L is -1, R is 1.
pub const SIDES: [f64; 2] = [-1.0, 1.0];

/// Axis times angle -> matrix.
pub fn matrices(r: V3) -> M3 {
    series::rotation(r, 1e-9)
}

/// Matrix -> axis times angle, by way of quaternions, which know half a turn as well.
pub fn vectors(m: M3) -> V3 {
    let [[m00, m01, m02], [m10, m11, m12], [m20, m21, m22]] = m;
    let half = |v: f64| maximum(0.0, v).sqrt() / 2.0;
    let w = half(1.0 + m00 + m11 + m22);
    let q = [half(1.0 + m00 - m11 - m22), half(1.0 - m00 + m11 - m22), half(1.0 - m00 - m11 + m22)];
    let sign = |v: f64| if v < 0.0 { -1.0 } else { 1.0 };
    let signs = if w > 1e-3 {
        [m21 - m12, m02 - m20, m10 - m01].map(sign)
    } else {
        let (a, b, c) = (sign(m01 + m10), sign(m02 + m20), sign(m12 + m21));
        // the row of the largest part; a NaN counts as the largest, as in `argmax`
        let [x, y, z] = q;
        if x.is_nan() || (!y.is_nan() && !z.is_nan() && x >= y && x >= z) {
            [1.0, a, b]
        } else if y.is_nan() || (!z.is_nan() && y >= z) {
            [a, 1.0, c]
        } else {
            [b, c, 1.0]
        }
    };
    let v = [q[0] * signs[0], q[1] * signs[1], q[2] * signs[2]];
    let n = norm(v);
    let turn = n.atan2(w);
    v.map(|x| x / maximum(n, 1e-9) * 2.0 * turn)
}

/// The smallest rotation that takes direction `a` to `b`.
pub fn between(a: V3, b: V3) -> M3 {
    let (a, b) = (unit(a), unit(b));
    let axis = cross(a, b);
    let (s, c) = (norm(axis), dot(a, b));
    let other = cross(a, if a[0].abs() < 0.8 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] });
    matrices(scale(unit(if s > 1e-6 { axis } else { other }), s.atan2(c)))
}

/// An upright body that has `right` to its right and `up` above it.
pub fn frame(right: V3, up: V3) -> M3 {
    let y = unit(up);
    let x = unit(sub(right, scale(y, dot(right, y))));
    series::columns(x, y, cross(x, y))
}

// ------------------------------------------------------------------ from what was seen

/// What was not seen well lies between what was; `good` is as long as the column.
pub fn filled(values: &mut [f64], good: &[bool]) {
    if !good.iter().any(|g| *g) || good.iter().all(|g| *g) {
        return;
    }
    let (at, of): (Vec<f64>, Vec<f64>) =
        values.iter().zip(good).enumerate().filter(|(_, (_, g))| **g).map(|(i, (v, _))| (i as f64, *v)).unzip();
    for (i, v) in values.iter_mut().enumerate() {
        *v = series::interp(i as f64, &at, &of);
    }
}

/// Without the shiver of a measurement; one wrong picture leaves no trace.
pub fn soft(values: &[f64], frames: f64) -> Result<Vec<f64>, Fault> {
    let held = series::pad_edge(values, 1)?;
    let middle: Vec<f64> = held.windows(3).map(|w| if let &[a, b, c] = w { median(&mut [a, b, c]) } else { f64::NAN }).collect();
    if frames <= 0.0 { Ok(middle) } else { blur(&middle, &series::bell(frames)?) }
}

fn soft_rows<const N: usize>(rows: &[[f64; N]], frames: f64) -> Result<Vec<[f64; N]>, Fault> {
    series::by_column(rows, |c| soft(c, frames))
}

/// Towards us (1) or away (-1): what the reader says, but nobody's arm flips to and fro while it is stretched into the depth.
pub fn sides(size: &[f64], told: &[f64]) -> Result<Vec<f64>, Fault> {
    let cost = |t: f64| [t * 6.0, -t * 6.0]; // of -1 and of +1
    let mut best = cost(*told.first().ok_or(Fault::Index)?);
    // for every picture after the first, whether the way to -1 and to +1 came from +1
    let mut came = Vec::with_capacity(size.len());
    for (i, w) in size.windows(2).enumerate() {
        let &[before, now] = w else { continue };
        let now_cost = cost(*told.get(i.saturating_add(1)).ok_or(Fault::Index)?);
        let turn = 0.02 + 14.0 * py_min(now, before);
        let [minus, plus] = best;
        let change = [plus + turn, minus + turn];
        let stays = change[1] < plus;
        came.push([change[0] < minus, !stays]);
        best = [minimum(minus, change[0]) + now_cost[0], minimum(plus, change[1]) + now_cost[1]];
    }
    let [minus, plus] = best;
    let mut up = !minus.is_nan() && (plus.is_nan() || plus < minus);
    let mut out = vec![0.0; size.len()];
    let mut came = came.iter().rev();
    for way in out.iter_mut().rev() {
        *way = if up { 1.0 } else { -1.0 };
        up = came.next().is_some_and(|&[minus, plus]| if up { plus } else { minus });
    }
    Ok(out)
}

/// The same point on the other side of the body.
pub fn swapped<T: Copy>(row: &[T; POINTS]) -> [T; POINTS] {
    const BODY: [(usize, usize); 11] =
        [(1, 2), (3, 4), (5, 6), (7, 8), (9, 10), (11, 12), (13, 14), (15, 16), (17, 20), (18, 21), (19, 22)];
    let mut out = *row;
    for (a, b) in BODY.into_iter().chain((91..112).zip(112..POINTS)) {
        out.swap(a, b);
    }
    out
}

/// What one dancer's pictures showed, in one window of the watcher's: `xy` in pixels, `y` down, `z` away from us, `score` 0 to 1,
/// `boxes` x0 y0 x1 y1. All as long as each other.
pub struct Seen<'a> {
    pub xy: &'a [[[f64; 2]; POINTS]],
    pub z: &'a [[f64; POINTS]],
    pub score: &'a [[f64; POINTS]],
    pub boxes: &'a [[f64; 4]],
}

/// Metres of the dancer's bones; what a file does not tell is taken from an average body.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Lengths {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thigh: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shin: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upper: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fore: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trunk: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shoulders: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hips: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Body {
    /// Where the pelvis goes, metres.
    pub way: Vec<V3>,
    pub turns: Vec<Turns>,
    /// Of each hand, L then R: how straight every finger is and how near thumb and index are, 0 to 1.
    pub hands: Vec<[f64; 12]>,
    /// How sure the body was seen.
    pub sure: Vec<f64>,
    pub lengths: Lengths,
}

/// One point of the body over the pictures: on the screen with y up, and towards us.
struct Track {
    at: Vec<[f64; 2]>,
    deep: Vec<f64>,
}

fn point(seen: &Seen, k: usize) -> Result<Track, Fault> {
    let good: Vec<bool> = seen.score.iter().map(|row| row.get(k).is_some_and(|s| *s > 0.3)).collect();
    let calm = |mut v: Vec<f64>, frames| {
        filled(&mut v, &good);
        soft(&v, frames)
    };
    let of = |c: usize| seen.xy.iter().map(|row| row.get(k).and_then(|p| p.get(c)).copied().unwrap_or(f64::NAN)).collect();
    let (x, y) = (calm(of(0), 0.7)?, calm(of(1), 0.7)?);
    let z = calm(column(seen.z, k), 2.0)?;
    Ok(Track { at: x.into_iter().zip(y).map(|(x, y)| [x, -y]).collect(), deep: z.into_iter().map(|z| -z).collect() })
}

fn middle(a: &Track, b: &Track) -> Track {
    Track {
        at: a.at.iter().zip(&b.at).map(|(a, b)| add(*a, *b).map(|v| v / 2.0)).collect(),
        deep: a.deep.iter().zip(&b.deep).map(|(a, b)| (a + b) / 2.0).collect(),
    }
}

/// How long the line from `a` to `b` is on the screen.
fn apart(a: &Track, b: &Track) -> Vec<f64> {
    a.at.iter().zip(&b.at).map(|(a, b)| norm(sub(*a, *b))).collect()
}

fn by_near(values: &[f64], near: &[f64]) -> Vec<f64> {
    values.iter().zip(near).map(|(v, near)| v / near).collect()
}

/// The direction of a bone from `a` to `b` of length `long`: what is missing from it on the screen is its depth.
fn bone(a: &Track, b: &Track, near: &[f64], long: f64, loose: f64) -> Result<Vec<V3>, Fault> {
    let flat: Vec<([f64; 2], f64)> =
        a.at.iter()
            .zip(&b.at)
            .zip(near)
            .map(|((a, b), near)| {
                let d = sub(*b, *a).map(|v| v / near / long);
                let l = norm(d);
                let under = minimum(1.0, l * loose);
                (d.map(|v| v / maximum(1.0, l)), maximum(0.0, 1.0 - under * under).sqrt())
            })
            .collect();
    let depth: Vec<f64> = flat.iter().map(|(_, depth)| *depth).collect();
    let told: Vec<f64> = a.deep.iter().zip(&b.deep).map(|(a, b)| clip((b - a) / 0.25, -1.0, 1.0)).collect();
    let way = sides(&depth, &told)?;
    Ok(flat.into_iter().zip(way).map(|((d, depth), way)| unit([d[0], d[1], depth * way])).collect())
}

/// For every picture five fingers from bent to straight, and thumb and index from apart to closed. `hand`: the 21 points of a hand, the
/// wrist first.
pub fn fingers(hand: &[[[f64; 2]; 21]]) -> Result<Vec<[f64; 6]>, Fault> {
    let long = |a: [f64; 2], b: [f64; 2]| norm(sub(a, b));
    let rows: Vec<[f64; 6]> = hand
        .iter()
        .map(|points| {
            let palm = long(points[9], points[0]);
            let mut out = [1.0 - clip(long(points[4], points[8]) / maximum(palm, 1e-6), 0.0, 1.0); 6];
            let [_, rest @ ..] = points;
            let (chains, _) = rest.as_chunks::<4>();
            for (out, &[a, b, c, d]) in out.iter_mut().zip(chains) {
                let way = long(a, b) + long(b, c) + long(c, d);
                *out = long(a, d) / maximum(way, 1e-6) * clip(way / maximum(palm * 0.8, 1e-6), 0.0, 1.0);
            }
            out
        })
        .collect();
    soft_rows(&rows, 1.5)
}

/// What one side of the dancer showed.
struct Limbs {
    shoulder: Track,
    elbow: Track,
    wrist: Track,
    hip: Track,
    knee: Track,
    ankle: Track,
    toe: Track,
    hand: Vec<Track>,
}

/// The directions of one side's bones.
struct Bones {
    thigh: Vec<V3>,
    shin: Vec<V3>,
    upper: Vec<V3>,
    fore: Vec<V3>,
}

/// The matrices of one side's joints.
struct Arm {
    shoulder: Vec<M3>,
    elbow: Vec<M3>,
    wrist: Vec<M3>,
    hip: Vec<M3>,
    knee: Vec<M3>,
    ankle: Vec<M3>,
}

fn each<A: Copy, B: Copy, C>(a: &[A], b: &[B], f: impl Fn(A, B) -> C) -> Vec<C> {
    a.iter().zip(b).map(|(a, b)| f(*a, *b)).collect()
}

/// A joint that turns its parent's `rest` direction to where the bone was seen to point.
fn joint(parent: &[M3], rest: V3, seen: &[V3]) -> Vec<M3> {
    each(parent, seen, |parent, seen| mul(between(apply(parent, rest), seen), parent))
}

/// Every joint against its parent.
fn against(parent: &[M3], child: &[M3]) -> Vec<V3> {
    each(parent, child, |parent, child| vectors(mul(transpose(parent), child)))
}

/// The body of one dancer in one window of the watcher's, and how sure it was seen.
pub fn body(seen: &Seen) -> Result<Body, Fault> {
    let limbs = |s: usize| -> Result<Limbs, Fault> {
        let of = |table: [usize; 2]| point(seen, table.get(s).copied().unwrap_or(NOSE));
        let start = HAND.get(s).copied().unwrap_or(NOSE);
        Ok(Limbs {
            shoulder: of(SHOULDER)?,
            elbow: of(ELBOW)?,
            wrist: of(WRIST)?,
            hip: of(HIP)?,
            knee: of(KNEE)?,
            ankle: of(ANKLE)?,
            toe: of(TOE)?,
            hand: (start..start.saturating_add(21)).map(|k| point(seen, k)).collect::<Result<_, _>>()?,
        })
    };
    let nose = point(seen, NOSE)?;
    let [ear_l, ear_r] = [point(seen, EAR[0])?, point(seen, EAR[1])?];
    let [l, r] = [limbs(0)?, limbs(1)?];
    let hips = middle(&l.hip, &r.hip);
    let neck = middle(&l.shoulder, &r.shoulder);
    let ears = middle(&ear_l, &ear_r);
    // pixels per metre: a bone is never seen longer than it is, so the longest of them tell
    let flat = [
        apart(&l.hip, &l.knee),
        apart(&r.hip, &r.knee),
        apart(&l.knee, &l.ankle),
        apart(&r.knee, &r.ankle),
        apart(&l.shoulder, &l.elbow),
        apart(&r.shoulder, &r.elbow),
        apart(&l.elbow, &l.wrist),
        apart(&r.elbow, &r.wrist),
        apart(&hips, &neck),
    ];
    let n = seen.xy.len();
    let [thigh, shin, upper, fore] = BONES.map(|(.., long)| long);
    let mut lengths: [f64; 9] = [thigh, thigh, shin, shin, upper, upper, fore, fore, 0.48]; // and from hips to neck
    let mut near = vec![1.0; n];
    let rows: Vec<[f64; 9]> = (0..n).map(|i| flat.each_ref().map(|c| c.get(i).copied().unwrap_or(f64::NAN))).collect();
    for _ in 0..3 {
        let ratio: Vec<f64> = rows
            .iter()
            .map(|row| {
                let mut of = *row;
                of.iter_mut().zip(lengths).for_each(|(v, l)| *v /= l);
                series::sort(&mut of);
                let [.., a, b, c, _] = of;
                (a + b + c) / 3.0
            })
            .collect();
        let reach = 24; // 0.8 s
        let held = series::pad_edge(&ratio, reach)?;
        let mut of = Vec::with_capacity(49);
        let far: Vec<f64> = held
            .windows(49)
            .map(|w| {
                of.clear();
                of.extend_from_slice(w);
                percentile(&mut of, 80.0)
            })
            .collect::<Result<_, _>>()?;
        near = soft(&far, 8.0)?;
        let mut own = [0.0; 9];
        for (own, c) in own.iter_mut().zip(&flat) {
            *own = percentile(&mut by_near(c, &near), 93.0)?;
        }
        for pair in own.as_chunks_mut::<2>().0 {
            *pair = [(pair[0] + pair[1]) / 2.0; 2];
        }
        for (long, own) in lengths.iter_mut().zip(own) {
            *long = clip(own, *long * 0.75, *long * 1.3);
        }
    }
    let [thigh, _, shin, _, upper, _, fore, _, trunk_long] = lengths;
    let k = TALL / (2.0 * (thigh + shin) + 0.05) * 0.99;
    let k = if k.is_finite() { clip(k, 0.8, 1.25) } else { 1.0 };

    let of_side = |s: &Limbs| -> Result<Bones, Fault> {
        Ok(Bones {
            thigh: bone(&s.hip, &s.knee, &near, thigh, 1.03)?,
            shin: bone(&s.knee, &s.ankle, &near, shin, 1.03)?,
            upper: bone(&s.shoulder, &s.elbow, &near, upper, 1.03)?,
            fore: bone(&s.elbow, &s.wrist, &near, fore, 1.03)?,
        })
    };
    let d = [of_side(&l)?, of_side(&r)?];
    let trunk = bone(&hips, &neck, &near, trunk_long, 1.10)?; // a spine that seems a little short is only a little short
    let width = |a: &Track, b: &Track| percentile(&mut by_near(&apart(b, a), &near), 93.0);
    let shoulders = width(&l.shoulder, &r.shoulder)?;
    let pelvis_width = width(&l.hip, &r.hip)?;
    let line = |a: &Track, b: &Track, wide: f64| soft_rows(&bone(a, b, &near, py_max(wide, 0.05), 1.02)?, 1.5);
    let shoulder_line = line(&l.shoulder, &r.shoulder, shoulders)?;
    let hip_line = line(&l.hip, &r.hip, pelvis_width)?;

    // the face: how far the nose stands from between the ears
    let ear_line: Vec<[f64; 2]> = each(&ear_r.at, &ear_l.at, sub);
    let ear_width: Vec<f64> = ear_line.iter().map(|v| norm(*v)).collect();
    let head_size = py_max(percentile(&mut by_near(&ear_width, &near), 90.0)? * 0.62, 0.05);
    let ahead: Vec<f64> = each(&nose.deep, &ears.deep, |nose, ears| clip((nose - ears) / 0.05, -1.0, 1.0));
    let ahead = sides(&vec![0.5; n], &ahead)?;
    let face: Vec<V3> = nose
        .at
        .iter()
        .zip(&ears.at)
        .zip(&near)
        .zip(ahead)
        .map(|(((nose, ears), near), ahead)| {
            let mut f = sub(*nose, *ears).map(|v| v / near / (head_size * 1.45));
            f[1] += 0.28;
            let f = f.map(|v| v / maximum(1.0, norm(f) / 0.98));
            [f[0], f[1], maximum(0.02, 1.0 - (f[0] * f[0] + f[1] * f[1])).sqrt() * ahead]
        })
        .collect();
    let face = soft_rows(&face, 1.2)?;
    let neck_way: Vec<V3> = (0..n)
        .zip(&ears.at)
        .zip(&neck.at)
        .zip(&ears.deep)
        .zip(&neck.deep)
        .zip(&near)
        .map(|(((((_, ears), neck), ears_deep), neck_deep), near)| {
            let d = sub(*ears, *neck).map(|v| v / near / 0.19);
            unit([d[0], d[1], 0.25 * clip((ears_deep - neck_deep) / 0.19, -1.0, 1.0)])
        })
        .collect();
    let crown: Vec<V3> = ear_line
        .iter()
        .zip(&ear_width)
        .zip(&near)
        .map(|((tilt, wide), near)| {
            let [x, y] = if wide / near > head_size * 0.7 { *tilt } else { [1.0, 0.0] };
            unit([-y, x.abs(), 0.0])
        })
        .collect();

    let pelvis = each(&hip_line, &trunk, frame);
    let chest = each(&shoulder_line, &trunk, frame);
    let spine = each(&pelvis, &chest, |pelvis, chest| mul(pelvis, matrices(vectors(mul(transpose(pelvis), chest)).map(|v| v / 2.0))));
    let neck_joint = each(&chest, &neck_way, |chest, neck| mul(between(transpose(chest)[1], neck), chest));
    let head: Vec<M3> = crown
        .iter()
        .zip(&face)
        .zip(&chest)
        .map(|((crown, face), chest)| {
            let side = cross(*crown, *face);
            frame(if norm(side) > 0.05 { side } else { transpose(*chest)[0] }, cross(unit(*face), unit(side)))
        })
        .collect();
    let mut arms = Vec::with_capacity(2);
    for ((s, d), (o, start)) in [&l, &r].into_iter().zip(&d).zip(SIDES.into_iter().zip(HAND)) {
        let out = unit([o * 0.28, 0.0, 0.0]);
        let shoulder = joint(&chest, out, &d.upper);
        let elbow = joint(&shoulder, out, &d.fore);
        let hand_seen: Vec<bool> = seen
            .score
            .iter()
            .map(|row| {
                let mut of: Vec<f64> = row.iter().skip(start).take(21).copied().collect();
                median(&mut of) > 0.35
            })
            .collect();
        let palm: Vec<V3> = near
            .iter()
            .zip(&d.fore)
            .enumerate()
            .map(|(i, (near, fore))| {
                let at = |k: usize| s.hand.get(k).and_then(|p| p.at.get(i)).copied().unwrap_or([f64::NAN; 2]);
                let sum = [9, 13, 17].into_iter().fold(at(5), |sum, k| add(sum, at(k)));
                let palm = sub(sum.map(|v| v / 4.0), at(0));
                let l = norm(palm) / near / 0.09;
                let flat = palm.map(|v| v / near / 0.09 / maximum(1.0, l));
                [flat[0], flat[1], fore[2] * 0.6]
            })
            .collect();
        let palm = soft_rows(&palm, 1.0)?;
        let toward: Vec<V3> =
            hand_seen.into_iter().zip(palm).zip(&d.fore).map(|((seen, palm), fore)| if seen { unit(palm) } else { *fore }).collect();
        let wrist: Vec<M3> =
            d.fore.iter().zip(&toward).zip(&elbow).map(|((fore, toward), elbow)| mul(between(*fore, *toward), *elbow)).collect();
        let hip = joint(&pelvis, [0.0, -1.0, 0.0], &d.thigh);
        let knee = joint(&hip, [0.0, -1.0, 0.0], &d.shin);
        let toe: Vec<V3> = near
            .iter()
            .enumerate()
            .map(|(i, near)| {
                let at = |p: &Track| p.at.get(i).copied().unwrap_or([f64::NAN; 2]);
                let deep = |p: &Track| p.deep.get(i).copied().unwrap_or(f64::NAN);
                let toe = sub(at(&s.toe), at(&s.ankle)).map(|v| v / near / 0.17);
                let l = norm(toe);
                let flat = toe.map(|v| v / maximum(1.0, l));
                let under = minimum(1.0, l);
                let toward = if deep(&s.toe) >= deep(&s.ankle) - 0.03 { 1.0 } else { -1.0 };
                unit([flat[0], flat[1], maximum(0.05, 1.0 - under * under).sqrt() * toward])
            })
            .collect();
        let ankle = joint(&knee, unit([0.0, -0.05, 0.16]), &soft_rows(&toe, 1.0)?);
        arms.push(Arm { shoulder, elbow, wrist, hip, knee, ankle });
    }
    let [left, right] = <[Arm; 2]>::try_from(arms).map_err(|_arms| Fault::Index)?;

    let parts: [Vec<V3>; 17] = [
        pelvis.iter().map(|m| vectors(*m)).collect(),
        against(&pelvis, &spine),
        against(&spine, &chest),
        against(&chest, &neck_joint),
        against(&neck_joint, &head),
        against(&chest, &left.shoulder),
        against(&left.shoulder, &left.elbow),
        against(&left.elbow, &left.wrist),
        against(&pelvis, &left.hip),
        against(&left.hip, &left.knee),
        against(&left.knee, &left.ankle),
        against(&chest, &right.shoulder),
        against(&right.shoulder, &right.elbow),
        against(&right.elbow, &right.wrist),
        against(&pelvis, &right.hip),
        against(&right.hip, &right.knee),
        against(&right.knee, &right.ankle),
    ];
    let turns: Vec<Turns> = (0..n).map(|i| parts.each_ref().map(|p| p.get(i).copied().unwrap_or_default())).collect();

    let typical = median(&mut near.clone());
    let mut way: Vec<V3> =
        hips.at.iter().zip(&near).map(|(hips, near)| [hips[0] / near, hips[1] / near, (near / typical).ln() * 2.2]).collect();
    let across = median(&mut column(&way, 0));
    let feet: Vec<f64> = l.ankle.at.iter().zip(&r.ankle.at).zip(&near).map(|((l, r), near)| minimum(l[1], r[1]) / near).collect();
    let floor = percentile(&mut feet.clone(), 25.0)?;
    for at in &mut way {
        at[0] -= across;
        at[1] -= floor;
        *at = scale(*at, k);
    }
    let of_hand = |s: &Limbs| -> Result<Vec<[f64; 6]>, Fault> {
        let points: Vec<[[f64; 2]; 21]> =
            (0..n).map(|i| std::array::from_fn(|k| s.hand.get(k).and_then(|p| p.at.get(i)).copied().unwrap_or([f64::NAN; 2]))).collect();
        fingers(&points)
    };
    let hands: Vec<[f64; 12]> = of_hand(&l)?
        .into_iter()
        .zip(of_hand(&r)?)
        .map(|(l, r)| {
            let mut out = [0.0; 12];
            out.iter_mut().zip(l.into_iter().chain(r)).for_each(|(out, v)| *out = v);
            out
        })
        .collect();
    let sure = seen
        .score
        .iter()
        .zip(seen.boxes)
        .map(|(score, found)| {
            let mut of: [f64; 17] = std::array::from_fn(|k| score.get(k).copied().unwrap_or(f64::NAN));
            median(&mut of) * if found[3] > 0.0 { 1.0 } else { 0.0 }
        })
        .collect();
    let told = |v: f64| num::round_to(v * k, 3).map(Some).map_err(|_wrong| Fault::Value);
    let lengths = Lengths {
        thigh: told(thigh)?,
        shin: told(shin)?,
        upper: told(upper)?,
        fore: told(fore)?,
        trunk: told(trunk_long)?,
        shoulders: told(shoulders)?,
        hips: told(pelvis_width)?,
    };
    Ok(Body { way, turns, hands, sure, lengths })
}

/// From which to which picture the pieces of at least `short` pictures go, one for every dancer who was followed, without the
/// pictures in which nobody was. `who` and `t` (seconds) are as long as each other.
pub fn pieces(who: &[i64], t: &[f64], short: i64) -> Result<Vec<(usize, usize)>, Fault> {
    let n = t.len();
    let ends = who.windows(2).zip(t.windows(2)).enumerate().filter_map(|(i, (who, t))| {
        let (&[a, b], &[before, now]) = (who, t) else { return None };
        (a != b || now - before > 0.2).then(|| i.saturating_add(1))
    });
    let mut out = Vec::new();
    let mut a = 0;
    for b in ends.chain([n]) {
        if i64::try_from(b.saturating_sub(a)).is_ok_and(|long| long >= short) && *who.get(a).ok_or(Fault::Index)? >= 0 {
            out.push((a, b));
        }
        a = b;
    }
    Ok(out)
}

fn take<T: Copy>(rows: &[T], at: &[usize]) -> Vec<T> {
    at.iter().filter_map(|&i| rows.get(i).copied()).collect()
}

fn mean_of(rows: &[V3]) -> V3 {
    std::array::from_fn(|c| mean(&column(rows, c)))
}

/// One body from the seconds in the song and the body of every piece. Where one piece follows on another she does not leap to the
/// place of the next dancer: she goes on from where she is, and is there after a moment. Two pictures at both sides of a seam are left
/// out, so that the limbs find their way, too. The lengths are those of the longest piece.
pub fn joined(parts: &[(&[f64], &Body)]) -> Result<(Vec<f64>, Body), Fault> {
    let mut order = Vec::with_capacity(parts.len());
    for &(t, body) in parts {
        order.push((*t.first().ok_or(Fault::Index)?, t, body));
    }
    order.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut times: Vec<f64> = Vec::new();
    let mut out = Body::default();
    let mut end: Option<(f64, V3)> = None;
    let mut last = 0; // how many pictures the piece before gave
    let mut longest: Option<(usize, Lengths)> = None;
    for &(_, t, body) in &order {
        if longest.is_none_or(|(long, _)| t.len() > long) {
            longest = Some((t.len(), body.lengths));
        }
    }
    for (mut first, t, body) in order {
        let mut at: Vec<usize> = (0..t.len()).collect();
        if let Some((till, _)) = end.filter(|(till, _)| first <= *till) {
            at.retain(|&i| t.get(i).is_some_and(|t| *t > till)); // seen twice
            if at.len() < SHORT {
                continue;
            }
            first = at.first().and_then(|&i| t.get(i)).copied().ok_or(Fault::Index)?;
        }
        let t = take(t, &at);
        let mut way = take(&body.way, &at);
        let mut skip = 0;
        if let Some((_, stood)) = end.filter(|(till, _)| first - till < SEAM_S) {
            skip = 2;
            let shorter = times.len().saturating_sub(last.min(2));
            times.truncate(shorter);
            out.way.truncate(shorter);
            out.turns.truncate(shorter);
            out.hands.truncate(shorter);
            out.sure.truncate(shorter);
            let long = py_min(SEAM_S, t.last().copied().ok_or(Fault::Index)? - first);
            let leap = sub(stood, mean_of(way.get(..way.len().min(3)).unwrap_or(&way)));
            for (way, t) in way.iter_mut().zip(&t) {
                let s = clip((t - first) / long, 0.0, 1.0);
                *way = add(*way, scale(leap, 1.0 - s * s * (3.0 - 2.0 * s)));
            }
        }
        let tail = way.get(way.len().saturating_sub(3)..).unwrap_or(&way);
        end = Some((t.last().copied().ok_or(Fault::Index)?, mean_of(tail)));
        last = t.len().saturating_sub(skip);
        times.extend(t.iter().skip(skip));
        out.way.extend(way.iter().skip(skip));
        out.turns.extend(at.iter().skip(skip).filter_map(|&i| body.turns.get(i)));
        out.hands.extend(at.iter().skip(skip).filter_map(|&i| body.hands.get(i)));
        out.sure.extend(at.iter().skip(skip).filter_map(|&i| body.sure.get(i)));
    }
    out.lengths = longest.ok_or(Fault::Index)?.1;
    Ok((times, out))
}

// ------------------------------------------------------------------ and back to places

/// One side of the body in a picture.
#[derive(Clone, Copy, Debug, Default)]
pub struct Limb {
    pub shoulder: V3,
    pub elbow: V3,
    pub wrist: V3,
    pub hip: V3,
    pub knee: V3,
    pub ankle: V3,
    pub tip: V3,
    pub toe: V3,
}

/// Where every joint of one picture is, in metres.
#[derive(Clone, Copy, Debug, Default)]
pub struct Posture {
    pub pelvis: V3,
    pub spine: V3,
    pub chest: V3,
    pub neck: V3,
    pub head: V3,
    /// L then R.
    pub side: [Limb; 2],
    pub crown: V3,
    pub nose: V3,
    pub hips: V3,
    pub waist: V3,
    /// Where the head looks and where its top is.
    pub face: V3,
    pub up: V3,
}

/// The pictures of a body as places; `way` has a row for each.
pub fn places(turns: &[Turns], way: &[V3], l: &Lengths) -> Vec<Posture> {
    // where each joint is from its parent at rest, with the lengths of the dancer
    let trunk = |v: V3| l.trunk.map_or(v, |t| scale(v, t).map(|v| v / 0.48));
    let bone = |rest: V3, long: f64| scale(unit(rest), long);
    let up = trunk([0.0, 0.16, 0.0]);
    let shoulders = l.shoulders.unwrap_or(2.0 * 0.17) / 2.0;
    let high = 0.16 * l.trunk.unwrap_or(0.48) / 0.48;
    let hips = l.hips.unwrap_or(2.0 * 0.09) / 2.0;
    let rest = SIDES.map(|o| Limb {
        shoulder: [o * shoulders, high, 0.0],
        elbow: bone([o * 0.28, 0.0, 0.0], l.upper.unwrap_or(0.28)),
        wrist: bone([o * 0.24, 0.0, 0.0], l.fore.unwrap_or(0.24)),
        hip: [o * hips, 0.0 * l.trunk.unwrap_or(0.48) / 0.48, 0.0],
        knee: bone([0.0, -0.40, 0.0], l.thigh.unwrap_or(0.40)),
        ankle: bone([0.0, -0.39, 0.0], l.shin.unwrap_or(0.39)),
        tip: [o * 0.12, 0.0, 0.0],
        toe: [0.0, -0.05, 0.16],
    });
    turns
        .iter()
        .zip(way)
        .map(|(turns, &pelvis)| {
            let [root, spine_turn, chest_turn, neck_turn, head_turn, sides @ ..] = turns.map(matrices);
            let spine_world = mul(root, spine_turn);
            let chest_world = mul(spine_world, chest_turn);
            let neck_world = mul(chest_world, neck_turn);
            let head_world = mul(neck_world, head_turn);
            let spine = add(pelvis, apply(root, up));
            let chest = add(spine, apply(spine_world, up));
            let neck = add(chest, apply(chest_world, up));
            let head = add(neck, apply(neck_world, [0.0, 0.19, 0.0]));
            let mut side = [Limb::default(); 2];
            for ((at, rest), turns) in side.iter_mut().zip(&rest).zip(sides.as_chunks::<6>().0) {
                let [shoulder_turn, elbow_turn, wrist_turn, hip_turn, knee_turn, ankle_turn] = *turns;
                let shoulder_world = mul(chest_world, shoulder_turn);
                let elbow_world = mul(shoulder_world, elbow_turn);
                let wrist_world = mul(elbow_world, wrist_turn);
                let hip_world = mul(root, hip_turn);
                let knee_world = mul(hip_world, knee_turn);
                let ankle_world = mul(knee_world, ankle_turn);
                let shoulder = add(chest, apply(chest_world, rest.shoulder));
                let elbow = add(shoulder, apply(shoulder_world, rest.elbow));
                let wrist = add(elbow, apply(elbow_world, rest.wrist));
                let hip = add(pelvis, apply(root, rest.hip));
                let knee = add(hip, apply(hip_world, rest.knee));
                let ankle = add(knee, apply(knee_world, rest.ankle));
                let tip = add(wrist, apply(wrist_world, rest.tip));
                let toe = add(ankle, apply(ankle_world, rest.toe));
                *at = Limb { shoulder, elbow, wrist, hip, knee, ankle, tip, toe };
            }
            let crown = add(head, apply(head_world, [0.0, 0.14, 0.0]));
            let nose = add(head, apply(head_world, [0.0, 0.0, 0.10]));
            let waist = add(scale(spine, 0.25), scale(chest, 0.75));
            let [_, up_axis, face] = transpose(head_world);
            Posture { pelvis, spine, chest, neck, head, side, crown, nose, hips: pelvis, waist, face, up: up_axis }
        })
        .collect()
}

// ------------------------------------------------------------------ kept

/// Numbers in a row of a dance's file: ms in the song, certainty in %, the pelvis in mm, the rotation of every joint in mrad and
/// how straight the fingers are, 0 to 9; all whole.
pub const ROW: usize = 2 + 3 + 3 * 17 + 12;

/// What `astype` makes of a number that was rounded: what is no number, or too large, becomes `none`.
fn whole<T: TryFrom<i128>>(v: f64, none: T) -> T {
    num::trunc(v).ok().and_then(|v| T::try_from(v).ok()).unwrap_or(none)
}

/// The rows that `write` puts into a file, a picture each, rounded half to even. `t` is as long as the body.
pub fn rows(t: &[f64], body: &Body) -> Vec<[i64; ROW]> {
    let pictures = t.iter().zip(&body.sure).zip(&body.way).zip(&body.turns).zip(&body.hands);
    pictures
        .map(|((((t, sure), way), turns), hands)| {
            let values = [t * 1000.0, sure * 100.0]
                .into_iter()
                .chain(way.iter().map(|v| v * 1000.0))
                .chain(turns.iter().flatten().map(|v| v * 1000.0))
                .chain(hands.iter().map(|v| clip(*v, 0.0, 1.0) * 9.0));
            let mut row = [0; ROW];
            row.iter_mut().zip(values).for_each(|(slot, v)| *slot = whole(v.round_ties_even(), i64::MIN));
            row
        })
        .collect()
}

/// `read`: the seconds and the body of a file's rows. The lengths stand in its head.
pub fn read_rows(rows: &[[f64; ROW]]) -> (Vec<f64>, Body) {
    let mut body = Body::default();
    let t = rows
        .iter()
        .map(|row| {
            let [t, sure, x, y, z, rest @ ..] = *row;
            body.sure.push(sure / 100.0);
            body.way.push([x, y, z].map(|v| v / 1000.0));
            let (turns, hands) = rest.split_at(51);
            let mut joints = [[0.0; 3]; 17];
            joints.iter_mut().flatten().zip(turns).for_each(|(slot, v)| *slot = v / 1000.0);
            body.turns.push(joints);
            let mut fingers = [0.0; 12];
            fingers.iter_mut().zip(hands).for_each(|(slot, v)| *slot = v / 9.0);
            body.hands.push(fingers);
            t / 1000.0
        })
        .collect();
    (t, body)
}

/// One window of the watcher's, turned back, as `write_points` gets it: the video it is from and the second of that video at which
/// the song begins. All but `size` (lines and columns of the pictures) are as long as `t`.
pub struct Window<'a> {
    pub video: u8,
    pub offset: f64,
    pub t: &'a [f64],
    pub xy: &'a [[[f32; 2]; POINTS]],
    pub z: &'a [[f32; POINTS]],
    pub score: &'a [[f32; POINTS]],
    pub boxes: &'a [[f32; 4]],
    pub who: &'a [i64],
    pub size: [i64; 2],
}

/// The points as they are kept beside a dance: `t` in ms, `xyz` in quarters of a pixel and mm, `score` in %.
#[derive(Debug, Default)]
pub struct Kept {
    pub t: Vec<i32>,
    pub xyz: Vec<[[i16; 3]; POINTS]>,
    pub score: Vec<[u8; POINTS]>,
    pub boxes: Vec<[i16; 4]>,
    pub video: Vec<u8>,
    pub who: Vec<i16>,
    /// By the number of the video.
    pub size: Vec<[i16; 2]>,
}

/// What `write_points` keeps: the pictures in which somebody was, by their time in the song; of two at one time the first.
pub fn kept_points(windows: &[Window]) -> Kept {
    let mut order: Vec<&Window> = windows.iter().collect();
    let begin = |w: &Window| w.t.first().map_or(f64::NAN, |t| t - w.offset);
    order.sort_by(|a, b| begin(a).partial_cmp(&begin(b)).unwrap_or(std::cmp::Ordering::Equal));
    let videos = order.iter().map(|w| usize::from(w.video).saturating_add(1)).max().unwrap_or(0);
    let mut size = vec![[0; 2]; videos];
    let mut found: Vec<(i32, &Window, usize)> = Vec::new();
    for w in order {
        if let Some(size) = size.get_mut(usize::from(w.video)) {
            *size = w.size.map(|v| i16::try_from(v).unwrap_or(0));
        }
        for (i, (&t, &who)) in w.t.iter().zip(w.who).enumerate() {
            if who >= 0 {
                found.push((whole(((t - w.offset) * 1000.0).round_ties_even(), 0), w, i));
            }
        }
    }
    found.sort_by_key(|(t, ..)| *t);
    found.dedup_by_key(|(t, ..)| *t);
    // in float32, as the watcher's numbers are
    let short = |v: f32| whole(f64::from(v.round_ties_even().clamp(-32768.0, 32767.0)), 0);
    let mut out = Kept { size, ..Kept::default() };
    for (t, w, i) in found {
        let (Some(xy), Some(z), Some(score), Some(boxes), Some(&who)) =
            (w.xy.get(i), w.z.get(i), w.score.get(i), w.boxes.get(i), w.who.get(i))
        else {
            continue;
        };
        out.t.push(t);
        out.xyz.push(std::array::from_fn(|k| {
            let ([x, y], z) = (xy.get(k).copied().unwrap_or_default(), z.get(k).copied().unwrap_or_default());
            [short(x * 4.0), short(y * 4.0), short(z * 1000.0)]
        }));
        out.score.push(score.map(|v| whole(f64::from((v * 100.0).round_ties_even().clamp(0.0, 100.0)), 0)));
        out.boxes.push(boxes.map(short));
        out.video.push(w.video);
        out.who.push(i16::try_from(who).unwrap_or(0));
    }
    out
}

/// What `points` makes of what was kept: seconds, pixels and metres, and shares.
pub fn points_of(t: i32, xyz: &[[i16; 3]; POINTS], score: &[u8; POINTS]) -> (f64, [[f64; 3]; POINTS], [f64; POINTS]) {
    let place = |[x, y, z]: [i16; 3]| [f64::from(x) * 0.25, f64::from(y) * 0.25, f64::from(z) * 0.001];
    (f64::from(t) / 1000.0, xyz.map(place), score.map(|v| f64::from(v) / 100.0))
}

/// Where the points themselves lie, beside a dance `file` (its path as `pathlib` writes it); `None` for a path without a name.
pub fn keypoints(file: &str) -> Option<String> {
    let name = file.rsplit_once('/').map_or(file, |(_, name)| name);
    if name.is_empty() || name == "." {
        return None;
    }
    let stem = name.rsplit_once('.').map(|(stem, _)| stem).filter(|stem| !stem.trim_start_matches('.').is_empty()).unwrap_or(name);
    Some(format!("{}{stem}.keypoints.npz", file.strip_suffix(name)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers of the files cannot be asked through the door: a row comes back as it was written, and of two pictures at one
    /// time the first is kept.
    #[test]
    fn a_file_keeps_whole_numbers_and_gives_them_back() {
        let mut body = Body {
            way: vec![[1.0005, -0.0025, 2.0]],
            turns: vec![[[0.5; 3]; 17]],
            hands: vec![[2.0; 12]],
            sure: vec![0.855],
            ..Body::default()
        };
        body.turns[0][0] = [f64::NAN, -0.0015, 0.0025];
        let written = rows(&[1.2345], &body);
        let [t, sure, x, y, z, a, b, c, .., finger] = written[0];
        assert_eq!([t, sure, x, y, z, a, b, c, finger], [1234, 86, 1000, -2, 2000, i64::MIN, -2, 2, 9]);
        let (t, read) = read_rows(&[written[0].map(|v| v as f64)]);
        assert_eq!((t, read.sure, read.way, read.hands), (vec![1.234], vec![0.86], vec![[1.0, -0.002, 2.0]], vec![[1.0; 12]]));

        let window = |video, offset, z| Window {
            video,
            offset,
            t: &[2.0, 3.0],
            xy: &[[[1.3, -9000.0]; POINTS]; 2],
            z,
            score: &[[0.555; POINTS]; 2],
            boxes: &[[0.5, 1.5, 2.5, 1e9]; 2],
            who: &[0, -1],
            size: [480, 640],
        };
        let kept = kept_points(&[window(1, 1.0, &[[0.25; POINTS]; 2]), window(0, 1.0, &[[0.5; POINTS]; 2])]);
        assert_eq!(
            (kept.t.as_slice(), kept.video.as_slice(), kept.size.as_slice()),
            ([1000].as_slice(), [1].as_slice(), [[480, 640]; 2].as_slice())
        );
        assert_eq!((kept.xyz[0][0], kept.score[0][0], kept.boxes[0]), ([5, -32768, 250], 56, [0, 2, 2, 32767]));
        let (t, xyz, score) = points_of(kept.t[0], &kept.xyz[0], &kept.score[0]);
        assert_eq!((t, xyz[0], score[0]), (1.0, [1.25, -8192.0, 0.25], 0.56));
    }
}
