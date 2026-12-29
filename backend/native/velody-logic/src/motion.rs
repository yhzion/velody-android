//! Turns recordings of real dancers into poses of Velody and packs them as small tables (`backend/stage/motion.py`).
//!
//! A pose is a row of `SIZE` numbers in the order of body.js: x, lift, z, roll, then a direction for every bone. Her left is the left
//! of the screen, so a dancer who faces us has his right arm there. x and z are in her units; her legs are 69 of them.

use crate::py::num;
use crate::series::{
    self, Fault, M3, V3, add, blur, clip, column, cross, dot, interp, maximum, median, minimum, norm, percentile, place_of, py_max, py_min,
    scale, sub, transpose, unit,
};
use crate::skeleton::{self, FPS, HAND, Lengths, Limb, POINTS, Posture, SIDES, Turns};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::f64::consts::PI;

pub const BONES: usize = 18;
pub const SIZE: usize = 4 + 3 * BONES;
pub type Pose = [f64; SIZE];
/// Keys per count.
const KEYS: i64 = 4;
/// What one step of a stored byte means: x, lift, z, roll, then every direction.
fn step(c: usize) -> f64 {
    match c {
        0..3 => 0.75,
        3 => 0.02,
        _ => 1.0 / 127.0,
    }
}
const LEGS: f64 = 69.0;

/// Keys per count of a move that was learned: hits are sharper than what is written by counts.
pub const FINE: i64 = 8;
/// Her arms when they are bold, and where they grow (LIMB, ARMY in body.js).
const UPPER: f64 = 46.4;
const FORE: f64 = 44.1;
const ROOT: [f64; 2] = [50.0, -4.0];
const REACH: f64 = UPPER + FORE;
/// Counts; what is longer is no phrase any more but a dance.
const PHRASES: i64 = 32;
/// Radians that she turns away from us and stays.
const MOST: f64 = 1.15;

/// Certainty from which on a picture shows the dancer.
pub const SEEN: f64 = 0.4;
/// Counts: a shorter gap lies between what was seen before and after it, and a shorter dance is none.
const BLINK: usize = 2;
const LEAST: i64 = 4;

/// Of a joint: there the page goes by `fingers()`.
pub const UNSEEN: u8 = 255;
/// A point below it was not seen (skeleton.py).
const SURE: f64 = 0.3;
/// Seconds; what lies further apart does not belong together, as in `skeleton::pieces`.
const GAP_S: f64 = 0.2;
/// Half of what the times of the points are rounded to.
const EXACT_S: f64 = 0.0005;
/// Radians; the bones of a stretched finger are never quite in one line, and those of a shaky one even less.
const SLACK: f64 = 0.15;
/// Radians from which on a joint is wholly bent, thumb first; the fingers as PHALANX in web/body.js.
const FOLDED: [[f64; 3]; 5] = [[0.9, 1.0, 1.4], [1.3, 1.75, 1.05], [1.3, 1.75, 1.05], [1.3, 1.75, 1.05], [1.3, 1.75, 1.05]];
/// A bone that is seen shorter, in pixels or of the palm, points at us or is a guess: it has no direction.
const SHORT_PX: f64 = 2.0;
const SHORT: f64 = 0.12;

/// Axis times angle -> matrix.
pub fn rotations(a: V3) -> M3 {
    series::rotation(a, 1e-8)
}

/// Poses from where the joints are, in metres, y up, z towards us. `face` and `crown` are where the head looks and where its top is,
/// `feet` which way they point; `floor` is where the ground is, if that is known.
pub fn poses(joint: &[Posture], face: &[V3], crown: &[V3], feet: &[[V3; 2]], floor: Option<f64>) -> Result<Vec<Pose>, Fault> {
    let mut out: Vec<Pose> = joint
        .iter()
        .zip(face)
        .zip(crown)
        .zip(feet)
        .map(|(((j, &face), &crown), feet)| {
            let [l, r] = &j.side;
            let along = |a: V3, b: V3| sub(b, a);
            let bones: [V3; BONES] = [
                face,
                along(j.hips, j.waist),
                along(j.waist, j.neck),
                add(unit(along(j.neck, j.head)), crown),
                along(l.shoulder, r.shoulder),
                along(l.hip, r.hip),
                along(l.shoulder, l.elbow),
                along(l.elbow, l.wrist),
                along(l.wrist, l.tip),
                along(r.shoulder, r.elbow),
                along(r.elbow, r.wrist),
                along(r.wrist, r.tip),
                along(l.hip, l.knee),
                along(l.knee, l.ankle),
                feet[0],
                along(r.hip, r.knee),
                along(r.knee, r.ankle),
                feet[1],
            ];
            let mut row = [0.0; SIZE];
            for (slot, bone) in row.iter_mut().skip(4).zip(bones.iter().flat_map(|b| {
                let [x, y, z] = unit(*b);
                [x, -y, z]
            })) {
                *slot = bone;
            }
            row
        })
        .collect();
    let mut legs: Vec<f64> =
        joint.iter().map(|j| norm(sub(j.side[0].hip, j.side[0].knee)) + norm(sub(j.side[0].knee, j.side[0].ankle))).collect();
    let k = LEGS / median(&mut legs);
    let low: Vec<f64> = joint
        .iter()
        .map(|j| {
            let [l, r] = &j.side;
            [r.ankle, l.knee, r.knee, l.wrist, r.wrist, j.hips, j.head].iter().fold(l.ankle[1], |low, at| minimum(low, at[1]))
        })
        .collect();
    let floor = match floor {
        Some(floor) => floor,
        None => percentile(&mut low.clone(), 8.0)?,
    };
    for ((((row, j), &face), &crown), low) in out.iter_mut().zip(joint).zip(face).zip(crown).zip(low) {
        row[0] = j.hips[0] * k;
        row[2] = j.hips[2] * k;
        row[1] = maximum(0.0, (low - floor) * k - 3.0);
        // the tilt of the head as we see it
        let side = cross(crown, face);
        row[3] = (-side[1]).atan2(side[0].hypot(side[2]));
    }
    Ok(out)
}

