//! From what the videos of a performance showed (`formation`) to what the drops dance, and to the evidence that is held against
//! it (`backend/stage/scorebook.py`).
//!
//! [`compose`] is the package of an edition, as `editions.py` and `web/ensemble.js` read it. [`reference`] is what was measured,
//! unrounded, as `dance_review::compare` and the ledger's review want it; it has never seen a package. Sections and views are the
//! operator's, in the format of `dance_review`: views is `{view: {member: {"framing": (n, 3)}}}` for everybody whom a section
//! protects. Both refuse as long as anything is open: in the manifest, in the footage, or between the two.
//!
//! A body is read in the picture of a camera. It is turned here to the stage by the direction from which that camera saw this
//! dancer, and it stays upright, as `formation` takes it to be. The way over the floor is the root alone, so a table never moves
//! anybody aside. Each pose uses the calibration of the camera that supplied it, even when the director was looking elsewhere.
//!
//! Only the Python parity path bridges up to `formation::BRIDGE` missing frames. [`compose_candidate`] requires
//! uninterrupted measurements and adjusts the package lens without changing the independent reference.

mod continuity;
mod framing;

use crate::answer::reader::Json;
use crate::dance_review::{self, Report};
use crate::editions::{self as rules, Manifest, Role};
use crate::formation::{self, Actor, BODY, BRIDGE, Policy, Recovered};
use crate::motion::{self, BONES, Pose, SIZE};
use crate::series::{self, V3, interp, maximum, minimum};
use crate::skeleton::{self, POINTS, Posture, SHORT, Seen, TALL};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

const FPS: f64 = 30.0;
/// Frames of one second.
const RATE: usize = 30;
/// Drops that `web/ensemble.js` has room for.
const MOST: usize = 13;
/// Units of `lift` in a standing height: that is three radii of 60 (`ensemble.js`), and `body.js` shows 0.85 of a lift.
const AIR: f64 = 3.0 * 60.0 / 0.85;
/// `formation.py` does not use what it doubts, and then reports a gap.
const ANSWERED: [&str; 5] = ["unmarked_cut", "track_leap", "track_across_cut", "duplicate", "crossing"];
/// Gaps that are no mere blink.
const CONTRADICTED: [&str; 3] = ["conflict", "duplicate", "crossing"];
/// `dance_review.WAVE`, from the hips up to the shoulders.
const CONTOUR: [f64; 4] = [1.0, 2.0 / 3.0, 1.0 / 3.0, 0.0];
/// Hips, knees, ankles, shoulders, elbows and wrists of both sides.
const LIMBS: std::ops::Range<usize> = 5..17;
/// Frames for which a foot stays, and by how much a standing foot may shiver (`formation.py`).
const STILL: i64 = 6;
const STAYS: f64 = 0.014;
/// Frames at both ends of a role in which somebody may still be coming (`editions.EDGE`).
const EDGE: usize = 2;
/// Of a point, `float32` as the scores are.
const SEEN: f32 = 0.3;

/// What Python raises: its class and its words.
#[derive(Debug)]
pub struct Refused {
    pub name: &'static str,
    pub words: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.words)
    }
}

impl std::error::Error for Refused {}

fn refused(words: impl Into<String>) -> Refused {
    Refused { name: "ValueError", words: words.into() }
}

fn raised(name: &'static str) -> impl Fn(&str) -> Refused {
    move |words| Refused { name, words: words.to_owned() }
}

fn rule(wrong: rules::Error, what: &str) -> Refused {
    Refused { name: wrong.name(), words: what.to_owned() }
}

fn at<T: Copy + Default>(of: &[T], i: usize) -> T {
    of.get(i).copied().unwrap_or_default()
}

/// `editions._numbers`: of this length, and all finite.
fn numbers(long: usize, n: usize, finite: bool, what: std::fmt::Arguments<'_>, shape: &str) -> Result<(), Refused> {
    if long == n && finite { Ok(()) } else { Err(refused(format!("{what}: not {shape} numbers"))) }
}

fn finite<'a>(values: impl IntoIterator<Item = &'a f64>) -> bool {
    values.into_iter().all(|v| v.is_finite())
}

// ------------------------------------------------------------------ whether everything is settled

struct Settled<'a> {
    m: Manifest,
    n: usize,
    cast: Vec<String>,
    /// In the order of the cast.
    actors: Vec<&'a Actor>,
}

fn actor_of<'a>(recovered: &'a Recovered, who: &str) -> Option<&'a Actor> {
    recovered.actors.iter().find(|(name, _)| name == who).map(|(_, actor)| actor)
}

