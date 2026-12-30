//! Everything together: the places of the cast, their bodies, what contradicts itself, and the way of the camera.

use super::camera::V3;
use super::clip::{Clip, mix};
use super::stage::{Merged, NEAR, Placed, Teller, merged_between};
use super::{Actor, BRIDGE, Blocker, Camera, Conflict, FPS, Gap, Kind, Points, Policy, SEEN, at, put, runs, spans};
use crate::series::{self, maximum, median, minimum};
use crate::skeleton::POINTS;

/// Degrees from top to bottom, the lens of `web/way.js` on a wide screen.
const LENS: f64 = 52.0;
/// What the aim of a camera is measured at.
const MARK: V3 = [0.0, 0.55, 0.0];
/// Frames without somebody on a stage that is seen whole, before they have left it.
const AWAY: usize = 15;

/// Straight ways between what is known, never through a time off stage when there is something known since.
pub fn filled<const N: usize>(v: &[[f64; N]], known: &[bool], on: &[bool]) -> Vec<[f64; N]> {
    let mut out = vec![[f64::NAN; N]; v.len()];
    let every: Vec<usize> = known.iter().enumerate().filter(|(_, k)| **k).map(|(i, _)| i).collect();
    if every.is_empty() {
        return out;
    }
    let off: Vec<bool> = on.iter().map(|on| !on).collect();
    for (s, e) in runs(on).into_iter().chain(runs(&off)) {
        let (a, b) = (every.partition_point(|&i| i < s), every.partition_point(|&i| i < e));
        let used = every.get(a..b).filter(|own| !own.is_empty()).unwrap_or(&every);
        let xs: Vec<f64> = used.iter().map(|&i| i as f64).collect();
        for c in 0..N {
            let ys: Vec<f64> = used.iter().map(|&i| v.get(i).and_then(|row| row.get(c)).copied().unwrap_or(f64::NAN)).collect();
            for (i, row) in out.iter_mut().enumerate().skip(s).take(e.saturating_sub(s)) {
                row.iter_mut().skip(c).take(1).for_each(|x| *x = series::interp(i as f64, &xs, &ys));
            }
        }
    }
    for ((out, v), _) in out.iter_mut().zip(v).zip(known).filter(|(_, known)| **known) {
        *out = *v;
    }
    out
}

/// The sum of the 31 values in every window, added as `numpy` adds them on this computer: four lanes of the first sixteen, then one
/// after the other. Which of two videos is clearer may hang on the last digit.
fn sums(v: &[f64]) -> Vec<f64> {
    v.windows(31)
        .map(|w| {
            let mut lanes = [0.0; 4];
            let (first, rest) = w.split_at_checked(16).unwrap_or((w, &[]));
            for four in first.chunks(4) {
                lanes.iter_mut().zip(four).for_each(|(lane, x)| *lane += x);
            }
            let [a, b, c, d] = lanes;
            rest.iter().fold((a + c) + (b + d), |sum, x| sum + x)
        })
        .collect()
}

/// `numpy` keeps the points of a member as `float32`.
#[expect(clippy::cast_possible_truncation, reason = "a float64 is rounded to the nearest float32, as numpy stores it")]
fn single(x: f64) -> f32 {
    x as f32
}

