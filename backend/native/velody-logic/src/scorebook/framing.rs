//! Candidate rail only. Predict head overlap on a level stage; the four real pictures, including hands, scenery and text,
//! are still judged against the original camera and the operator's independent framing.

use super::{AIR, MOST};
use crate::formation::{Actor, Camera};
use crate::motion::Pose;
use std::borrow::Cow;
use std::ops::Range;

/// `motion::pack` column 1. Keep one byte per picture, not a second cast of poses or a decoded copy of the tables.
const LIFT_STEP: f64 = 0.75;
/// `blocking.js` WIDE and TALL in standing heights (`ensemble.js` HIGH is three radii).
const HALF_WIDTH: f64 = 2.8 / 3.0;
const HEIGHT: f64 = 4.3 / 3.0;

pub(super) struct Member<'a> {
    root: &'a [[f64; 2]],
    track: &'a [i64],
    observed: &'a [bool],
    lift: Vec<u8>,
}

impl<'a> Member<'a> {
    pub(super) fn new(actor: &'a Actor, rows: &[Pose]) -> Self {
        let lift = rows
            .iter()
            .map(|row| {
                let steps = (row[1] / LIFT_STEP).round_ties_even().clamp(0.0, 127.0);
                crate::py::num::trunc(steps).ok().and_then(|n| u8::try_from(n).ok()).unwrap_or_default()
            })
            .collect();
        Self { root: &actor.root, track: &actor.track, observed: &actor.observed, lift }
    }
}

/// No entrances, exits, substitutions or bridges, even if the number of dancers stays the same.
fn eligible(camera: &Camera, cast: &[Member], frames: Range<usize>) -> Option<()> {
    if camera.observed.get(frames.clone())?.contains(&false) {
        return None;
    }
    let mut on = 0_usize;
    for member in cast {
        let tracks = member.track.get(frames.clone())?;
        let &first = tracks.first()?;
        if first < 0 || tracks.iter().any(|&t| t != first) {
            return None;
        }
        if first > 0 {
            if member.observed.get(frames.clone())?.contains(&false) {
                return None;
            }
            on = on.saturating_add(1);
        }
    }
    if on < 4 {
        return None;
    }

    // A nearly stationary front wide, not a pan, an overhead or a close-up. Bound the whole excursion, not just the ends.
    let mut bounds = [(f64::INFINITY, f64::NEG_INFINITY); 7];
    for (&[yaw, up, roll, range], &[x, y, z]) in camera.rail.get(frames.clone())?.iter().zip(camera.aim.get(frames)?) {
        if yaw.abs() > 10.0 || !(0.0..=25.0).contains(&up) || roll.abs() > 2.0 || range < 4.0 || y <= 0.0 {
            return None;
        }
        for ((lo, hi), v) in bounds.iter_mut().zip([yaw, up, roll, x, y, z, range]) {
            *lo = lo.min(v);
            *hi = hi.max(v);
        }
    }
    let limits = [1.0, 1.0, 1.0, 0.05, 0.05, 0.05, 0.02 * bounds[6].0];
    bounds.into_iter().zip(limits).all(|((lo, hi), limit)| hi - lo <= limit).then_some(())
}

#[derive(Clone, Copy, Default)]
struct Head {
    x: f64,
    y: f64,
    radius: f64,
    height: f64,
    far_squared: f64,
    clearance: f64,
}

impl Head {
    /// `rehearsal.mjs` protects the middle half of the farther circle. Express the signed margin in its radii.
    fn behind(&mut self, nearer: &Self) {
        let apart = (self.x - nearer.x).hypot(self.y - nearer.y);
        self.clearance = self.clearance.min((apart - nearer.radius) / self.radius - 0.5);
    }
}