/// Without the shiver of a measurement.
pub fn smooth<const N: usize>(rows: &[[f64; N]], frames: f64) -> Result<Vec<[f64; N]>, Fault> {
    if frames <= 0.0 {
        return Ok(rows.to_vec());
    }
    let w = series::bell(frames)?;
    series::by_column(rows, |c| blur(c, &w))
}

/// The directions of a pose made as long as 1 again.
fn straighten(row: &mut Pose) {
    for direction in row.split_at_mut(4).1.as_chunks_mut::<3>().0 {
        *direction = unit(*direction);
    }
}

fn mix<const N: usize>(a: [f64; N], b: [f64; N], f: f64) -> [f64; N] {
    let mut out = a;
    out.iter_mut().zip(b).for_each(|(a, b)| *a = *a * (1.0 - f) + b * f);
    out
}

/// The row at `place`, which is no larger than the last but one; of a single row, that row.
fn between_rows<const N: usize>(rows: &[[f64; N]], place: f64) -> Result<[f64; N], Fault> {
    let last = rows.len().checked_sub(1).ok_or(Fault::Index)?;
    if place.is_nan() {
        return Err(Fault::Index);
    }
    let whole = num::trunc(place).map_err(|_wrong| Fault::Index)?;
    let i = whole.min(i128::try_from(last).map_err(|_wrong| Fault::Index)?.saturating_sub(1));
    let f = place - i as f64;
    let row = |i: i128| {
        let at = if i < 0 { i.checked_add(i128::try_from(rows.len()).ok()?)? } else { i };
        rows.get(usize::try_from(at).ok()?).copied()
    };
    let (Some(a), Some(b)) = (row(i), i.checked_add(1).and_then(row)) else { return Err(Fault::Index) };
    Ok(mix(a, b, f))
}

/// `counts` counts of `seconds` each from second `start` on, with the pose they arrive at; she stays around the middle.
pub fn cut(rows: &[Pose], fps: f64, start: f64, counts: i64, seconds: f64) -> Result<Vec<Pose>, Fault> {
    let keys = counts.saturating_mul(KEYS).saturating_add(1);
    let top = rows.len() as f64 - 1.0;
    let mut out = Vec::new();
    for i in 0..keys {
        let at = (start + i as f64 / KEYS as f64 * seconds) * fps;
        let at = minimum(maximum(at, 0.0), top);
        out.push(between_rows(rows, at)?);
    }
    if out.is_empty() {
        return Err(Fault::Value);
    }
    for c in [0, 2] {
        let values = column(&out, c);
        let (high, low) = values.iter().fold((f64::NEG_INFINITY, f64::INFINITY), |(high, low), &v| (maximum(high, v), minimum(low, v)));
        let centre = (high + low) / 2.0;
        let far = values.iter().fold(0.0, |far, v| maximum(far, (v - centre).abs()));
        let small = py_min(1.0, 60.0 / py_max(1.0, far)); // the stage is small
        for v in out.iter_mut().filter_map(|row| row.get_mut(c)) {
            *v = (*v - centre) * small;
        }
    }
    out.iter_mut().for_each(straighten);
    Ok(out)
}

fn byte(v: f64) -> i8 {
    num::trunc(v).ok().and_then(|v| i8::try_from(v).ok()).unwrap_or(0)
}

/// Rows as bytes in base64, a step of each column a byte.
pub fn pack(rows: &[Pose]) -> String {
    let bytes: Vec<u8> = rows
        .iter()
        .flat_map(|row| row.iter().enumerate().map(|(c, v)| byte(clip((v / step(c)).round_ties_even(), -127.0, 127.0)).cast_unsigned()))
        .collect();
    STANDARD.encode(bytes)
}

/// Why there are no rows: Python's own words.
#[derive(Clone, Copy, Debug)]
pub enum Unread {
    /// `ValueError`: not ASCII, or no whole rows.
    Value,
    /// `binascii.Error`
    Base64(&'static str),
    /// `binascii.Error`: so many letters can be no bytes.
    Letters(usize),
}

/// `base64.b64decode` of Python: what is no letter of it is passed over.
pub(crate) fn decoded(text: &str) -> Result<Vec<u8>, Unread> {
    if !text.is_ascii() {
        return Err(Unread::Value);
    }
    let (mut out, mut bits, mut have, mut pads, mut letters) = (Vec::new(), 0_u32, 0_u32, 0_usize, 0_usize);
    for c in text.bytes() {
        let six = match c {
            b'A'..=b'Z' => c.wrapping_sub(b'A'),
            b'a'..=b'z' => c.wrapping_sub(b'a').wrapping_add(26),
            b'0'..=b'9' => c.wrapping_sub(b'0').wrapping_add(52),
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                pads = pads.saturating_add(1);
                continue;
            }
            _ => continue,
        };
        pads = 0;
        letters = letters.saturating_add(1);
        bits = (bits << 6) | u32::from(six);
        have = have.saturating_add(6);
        if have >= 8 {
            have = have.saturating_sub(8);
            out.push((bits >> have).to_le_bytes()[0]);
        }
    }
    match letters & 3 {
        0 => Ok(out),
        1 => Err(Unread::Letters(letters)),
        left if left.saturating_add(pads) < 4 => Err(Unread::Base64("Incorrect padding")),
        _ => Ok(out),
    }
}

