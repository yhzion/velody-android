//! Places on the stage, what several videos tell about one of them, and whether the videos are at the same moment.

use super::camera::{M3, V3, floor, ray};
use super::clip::{Clip, Person, hips_seen};
use super::{Conflict, FPS, HIPS, Kind, SEEN, SourceReport, at, put, runs, spans};
use crate::py::num;
use crate::series::{self, maximum, median, minimum, py_max, py_min};
use crate::skeleton::{self, TALL};

/// A still foot that seems so much farther away than it is hangs in the air.
const LIFTED: f64 = 0.22;
/// Frames between two contacts over which the depth of a body is known.
const AIRBORNE: usize = 24;
/// A place that may be wrong by more is none.
const WEAK: f64 = 0.35;
/// Two videos mean the same place.
pub const NEAR: f64 = 0.18;
/// Frames without a break for which another video says the same: two who pass each other are at one place for less.
const AGREES: usize = 15;
/// Frames in which another offset is looked for.
const LAG: i32 = 12;
/// Standing heights a frame that joints rise or sink on average: below it only the shiver of the reader is left.
const MOVING: f64 = 0.006;
/// nose, elbows, wrists, knees and ankles
const MOVES: [usize; 9] = [0, 8, 7, 10, 9, 14, 13, 16, 15];

/// A member on the stage as one video tells it, a row a frame.
#[derive(Clone, Debug, Default)]
pub struct Placed {
    pub ok: Vec<bool>,
    /// A place that may be wrong by too much.
    pub weak: Vec<bool>,
    pub root: Vec<[f64; 2]>,
    /// One deviation of `root`.
    pub u: Vec<f64>,
    pub feet: Vec<[V3; 2]>,
    pub planted: Vec<[bool; 2]>,
    /// How high the nose is.
    pub top: Vec<f64>,
}

fn times(v: V3, by: f64) -> V3 {
    v.map(|x| x * by)
}

pub fn placed(clip: &Clip, p: &Person) -> Placed {
    let n = clip.n;
    let mut out = Placed {
        ok: vec![false; n],
        weak: vec![false; n],
        root: vec![[f64::NAN; 2]; n],
        u: vec![f64::INFINITY; n],
        feet: vec![[[f64::NAN; 3]; 2]; n],
        planted: vec![[false; 2]; n],
        top: vec![f64::NAN; n],
    };
    for &(s, e) in &p.runs {
        if !clip.f.get(s).is_some_and(|f| f.is_finite()) {
            continue;
        }
        let (Some(f), Some(r), Some(c), Some(foot), Some(still), Some(deep), Some(body), Some(conf), Some(tall), Some(rms)) = (
            clip.f.get(s..e),
            clip.r.get(s..e),
            clip.c.get(s..e),
            p.foot.get(s..e),
            p.still.get(s..e),
            p.deep.get(s..e),
            p.body.get(s..e),
            p.conf.get(s..e),
            p.tall.get(s..e),
            clip.rms.get(s..e),
        ) else {
            continue;
        };
        run(&mut out, s, &Seen { f, r, c, rms, foot, still, deep, body, conf, tall, sees: p.sees.get(s..e).unwrap_or(&[]) });
    }
    out
}

/// What is known of one run of frames.
struct Seen<'a> {
    f: &'a [f64],
    r: &'a [M3],
    c: &'a [V3],
    rms: &'a [f64],
    foot: &'a [[[f64; 2]; 2]],
    still: &'a [[bool; 2]],
    sees: &'a [[bool; 2]],
    deep: &'a [[f64; 2]],
    body: &'a [[[f64; 2]; super::BODY]],
    conf: &'a [[f64; super::BODY]],
    tall: &'a [f64],
}