/// Perspective slopes in the planned 52° × 16:9 lens, with the measured yaw, elevation, roll, aim and equivalent range.
fn picture<'a>(camera: &Camera, cast: &[Member], frame: usize, extra: f64, heads: &'a mut [Head; MOST]) -> Option<&'a [Head]> {
    let &[yaw, up, roll, range] = camera.rail.get(frame)?;
    let &[ax, ay, az] = camera.aim.get(frame)?;
    let (sa, ca) = yaw.to_radians().sin_cos();
    let (se, ce) = (up + extra).to_radians().sin_cos();
    let (sr, cr) = roll.to_radians().sin_cos();
    // `take.js` stands the card on its sole, along normalized (0.6 camera up + 0.4 vertical).
    let unit = (0.52 + 0.48 * ce * cr).sqrt();
    let right = -0.4 * ce * sr / unit;
    let rise = (0.6 + 0.4 * ce * cr) / unit;
    let nearer = 0.4 * se / unit;
    let ty = 0.94 * 26.0_f64.to_radians().tan(); // `Score.lacks` margin.
    let tx = ty * 16.0 / 9.0;
    let mut used = 0_usize;
    for member in cast {
        if *member.track.get(frame)? == 0 {
            continue;
        }
        let &[x, z] = member.root.get(frame)?;
        let (x, z) = (x - ax, z - az);
        let (side, front) = (x * ca - z * sa, z * ca + x * sa);
        let high = -ay * ce - front * se;
        let (u, v) = (side * cr - high * sr, high * cr + side * sr);
        let depth = range + ay * se - front * ce;
        let lift = f64::from(*member.lift.get(frame)?) * LIFT_STEP / AIR;
        let top = HEIGHT + lift;
        // Enclose both the upright planning box and the tilted card, including roll, at their nearest possible depth.
        let near = depth - top * se - HALF_WIDTH * sr.abs();
        if near < 3.0
            || u.abs() + HALF_WIDTH + top * sr.abs() > tx * near
            || v.abs().max((v + top).abs()) + HALF_WIDTH * sr.abs() > ty * near
        {
            return None;
        }
        let h = 2.0 / 3.0 + lift;
        let d = depth - h * nearer;
        // The painter orders cards by horizontal eye distance, not by screen y or roster order.
        let mut head = Head {
            x: (u + h * right) / d,
            y: (v + h * rise) / d,
            radius: (1.0 / 3.0) / d,
            height: (v + top * rise) / (depth - top * nearer) - v / depth,
            far_squared: (side + h * 0.6 * sr / unit).powi(2) + (range * ce - front + h * 0.6 * se * cr / unit).powi(2),
            clearance: f64::INFINITY,
        };
        for other in heads.get_mut(..used)? {
            if other.far_squared < head.far_squared {
                head.behind(other);
            } else if head.far_squared < other.far_squared {
                other.behind(&head);
            }
        }
        *heads.get_mut(used)? = head;
        used = used.saturating_add(1);
    }
    heads.get(..used)
}

/// Reserve some of the signature-section framing budget for actual movement. A newly hidden head vetoes the entire shot.
fn saved(before: &[Head], after: &[Head]) -> Option<usize> {
    let shift = 2.0 * 0.04 * 26.0_f64.to_radians().tan();
    let mut count = 0_usize;
    for (a, b) in before.iter().zip(after) {
        if (b.x - a.x).abs().max((b.y - a.y).abs()) > shift
            || !(0.92..=1.08).contains(&(b.radius / a.radius))
            || !(0.92..=1.08).contains(&(b.height / a.height))
            || b.clearance < a.clearance.min(0.0)
        {
            return None;
        }
        // A tangent is not a convincing gain. Leave room for sway and the four-decimal package rounding.
        if a.clearance < 0.0 && b.clearance >= 0.1 {
            count = count.saturating_add(1);
        }
    }
    Some(count)
}

fn choose<const N: usize>(
    camera: &Camera,
    cast: &[Member],
    frames: impl ExactSizeIterator<Item = usize>,
    offsets: [f64; N],
) -> Option<f64> {
    let mut original = [Head::default(); MOST];
    let mut raised = [Head::default(); MOST];
    let mut gains = [Some(0_usize); N];
    let mut hidden = 0_usize;
    let minimum = frames.len().div_ceil(4);
    for frame in frames {
        let before = picture(camera, cast, frame, 0.0, &mut original)?;
        hidden = hidden.saturating_add(before.iter().filter(|p| p.clearance < 0.0).count());
        for (&extra, gain) in offsets.iter().zip(&mut gains) {
            if let Some(total) = *gain {
                *gain = picture(camera, cast, frame, extra, &mut raised)
                    .and_then(|after| saved(before, after))
                    .map(|n| total.saturating_add(n));
            }
        }
        if gains.iter().all(Option::is_none) {
            return None;
        }
    }
    // Require at least one hidden actor-frame per four frames and recover at least a quarter of those. Prefer less tilt on ties.
    if hidden < minimum {
        return None;
    }
    let (mut best, mut most) = (None, 0);
    for (offset, gain) in offsets.into_iter().zip(gains) {
        if let Some(n) = gain
            && n > most
            && n >= hidden.div_ceil(4)
        {
            (best, most) = (Some(offset), n);
        }
    }
    best
}