pub fn unpack(text: &str) -> Result<Vec<Pose>, Unread> {
    let bytes = decoded(text)?;
    let (rows, rest) = bytes.as_chunks::<SIZE>();
    if !rest.is_empty() {
        return Err(Unread::Value);
    }
    Ok(rows
        .iter()
        .map(|row| {
            let mut out = [0.0; SIZE];
            out.iter_mut().zip(row).enumerate().for_each(|(c, (out, b))| *out = f64::from(b.cast_signed()) * step(c));
            out
        })
        .collect())
}

// ------------------------------------------------------------------ a dancer's movement on her body

/// Directions of her upper arm and forearm so that the hand is where the dancer has it on the body: on the head, the hip, the heart.
/// Everything in the frame of the chest, x to her side, y up, z ahead; the dancer in metres, she in units. A stretched arm stays one.
pub fn arm(hand: V3, shoulder: V3, elbow: V3, o: f64, wide: f64, long: f64) -> (V3, V3) {
    let [u, v, w] = [hand[0] / wide, hand[1], hand[2]];
    let sign = if u > 0.0 {
        1.0
    } else if u < 0.0 {
        -1.0
    } else if u == 0.0 {
        0.0
    } else {
        f64::NAN
    };
    let x = sign * (minimum(u.abs(), 1.0) * ROOT[0] + maximum(u.abs() - 1.0, 0.0) * wide * 156.0);
    let y = -ROOT[1]
        + if v > 0.0 {
            minimum(v, 0.33) * 176.0 + maximum(v - 0.33, 0.0) * 156.0
        } else {
            maximum(v, -0.46) * 109.0 + minimum(v + 0.46, 0.0) * 130.0
        };
    let on_her = [x, y, clip(w * 170.0, -50.0, 62.0)];
    let root = [o * ROOT[0], -ROOT[1], 0.0];
    let way = sub(hand, shoulder);
    let far = norm(way) / long;
    let free = add(root, scale(scale(unit(way), REACH), minimum(far, 1.0)));
    let k = clip((far - 0.62) / 0.26, 0.0, 1.0);
    let target = sub(add(on_her, scale(sub(free, on_her), k * k * (3.0 - 2.0 * k))), root);
    let l = norm(target);
    let to = target.map(|v| v / maximum(l, 1e-6));
    let l = clip(l, 9.0, REACH * 0.995);
    let bend = sub(elbow, shoulder);
    let pole = sub(bend, scale(to, dot(bend, to)));
    let pole = unit(add(pole, [o * 0.02, -0.02, -0.01]));
    let c = (UPPER * UPPER + l * l - FORE * FORE) / (2.0 * UPPER * l);
    let upper = add(scale(to, c), scale(pole, maximum(0.0, 1.0 - c * c).sqrt()));
    (upper, unit(sub(scale(to, l), scale(upper, UPPER))))
}

fn turns_of(angle: f64) -> Result<f64, Fault> {
    let whole = (angle / (2.0 * PI)).round_ties_even();
    if whole.is_nan() {
        Err(Fault::Value)
    } else if whole.is_infinite() {
        Err(Fault::Overflow)
    } else {
        Ok(whole + 0.0)
    }
}

/// How far the dancer is turned, and how far she is. Her arms have their places on her outline, so from behind she tells nothing: she
/// turns as he does up to `MOST`; when he goes on around she whips through her back within a count, and is there again with her face.
pub fn facing(ahead: &[V3], keys: i64) -> Result<(Vec<f64>, Vec<f64>), Fault> {
    let turn = series::unwrap(&ahead.iter().map(|a| a[0].atan2(a[2])).collect::<Vec<_>>());
    let mut k = turns_of(*turn.first().ok_or(Fault::Index)?)?;
    let mut hers = Vec::with_capacity(turn.len());
    for &v in &turn {
        if (v - 2.0 * PI * k).abs() > PI + 0.4 {
            // only somebody who really goes around has gone around
            k = turns_of(v)?;
        }
        let round = 2.0 * PI * k;
        hers.push(round + MOST * ((v - round) / MOST).tanh());
    }
    let r = usize::try_from(keys.div_euclid(3).max(1)).ok().filter(|r| *r < 1_000_000).ok_or(Fault::Overflow)?;
    let mut w = series::hanning(r.saturating_mul(2).saturating_add(3));
    w.pop();
    w.remove(0);
    let whole = series::sum(&w);
    w.iter_mut().for_each(|w| *w /= whole);
    Ok((turn, series::convolve_valid(&series::pad_edge(&hers, r)?, &w)))
}

/// Directions that go further from where they are on average around that moment.
pub fn louder(v: &[V3], by: f64, keys: i64) -> Result<Vec<V3>, Fault> {
    let calm = smooth(v, keys as f64 * 1.6)?;
    Ok(v.iter().zip(calm).map(|(&v, calm)| unit(add(calm, scale(sub(v, calm), by)))).collect())
}