fn settled<'a>(manifest: &Value, recovered: &'a Recovered, policy: Policy) -> Result<Settled<'a>, Refused> {
    let m = rules::check(manifest).map_err(|wrong| rule(wrong, "manifest: not one of an edition"))?;
    let blockers = rules::blockers(&m).map_err(|wrong| rule(wrong, "manifest: not one of an edition"))?;
    if let Some(b) = blockers.first() {
        return Err(refused(format!("manifest: {}: {}", b.rule, b.what)));
    }
    let cast: Vec<String> = m.roster.members.iter().map(|p| p.id.clone()).collect();
    let n = m.recording.frames.and_then(|n| usize::try_from(n).ok());
    let same = recovered.edition.as_deref() == Some(m.evidence.edition.as_str()) && n == Some(recovered.frames);
    let n = n.filter(|_| same).ok_or_else(|| refused("footage: of another edition or length"))?;
    if cast.len() > MOST {
        return Err(refused(format!("roster: more than {MOST}")));
    }
    if let Some(b) = recovered.blockers.first() {
        let id = b.id.as_deref().unwrap_or("None");
        return Err(refused(format!("footage: {} {id} from {} to {}: {}", b.scope, b.from, b.till, b.why)));
    }
    if let Some(c) = recovered.conflicts.iter().find(|c| !c.settled.unwrap_or(false) && !ANSWERED.contains(&c.kind.as_str())) {
        return Err(refused(format!("footage: {} in {} from {} to {}", c.kind, c.source, c.from, c.till)));
    }
    if let Some(g) = recovered.gaps.iter().find(|g| !g.filled || CONTRADICTED.contains(&g.why)) {
        return Err(refused(format!("footage: {} from {} to {}: {}", g.member, g.from, g.till, g.why)));
    }
    sources(&m, recovered)?;
    if policy == Policy::Candidate {
        continuity::required(&m, recovered)?;
    }
    let actors = actors(&m, recovered, n, &cast)?;
    Ok(Settled { m, n, cast, actors })
}

fn sources(m: &Manifest, recovered: &Recovered) -> Result<(), Refused> {
    let used: Vec<_> = recovered.sources.iter().filter(|s| s.used).collect();
    for s in &used {
        let told = m.evidence.sources.iter().rev().find(|told| told.id == s.id);
        let same = told.is_some_and(|told| {
            Some(told.kind.as_str()) == s.kind.as_deref()
                && told.status == "analysed"
                && told.performance.as_deref() == Some(m.evidence.edition.as_str())
        });
        if !same {
            return Err(refused(format!("source {}: not the one of the manifest", s.id)));
        }
    }
    let wide = |s: &&formation::SourceReport| {
        s.kind.as_deref() == Some("wide") && s.geometry.iter().any(|g| g.how.is_some_and(|how| !how.is_empty()))
    };
    if !used.iter().any(wide) {
        return Err(refused("footage: no wide video that shows the stage"));
    }
    let directed =
        recovered.camera.as_ref().filter(|camera| used.iter().any(|s| s.kind.as_deref() == Some("broadcast") && s.id == camera.source));
    let camera = directed.ok_or_else(|| refused("footage: no directed camera"))?;
    let n = recovered.frames;
    numbers(camera.rail.len(), n, finite(camera.rail.as_flattened()), format_args!("camera rail"), &format!("{n} x 4"))?;
    numbers(camera.aim.len(), n, finite(camera.aim.as_flattened()), format_args!("camera aim"), &format!("{n} x 3"))?;
    numbers(camera.distance.len(), n, finite(&camera.distance), format_args!("camera distance"), &format!("{n}"))?;
    numbers(camera.shot.len(), n, true, format_args!("camera shot"), &format!("{n}"))?;
    let backwards = camera.shot.windows(2).any(|w| if let &[a, b] = w { b < a } else { false });
    if camera.shot.iter().any(|&s| s < 1) || backwards {
        return Err(refused("camera shot: not in order"));
    }
    Ok(())
}