/// The points of a member from the clearest video of every moment; it changes only for one that is much clearer. A camera whose
/// place is not known supplies none, however clear it is: nobody could say from where it saw them. Only how somebody moved who is in
/// no calibrated picture is told by it. `order` names the sources, `bad` the frames of a video that are not to be read.
pub fn bodies(clips: &[Clip], order: &[String], member: &str, n: usize, bad: &[(String, Vec<bool>)]) -> (Points, Vec<i64>) {
    let lines = 1080.0;
    let wide = clips.iter().map(|c| c.data.size[1] / c.data.size[0]).reduce(f64::max).unwrap_or(1.0);
    let columns = crate::py::num::round(lines * wide).ok().and_then(|x| i64::try_from(x).ok()).unwrap_or_default();
    let mut out = Points {
        t: (0..n).map(|i| i as f64 / FPS as f64).collect(),
        xy: vec![[[0.0; 2]; POINTS]; n],
        z: vec![[0.0; POINTS]; n],
        score: vec![[0.0; POINTS]; n],
        boxes: vec![[0.0; 4]; n],
        who: vec![-1; n],
        size: [1080, columns],
    };
    let mut source = vec![-1_i64; n];
    let those: Vec<(&Clip, &super::clip::Person)> =
        clips.iter().filter_map(|c| Some((c, c.people.iter().find(|p| p.member == member)?))).collect();
    if those.is_empty() {
        return (out, source);
    }
    let followed = |i: usize, p: &super::clip::Person| at(&p.piece, i) >= 0;
    let mut placed: Vec<Vec<bool>> =
        those.iter().map(|(c, p)| (0..n).map(|i| followed(i, p) && c.f.get(i).is_some_and(|f| f.is_finite())).collect()).collect();
    if !placed.iter().any(|k| k.contains(&true)) {
        placed = those.iter().map(|(_, p)| (0..n).map(|i| followed(i, p)).collect()).collect();
    }
    let clear: Vec<Vec<f64>> = those
        .iter()
        .zip(&placed)
        .map(|((c, p), there)| {
            let bad = bad.iter().find(|(id, _)| *id == c.id).map(|(_, bad)| bad.as_slice()).unwrap_or(&[]);
            let (used, worth): (Vec<bool>, Vec<f64>) = (0..n)
                .map(|i| {
                    let mut seen = [0.0; 17];
                    if let Some(conf) = p.conf.get(i) {
                        seen.iter_mut().zip(conf).for_each(|(to, v)| *to = *v);
                    }
                    let good = median(&mut seen);
                    let used = at(there, i) && !at(&p.doubt, i) && good > SEEN && !at(bad, i);
                    let worth = if used { good * minimum(1.0, at(&p.tall, i) * c.data.size[0] / 400.0).sqrt() } else { 0.0 };
                    (used, worth)
                })
                .unzip();
            let around = sums(&series::pad_edge(&worth, FPS >> 1).unwrap_or_default());
            used.iter().zip(around).map(|(&used, sum)| if used { sum + 1e-6 } else { 0.0 }).collect()
        })
        .collect();
    let mut whom: Vec<Option<usize>> = vec![None; n];
    let mut now: Option<usize> = None;
    for (i, whom) in whom.iter_mut().enumerate() {
        let column: Vec<f64> = clear.iter().map(|c| at(c, i)).collect();
        let top = series::argmax(&column).unwrap_or(0);
        let held = match now {
            // only for one that is much clearer
            Some(k) if at(&column, k) * 1.4 < at(&column, top) => top,
            Some(k) => k,
            None => top,
        };
        now = Some(held);
        if at(&column, held) > 0.0 {
            *whom = Some(held);
        }
    }
    let (mut shot, mut track) = (vec![-1_i64; n], vec![-1_i64; n]);
    for (k, (c, p)) in those.iter().enumerate() {
        let d = &c.data;
        let big = lines / d.size[0];
        let number = order.iter().position(|id| *id == c.id).and_then(|i| i64::try_from(i).ok()).unwrap_or(-1);
        for i in (0..n).filter(|&i| whom.get(i) == Some(&Some(k))) {
            let (a, b, part) = (at(&p.a, i), at(&p.b, i), at(&c.part, i));
            if let (Some(xy), Some(xa), Some(xb)) = (out.xy.get_mut(i), d.xy.get(a), d.xy.get(b)) {
                for ((to, a), b) in xy.iter_mut().zip(xa).zip(xb) {
                    *to = [0, 1].map(|c| single(mix(at(a, c), at(b, c), part) * big));
                }
            }
            if let (Some(z), Some(za), Some(zb)) = (out.z.get_mut(i), d.z.get(a), d.z.get(b)) {
                z.iter_mut().zip(za).zip(zb).for_each(|((to, &a), &b)| *to = single(mix(a, b, part)));
            }
            if let (Some(score), Some(sa), Some(sb)) = (out.score.get_mut(i), d.score.get(a), d.score.get(b)) {
                score.iter_mut().zip(sa).zip(sb).for_each(|((to, &a), &b)| *to = single(minimum(a, b)));
            }
            if let (Some(to), Some(ba), Some(bb)) = (out.boxes.get_mut(i), d.boxes.get(a), d.boxes.get(b)) {
                *to = [0, 1, 2, 3].map(|c| single(mix(at(ba, c), at(bb, c), part) * big));
            }
            put(&mut source, i, number);
            put(&mut shot, i, at(&c.shot, i));
            put(&mut track, i, at(&p.track, i));
        }
    }
    let read: Vec<bool> = whom.iter().map(Option::is_some).collect();
    let changed = |i: usize| {
        let before = i.saturating_sub(1);
        whom.get(i) != whom.get(before) || at(&shot, i) != at(&shot, before) || at(&track, i) != at(&track, before)
    };
    for (k, (s, e)) in spans(&read, changed).into_iter().enumerate() {
        let k = i64::try_from(k).unwrap_or(-1);
        out.who.iter_mut().skip(s).take(e.saturating_sub(s)).for_each(|who| *who = k);
    }
    (out, source)
}