/// The places of the run that begins at frame `s`.
fn run(out: &mut Placed, s: usize, seen: &Seen) {
    let m = seen.f.len();
    let see = |i: usize, q: [f64; 2]| ray(at(seen.f, i), &seen.r.get(i).copied().unwrap_or_default(), q);
    let ahead: Vec<V3> = seen.r.iter().map(|r| r[2]).collect();
    let mut hit: Vec<[V3; 2]> = seen.foot.iter().enumerate().map(|(i, foot)| foot.map(|q| floor(at(seen.c, i), see(i, q)))).collect();
    let mut stands: Vec<[bool; 2]> = seen
        .still
        .iter()
        .zip(&hit)
        .map(|(&still, &hit)| {
            let finite = hit.map(|hit| hit.iter().all(|x| x.is_finite()));
            [still[0] && finite[0], still[1] && finite[1]]
        })
        .collect();
    for j in 0..2 {
        let standing: Vec<bool> = stands.iter().map(|s| at(s, j)).collect();
        for (a, b) in runs(&standing) {
            let Some(way) = hit.get(a..b) else { continue };
            let way: Vec<V3> = way.iter().map(|hit| at(hit, j)).collect();
            let spread = (0..3).all(|c| {
                let (low, high) = series::column(&way, c)
                    .into_iter()
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| (minimum(low, v), maximum(high, v)));
                high - low <= 0.1
            });
            let new = if spread {
                let sum = way.iter().skip(1).fold(at(&way, 0), |sum, v| series::add(sum, *v));
                vec![sum.map(|x| x / way.len() as f64); way.len()]
            } else {
                series::by_column(&way, |column| skeleton::soft(column, 3.0)).unwrap_or(way)
            };
            for (hit, new) in hit.iter_mut().skip(a).zip(new) {
                put(hit, j, new);
            }
        }
    }
    // both are still, but one seems farther away than the reader of depths says: it hangs in the air
    let both: Vec<bool> = stands.iter().map(|s| s[0] && s[1]).collect();
    for (a, b) in runs(&both) {
        let mut more: Vec<f64> = (a..b)
            .map(|i| {
                let (hit, c, ahead, deep) = (at(&hit, i), at(seen.c, i), at(&ahead, i), at(seen.deep, i));
                let [one, two] = [0, 1].map(|j| series::dot(series::sub(at(&hit, j), c), ahead) - at(&deep, j) / TALL);
                two - one
            })
            .collect();
        let more = median(&mut more);
        if more.abs() > LIFTED {
            for stands in stands.iter_mut().skip(a).take(b.saturating_sub(a)) {
                put(stands, usize::from(more > 0.0), false);
            }
        }
    }
    let known: Vec<usize> = stands.iter().enumerate().filter(|(_, s)| s[0] || s[1]).map(|(i, _)| i).collect();
    if known.is_empty() {
        return;
    }
    let steps: Vec<f64> = known.iter().map(|&k| k as f64).collect();
    let middle: Vec<V3> = known
        .iter()
        .map(|&k| {
            let (hit, stands) = (at(&hit, k), at(&stands, k));
            let [one, two] = [0, 1].map(|j| if at(&stands, j) { at(&hit, j) } else { [0.0; 3] });
            let count = usize::from(stands[0]).saturating_add(usize::from(stands[1])).max(1);
            series::add(one, two).map(|x| x / count as f64)
        })
        .collect();
    let columns: [Vec<f64>; 3] = std::array::from_fn(|c| {
        let of = series::column(&middle, c);
        let way: Vec<f64> = (0..m).map(|i| series::interp(i as f64, &steps, &of)).collect();
        skeleton::soft(&way, 2.0).unwrap_or(way)
    });
    for i in 0..m {
        let way = [0, 1, 2].map(|c| columns.get(c).map_or(f64::NAN, |column| at(column, i)));
        let k = known.partition_point(|&k| k <= i);
        let before = at(&known, k.saturating_sub(1));
        let after = at(&known, k.min(known.len().saturating_sub(1)));
        let measured = known.get(k.saturating_sub(1)) == Some(&i);
        let lag = if measured { 0 } else { i.abs_diff(before).min(after.abs_diff(i)) };
        let hole = if measured {
            0
        } else if k == 0 || k == known.len() {
            lag.saturating_mul(6)
        } else {
            after.saturating_sub(before)
        };
        let (c, conf, body) = (at(seen.c, i), seen.conf.get(i), seen.body.get(i));
        let (Some(conf), Some(body)) = (conf, body) else { continue };
        let [x, y, z] = at(&ahead, i);
        let flat = series::unit([x * 1.0, y * 0.0, z * 1.0]);
        let far = series::dot(series::sub(way, c), flat);
        let upright = |q: [f64; 2]| {
            let d = see(i, q);
            series::add(c, times(d, far / maximum(series::dot(d, flat), 1e-6)))
        };
        let middle = |q: [f64; 2], r: [f64; 2]| [(q[0] + r[0]) / 2.0, (q[1] + r[1]) / 2.0];
        let pelvis = upright(middle(at(body, HIPS[0]), at(body, HIPS[1])));
        let ok = hole <= AIRBORNE && hips_seen(conf) && pelvis[1] > 0.02 && pelvis[1] < 0.85 && far > 0.3;
        // an error of the picture, on a floor that is seen at a flat angle
        let gone = series::sub(way, c);
        let u = (at(seen.rms, i).hypot(0.008 * at(seen.tall, i))) / at(seen.f, i) * series::dot(gone, gone) / c[1] + 0.015 * lag as f64;
        let frame = s.saturating_add(i);
        put(&mut out.weak, frame, ok && u > WEAK);
        let ok = ok && u <= WEAK;
        put(&mut out.ok, frame, ok);
        put(&mut out.root, frame, if ok { [pelvis[0], pelvis[2]] } else { [f64::NAN; 2] });
        put(&mut out.u, frame, if ok { maximum(u, 0.005) } else { f64::INFINITY });
        let (stands, hit, sees, foot) = (at(&stands, i), at(&hit, i), at(seen.sees, i), at(seen.foot, i));
        put(&mut out.planted, frame, stands.map(|s| s && ok));
        let feet = [0, 1].map(|j| {
            let mut up = upright(at(&foot, j));
            up[1] = maximum(up[1], 0.0);
            let [x, y, z] = at(&hit, j);
            let on = if at(&stands, j) { [x, y * 0.0, z] } else { up };
            if ok && at(&sees, j) { on } else { [f64::NAN; 3] }
        });
        put(&mut out.feet, frame, feet);
        // also of bodies that are too tall to be placed: that shows marks in a wrong unit
        let top = if hole <= AIRBORNE && conf[0] > SEEN { upright(body[0])[1] } else { f64::NAN };
        put(&mut out.top, frame, top);
    }
}