fn actors<'a>(m: &Manifest, recovered: &'a Recovered, n: usize, cast: &[String]) -> Result<Vec<&'a Actor>, Refused> {
    let named: BTreeSet<&str> = recovered.actors.iter().map(|(name, _)| name.as_str()).collect();
    if named != cast.iter().map(String::as_str).collect() {
        return Err(refused("footage: not the members of the roster"));
    }
    let roster = || refused("footage: not the members of the roster");
    let mut taken = BTreeSet::new();
    let mut on: Vec<Vec<bool>> = Vec::with_capacity(cast.len());
    let mut all = Vec::with_capacity(cast.len());
    for who in cast {
        let a = actor_of(recovered, who).ok_or_else(roster)?;
        numbers(a.root.len(), n, finite(a.root.as_flattened()), format_args!("{who} root"), &format!("{n} x 2"))?;
        let feet = finite(a.feet.as_flattened().as_flattened());
        numbers(a.feet.len(), n, feet, format_args!("{who} feet"), &format!("{n} x 2 x 3"))?;
        numbers(a.track.len(), n, true, format_args!("{who} track"), &format!("{n}"))?;
        let there: Vec<bool> = a.track.iter().map(|&t| t > 0).collect();
        let own: BTreeSet<i64> = a.track.iter().copied().filter(|&t| t > 0).collect();
        if own.len() != 1 || own.iter().any(|t| taken.contains(t)) {
            return Err(refused(format!("{who}: not one dancer of their own")));
        }
        taken.extend(own);
        let placed = |i: usize| at(&a.observed, i) || at(&a.interpolated, i);
        if there.iter().enumerate().any(|(i, &there)| there && !placed(i)) {
            return Err(refused(format!("{who}: on stage without a place")));
        }
        let mut danced = vec![false; n];
        for claim in &m.roles {
            let role = &claim.role;
            if role.role == "dance" && role.members.contains(who) {
                let from = usize::try_from(role.time.from).unwrap_or(0).min(n);
                let till = usize::try_from(role.time.till).unwrap_or(0).clamp(from, n);
                danced.get_mut(from..till).unwrap_or_default().fill(true);
            }
        }
        let unsaid: Vec<bool> = there.iter().zip(&danced).map(|(&on, &danced)| on && !danced).collect();
        if let Some((lo, hi)) = formation::runs(&unsaid).into_iter().find(|(lo, hi)| hi.saturating_sub(*lo) > EDGE) {
            return Err(refused(format!("{who}: on stage from {lo} to {hi}, and the manifest does not say so")));
        }
        on.push(there);
        all.push(a);
    }
    for claim in &m.roles {
        let role = &claim.role;
        let (lo, hi) = rules::inside(role.time);
        for who in &role.members {
            let there = cast
                .iter()
                .position(|c| c == who)
                .and_then(|i| on.get(i))
                .ok_or(Refused { name: "KeyError", words: crate::py::text::repr_str(who) })?;
            let lo = usize::try_from(lo).unwrap_or(0).min(there.len());
            let hi = usize::try_from(hi).unwrap_or(0).clamp(lo, there.len());
            if !rules::voice(&role.role) && !there.get(lo..hi).unwrap_or_default().iter().all(|&on| on) {
                return Err(refused(format!("{} from {}: {who} is off", role.role, role.time.from)));
            }
        }
    }
    for (i, one) in all.iter().enumerate() {
        for (j, other) in all.iter().enumerate().skip(i.saturating_add(1)) {
            let (p, q) = (&one.points, &other.points);
            let twice = (0..p.who.len().min(q.who.len())).find(|&k| {
                p.who.get(k).is_some_and(|&w| w >= 0)
                    && q.who.get(k).is_some_and(|&w| w >= 0)
                    && one.source.get(k) == other.source.get(k)
                    && p.xy.get(k).and_then(|xy| xy.get(..BODY)) == q.xy.get(k).and_then(|xy| xy.get(..BODY))
            });
            if let Some(k) = twice {
                let (one, other) = (cast.get(i).map_or("", String::as_str), cast.get(j).map_or("", String::as_str));
                return Err(refused(format!("{one} and {other}: the same body at {k}")));
            }
        }
    }
    Ok(all)
}

// ------------------------------------------------------------------ the body, on the stage

/// Every shot of a body by itself, so that nothing runs from one camera into the next. One that is too short to make up for what
/// is hidden counts only when each limb was seen in most of its pictures; less than [`STILL`] frames tell nothing.
fn pieces(points: &formation::Points) -> Result<Vec<(usize, usize)>, Refused> {
    let mut found = skeleton::pieces(&points.who, &points.t, STILL).map_err(|fault| raised(fault.name())("points"))?;
    found.retain(|&(a, b)| {
        let long = b.saturating_sub(a);
        long >= SHORT || { LIMBS }.all(|limb| {
            let seen = points.score.get(a..b).unwrap_or_default().iter().filter(|s| s.get(limb).is_some_and(|&s| s > SEEN));
            seen.count() as f64 / long as f64 > 0.5
        })
    });
    Ok(found)
}

struct Dancer {
    /// (n)
    known: Vec<bool>,
    /// As in a table, not rounded.
    rows: Vec<Pose>,
    hands: Vec<[f64; 12]>,
    /// Whether each hand was seen.
    held: Vec<[bool; 2]>,
    /// The middle of the ankles, hips, neck and head around the hips, in standing heights, y up.
    line: Vec<[V3; 4]>,
}

/// `np.nan_to_num`
fn number(v: f64) -> f64 {
    if v.is_nan() { 0.0 } else { v.clamp(f64::MIN, f64::MAX) }
}