/// The same way through the same poses at the same moments, but she arrives early in a pose where the dancer comes to rest, holds it
/// and leaves it late and fast: that is what tells a hit from a wave on a body as soft as hers. What flows goes on flowing, and a turn
/// (`turning`, radians per key) is never held up.
pub fn hits<const N: usize, const M: usize>(
    rows: &[[f64; N]],
    arms: &[[f64; M]],
    turning: &[f64],
    keys: i64,
    hold: f64,
) -> Result<Vec<[f64; N]>, Fault> {
    let n = i64::try_from(rows.len()).map_err(|_wrong| Fault::Overflow)?;
    let mut speed = vec![0.0];
    speed.extend(arms.windows(2).filter_map(|w| if let &[a, b] = w { Some(norm(sub(b, a))) } else { None }));
    let speed = series::convolve_valid(&series::pad_edge(&speed, 1)?, &[0.25, 0.5, 0.25]);
    let typical = percentile(&mut speed.clone(), 75.0)? + 1e-6;
    let at = |i: i64| usize::try_from(i).ok().and_then(|i| speed.get(i)).copied().ok_or(Fault::Index);
    let mut rest = vec![0];
    for i in 1..n.saturating_sub(1) {
        let (now, before, after) = (at(i)?, at(i.saturating_sub(1))?, at(i.saturating_add(1))?);
        if now <= before && now < after && now < 0.6 * typical {
            rest.push(i);
        }
    }
    let last = n.saturating_sub(1);
    rest.push(last);
    let apart = keys.div_euclid(4);
    let kept: Vec<i64> = rest
        .iter()
        .enumerate()
        .filter(|&(k, &i)| k == 0 || k.checked_sub(1).and_then(|k| rest.get(k)).is_some_and(|b| i.saturating_sub(*b) >= apart) || i == last)
        .map(|(_, &i)| i)
        .collect();
    let mut when: Vec<f64> = (0..rows.len()).map(|i| i as f64).collect();
    for pair in kept.windows(2) {
        let &[a, b] = pair else { continue };
        if b.saturating_sub(a) < 3 {
            continue;
        }
        let (Ok(from), Ok(till)) = (usize::try_from(a), usize::try_from(b)) else { return Err(Fault::Index) };
        let turned = turning.get(from..turning.len().min(till.saturating_add(1))).filter(|t| !t.is_empty()).ok_or(Fault::Value)?;
        let turned = turned.iter().fold(f64::NEG_INFINITY, |most, &t| maximum(most, t));
        let still = hold * clip(1.25 - at(a)? / typical * 1.6, 0.0, 1.0) * clip(1.6 - turned * keys as f64 / 1.2, 0.0, 1.0);
        let long = b.saturating_sub(a) as f64;
        for (i, when) in when.iter_mut().enumerate().take(till.saturating_add(1)).skip(from) {
            let x = (i as f64 - a as f64) / long;
            // as much early there as late away: on the whole she is with him
            *when = a as f64 + long * clip((x - still / 2.0) / (1.0 - still), 0.0, 1.0);
        }
    }
    when.into_iter().map(|when| between_rows(rows, when)).collect()
}

/// What a dance needs for her: its pictures in the time of the song.
pub struct Dance<'a> {
    pub t: &'a [f64],
    pub way: &'a [V3],
    pub turns: &'a [Turns],
    pub sure: &'a [f64],
    pub hands: &'a [[f64; 12]],
}

/// The seconds of the keys of `keys` keys from count `one` on; `at` are the seconds of the counts.
fn seconds(at: &[f64], first: i64, one: i64, last: i64) -> Result<Vec<f64>, Fault> {
    if at.is_empty() {
        return Err(Fault::Value);
    }
    let counts: Vec<f64> = (0..at.len()).map(|i| i as f64).collect();
    Ok((first..last).map(|i| interp(i as f64 / FINE as f64 + one as f64, &counts, at)).collect())
}

/// The places of the joints at second `x`, between the pictures at `t`.
fn at_second(x: f64, t: &[f64], places: &[Posture]) -> Posture {
    let of = |pick: &dyn Fn(&Posture) -> V3| -> V3 {
        std::array::from_fn(|c| series::interp_by(x, t, |i| places.get(i).and_then(|p| pick(p).get(c).copied()).unwrap_or(f64::NAN)))
    };
    let limb = |side: fn(&Posture) -> &Limb| Limb {
        shoulder: of(&|p| side(p).shoulder),
        elbow: of(&|p| side(p).elbow),
        wrist: of(&|p| side(p).wrist),
        hip: of(&|p| side(p).hip),
        knee: of(&|p| side(p).knee),
        ankle: of(&|p| side(p).ankle),
        tip: of(&|p| side(p).tip),
        toe: of(&|p| side(p).toe),
    };
    Posture {
        neck: of(&|p| p.neck),
        head: of(&|p| p.head),
        side: [limb(|p| &p.side[0]), limb(|p| &p.side[1])],
        hips: of(&|p| p.hips),
        waist: of(&|p| p.waist),
        face: of(&|p| p.face),
        up: of(&|p| p.up),
        ..Posture::default()
    }
}

/// What one of her arms and legs does, key by key.
struct Side {
    upper: Vec<V3>,
    fore: Vec<V3>,
    hand: Vec<V3>,
    thigh: Vec<V3>,
    shin: Vec<V3>,
    foot: Vec<V3>,
}