/// What one video says about a member, and whether its name for them holds.
pub struct Teller<'a> {
    pub placed: &'a Placed,
    pub doubt: &'a mut Vec<bool>,
    pub suspect: &'a [bool],
    /// Which run of its video a frame is in, -1: none.
    pub piece: &'a [i64],
}

/// One place out of those that several videos tell.
#[derive(Clone, Debug, Default)]
pub struct Merged {
    pub ok: Vec<bool>,
    /// They contradict each other and no majority settles it.
    pub split: Vec<bool>,
    /// By video: the frames in which the majority says otherwise.
    pub outvoted: Vec<Vec<bool>>,
    pub root: Vec<[f64; 2]>,
    pub u: Vec<f64>,
    pub feet: Vec<[V3; 2]>,
    pub planted: Vec<[bool; 2]>,
}

fn apart(a: [f64; 2], b: [f64; 2]) -> f64 {
    series::norm(series::sub(a, b).map(finite))
}

/// `np.nan_to_num`
fn finite(x: f64) -> f64 {
    if x.is_nan() { 0.0 } else { x.clamp(f64::MIN, f64::MAX) }
}

/// Spreads of the columns of `way` are all at most `most`.
fn stays<const N: usize>(way: &[[f64; N]], most: f64) -> bool {
    (0..N).all(|c| {
        let (low, high) = way.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| {
            let v = v.get(c).copied().unwrap_or(f64::NAN);
            (minimum(low, v), maximum(high, v))
        });
        high - low <= most
    })
}

/// None where the videos contradict each other and no majority settles it.
pub fn merged(many: &mut [Teller], n: usize) -> Merged {
    merged_between(many, n, &[])
}