/// Off stage: a calibrated wide video shows everybody by name, and this one is not among them, nor went behind somebody.
pub fn absent(clips: &[Clip], member: &str, place: &Merged, n: usize) -> Vec<bool> {
    absent_for(clips, member, place, n, Policy::Parity)
}

fn absent_for(clips: &[Clip], member: &str, place: &Merged, n: usize, policy: Policy) -> Vec<bool> {
    let (mut watched, mut seen, mut near) = (vec![false; n], vec![false; n], vec![false; n]);
    for c in clips {
        if c.kind == Kind::Wide {
            for (i, watched) in watched.iter_mut().enumerate() {
                *watched |= at(&c.valid, i) && c.f.get(i).is_some_and(|f| f.is_finite()) && !at(&c.stray, i);
            }
        }
        if let Some(p) = c.people.iter().find(|p| p.member == member) {
            seen.iter_mut().zip(&p.have).for_each(|(seen, &have)| *seen |= have);
            near.iter_mut().zip(&p.touch).for_each(|(near, &touch)| *near |= touch);
        }
    }
    let mut off = vec![false; n];
    let gone: Vec<bool> = watched.iter().zip(&seen).map(|(&w, &s)| w && !s).collect();
    for (s, e) in runs(&gone) {
        let length = e.saturating_sub(s);
        let touched = |a: usize, b: usize| near.get(a..b.min(n)).is_some_and(|near| near.contains(&true));
        // A clear wide shot can establish a late entrance or early exit even near the edge of the song.
        // Candidate composition separately requires every key of the operator's declared dance.
        let edge = policy == Policy::Candidate && (s == 0 || e == n);
        if (!edge && length < AWAY) || touched(s.saturating_sub(3), s) || touched(e.min(n), e.saturating_add(3)) {
            continue;
        }
        let before = place.ok.iter().take(s).rposition(|ok| *ok);
        let after = place.ok.iter().skip(e).position(|ok| *ok).map(|i| i.saturating_add(e));
        if let (Some(before), Some(after)) = (before, after)
            && length <= 3 * FPS
            && series::norm(series::sub(at(&place.root, before), at(&place.root, after))) < 0.6
        {
            continue; // back at once at the same place: the reader has missed them
        }
        off.iter_mut().skip(s).take(length).for_each(|off| *off = true);
    }
    off
}

/// What one video says about everybody it shows: who, whether the name is in doubt, and where.
pub struct View<'a> {
    pub id: &'a str,
    pub placed: Vec<(&'a str, &'a [bool], &'a Placed)>,
}