fn limbs(j: &[Posture], chest: &[M3], middle: &[V3], faced: &impl Fn(usize, V3) -> V3, s: usize, o: f64, (wide, long): (f64, f64)) -> Side {
    let mut out = Side { upper: Vec::new(), fore: Vec::new(), hand: Vec::new(), thigh: Vec::new(), shin: Vec::new(), foot: Vec::new() };
    for (i, ((j, &chest), &middle)) in j.iter().zip(chest).zip(middle).enumerate() {
        let [l, r] = &j.side;
        let limb = if s == 0 { l } else { r };
        let to_chest = transpose(chest);
        let inside = |v: V3| to_chest.map(|axis| dot(axis, sub(v, middle))); // `einsum("nij,ni->nj")`
        let (shoulder, elbow, wrist) = (inside(limb.shoulder), inside(limb.elbow), inside(limb.wrist));
        let (mut upper, mut fore) = arm(wrist, shoulder, elbow, o, wide, long);
        // an elbow that leaves the body is seen beside it
        let away = clip((o * unit(sub(elbow, shoulder))[0] - 0.1) / 0.35, 0.0, 1.0);
        for v in [&mut upper, &mut fore] {
            v[2] = if v[2] < 0.0 { v[2] * 0.35 } else { v[2] * (1.0 - 0.4 * away) };
            // nothing is told behind her
        }
        upper[0] += o * 0.35 * away;
        // `einsum("nij,nj->ni")` adds the middle one last
        let outside = |[x, y, z]: V3| chest.map(|[a, b, c]| (a * x + c * z) + b * y);
        let turned = |v: V3| faced(i, outside(unit(v)));
        let (upper, fore) = (turned(upper), turned(fore));
        let palm = faced(i, unit(sub(limb.tip, limb.wrist)));
        out.hand.push(unit(add(palm, scale(fore, 0.6))));
        out.upper.push(upper);
        out.fore.push(fore);
        let leg = |a: V3, b: V3| {
            let mut v = faced(i, unit(sub(b, a)));
            v[0] *= 1.35 + 0.9 * clip((v[0].abs() - 0.1) / 0.25, 0.0, 1.0); // a wide stance is wide, a kick is a kick
            unit(v)
        };
        out.thigh.push(leg(limb.hip, limb.knee));
        out.shin.push(leg(limb.knee, limb.ankle));
        out.foot.push(unit(add(faced(i, unit(sub(limb.toe, limb.ankle))), [o * 0.35, -0.1, 0.1])));
    }
    out
}