pub(super) fn merged_between(many: &mut [Teller], n: usize, cuts: &[bool]) -> Merged {
    // after an unclear crossing a name counts again, but only where a video that was never in doubt says the same for long enough
    let told: Vec<(&Placed, &[bool], &[i64])> = many.iter().map(|t| (t.placed, t.suspect, t.piece)).collect();
    for (t, &(p, suspect, piece)) in many.iter_mut().zip(&told) {
        for &(q, theirs, other) in &told {
            let same: Vec<bool> = (0..n)
                .map(|i| at(suspect, i) && !at(theirs, i) && at(&p.ok, i) && at(&q.ok, i) && apart(at(&p.root, i), at(&q.root, i)) <= NEAR)
                .collect();
            let changed = |i: usize| {
                let before = i.saturating_sub(1);
                at(piece, i) != at(piece, before) || at(other, i) != at(other, before)
            };
            for (s, e) in spans(&same, changed) {
                if e.saturating_sub(s) >= AGREES {
                    t.doubt.iter_mut().skip(s).take(e.saturating_sub(s)).for_each(|d| *d = false);
                }
            }
        }
    }
    let k = many.len();
    let mut out = Merged {
        ok: vec![false; n],
        split: vec![false; n],
        outvoted: vec![vec![false; n]; k],
        root: vec![[f64::NAN; 2]; n],
        u: vec![f64::INFINITY; n],
        feet: vec![[[f64::NAN; 3]; 2]; n],
        planted: vec![[false; 2]; n],
    };
    for i in 0..n {
        let ok: Vec<bool> = many.iter().map(|t| at(&t.placed.ok, i) && !at(t.doubt, i)).collect();
        let root: Vec<[f64; 2]> = many.iter().map(|t| at(&t.placed.root, i).map(finite)).collect();
        let u: Vec<f64> = many.iter().zip(&ok).map(|(t, &ok)| if ok { at(&t.placed.u, i) } else { 1e6 }).collect();
        let agree = |a: usize, b: usize| {
            at(&ok, a)
                && at(&ok, b)
                && series::norm(series::sub(at(&root, a), at(&root, b))) <= maximum(NEAR, 2.5 * at(&u, a).hypot(at(&u, b)))
        };
        let score: Vec<f64> = (0..k).map(|a| (0..k).filter(|&b| agree(a, b)).count() as f64 - minimum(at(&u, a), 9.0)).collect();
        let best = series::argmax(&score).unwrap_or(0);
        let inside: Vec<bool> = (0..k).map(|b| agree(best, b)).collect();
        let count = |of: &[bool]| of.iter().filter(|x| **x).count();
        let good = count(&inside).saturating_mul(2) > count(&ok);
        let w: Vec<f64> = inside.iter().zip(&u).map(|(&inside, &u)| if inside && good { 1.0 / (u * u) } else { 0.0 }).collect();
        let sum = |of: &mut dyn Iterator<Item = f64>| of.reduce(|sum, x| sum + x).unwrap_or(0.0);
        let total = maximum(sum(&mut w.iter().copied()), 1e-12);
        put(&mut out.ok, i, good);
        put(&mut out.split, i, ok.contains(&true) && !good);
        for ((outvoted, &ok), &inside) in out.outvoted.iter_mut().zip(&ok).zip(&inside) {
            put(outvoted, i, ok && !inside && good);
        }
        if good {
            put(&mut out.root, i, [0, 1].map(|c| sum(&mut w.iter().zip(&root).map(|(w, root)| w * at_of(*root, c))) / total));
            let least = inside.iter().zip(&u).map(|(&inside, &u)| if inside { u } else { 1e6 }).fold(f64::INFINITY, minimum);
            put(&mut out.u, i, least);
        }
        let planted = [0, 1].map(|j| {
            let stood = w.iter().zip(many.iter()).map(|(w, t)| w * f64::from(u8::from(at_of(at(&t.placed.planted, i), j))));
            sum(&mut stood.into_iter()) > 0.5 * total && good
        });
        put(&mut out.planted, i, planted);
        let feet = [0, 1].map(|j| {
            let part: Vec<f64> = w
                .iter()
                .zip(many.iter())
                .map(|(&w, t)| {
                    let foot = t.placed.feet.get(i).map_or([f64::NAN; 3], |feet| at_of(*feet, j));
                    let counts = !at_of(planted, j) || at_of(at(&t.placed.planted, i), j);
                    w * f64::from(u8::from(foot.iter().all(|x| x.is_finite()))) * f64::from(u8::from(counts))
                })
                .collect();
            let whole = sum(&mut part.iter().copied());
            [0, 1, 2].map(|c| {
                if whole > 0.0 {
                    let weighed = part
                        .iter()
                        .zip(many.iter())
                        .map(|(part, t)| part * finite(t.placed.feet.get(i).map_or(f64::NAN, |feet| at_of(at_of(*feet, j), c))));
                    sum(&mut weighed.into_iter()) / maximum(whole, 1e-12)
                } else {
                    f64::NAN
                }
            })
        });
        put(&mut out.feet, i, feet);
    }
    for (s, e) in spans(&out.ok, |i| at(cuts, i)) {
        let Some(place) = out.root.get_mut(s..e) else { continue };
        if let Ok(soft) = series::by_column(place, |column| skeleton::soft(column, 1.0)) {
            place.copy_from_slice(&soft);
        }
    }
    for j in 0..2 {
        let planted: Vec<bool> = out.planted.iter().map(|p| at_of(*p, j)).collect();
        for (s, e) in spans(&planted, |i| at(cuts, i)) {
            let Some(feet) = out.feet.get_mut(s..e) else { continue };
            let way: Vec<V3> = feet.iter().map(|feet| at_of(*feet, j)).collect();
            if stays(&way, 0.12) {
                // what stands does not slide because another video joins in
                let sum = way.iter().skip(1).fold(at(&way, 0), |sum, v| series::add(sum, *v));
                let mean = sum.map(|x| x / way.len() as f64);
                for foot in feet.iter_mut().flat_map(|feet| feet.iter_mut().skip(j).take(1)) {
                    *foot = mean;
                }
            }
        }
    }
    out
}