fn seen(actor: &Actor) -> Result<Dancer, Refused> {
    let n = actor.track.len();
    let points = &actor.points;
    let mut out = Dancer {
        known: vec![false; n],
        rows: vec![[0.0; SIZE]; n],
        hands: vec![[0.0; 12]; n],
        held: vec![[false; 2]; n],
        line: vec![[[0.0; 3]; 4]; n],
    };
    let index = raised("IndexError");
    let fault = |fault: series::Fault| raised(fault.name())("a body that cannot be read");
    for (a, b) in pieces(points)? {
        let mut frames = Vec::with_capacity(b.saturating_sub(a));
        for &t in points.t.get(a..b).unwrap_or_default() {
            let i = crate::py::num::trunc((t * FPS).round_ties_even()).ok().and_then(|i| usize::try_from(i).ok());
            frames.push(i.filter(|&i| i < n).ok_or_else(|| index("a time beyond the recording"))?);
        }
        let good: Vec<bool> = frames
            .iter()
            .map(|&i| {
                at(&actor.track, i) > 0
                    && at(&actor.source, i) >= 0
                    && actor.eye.get(i).is_some_and(|eye| eye.iter().all(|v| v.is_finite()))
                    && at(&actor.lean, i).is_finite()
            })
            .collect();
        if !good.contains(&true) {
            continue;
        }
        let wide = |v: &[f32; POINTS]| v.map(f64::from);
        let xy: Vec<[[f64; 2]; POINTS]> = points.xy.get(a..b).unwrap_or_default().iter().map(|row| row.map(|p| p.map(f64::from))).collect();
        let z: Vec<[f64; POINTS]> = points.z.get(a..b).unwrap_or_default().iter().map(wide).collect();
        let score: Vec<[f64; POINTS]> = points.score.get(a..b).unwrap_or_default().iter().map(wide).collect();
        let boxes: Vec<[f64; 4]> = points.boxes.get(a..b).unwrap_or_default().iter().map(|row| row.map(f64::from)).collect();
        let body = skeleton::body(&Seen { xy: &xy, z: &z, score: &score, boxes: &boxes }).map_err(fault)?;
        let mut joints = skeleton::places(&body.turns, &vec![[0.0; 3]; frames.len()], &body.lengths);
        for (joint, &i) in joints.iter_mut().zip(&frames) {
            let (eye, root) = (actor.eye.get(i).copied().unwrap_or_default(), at(&actor.root, i));
            let turn = number(eye[0] - root[0]).atan2(number(eye[2] - root[1]));
            let lean = number(at(&actor.lean, i));
            let (c, s, cl, sl) = (turn.cos(), turn.sin(), lean.cos(), lean.sin());
            staged(joint, |[v0, v1, v2]| {
                let (x, y) = (v0 * cl + v1 * sl, v1 * cl - v0 * sl);
                [x * c + v2 * s, y, v2 * c - x * s]
            });
        }
        let face: Vec<V3> = joints.iter().map(|j| j.face).collect();
        let up: Vec<V3> = joints.iter().map(|j| j.up).collect();
        let feet: Vec<[V3; 2]> = joints.iter().map(|j| j.side.map(|side| series::sub(side.toe, side.ankle))).collect();
        let mut rows = motion::poses(&joints, &face, &up, &feet, Some(0.0)).map_err(fault)?;
        // The feet tell how high somebody is in the air, unless a hand, a knee or the back is lower than they are.
        for ((row, j), &i) in rows.iter_mut().zip(&joints).zip(&frames) {
            let [l, r] = &j.side;
            let lowest = [r.knee, l.wrist, r.wrist, j.hips, j.head].iter().fold(l.knee[1], |low, p| minimum(low, p[1]));
            let low = lowest - minimum(l.ankle[1], r.ankle[1]);
            let soles = actor.feet.get(i).copied().unwrap_or_default();
            let high = minimum(soles[0][1], soles[1][1]) + minimum(low, 0.0) / TALL - STAYS;
            let planted = actor.planted.get(i).ok_or_else(|| Refused {
                name: "IndexError",
                words: format!("index {i} is out of bounds for axis 0 with size {}", actor.planted.len()),
            })?;
            row[0] = 0.0;
            row[2] = 0.0;
            row[1] = if planted[0] || planted[1] { 0.0 } else { maximum(high, 0.0) * AIR };
        }
        for (((&i, &good), (row, j)), (hands, told)) in
            frames.iter().zip(&good).zip(rows.iter().zip(&joints)).zip(body.hands.iter().zip(points.score.get(a..b).unwrap_or_default()))
        {
            if !good {
                continue;
            }
            let held = skeleton::HAND.map(|start| {
                let mut hand: Vec<f64> = told.iter().skip(start).take(21).map(|&v| f64::from(v)).collect();
                series::median(&mut hand) > f64::from(SEEN)
            });
            let [l, r] = &j.side;
            let ankles = series::add(l.ankle, r.ankle).map(|v| v / 2.0);
            let line = [ankles, j.hips, j.neck, j.head].map(|p| p.map(|v| v / TALL));
            if let (Some(known), Some(to), Some(hand), Some(kept), Some(out_line)) =
                (out.known.get_mut(i), out.rows.get_mut(i), out.hands.get_mut(i), out.held.get_mut(i), out.line.get_mut(i))
            {
                (*known, *to, *hand, *kept, *out_line) = (true, *row, *hands, held, line);
            }
        }
    }
    Ok(out)
}