/// Which videos say something else, and whether they mean somebody else.
pub fn quarrels(member: &str, views: &[View], places: &Merged, log: &mut Vec<Conflict>) {
    let many: Vec<(&View, &[bool], &Placed)> =
        views.iter().filter_map(|v| v.placed.iter().find(|(m, ..)| *m == member).map(|&(_, doubt, p)| (v, doubt, p))).collect();
    let mut told = |mask: Vec<bool>, one: (&View, &Placed), other: &View, settled: bool| {
        for (s, e) in runs(&mask) {
            if e.saturating_sub(s) < 3 {
                continue;
            }
            let mine = one.1.root.get(s..e).unwrap_or(&[]);
            let mut members = vec![member.to_owned()];
            members.extend(
                other
                    .placed
                    .iter()
                    .filter(|(m, _, q)| {
                        let there = mine
                            .iter()
                            .enumerate()
                            .filter(|(i, mine)| {
                                let i = s.saturating_add(*i);
                                let theirs = at(&q.root, i).map(|x| if x.is_nan() { 99.0 } else { x });
                                at(&q.ok, i) && series::norm(series::sub(**mine, theirs)) <= NEAR
                            })
                            .count();
                        *m != member && there.saturating_mul(2) > mine.len()
                    })
                    .map(|(m, ..)| (*m).to_owned()),
            );
            log.push(Conflict {
                kind: (if members.len() > 1 { "identity" } else { "position" }).to_owned(),
                source: one.0.id.to_owned(),
                against: Some(other.id.to_owned()),
                members,
                from: s,
                till: e,
                settled: Some(settled),
                ..Conflict::default()
            });
        }
    };
    for (i, &(one, doubt, p)) in many.iter().enumerate() {
        for (k, &(other, their_doubt, q)) in many.iter().enumerate().skip(i.saturating_add(1)) {
            let differ: Vec<bool> = (0..places.ok.len())
                .map(|t| {
                    let both = at(&p.ok, t) && !at(doubt, t) && at(&q.ok, t) && !at(their_doubt, t);
                    let apart = series::norm(series::sub(at(&p.root, t), at(&q.root, t)));
                    both && !apart.is_nan() && apart > NEAR
                })
                .collect();
            let out = |v: usize, t: usize| places.outvoted.get(v).is_some_and(|o| at(o, t));
            let of = |keep: &dyn Fn(usize) -> bool| differ.iter().enumerate().map(|(t, &d)| d && keep(t)).collect::<Vec<bool>>();
            told(of(&|t| at(&places.split, t)), (one, p), other, false);
            told(of(&|t| out(i, t)), (one, p), other, true);
            told(of(&|t| out(k, t) && !out(i, t)), (other, q), one, true);
        }
    }
}

/// What the videos that show `member` say about them.
fn tellers<'a>(clips: &'a mut [Clip], places: &'a [Vec<Placed>], member: &str) -> Vec<Teller<'a>> {
    clips
        .iter_mut()
        .zip(places)
        .filter_map(|(clip, places)| {
            let i = clip.people.iter().position(|p| p.member == member)?;
            let p = clip.people.get_mut(i)?;
            Some(Teller { placed: places.get(i)?, doubt: &mut p.doubt, suspect: &p.suspect, piece: &p.piece })
        })
        .collect()
}

pub(super) struct Cast {
    policy: Policy,
    pub(super) actors: Vec<(String, Actor)>,
    pub(super) gaps: Vec<Gap>,
    pub(super) blockers: Vec<Blocker>,
}

