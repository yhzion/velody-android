//! Where everybody of a group stands, and from where the camera looks: one stage out of several videos of the same performance
//! (`backend/stage/formation.py`).
//!
//! `recover` takes what was read from videos that were laid over the same recording before. It never guesses who somebody is: a name
//! comes only from `tracks`, which a person has filled in. What was not measured is said to be missing, and is never made to look
//! measured.
//!
//! Stage: one length is the standing height of a dancer, x to the right of the audience's picture, y up, z towards the audience, the
//! floor is y = 0.
//!
//! How a place is found: a foot that stays where it is while the background is held still stands on the floor, so its pixel is a point
//! of the floor. The body is upright above its feet, in a plane that faces the camera. A camera that nobody calibrated is reckoned
//! from feet whose places are known from a calibrated one at the same moment, for one shot at a time, and must explain all of them with
//! one place, one lens and the measured movement of the background. The size of a dancer in the picture never tells a distance. A
//! camera that travels does not fit, and is reported.
//!
//! Spans are frames, half open. Arrays of the Python are rows here: `data[frame]`.

pub mod camera;
pub mod clip;
pub mod fit;
pub mod stage;
pub mod together;

use crate::py::num;
use crate::skeleton::POINTS;
use camera::V3;
use clip::{Clip, Footage};
use serde::Serialize;
use serde_json::Value;

/// Frames a second of the song.
pub const FPS: usize = 30;
/// Score of a point.
pub const SEEN: f64 = 0.3;
/// Points of the body and the feet.
pub const BODY: usize = 23;
pub const HIPS: [usize; 2] = [11, 12];
/// Frames of a gap that may be filled in between two measured places.
pub const BRIDGE: usize = 15;

/// Whom to believe when two videos disagree about the time: the smaller, the sooner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    #[default]
    Wide,
    Broadcast,
    Individual,
}

impl Kind {
    pub fn of(name: &str) -> Option<Kind> {
        match name {
            "wide" => Some(Kind::Wide),
            "broadcast" => Some(Kind::Broadcast),
            "individual" => Some(Kind::Individual),
            _ => None,
        }
    }
}

/// Marks on the floor, in the pixels of the file as it is (also when it is a mirror): `points` are `[x, y, stage x, stage z]`, four
/// at least, six or more so that a wrong one shows; a `homography` takes pixels to stage x and z. `t` is a second of the video,
/// without it the marks are for the only shot there is.
#[derive(Clone, Debug, Default)]
pub struct Calibration {
    pub t: Option<f64>,
    pub points: Option<Value>,
    pub homography: Option<Value>,
}

/// One video.
#[derive(Debug, Default)]
pub struct Source {
    pub id: String,
    pub edition: Option<String>,
    pub kind: Option<String>,
    /// The second of the video at which the recording begins.
    pub offset: Option<f64>,
    /// The number of a track and who that is, as a person has told it.
    pub tracks: Option<Vec<(i64, String)>>,
    /// The video shows a mirror.
    pub mirrored: bool,
    /// What the watcher read; `None`: there is no such data.
    pub data: Option<Footage>,
    pub calibration: Vec<Calibration>,
}

/// The points of one member for `skeleton::pieces` and then `skeleton::body`: `who` is -1 where nobody was read, another number for
/// every video, shot and track.
#[derive(Debug)]
pub struct Points {
    pub t: Vec<f64>,
    pub xy: Vec<[[f32; 2]; POINTS]>,
    pub z: Vec<[f32; POINTS]>,
    pub score: Vec<[f32; POINTS]>,
    pub boxes: Vec<[f32; 4]>,
    pub who: Vec<i64>,
    /// Lines and columns.
    pub size: [i64; 2],
}

#[derive(Debug)]
pub struct Actor {
    /// The number of the member while on stage, 0 while a calibrated wide video shows the stage without them.
    pub track: Vec<i64>,
    /// The place and the body were both measured here; everything else is filled in, or not known.
    pub observed: Vec<bool>,
    /// Filled in over at most `BRIDGE` frames between two measured places.
    pub interpolated: Vec<bool>,
    /// x and z of the pelvis; nan throughout for somebody who was never placed, so that no reader can take it for a place.
    pub root: Vec<[f64; 2]>,
    /// x y z, first L then R of `skeleton`.
    pub feet: Vec<[V3; 2]>,
    /// Camera centre of the observation the body was read from; nan without calibration.
    pub eye: Vec<V3>,
    /// Roll of that camera in radians.
    pub lean: Vec<f64>,
    pub planted: Vec<[bool; 2]>,
    /// Of the root, one deviation, infinite where nothing was measured.
    pub uncertainty: Vec<f64>,
    /// Index in the sources of the video from which the body was read, -1 for none.
    pub source: Vec<i64>,
    pub points: Points,
}