/// Turns every place and direction of one picture.
fn staged(j: &mut Posture, turned: impl Fn(V3) -> V3) {
    let mut each = |v: &mut V3| *v = turned(*v);
    [&mut j.pelvis, &mut j.spine, &mut j.chest, &mut j.neck, &mut j.head].into_iter().for_each(&mut each);
    [&mut j.crown, &mut j.nose, &mut j.hips, &mut j.waist, &mut j.face, &mut j.up].into_iter().for_each(&mut each);
    for side in &mut j.side {
        [&mut side.shoulder, &mut side.elbow, &mut side.wrist, &mut side.hip].into_iter().for_each(&mut each);
        [&mut side.knee, &mut side.ankle, &mut side.tip, &mut side.toe].into_iter().for_each(&mut each);
    }
}

/// The rows of every time on stage without holes.
fn bridged(who: &str, dancer: &Dancer, on: &[(usize, usize)]) -> Result<Vec<Pose>, Refused> {
    let mut rows = dancer.rows.clone();
    for &(lo, hi) in on {
        let known: Vec<usize> = (lo..hi).filter(|&i| at(&dancer.known, i)).collect();
        let holes: Vec<usize> = (lo..hi).filter(|&i| !at(&dancer.known, i)).collect();
        if holes.is_empty() {
            continue;
        }
        let blind: Vec<bool> = (lo..hi).map(|i| !at(&dancer.known, i)).collect();
        for (a, b) in formation::runs(&blind) {
            if a == 0 || b == hi.saturating_sub(lo) || b.saturating_sub(a) > BRIDGE {
                let (from, till) = (lo.saturating_add(a), lo.saturating_add(b));
                return Err(refused(format!("{who}: no body from {from} to {till}")));
            }
        }
        let times: Vec<f64> = known.iter().map(|&i| i as f64).collect();
        for c in 0..SIZE {
            let values: Vec<f64> = known.iter().map(|&i| rows.get(i).and_then(|r| r.get(c)).copied().unwrap_or_default()).collect();
            for &i in &holes {
                if let Some(v) = rows.get_mut(i).and_then(|r| r.get_mut(c)) {
                    *v = interp(i as f64, &times, &values);
                }
            }
        }
        for &i in &holes {
            if let Some(row) = rows.get_mut(i) {
                for direction in row.split_at_mut(4).1.as_chunks_mut::<3>().0 {
                    *direction = series::unit(*direction);
                }
            }
        }
    }
    Ok(rows)
}

fn byte(v: f64) -> u8 {
    let v = maximum(0.0, minimum(9.0, (v * 9.0).round_ties_even()));
    crate::py::num::trunc(v).ok().and_then(|v| u8::try_from(v).ok()).unwrap_or(0)
}

/// A missing hand may borrow a gesture only from the same appearance and shot.
fn fingers(dancer: &Dancer, spans: &[(usize, usize)]) -> Option<Vec<u8>> {
    let mut out = vec![[0.0; 12]; dancer.hands.len()];
    for &(lo, hi) in spans {
        for side in 0..2 {
            let held: Vec<usize> = (lo..hi).filter(|&i| dancer.held.get(i).and_then(|h| h.get(side)) == Some(&true)).collect();
            if held.is_empty() {
                return None;
            }
            let times: Vec<f64> = held.iter().map(|&i| i as f64).collect();
            let from = side.saturating_mul(6);
            for c in from..from.saturating_add(6) {
                let values: Vec<f64> =
                    held.iter().map(|&i| dancer.hands.get(i).and_then(|h| h.get(c)).copied().unwrap_or_default()).collect();
                for i in lo..hi {
                    if let Some(v) = out.get_mut(i).and_then(|row| row.get_mut(c)) {
                        *v = interp(i as f64, &times, &values);
                    }
                }
            }
        }
    }
    Some(out.iter().flatten().map(|&v| byte(v)).collect())
}