/// The cameras that are still missing, and then everybody of the cast. `clips` are the videos that are used.
pub(super) fn cast(
    clips: &mut [Clip],
    order: &[String],
    members: &[String],
    frames: usize,
    log: &mut Vec<Conflict>,
    policy: Policy,
) -> Cast {
    let cuts: Vec<bool> = match policy {
        Policy::Parity => Vec::new(),
        Policy::Candidate => (0..frames).map(|i| clips.iter().any(|c| c.link.get(i) != c.link.get(i.saturating_sub(1)))).collect(),
    };
    let mut places: Vec<Vec<Placed>> = clips.iter().map(Clip::place).collect();
    // a dancer who stands up is about one standing height: else the marks are in another unit, or wrong
    for (clip, places) in clips.iter_mut().zip(&mut places) {
        for link in clip.how.iter().map(|(link, _)| *link).collect::<Vec<_>>() {
            let Some(&(_, a, b)) = clip.links.iter().find(|(k, ..)| *k == link) else { continue };
            let mut tops: Vec<f64> =
                places.iter().flat_map(|p| p.top.get(a..b).unwrap_or(&[])).copied().filter(|t| t.is_finite()).collect();
            if tops.len() >= FPS && !series::percentile(&mut tops, 90.0).is_ok_and(|top| 0.7 < top && top < 1.2) {
                clip.forget(link, "calibration_scale");
                *places = clip.place();
            }
        }
    }
    let known: Option<Vec<(String, Merged)>> = clips
        .iter()
        .any(|c| !c.how.is_empty())
        .then(|| members.iter().map(|m| (m.clone(), merged_between(&mut tellers(clips, &places, m), frames, &cuts))).collect());
    for (clip, places) in clips.iter_mut().zip(&mut places) {
        let before = clip.how.len();
        clip.fit(known.as_deref());
        if clip.how.len() > before {
            *places = clip.place();
        }
    }
    let mut out = Cast { policy, actors: Vec::with_capacity(members.len()), gaps: Vec::new(), blockers: Vec::new() };
    for (number, member) in (1_i64..).zip(members) {
        let place = merged_between(&mut tellers(clips, &places, member), frames, &cuts);
        let views: Vec<View> = clips
            .iter()
            .zip(&places)
            .map(|(c, places)| View {
                id: &c.id,
                placed: c.people.iter().zip(places).map(|(p, q)| (p.member.as_str(), p.doubt.as_slice(), q)).collect(),
            })
            .collect();
        quarrels(member, &views, &place, log);
        out.actor(clips, &places, order, member, number, &place, frames);
    }
    out
}