/// Element `i` of a short array.
fn at_of<T: Copy + Default, const N: usize>(of: [T; N], i: usize) -> T {
    at(&of, i)
}

/// How joints rise and sink against the hips, from every side the same: by frame after the first, how much, and whether it was seen.
pub fn motion(p: &Person) -> (Vec<[f64; 9]>, Vec<[bool; 9]>) {
    let rows: Vec<([f64; 9], [bool; 9])> = p
        .body
        .iter()
        .zip(&p.conf)
        .zip(&p.tall)
        .enumerate()
        .map(|(i, ((body, conf), &tall))| {
            let [l, r] = HIPS.map(|k| at_of(*body, k)[1]);
            let hips = (l + r) / 2.0;
            let followed = hips_seen(conf) && at(&p.piece, i) >= 0 && !at(&p.doubt, i);
            (MOVES.map(|k| (at_of(*body, k)[1] - hips) / tall), MOVES.map(|k| at_of(*conf, k) > SEEN && followed))
        })
        .collect();
    rows.iter()
        .zip(rows.iter().skip(1))
        .enumerate()
        .map(|(i, ((v, good), (next, then)))| {
            let one = at(&p.piece, i.saturating_add(1)) == at(&p.piece, i);
            let there: [bool; 9] = std::array::from_fn(|c| at_of(*then, c) && at_of(*good, c) && one);
            let moved: [f64; 9] = std::array::from_fn(|c| if at_of(there, c) { at_of(*next, c) - at_of(*v, c) } else { 0.0 });
            (moved, there)
        })
        .unzip()
}

/// (frames by which the other is later, how alike they move there, how alike they move as they lie, frames seen by both); `None`
/// when too little moves.
pub fn late(one: &Clip, other: &Clip) -> Option<(f64, f64, f64, usize)> {
    let pairs: Vec<_> =
        one.people.iter().filter_map(|p| Some((motion(p), motion(other.people.iter().find(|q| q.member == p.member)?)))).collect();
    let (mut like, mut seen, mut moving) = (Vec::new(), 0_usize, false);
    for d in -LAG..=LAG {
        let (mut top, mut left, mut right, mut cells) = (0.0, 0.0, 0.0, 0_usize);
        let shift = usize::try_from(d.unsigned_abs()).unwrap_or(0);
        let (first, second) = if d < 0 { (shift, 0) } else { (0, shift) };
        for ((a, there), (b, there_)) in &pairs {
            let length = a.len().saturating_sub(shift).min(b.len().saturating_sub(shift));
            let (mut xy, mut xx, mut yy) = (Vec::new(), Vec::new(), Vec::new());
            for i in 0..length {
                let (i, j) = (i.saturating_add(first), i.saturating_add(second));
                let (Some(x), Some(y), Some(seen_x), Some(seen_y)) = (a.get(i), b.get(j), there.get(i), there_.get(j)) else { continue };
                let mut frame = false;
                for (((&x, &y), &seen_x), &seen_y) in x.iter().zip(y).zip(seen_x).zip(seen_y) {
                    let both = seen_x && seen_y;
                    // as numpy multiplies: a nan stays one
                    let kept = f64::from(u8::from(both));
                    let (x, y) = (x * kept, y * kept);
                    xy.push(x * y);
                    xx.push(x * x);
                    yy.push(y * y);
                    cells = cells.saturating_add(usize::from(both));
                    frame |= both;
                }
                if d == 0 {
                    seen = seen.saturating_add(usize::from(frame));
                }
            }
            (top, left, right) = (top + series::sum(&xy), left + series::sum(&xx), right + series::sum(&yy));
        }
        if d == 0 {
            moving = py_min(left, right) > cells as f64 * (MOVING * MOVING);
        }
        like.push(top / py_max((left * right).powf(0.5), 1e-12));
    }
    if seen < 45 || !moving {
        return None;
    }
    let k = series::argmax(&like)?;
    let lag = usize::try_from(LAG).unwrap_or(0);
    let mut fine = 0.0;
    if 0 < k && k.saturating_add(1) < like.len() {
        let (before, here, after) = (at(&like, k.saturating_sub(1)), at(&like, k), at(&like, k.saturating_add(1)));
        fine = 0.5 * (before - after) / py_min(-1e-9, before - 2.0 * here + after);
    }
    Some((k as f64 - lag as f64 + series::clip(fine, -0.5, 0.5), at(&like, k), at(&like, lag), seen))
}