/// The way of the camera: `rail` is yaw, elevation, roll in degrees and range; the camera stands at
/// `aim + range * (sin yaw cos elevation, sin elevation, cos yaw cos elevation)`. Roll is positive when the camera turns clockwise.
/// The aim is where the line of sight passes the mark of the stage, not a dancer. Range is that of a lens of `LENS` degrees which
/// shows things at the aim as large, because the stage has one lens; `distance` and `fov` are those of the real camera. All nan
/// where nothing is known.
#[derive(Debug)]
pub struct Camera {
    pub rail: Vec<[f64; 4]>,
    pub aim: Vec<V3>,
    pub shot: Vec<i64>,
    pub observed: Vec<bool>,
    pub distance: Vec<f64>,
    pub fov: Vec<f64>,
    pub source: String,
}

#[derive(Debug, Serialize)]
pub struct Geometry {
    pub shot: i64,
    pub from: usize,
    pub till: usize,
    pub how: Option<&'static str>,
    pub rms: Option<f64>,
    pub contacts: usize,
    pub why: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct SourceReport {
    pub id: String,
    pub kind: Option<String>,
    pub used: bool,
    pub why: Option<&'static str>,
    pub late_ms: Option<i64>,
    pub against: Option<String>,
    pub geometry: Vec<Geometry>,
}

/// What contradicts itself, also where others settled it.
#[derive(Debug, Default, Serialize)]
pub struct Conflict {
    pub kind: String,
    pub source: String,
    pub members: Vec<String>,
    pub from: usize,
    pub till: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub against: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub late_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub like: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settled: Option<bool>,
}

/// On stage, not measured; `filled`: short enough to be interpolated.
#[derive(Debug, Serialize)]
pub struct Gap {
    pub member: String,
    pub from: usize,
    pub till: usize,
    pub why: &'static str,
    pub filled: bool,
}

/// What has to be settled before this may be a reference.
#[derive(Debug, Serialize)]
pub struct Blocker {
    /// `source`, `camera` or `member`.
    pub scope: &'static str,
    pub id: Option<String>,
    pub from: usize,
    pub till: usize,
    pub why: &'static str,
}

#[derive(Debug)]
pub struct Recovered {
    pub frames: usize,
    pub edition: Option<String>,
    pub actors: Vec<(String, Actor)>,
    pub camera: Option<Camera>,
    pub sources: Vec<SourceReport>,
    pub conflicts: Vec<Conflict>,
    pub gaps: Vec<Gap>,
    pub blockers: Vec<Blocker>,
}

/// The `ValueError`s of the Python: a cast, a clock or names of sources that make no sense. Bad footage is reported, not raised.
pub const NO_CAST: &str = "cast or clock";
pub const NO_NAMES: &str = "every source needs a name of its own";

/// Row `i` of an array. Every index is counted from the arrays' own lengths; one that were not would read as nothing.
fn at<T: Copy + Default>(of: &[T], i: usize) -> T {
    of.get(i).copied().unwrap_or_default()
}

fn put<T>(of: &mut [T], i: usize, value: T) {
    if let Some(to) = of.get_mut(i) {
        *to = value;
    }
}

/// The frame or row a number of them is, rounded half to even and held within `0..=top`.
fn index(x: f64, top: usize) -> usize {
    num::trunc(x.round_ties_even().max(0.0)).ok().and_then(|x| usize::try_from(x).ok()).unwrap_or(0).min(top)
}

fn distinct(names: &[&str]) -> bool {
    let mut sorted = names.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    sorted.len() == names.len() && !sorted.first().is_some_and(|name| name.is_empty())
}

/// The runs in which `mask` holds.
pub fn runs(mask: &[bool]) -> Vec<(usize, usize)> {
    spans(mask, |_| false)
}

/// The runs in which `used` holds and nothing changes: `changed(i)` says whether frame `i` differs from the one before.
pub fn spans(used: &[bool], changed: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = None;
    for (i, &on) in used.iter().enumerate() {
        if let Some(a) = from
            && (!on || changed(i))
        {
            out.push((a, i));
            from = None;
        }
        if on && from.is_none() {
            from = Some(i);
        }
    }
    if let Some(a) = from {
        out.push((a, used.len()));
    }
    out
}

/// Historical Python comparisons allow holds and short bridges. A new edition needs continuous support.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Policy {
    Parity,
    Candidate,
}