/// One positive offset per eligible shot, never a per-frame winner. Rank at most 180 pictures, then check the winner on every
/// frame. Copy the rail only on the first change. The measured camera remains available intact for the independent reference.
pub(super) fn rail<'a>(camera: &'a Camera, cast: &[Member<'_>]) -> Cow<'a, [[f64; 4]]> {
    let mut out = Cow::Borrowed(camera.rail.as_slice());
    if cast.len() < 4 {
        return out;
    }
    let mut end = 0_usize;
    for shot in camera.shot.chunk_by(|a, b| a == b) {
        let start = end;
        end = start.saturating_add(shot.len());
        let frames = start..end;
        if eligible(camera, cast, frames.clone()).is_none() {
            continue;
        }
        let step = shot.len().div_ceil(180);
        let Some(extra) = choose(camera, cast, frames.clone().step_by(step), [2.0, 4.0]) else { continue };
        if step > 1 && choose(camera, cast, frames.clone(), [extra]).is_none() {
            continue;
        }
        for row in out.to_mut().get_mut(frames).unwrap_or_default() {
            row[1] += extra;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRONT: [f64; 4] = [0.0, 10.0, 0.0, 13.0];
    const ROOTS: [[f64; 2]; 4] = [[0.0, 1.3], [0.0, -1.3], [-1.4, 0.0], [1.4, 0.0]];

    fn camera(n: usize) -> Camera {
        Camera {
            rail: vec![FRONT; n],
            aim: vec![[0.0, 0.55, 0.0]; n],
            shot: vec![1; n],
            observed: vec![true; n],
            distance: vec![13.0; n],
            fov: vec![52.0; n],
            source: String::new(),
        }
    }

    fn member<'a, const N: usize>(root: &'a [[f64; 2]; N], track: &'a [i64; N]) -> Member<'a> {
        Member { root, track, observed: &[true; N], lift: vec![0; N] }
    }

    fn group<const N: usize>([a, b, c, d]: &[[[f64; 2]; N]; 4]) -> [Member<'_>; 4] {
        [member(a, &[1; N]), member(b, &[2; N]), member(c, &[3; N]), member(d, &[4; N])]
    }

    #[test]
    fn keeps_the_pair_until_the_cut_and_preserves_the_measured_movement() {
        let roots = ROOTS.map(|root| [root; 4]);
        let mut cast = group(&roots);
        cast[2].track = &[0, 0, 3, 3];
        cast[3].track = &[0, 0, 4, 4];
        let mut cam = camera(4);
        cam.rail = vec![FRONT, FRONT, FRONT, [0.2, 10.25, -0.2, 13.1]];
        assert!(matches!(rail(&cam, &cast), Cow::Borrowed(_)));
        cam.shot = vec![1, 1, 2, 2];
        assert_eq!(rail(&cam, &cast).as_ref(), &[FRONT, FRONT, [0.0, 14.0, 0.0, 13.0], [0.2, 14.25, -0.2, 13.1]]);
        assert_eq!(cam.rail, [FRONT, FRONT, FRONT, [0.2, 10.25, -0.2, 13.1]]);
    }

    #[test]
    fn leaves_clear_or_unobserved_groups_and_directed_shots_alone() {
        let clear = [-1.5, -0.5, 0.5, 1.5].map(|x| [[x, 0.0]; 3]);
        let mut cam = camera(3);
        assert!(matches!(rail(&cam, &group(&clear)), Cow::Borrowed(_)));
        let roots = ROOTS.map(|root| [root; 3]);
        let mut cast = group(&roots);
        cast[1].observed = &[true, false, true];
        assert!(matches!(rail(&cam, &cast), Cow::Borrowed(_)));
        let cast = group(&roots);
        cam.observed = vec![true, false, true];
        assert!(matches!(rail(&cam, &cast), Cow::Borrowed(_)));
        cam.observed.fill(true);
        for middle in [[0.0, 11.1, 0.0, 13.0], [0.0, 10.0, 0.0, 13.3], [0.0, 10.0, 0.0, 3.0]] {
            cam.rail = vec![FRONT, middle, FRONT];
            assert!(matches!(rail(&cam, &cast), Cow::Borrowed(_)));
        }
    }

    #[test]
    fn a_single_lift_between_ranked_frames_vetoes_clipping() -> Result<(), &'static str> {
        let mut roots = ROOTS.map(|root| [root; 181]);
        roots[3].fill([9.45, 0.0]);
        let mut cast = group(&roots);
        let cam = camera(181);
        assert!(matches!(rail(&cam, &cast), Cow::Owned(_)));
        *cast[3].lift.get_mut(1).ok_or("missing second key")? = 127;
        assert!(matches!(rail(&cam, &cast), Cow::Borrowed(_)));
        Ok(())
    }
}