fn bends(actor: &Actor) -> Vec<[u8; 30]> {
    let p = &actor.points;
    let xy: Vec<[[f64; 2]; POINTS]> = p.xy.iter().map(|row| row.map(|p| p.map(f64::from))).collect();
    let score: Vec<[f64; POINTS]> = p.score.iter().map(|row| row.map(f64::from)).collect();
    let who: Vec<f64> = p.who.iter().map(|&w| w as f64).collect();
    let video: Vec<f64> = actor.source.iter().map(|&s| s as f64).collect();
    motion::bends(Some(&motion::Points { t: &p.t, xy: &xy, score: &score, who: &who, video: &video }), &p.t)
}

// ------------------------------------------------------------------ both sides

/// The shots of the camera, from 0.
fn shots(shot: &[i64]) -> Vec<i64> {
    let mut number = 0_i64;
    let mut before = shot.first().copied();
    shot.iter()
        .map(|&s| {
            if before.replace(s) != Some(s) {
                number = number.saturating_add(1);
            }
            number
        })
        .collect()
}

/// `np.round(v, 4).tolist()`
fn round4(v: f64) -> Value {
    json!((v * 10000.0).round_ties_even() / 10000.0)
}

fn rounded<const N: usize>(rows: &[[f64; N]]) -> Value {
    Value::Array(rows.iter().map(|row| Value::Array(row.iter().map(|&v| round4(v)).collect())).collect())
}

/// `editions.roles(manifest)`
fn roles(m: &Manifest) -> Value {
    let rows: Vec<Role> = rules::roles(m.roles.iter().map(|claim| claim.role.clone()).collect());
    Value::Array(rows.iter().map(|r| json!({"role": r.role, "members": r.members, "from": r.time.from, "till": r.time.till})).collect())
}

/// The package, plain JSON.
///
/// # Errors
/// A `ValueError` that names what is not settled, or whose body is missing and when.
pub fn compose(manifest: &Value, recovered: &Recovered) -> Result<Value, Refused> {
    package(manifest, recovered, Policy::Parity)
}

/// Compose a newly measured edition. Only the package gets the rehearsal lens, never the evidence.
pub fn compose_candidate(manifest: &Value, recovered: &Recovered) -> Result<Value, Refused> {
    package(manifest, recovered, Policy::Candidate)
}

fn package(manifest: &Value, recovered: &Recovered, policy: Policy) -> Result<Value, Refused> {
    let Settled { m, cast, actors, .. } = settled(manifest, recovered, policy)?;
    let camera = recovered.camera.as_ref().ok_or_else(|| refused("footage: no directed camera"))?;
    let mut members = Vec::with_capacity(cast.len());
    let mut framing_cast = Vec::new();
    for ((p, who), actor) in m.roster.members.iter().zip(&cast).zip(&actors) {
        let there: Vec<bool> = actor.track.iter().map(|&t| t > 0).collect();
        let (on, dancer) = (formation::runs(&there), seen(actor)?);
        let spans = formation::spans(&there, |i| {
            let before = i.saturating_sub(1);
            camera.shot.get(i) != camera.shot.get(before)
                || (policy == Policy::Candidate && actor.points.who.get(i) != actor.points.who.get(before))
        });
        let mut one = Map::new();
        one.insert("id".to_owned(), json!(who));
        one.insert("shoe".to_owned(), json!(p.shoe));
        one.insert("accent".to_owned(), json!(p.accent));
        one.insert("on".to_owned(), json!(on.iter().map(|&(a, b)| [a, b]).collect::<Vec<_>>()));
        one.insert("root".to_owned(), rounded(&actor.root));
        let table = match policy {
            Policy::Parity => motion::pack(&bridged(who, &dancer, &spans)?),
            Policy::Candidate => {
                continuity::supported(who, actor, &dancer.known)?;
                framing_cast.push(framing::Member::new(actor, &dancer.rows));
                motion::pack(&dancer.rows)
            }
        };
        one.insert("table".to_owned(), json!(table));
        if let Some(fingers) = fingers(&dancer, &spans) {
            one.insert("fingers".to_owned(), json!(motion::pack_bytes(&fingers)));
        }
        let bends = bends(actor);
        if bends.iter().flatten().any(|&v| v != motion::UNSEEN) {
            one.insert("bends".to_owned(), json!(motion::pack_bytes(bends.as_flattened())));
        }
        members.push(Value::Object(one));
    }
    let rail = match policy {
        Policy::Parity => rounded(&camera.rail),
        Policy::Candidate => rounded(framing::rail(camera, &framing_cast).as_ref()),
    };
    let package = json!({"version": 1, "recording": m.recording.id, "edition": m.evidence.edition, "frames": recovered.frames,
        "fps": RATE, "members": members, "roles": roles(&m),
        "camera": {"rail": rail, "shot": shots(&camera.shot), "aim": rounded(&camera.aim)}});
    rules::unpacked(&package, &m).map_err(|wrong| rule(wrong, "package: not one of this edition"))?;
    Ok(package)
}