/// See above.
pub fn recover(sources: Vec<Source>, members: &[String], frames: i64) -> Result<Recovered, &'static str> {
    recover_with(sources, members, frames, Policy::Parity)
}

/// Recover a new edition from source observations, without carrying an identity or a measurement through a gap.
pub fn recover_candidate(sources: Vec<Source>, members: &[String], frames: i64) -> Result<Recovered, &'static str> {
    recover_with(sources, members, frames, Policy::Candidate)
}

fn recover_with(sources: Vec<Source>, members: &[String], frames: i64, policy: Policy) -> Result<Recovered, &'static str> {
    let named: Vec<&str> = members.iter().map(String::as_str).collect();
    let frames = usize::try_from(frames).ok().filter(|n| *n > 0).ok_or(NO_CAST)?;
    if members.is_empty() || !distinct(&named) {
        return Err(NO_CAST);
    }
    let names: Vec<&str> = sources.iter().map(|s| s.id.as_str()).collect();
    if !distinct(&names) {
        return Err(NO_NAMES);
    }
    let mut ranked: Vec<&Source> = sources.iter().collect();
    ranked.sort_by_key(|s| s.kind.as_deref().and_then(Kind::of).map_or(9, |k| k as u8));
    let edition = ranked.iter().find_map(|s| s.edition.clone().filter(|e| !e.is_empty()));
    let mut report: Vec<SourceReport> = sources
        .iter()
        .map(|s| SourceReport {
            id: s.id.clone(),
            kind: s.kind.clone(),
            used: true,
            why: None,
            late_ms: None,
            against: None,
            geometry: Vec::new(),
        })
        .collect();
    let order: Vec<String> = sources.iter().map(|s| s.id.clone()).collect();
    let mut log = Vec::new();
    let mut clips = Vec::new();
    let mut told = Vec::new();
    for (mut source, entry) in sources.into_iter().zip(&mut report) {
        let calibration = std::mem::take(&mut source.calibration);
        let made = if edition.is_none() || source.edition != edition {
            Err("edition")
        } else {
            Clip::read(source, members, frames, &mut log, policy)
        };
        match made {
            Ok(clip) => {
                clips.push(clip);
                told.push(calibration);
            }
            Err(why) => (entry.used, entry.why) = (false, Some(why)),
        }
    }
    for clip in &mut clips {
        clip.untangle_for(&mut log, policy);
        clip.settle();
    }
    let used = stage::in_time(&clips, &mut report, &mut log);
    let (mut kept, mut dropped) = (Vec::with_capacity(used.len()), Vec::new());
    for (i, (mut clip, told)) in clips.into_iter().zip(told).enumerate() {
        if used.contains(&i) {
            clip.calibrate(&told);
            kept.push(clip);
        } else {
            dropped.push((i, clip));
        }
    }
    let cast = together::cast(&mut kept, &order, members, frames, &mut log, policy);
    let mut blockers: Vec<Blocker> = report
        .iter()
        .filter(|r| !r.used)
        .map(|r| Blocker { scope: "source", id: Some(r.id.clone()), from: 0, till: frames, why: r.why.unwrap_or_default() })
        .collect();
    blockers.extend(cast.blockers);
    let (camera, more) = together::camera_way(&kept, frames);
    blockers.extend(more);
    // every clip in the order of the sources, those that lie elsewhere too
    for (i, clip) in dropped {
        kept.insert(i.min(kept.len()), clip);
    }
    for clip in &kept {
        let Some(entry) = report.iter_mut().find(|r| r.id == clip.id) else { continue };
        for &(link, a, b) in &clip.links {
            let how = clip.how.iter().find(|(k, _)| *k == link).map(|(_, how)| how);
            entry.geometry.push(Geometry {
                shot: clip.shot.get(a).copied().unwrap_or(-1),
                from: a,
                till: b,
                how: how.map(|h| h.how),
                rms: how.map(|h| num::round_to(h.rms, 5).unwrap_or(h.rms)),
                contacts: how.map_or(0, |h| h.contacts),
                why: clip.why_of(link),
            });
        }
    }
    log.sort_by_key(|c| c.from);
    Ok(Recovered { frames, edition, actors: cast.actors, camera, sources: report, conflicts: log, gaps: cast.gaps, blockers })
}