/// Poses of Velody, `FINE` per count and the one she arrives at, from a body in the time of a song whose counts are at seconds `at`.
pub fn her(body: &Dance, lengths: &Lengths, at: &[f64], one: i64, counts: i64) -> Result<Vec<Pose>, Fault> {
    let pad = 2; // counts before and after, for what looks around
    let last = counts.saturating_add(pad).saturating_mul(FINE).saturating_add(1);
    let t = seconds(at, pad.saturating_mul(FINE).saturating_neg(), one, last)?;
    let places = skeleton::places(body.turns, body.way, lengths);
    if body.t.is_empty() || body.t.len() != places.len() {
        return Err(Fault::Value);
    }
    let j: Vec<Posture> = t.iter().map(|&x| at_second(x, body.t, &places)).collect();
    let middle: Vec<V3> = j.iter().map(|j| add(j.side[0].shoulder, j.side[1].shoulder).map(|v| v / 2.0)).collect();
    let chest: Vec<M3> = j
        .iter()
        .zip(&middle)
        .map(|(j, &middle)| skeleton::frame(sub(j.side[1].shoulder, j.side[0].shoulder), sub(middle, j.hips)))
        .collect();
    let l = lengths;
    let wide = l.shoulders.unwrap_or(0.34) / 2.0;
    let long = l.upper.unwrap_or(0.28) + l.fore.unwrap_or(0.24);
    let ahead: Vec<V3> = chest.iter().map(|m| transpose(*m)[2]).collect();
    let (turn, back) = facing(&ahead, FINE)?;
    let turned: Vec<(f64, f64)> = back.iter().zip(&turn).map(|(back, turn)| ((back - turn).cos(), (back - turn).sin())).collect();
    // turned as far as she turns
    let faced = |i: usize, v: V3| {
        let (c, z) = turned.get(i).copied().unwrap_or((f64::NAN, f64::NAN));
        [v[0] * c + v[2] * z, v[1], v[2] * c - v[0] * z]
    };
    let sides: Vec<Side> = SIDES.into_iter().enumerate().map(|(s, o)| limbs(&j, &chest, &middle, &faced, s, o, (wide, long))).collect();
    let [left, right] = <[Side; 2]>::try_from(sides).map_err(|_sides| Fault::Index)?;
    let each = |of: &dyn Fn(&Posture) -> V3| -> Vec<V3> { j.iter().enumerate().map(|(i, j)| faced(i, of(j))).collect() };
    let pelvis = louder(&each(&|j| unit(sub(j.waist, j.hips))), 1.9, FINE)?;
    let breast = louder(&each(&|j| unit(sub(j.neck, j.waist))), 1.9, FINE)?;
    let neck = louder(&each(&|j| unit(add(unit(sub(j.head, j.neck)), j.up))), 1.7, FINE)?;
    // she looks at him more than dancers do
    let face: Vec<V3> = each(&|j| unit(j.face)).into_iter().map(|v| unit(add(v, [0.0, 0.0, 0.6]))).collect();
    let shoulders = louder(&each(&|j| unit(sub(j.side[1].shoulder, j.side[0].shoulder))), 1.5, FINE)?;
    let hips = louder(&each(&|j| unit(sub(j.side[1].hip, j.side[0].hip))), 1.7, FINE)?;
    let leg = l.thigh.unwrap_or(0.4) + l.shin.unwrap_or(0.39);
    if leg == 0.0 {
        return Err(Fault::ZeroDivision);
    }
    let k = LEGS / leg;
    let bones: [&[V3]; BONES] = [
        &face,
        &pelvis,
        &breast,
        &neck,
        &shoulders,
        &hips,
        &left.upper,
        &left.fore,
        &left.hand,
        &right.upper,
        &right.fore,
        &right.hand,
        &left.thigh,
        &left.shin,
        &left.foot,
        &right.thigh,
        &right.shin,
        &right.foot,
    ];
    let mut rows: Vec<Pose> = (0..t.len())
        .map(|i| {
            let mut row = [0.0; SIZE];
            for (slots, bone) in row.split_at_mut(4).1.as_chunks_mut::<3>().0.iter_mut().zip(bones) {
                let [x, y, z] = bone.get(i).copied().unwrap_or([f64::NAN; 3]);
                *slots = [x, -y, z];
            }
            row
        })
        .collect();
    let way: Vec<V3> = j.iter().map(|j| scale(j.hips, k)).collect();
    let longer = counts > PHRASES;
    // in a whole song the dancer wanders, or the camera does
    let calm = if longer {
        smooth(&way, 8.0 * FINE as f64)?
    } else {
        let middle: V3 = std::array::from_fn(|c| median(&mut column(&way, c)));
        vec![middle; way.len()]
    };
    let low: Vec<f64> = j.iter().map(|j| minimum(j.side[0].ankle[1], j.side[1].ankle[1])).collect();
    let around = usize::try_from(2 * FINE).unwrap_or(0);
    let mut near = Vec::new();
    for (i, (((row, way), calm), j)) in rows.iter_mut().zip(&way).zip(calm).zip(&j).enumerate() {
        near.clear();
        near.extend_from_slice(low.get(i.saturating_sub(around)..low.len().min(i.saturating_add(around).saturating_add(1))).unwrap_or(&[]));
        let floor = percentile(&mut near, 20.0)?;
        row[0] = (way[0] - calm[0]) * 1.15;
        row[2] = (way[2] - calm[2]) * 0.6;
        row[1] = maximum(0.0, (low.get(i).copied().unwrap_or(f64::NAN) - floor) * k - 2.0) * 1.5;
        let side = cross(j.up, j.face);
        row[3] = (-side[1]).atan2(side[0].hypot(side[2])) * 1.4;
    }
    for c in [0, 2] {
        let mut far: Vec<f64> = column(&rows, c).iter().map(|v| v.abs()).collect();
        let small = py_min(1.0, 58.0 / py_max(1.0, percentile(&mut far, if longer { 98.0 } else { 100.0 })?));
        for v in rows.iter_mut().filter_map(|row| row.get_mut(c)) {
            *v = clip(*v * small, -58.0, 58.0);
        }
    }
    let arms: Vec<[f64; 12]> = (0..t.len())
        .map(|i| {
            let mut out = [0.0; 12];
            let parts = [(&left.upper, UPPER), (&right.upper, UPPER), (&left.fore, FORE), (&right.fore, FORE)];
            for (slots, (part, w)) in out.as_chunks_mut::<3>().0.iter_mut().zip(parts) {
                *slots = scale(part.get(i).copied().unwrap_or([f64::NAN; 3]), w);
            }
            out
        })
        .collect();
    let line = series::unwrap(&shoulders.iter().map(|v| v[2].atan2(v[0])).collect::<Vec<_>>());
    let turning: Vec<f64> = series::gradient(&line, 1.0)?.into_iter().map(f64::abs).collect();
    let mut rows = hits(&rows, &arms, &turning, FINE, 0.3)?;
    rows.iter_mut().for_each(straighten);
    let from = usize::try_from(pad * FINE).unwrap_or(0);
    let till = usize::try_from(pad.saturating_add(counts).saturating_mul(FINE).saturating_add(1)).unwrap_or(0);
    rows.truncate(till);
    rows.drain(..from.min(rows.len()));
    Ok(rows)
}

fn kept<T: Copy>(rows: &[T], good: &[bool]) -> Vec<T> {
    rows.iter().zip(good).filter(|(_, good)| **good).map(|(row, _)| *row).collect()
}

/// The count at which a dance begins, its poses, and the counts from which to which the dancer was seen.
pub type Whole = (usize, Vec<Pose>, Vec<[usize; 2]>);