/// How far chest, back, waist and hips are to the right of the middle of the body in the directed picture. Nobody has seen more of
/// a back than its two ends: a wave that these do not tell stays without evidence in `dance_review`.
fn wave(dancer: &Dancer, root: &[[f64; 2]], eye: &[V3]) -> Vec<[f64; 4]> {
    dancer
        .line
        .iter()
        .zip(root.iter().zip(eye))
        .map(|(line, (root, eye))| {
            let turn = (eye[0] - root[0]).atan2(eye[2] - root[1]);
            let (c, s) = (turn.cos(), turn.sin());
            let aside = line.map(|p| p[0] * c - p[2] * s);
            let (hips, neck) = (aside[1], aside[2]);
            let mean = series::sum(&aside) / 4.0;
            CONTOUR.map(|k| hips + (neck - hips) * k - mean)
        })
        .collect()
}

/// `told['framing']` as `(n, 3)` finite numbers, not all of them flags.
fn framing(told: &Value, n: usize, view: &str, who: &str) -> Result<Vec<V3>, Refused> {
    let wrong = || refused(format!("views {view} {who}: not {n} x 3 numbers"));
    let rows = told.as_array().filter(|rows| rows.len() == n).ok_or_else(wrong)?;
    let mut counted = false;
    let mut out = Vec::with_capacity(n);
    for row in rows {
        let row = row.as_array().filter(|row| row.len() == 3).ok_or_else(wrong)?;
        let mut of = [0.0; 3];
        for (to, from) in of.iter_mut().zip(row) {
            counted |= from.is_number();
            *to = crate::py::value::number(from).filter(|v| v.is_finite()).ok_or_else(wrong)?;
        }
        out.push(of);
    }
    if counted { Ok(out) } else { Err(wrong()) }
}

/// `views.get(view, {}).get(who, {})`, and `told['framing']` in it.
fn told<'a>(views: &'a Value, view: &str, who: &str) -> Result<&'a Value, Refused> {
    let attribute = |of: &Value| {
        let kind = match of {
            Value::Null => "NoneType",
            Value::Bool(_) => "bool",
            Value::Number(number) if number.is_f64() => "float",
            Value::Number(_) => "int",
            Value::String(_) => "str",
            Value::Array(_) => "list",
            Value::Object(_) => "dict",
        };
        raised("AttributeError")(&format!("'{kind}' object has no attribute 'get'"))
    };
    let without = || refused(format!("views: {view} without {who}"));
    let views = views.as_object().ok_or_else(|| attribute(views))?;
    let of = match views.get(view) {
        None => return Err(without()),
        Some(of) => of.as_object().ok_or_else(|| attribute(of))?,
    };
    let kind = raised("TypeError");
    match of.get(who) {
        None => Err(without()),
        Some(Value::Object(shown)) => shown.get("framing").ok_or_else(without),
        Some(Value::Array(items)) if !items.iter().any(|v| v == "framing") => Err(without()),
        Some(Value::String(text)) if !text.contains("framing") => Err(without()),
        Some(_) => Err(kind("indices must be integers")),
    }
}

/// The evidence. A frame counts as observed when the place and the body were both measured; where no body was, the bones are
/// zeros.
///
/// # Errors
/// As [`compose`]; what is malformed in the sections or views is refused in Python's words.
pub fn reference(manifest: &Value, recovered: &Recovered, sections: &Value, views: &Value) -> Result<Value, Refused> {
    let Settled { m, n, cast, actors } = settled(manifest, recovered, Policy::Parity)?;
    let camera = recovered.camera.as_ref().ok_or_else(|| refused("footage: no directed camera"))?;
    let shot = shots(&camera.shot);
    let used: Vec<&str> = recovered.sources.iter().filter(|s| s.used).map(|s| s.id.as_str()).collect();
    let mut out = json!({"recording": m.recording.id, "edition": m.evidence.edition, "frames": n, "members": cast,
        "sources": used, "sections": sections, "camera": {"rail": camera.rail, "shot": shot, "views": {}}});
    let scored = Json::of(&out);
    dance_review::score(&mut Report::default(), &scored, &scored).map_err(|wrong| Refused { name: "Unusable", words: wrong.0 })?;
    // The score is sound: the sections are a list of objects with `protect` and `gestures`.
    let sections = sections.as_array().map(Vec::as_slice).unwrap_or_default();
    let protected: BTreeSet<&str> = sections
        .iter()
        .filter_map(|section| section.get("protect").and_then(Value::as_object))
        .flat_map(|protect| protect.keys().map(String::as_str))
        .collect();
    let mut all = Map::new();
    for view in dance_review::VIEWS {
        let mut shown = Map::new();
        for who in &protected {
            let rows = framing(told(views, view, who)?, n, view, who)?;
            shown.insert((*who).to_owned(), json!({"framing": rows}));
        }
        all.insert(view.to_owned(), Value::Object(shown));
    }
    let waving: BTreeSet<&str> = sections
        .iter()
        .filter_map(|section| section.get("gestures").and_then(Value::as_array))
        .flatten()
        .filter(|cue| cue.get("kind").and_then(Value::as_str) == Some("wave"))
        .filter_map(|cue| cue.get("member").and_then(Value::as_str))
        .collect();
    let directed: Vec<V3> = camera
        .rail
        .iter()
        .zip(camera.aim.iter().zip(&camera.distance))
        .map(|(rail, (aim, &distance))| {
            let (yaw, up) = (rail[0].to_radians(), rail[1].to_radians());
            let towards = [yaw.sin() * up.cos(), up.sin(), yaw.cos() * up.cos()];
            series::add(*aim, towards.map(|v| distance * v))
        })
        .collect();
    let mut measured = Map::new();
    for (who, actor) in cast.iter().zip(&actors) {
        measured.insert(who.clone(), evidence(actor, waving.contains(who.as_str()).then_some(&directed))?);
    }
    if let Some(out) = out.as_object_mut() {
        if let Some(camera) = out.get_mut("camera").and_then(Value::as_object_mut) {
            camera.insert("views".to_owned(), Value::Object(all));
        }
        out.insert("actors".to_owned(), Value::Object(measured));
    }
    Ok(out)
}