impl Cast {
    #[allow(clippy::too_many_arguments, reason = "what recover knows of one member")]
    fn actor(
        &mut self,
        clips: &[Clip],
        places: &[Vec<Placed>],
        order: &[String],
        member: &str,
        number: i64,
        place: &Merged,
        frames: usize,
    ) {
        let many: Vec<(&Clip, &super::clip::Person, &Placed)> = clips
            .iter()
            .zip(places)
            .filter_map(|(c, places)| c.people.iter().zip(places).find(|(p, _)| p.member == member).map(|(p, q)| (c, p, q)))
            .collect();
        let bad: Vec<(String, Vec<bool>)> = many
            .iter()
            .zip(&place.outvoted)
            .map(|((c, ..), out)| (c.id.clone(), out.iter().zip(&place.split).map(|(&o, &s)| o || s).collect()))
            .collect();
        let (points, source) = bodies(clips, order, member, frames, &bad);
        let mut eye = vec![[f64::NAN; 3]; frames];
        let mut lean = vec![f64::NAN; frames];
        for (c, ..) in &many {
            let number = order.iter().position(|id| *id == c.id).and_then(|i| i64::try_from(i).ok());
            for (i, _) in source.iter().enumerate().filter(|(_, s)| Some(**s) == number) {
                put(&mut eye, i, at(&c.c, i));
                let r = c.r.get(i).copied().unwrap_or([[f64::NAN; 3]; 3]);
                put(&mut lean, i, (-r[0][1]).atan2(-r[1][1]));
            }
        }
        let observed: Vec<bool> = place.ok.iter().zip(&points.who).map(|(&ok, &who)| ok && who >= 0).collect();
        let seen: Vec<bool> = (0..frames).map(|i| many.iter().any(|(_, p, _)| at(&p.have, i))).collect();
        let on: Vec<bool> = if seen.contains(&true) {
            absent_for(clips, member, place, frames, self.policy).into_iter().map(|off| !off).collect()
        } else {
            vec![false; frames]
        };
        let why: Vec<&'static str> = (0..frames)
            .map(|i| {
                if at(&place.split, i) {
                    return "conflict";
                }
                // the last reason that any video has is the one that is told
                let any = |flags: &dyn Fn(&Clip, &super::clip::Person, &Placed) -> bool| many.iter().any(|(c, p, q)| flags(c, p, q));
                if any(&|_, p, _| at(&p.doubt, i)) {
                    "crossing"
                } else if any(&|_, p, _| at(&p.dup, i)) {
                    "duplicate"
                } else if any(&|_, p, _| at(&p.hidden, i)) {
                    "hidden"
                } else if any(&|_, _, q| at(&q.weak, i)) {
                    "weak"
                } else if any(&|c, p, _| at(&p.have, i) && c.f.get(i).is_some_and(|f| f.is_finite())) {
                    "no_contact"
                } else if any(&|_, p, _| at(&p.have, i)) {
                    "no_geometry"
                } else {
                    "unseen"
                }
            })
            .collect();
        let missed: Vec<bool> = on.iter().zip(&observed).map(|(&on, &observed)| on && !observed).collect();
        let mut interpolated = vec![false; frames];
        for (s, e) in runs(&missed) {
            let length = e.saturating_sub(s);
            let filled = self.policy == Policy::Parity
                && length <= BRIDGE
                && s > 0
                && e < frames
                && at(&observed, s.saturating_sub(1))
                && at(&observed, e);
            interpolated.iter_mut().skip(s).take(length).for_each(|to| *to = filled);
            let why = why.get(s..e).unwrap_or(&[]);
            for (a, b) in spans(&vec![true; length], |i| why.get(i) != why.get(i.saturating_sub(1))) {
                let (from, till) = (s.saturating_add(a), s.saturating_add(b));
                let why = why.get(a).copied().unwrap_or("unseen");
                self.gaps.push(Gap { member: member.to_owned(), from, till, why, filled });
                if !filled {
                    self.blockers.push(Blocker { scope: "member", id: Some(member.to_owned()), from, till, why });
                }
            }
        }
        if !seen.contains(&true) {
            self.blockers.push(Blocker { scope: "member", id: Some(member.to_owned()), from: 0, till: frames, why: "unseen" });
        }
        let root = filled(&place.root, &place.ok, &on);
        let [left, right] = [0, 1].map(|j| {
            let foot: Vec<V3> = place.feet.iter().map(|feet| feet.get(j).copied().unwrap_or([f64::NAN; 3])).collect();
            let known: Vec<bool> = place.ok.iter().zip(&foot).map(|(&ok, f)| ok && f.iter().all(|x| x.is_finite())).collect();
            filled(&foot, &known, &on)
        });
        // a foot that was never seen is below them
        let feet: Vec<[V3; 2]> = left
            .into_iter()
            .zip(right)
            .zip(&root)
            .map(|((left, right), &[x, z])| [left, right].map(|f| if f.iter().all(|x| x.is_finite()) { f } else { [x, x * 0.0, z] }))
            .collect();
        let shown: Vec<bool> = observed.iter().zip(&on).map(|(&observed, &on)| observed && on).collect();
        self.actors.push((
            member.to_owned(),
            Actor {
                track: on.iter().map(|&on| if on { number } else { 0 }).collect(),
                planted: place.planted.iter().zip(&shown).map(|(planted, &shown)| planted.map(|p| p && shown)).collect(),
                observed: shown,
                interpolated,
                root,
                feet,
                eye,
                lean,
                uncertainty: observed.iter().zip(&place.u).map(|(&observed, &u)| if observed { u } else { f64::INFINITY }).collect(),
                source,
                points,
            },
        ));
    }
}