/// All that was seen of a dance: the count at which it begins, its poses as `her` makes them, and from which count to which the
/// dancer was really seen. Between those the poses only lead from one to the other.
pub fn whole(body: &Dance, lengths: &Lengths, at: &[f64]) -> Result<Whole, Fault> {
    let good: Vec<bool> = body.sure.iter().map(|sure| *sure >= SEEN).collect();
    if body.t.len() != good.len() {
        return Err(Fault::Index);
    }
    let t = kept(body.t, &good);
    let (first, counts) = match (t.first(), t.last()) {
        (Some(&from), Some(&till)) => {
            let first = place_of(at, from, false);
            let till = place_of(at, till, true);
            (first, i64::try_from(till).unwrap_or(0).saturating_sub(1).saturating_sub(i64::try_from(first).unwrap_or(0)))
        }
        _ => (0, 0),
    };
    if counts < LEAST {
        return Ok((first, vec![[0.0; SIZE]], Vec::new()));
    }
    let number = usize::try_from(counts).map_err(|_wrong| Fault::Index)?;
    let edges = at.get(first..first.saturating_add(number).saturating_add(1).min(at.len())).ok_or(Fault::Index)?;
    if edges.windows(2).any(|w| if let &[a, b] = w { a > b } else { false }) {
        return Err(Fault::Value);
    }
    let mut pictures = vec![0_u32; edges.len().saturating_sub(1)];
    let end = edges.last().copied();
    for &x in &t {
        let bin = if end == Some(x) { pictures.len().checked_sub(1) } else { edges.partition_point(|e| *e <= x).checked_sub(1) };
        if let Some(count) = bin.and_then(|bin| pictures.get_mut(bin)) {
            *count = count.saturating_add(1);
        }
    }
    let seen = pictures.iter().zip(edges.windows(2)).map(|(&count, w)| {
        let long = if let &[a, b] = w { b - a } else { f64::NAN };
        f64::from(count) >= 0.6 * long * FPS
    });
    let mut spans: Vec<[usize; 2]> = Vec::new();
    let mut from = None;
    for (i, seen) in seen.chain([false]).enumerate() {
        match (from, seen) {
            (None, true) => from = Some(i),
            (Some(a), false) => {
                from = None;
                match spans.last_mut() {
                    Some(last) if a.saturating_sub(last[1]) <= BLINK => last[1] = i,
                    _ => spans.push([a, i]),
                }
            }
            _ => {}
        }
    }
    spans.retain(|[a, z]| i64::try_from(z.saturating_sub(*a)).is_ok_and(|long| long >= LEAST));
    // what was guessed in between pulls at nothing
    let (way, turns) = (kept(body.way, &good), kept(body.turns, &good));
    let clear = Dance { t: &t, way: &way, turns: &turns, sure: body.sure, hands: body.hands };
    let one = i64::try_from(first).map_err(|_wrong| Fault::Overflow)?;
    Ok((first, her(&clear, lengths, at, one, counts)?, spans))
}

/// The seconds of the keys of `counts` counts from count `one` on, and of the one they arrive at.
pub fn moments(at: &[f64], one: i64, counts: i64) -> Result<Vec<f64>, Fault> {
    seconds(at, 0, one, counts.saturating_mul(FINE).saturating_add(1))
}

/// What her hands do on the same keys as the rows of `her`, her left one first: how straight every finger is, thumb first, and how
/// near thumb and index are, 0 to 9.
pub fn fingers(body: &Dance, at: &[f64], one: i64, counts: i64) -> Result<Vec<[[u8; 6]; 2]>, Fault> {
    let t = moments(at, one, counts)?;
    let mut good: Vec<bool> = body.sure.iter().map(|sure| *sure >= SEEN).collect();
    if !good.iter().any(|g| *g) {
        good.fill(true);
    }
    if body.hands.len() != good.len() || body.t.len() != good.len() {
        return Err(Fault::Index);
    }
    let (hands, seen) = (kept(body.hands, &good), kept(body.t, &good));
    if seen.is_empty() {
        return Err(Fault::Value);
    }
    Ok(t.into_iter()
        .map(|x| {
            let keys: [u8; 12] = std::array::from_fn(|c| {
                let v = series::interp_by(x, &seen, |i| hands.get(i).and_then(|h| h.get(c)).copied().unwrap_or(f64::NAN));
                unsigned(clip((v * 9.0).round_ties_even(), 0.0, 9.0))
            });
            let [a, b, c, d, e, f, g, h, i, j, k, l] = keys;
            [[a, b, c, d, e, f], [g, h, i, j, k, l]]
        })
        .collect())
}

fn unsigned(v: f64) -> u8 {
    num::trunc(v).ok().and_then(|v| u8::try_from(v).ok()).unwrap_or(0)
}

/// The bytes of fingers or bends in base64.
pub fn pack_bytes(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

// ------------------------------------------------------------------ every joint of every finger

/// Every joint of the fingers of both hands, thumb to little finger, from the root to the tip.
pub type Hands<T> = [[[T; 3]; 5]; 2];

/// How far every joint of the fingers is turned in a picture, 0 to 1, and whether that can be told. A joint needs its own three points
/// only: one finger that is hidden takes nothing from the others.
pub fn joints(xy: &[[f64; 2]; POINTS], sure: &[f64; POINTS]) -> (Hands<f64>, Hands<bool>) {
    let mut value = [[[0.0; 3]; 5]; 2];
    let mut good = [[[false; 3]; 5]; 2];
    for ((value, good), start) in value.iter_mut().zip(&mut good).zip(HAND) {
        // points of a hand along every finger, from the wrist to the tip
        let chains: [[(f64, bool, [f64; 2]); 5]; 5] = std::array::from_fn(|f| {
            std::array::from_fn(|n| {
                let k = if n == 0 { start } else { start.saturating_add(f.saturating_mul(4)).saturating_add(n) };
                let at = xy.get(k).copied().unwrap_or([f64::NAN; 2]);
                let told = sure.get(k).is_some_and(|s| *s >= SURE) && at.iter().all(|v| v.is_finite());
                (0.0, told, if told { at } else { [0.0; 2] })
            })
        });
        let bones: [[(f64, bool, [f64; 2]); 4]; 5] = chains.map(|chain| {
            std::array::from_fn(|n| {
                let (Some(&(_, ta, a)), Some(&(_, tb, b))) = (chain.get(n), chain.get(n.saturating_add(1))) else {
                    return (0.0, false, [0.0; 2]);
                };
                let bone = sub(b, a);
                (bone[0].hypot(bone[1]), ta && tb, bone)
            })
        });
        let palm = bones.iter().skip(1).fold(0.0, |palm, finger| maximum(palm, if finger[0].1 { finger[0].0 } else { 0.0 }));
        let least = maximum(SHORT_PX, SHORT * palm);
        for ((value, good), (finger, folded)) in value.iter_mut().zip(good.iter_mut()).zip(bones.iter().zip(FOLDED)) {
            for (((value, good), pair), folded) in value.iter_mut().zip(good.iter_mut()).zip(finger.windows(2)).zip(folded) {
                let &[(long_a, whole_a, a), (long_b, whole_b, b)] = pair else { continue };
                let turn = (a[0] * b[1] - a[1] * b[0]).atan2(dot(a, b)).abs();
                *value = clip((turn - SLACK) / (folded - SLACK), 0.0, 1.0);
                *good = whole_a && long_a >= least && whole_b && long_b >= least;
            }
        }
    }
    (value, good)
}

/// The points of one dancer as `skeleton.points` gives them, in seconds and pixels.
pub struct Points<'a> {
    pub t: &'a [f64],
    pub xy: &'a [[[f64; 2]; POINTS]],
    pub score: &'a [[f64; POINTS]],
    pub who: &'a [f64],
    pub video: &'a [f64],
}