fn milliseconds(frames: f64) -> i64 {
    num::round(frames * 1000.0 / FPS as f64).ok().and_then(|ms| i64::try_from(ms).ok()).unwrap_or_default()
}

/// Which clips stay, without those that lie elsewhere than the others. Of two alone nobody can tell which one is wrong: the one that
/// carries the stage stays.
pub fn in_time(clips: &[Clip], report: &mut [SourceReport], log: &mut Vec<Conflict>) -> Vec<usize> {
    let kind = |i: usize| clips.get(i).map_or(Kind::Individual, |c| c.kind);
    let mut ranked: Vec<usize> = (0..clips.len()).collect();
    ranked.sort_by_key(|&i| kind(i));
    let mut wrong: Vec<(usize, usize, &'static str)> = Vec::new();
    for (place, &a) in ranked.iter().enumerate() {
        for &b in ranked.iter().skip(place.saturating_add(1)) {
            let (Some(one), Some(other)) = (clips.get(a), clips.get(b)) else { continue };
            let Some((late, best, here, seen)) = late(one, other) else { continue };
            let entry = report.iter_mut().find(|r| r.id == other.id);
            if let Some(entry) = entry.filter(|r| r.late_ms.is_none()) {
                (entry.late_ms, entry.against) = (Some(milliseconds(late)), Some(one.id.clone()));
            }
            let why = if late.abs() >= 1.5 && best >= 0.5 && best - here >= 0.05 {
                "offset"
            } else if best < 0.25 && seen >= 5 * FPS {
                "other_movement"
            } else {
                continue;
            };
            wrong.push((a, b, why));
            let mut members: Vec<String> =
                one.people.iter().filter(|p| other.people.iter().any(|q| q.member == p.member)).map(|p| p.member.clone()).collect();
            members.sort_unstable();
            log.push(Conflict {
                kind: why.to_owned(),
                source: other.id.clone(),
                against: Some(one.id.clone()),
                members,
                from: 0,
                till: one.n,
                late_ms: Some(milliseconds(late)),
                like: Some(num::round_to(best, 2).unwrap_or(best)),
                ..Conflict::default()
            });
        }
    }
    let mut out: Vec<usize> = (0..clips.len()).collect();
    while !wrong.is_empty() {
        let count = |i: usize| wrong.iter().filter(|(a, b, _)| *a == i || *b == i).count();
        let Some(worst) = out.iter().copied().max_by_key(|&i| (count(i), kind(i), i)) else { break };
        let why = wrong.iter().find(|(a, b, _)| *a == worst || *b == worst).map(|(.., why)| *why);
        if let Some(entry) = clips.get(worst).and_then(|c| report.iter_mut().find(|r| r.id == c.id)) {
            (entry.used, entry.why) = (false, why);
        }
        out.retain(|&i| i != worst);
        wrong.retain(|(a, b, _)| *a != worst && *b != worst);
    }
    out
}