/// The way of the camera of the broadcast; without one, that of the wide video.
pub fn camera_way(clips: &[Clip], n: usize) -> (Option<Camera>, Vec<Blocker>) {
    let kind = if clips.iter().any(|c| c.kind == Kind::Broadcast) { Kind::Broadcast } else { Kind::Wide };
    let known = |c: &Clip| (c.f.iter().filter(|f| f.is_finite()).count(), c.valid.iter().filter(|v| **v).count());
    let best = clips.iter().filter(|c| c.kind == kind).reduce(|best, c| if known(c) > known(best) { c } else { best });
    let Some(c) = best else {
        return (None, vec![Blocker { scope: "camera", id: None, from: 0, till: n, why: "no_source" }]);
    };
    let block = |(from, till): (usize, usize), why: &'static str| Blocker { scope: "camera", id: Some(c.id.clone()), from, till, why };
    let lost: Vec<bool> = c.valid.iter().map(|v| !v).collect();
    let mut blockers: Vec<Blocker> = runs(&lost).into_iter().map(|span| block(span, "no_picture")).collect();
    let look: Vec<V3> = c.r.iter().map(|r| r[2]).collect();
    let far: Vec<f64> = c.c.iter().zip(&look).map(|(&c, &d)| series::dot(series::sub(MARK, c), d)).collect();
    let there: Vec<bool> = c.f.iter().zip(&far).map(|(f, &far)| f.is_finite() && !far.is_nan() && maximum(far, f64::MIN) > 0.3).collect();
    let why: Vec<&'static str> = c.link.iter().map(|&link| c.why_of(link).unwrap_or("aim")).collect();
    let dim: Vec<bool> = c.valid.iter().zip(&there).map(|(&v, &t)| v && !t).collect();
    for span in spans(&dim, |i| why.get(i) != why.get(i.saturating_sub(1))) {
        blockers.push(block(span, why.get(span.0).copied().unwrap_or("aim")));
    }
    if !there.contains(&true) {
        return (None, blockers);
    }
    let half = (LENS / 2.0).to_radians().tan();
    let mut rail = vec![[f64::NAN; 4]; n];
    let mut aim = vec![[f64::NAN; 3]; n];
    let mut distance = vec![f64::NAN; n];
    let mut fov = Vec::with_capacity(n);
    for (i, (((&f, r), &far), &d)) in c.f.iter().zip(&c.r).zip(&far).zip(&look).enumerate() {
        fov.push((2.0 * (0.5 / f).atan()).to_degrees());
        if !at(&there, i) {
            continue;
        }
        put(&mut distance, i, far);
        put(
            &mut rail,
            i,
            [
                (-d[0]).atan2(-d[2]).to_degrees(),
                series::clip(-d[1], -1.0, 1.0).asin().to_degrees(),
                (-r[0][1]).atan2(-r[1][1]).to_degrees(),
                far * 0.5 / half / f,
            ],
        );
        put(&mut aim, i, series::add(at(&c.c, i), d.map(|x| x * far)));
    }
    let seen: Vec<usize> = c.valid.iter().enumerate().filter(|(_, v)| **v).map(|(i, _)| i).collect();
    let shot: Vec<i64> = (0..n).map(|i| at(&c.shot, at(&seen, seen.partition_point(|&s| s <= i).saturating_sub(1)))).collect();
    let mut shots = shot.clone();
    shots.sort_unstable();
    shots.dedup();
    let camera = Camera {
        rail,
        aim,
        shot: shot.iter().map(|s| i64::try_from(shots.partition_point(|x| x < s)).map_or(0, |i| i.saturating_add(1))).collect(),
        observed: there.iter().zip(&c.known).map(|(&t, &k)| t && k).collect(),
        distance,
        fov,
        source: c.id.clone(),
    };
    (Some(camera), blockers)
}