fn flat<T: Copy + Default>(hands: Hands<T>) -> [T; 30] {
    let mut out = [T::default(); 30];
    out.iter_mut().zip(hands.into_iter().flatten().flatten()).for_each(|(out, v)| *out = v);
    out
}

/// How far every joint of her fingers is bent at `times`: 0 is straight, 254 wholly bent, `UNSEEN` what nobody can tell; a row of 30
/// for every time. Nothing is made up between two dancers, two videos or over a gap; when there are no points, or broken ones,
/// nothing can be told at all.
pub fn bends(points: Option<&Points>, times: &[f64]) -> Vec<[u8; 30]> {
    let mut keys = vec![[UNSEEN; 30]; times.len()];
    let Some(p) = points else { return keys };
    let t = p.t;
    if t.is_empty() || !t.iter().all(|t| t.is_finite()) || t.windows(2).any(|w| if let &[a, b] = w { b - a <= 0.0 } else { false }) {
        return keys;
    }
    let (mut value, mut good): (Vec<[f64; 30]>, Vec<[bool; 30]>) =
        p.xy.iter().zip(p.score).map(|(xy, score)| joints(xy, score)).map(|(v, g)| (flat(v), flat(g))).unzip();
    for (good, who) in good.iter_mut().zip(p.who) {
        if who.is_nan() || *who < 0.0 {
            *good = [false; 30];
        }
    }
    let mut run = Vec::with_capacity(t.len());
    let mut number = 0_u32;
    let (mut who_before, mut video_before) = (None, None);
    for (&who, &video) in p.who.iter().zip(p.video) {
        if who_before.replace(who).is_some_and(|w: f64| w != who) | video_before.replace(video).is_some_and(|v: f64| v != video) {
            number = number.saturating_add(1);
        }
        run.push(number);
    }
    // without the shiver of a measurement, wherever a picture has neighbours of its own kind; one wrong picture leaves no trace
    let amid: Vec<[bool; 30]> = good
        .windows(3)
        .zip(run.windows(3).zip(t.windows(3)))
        .map(|(good, (run, t))| {
            let (&[a, b, c], &[first, _, last], &[from, _, till]) = (good, run, t) else { return [false; 30] };
            let kind = first == last && till - from <= GAP_S + EXACT_S;
            std::array::from_fn(|i| kind && [a, b, c].iter().all(|row| row.get(i) == Some(&true)))
        })
        .collect();
    let calms: [fn(f64, f64, f64) -> f64; 2] = [|a, b, c| median(&mut [a, b, c]), |a, b, c| (a + 2.0 * b + c) / 4.0];
    for calm in calms {
        let was = value.clone();
        for ((row, amid), w) in value.iter_mut().skip(1).zip(&amid).zip(was.windows(3)) {
            let &[a, b, c] = w else { continue };
            for ((((v, amid), a), b), c) in row.iter_mut().zip(amid).zip(a).zip(b).zip(c) {
                if *amid {
                    *v = calm(a, b, c);
                }
            }
        }
    }
    for c in 0..30 {
        let seen: Vec<usize> = good.iter().enumerate().filter(|(_, g)| g.get(c) == Some(&true)).map(|(i, _)| i).collect();
        let there: Vec<f64> = seen.iter().filter_map(|&i| t.get(i)).copied().collect();
        let Some(top) = seen.len().checked_sub(1) else { continue };
        let at = |j: usize| {
            let i = seen.get(j).copied().unwrap_or(0);
            (
                there.get(j).copied().unwrap_or(f64::NAN),
                value.get(i).and_then(|row| row.get(c)).copied().unwrap_or(f64::NAN),
                run.get(i).copied(),
            )
        };
        for (row, &x) in keys.iter_mut().zip(times) {
            let z = place_of(&there, x, false).min(top);
            let ((before, v_before, run_before), (after, v_after, run_after)) = (at(z.saturating_sub(1)), at(z));
            let gap = after - before;
            let between = x >= before && x <= after && gap <= GAP_S + EXACT_S && run_before == run_after;
            let last = (x - after).abs() <= (x - before).abs();
            let on = (x - if last { after } else { before }).abs() <= EXACT_S;
            if !(between || on) {
                continue;
            }
            let f = if between {
                (x - before) / maximum(gap, 1e-9)
            } else if last {
                1.0
            } else {
                0.0
            };
            if let Some(key) = row.get_mut(c) {
                *key = unsigned(((v_before * (1.0 - f) + v_after * f) * 254.0).round_ties_even());
            }
        }
    }
    keys
}