fn evidence(actor: &Actor, directed: Option<&[V3]>) -> Result<Value, Refused> {
    let dancer = seen(actor)?;
    let observed: Vec<bool> = actor.observed.iter().zip(&dancer.known).map(|(&a, &b)| a && b).collect();
    // `planted & observed[:, None]` still checks the shape when no piece indexed the missing frame.
    let (rows, n) = (actor.planted.len(), dancer.known.len());
    if rows != n && rows != 1 {
        return Err(refused(format!("operands could not be broadcast together with shapes ({rows},2) ({n},1) ")));
    }
    let planted: Vec<[bool; 2]> = actor.planted.iter().cycle().zip(&observed).map(|(p, &seen)| p.map(|p| p && seen)).collect();
    let bones: Vec<&[[f64; 3]]> = dancer.rows.iter().map(|row| row.split_at(4).1.as_chunks::<3>().0).collect();
    debug_assert!(bones.iter().all(|b| b.len() == BONES));
    let mut one = Map::new();
    one.insert("track".to_owned(), json!(actor.track));
    one.insert("observed".to_owned(), json!(observed));
    one.insert("bones".to_owned(), json!(bones));
    one.insert("root".to_owned(), json!(actor.root));
    one.insert("feet".to_owned(), json!(actor.feet));
    one.insert("planted".to_owned(), json!(planted));
    if let Some(directed) = directed {
        one.insert("wave".to_owned(), json!(wave(&dancer, &actor.root, directed)));
    }
    Ok(Value::Object(one))
}

#[test]
fn guard_planted_for_every_frame() -> Result<(), Box<dyn std::error::Error>> {
    // Model actor a of the ten-frame reference in scorebook.jsonl, with all limbs visible in a single shot.
    let mut recovered = formation::recover(Vec::new(), &["a".to_owned()], 10)?;
    let (_, actor) = recovered.actors.first_mut().ok_or("missing actor a")?;
    actor.track.fill(1);
    actor.source.fill(1);
    actor.observed.fill(true);
    actor.root.fill([0.0; 2]);
    actor.eye.fill([3.2, 1.9, 4.4]);
    actor.lean.fill(0.0);
    actor.feet.fill([[0.0; 3]; 2]);
    actor.points.who.fill(1);
    actor.points.xy.fill(std::array::from_fn(|i| [100.0, i as f32 * 10.0]));
    actor.points.score.fill([1.0; POINTS]);
    actor.planted.fill([true; 2]);
    assert_eq!(evidence(actor, None)?.get("planted"), Some(&serde_json::to_value([[true; 2]; 10])?));

    actor.planted.truncate(9);
    let failure = |actor: &Actor| evidence(actor, None).err().map(|e| (e.name, e.words));
    assert_eq!(failure(actor), Some(("IndexError", "index 9 is out of bounds for axis 0 with size 9".to_owned())));
    actor.points.who.fill(-1);
    assert_eq!(failure(actor), Some(("ValueError", "operands could not be broadcast together with shapes (9,2) (10,1) ".to_owned())));
    actor.planted.truncate(1);
    assert_eq!(evidence(actor, None)?.get("planted"), Some(&serde_json::to_value([[false; 2]; 10])?));
    Ok(())
}
