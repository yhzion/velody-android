//! One video, in the time of the song: a source as `FPS` frames a second of it, with what was seen in each frame, by whom, and how
//! the camera moved.

use super::camera::{M3, V3, Z, held, views};
use super::fit::{Fit, fitted};
use super::stage::{Merged, Placed, placed};
use super::{BODY, Calibration, Conflict, FPS, HIPS, Kind, Policy, SEEN, Source, at, index, put, runs, spans};
use crate::py::num;
use crate::series::{self, maximum, median, minimum};
use crate::skeleton::{self, POINTS, TALL};
use serde_json::Value;
use std::collections::BTreeMap;

mod cameras;
mod follow;
mod identity;
#[cfg(test)]
mod observations;
mod people;

/// `camera_score`; `group_watch.py` gives 0.35 to a background that may be a wall of lights.
const SURE: f64 = 0.5;

/// What a video's archive holds, as it was read: a row a picture (`t`, `shot`, `flow`, `camera_score`) and a row for everybody in a
/// picture (`frame`, `track`, `xy`, `z`, `score`, `boxes`). `flow` is how the background moved since the picture before: right and
/// down in shares of width and height, logarithm of the scale, radians clockwise on the screen.
#[derive(Clone, Debug, Default)]
pub struct Footage {
    /// Seconds.
    pub t: Vec<f64>,
    /// Lines and columns.
    pub size: [f64; 2],
    /// Another number after a cut.
    pub shot: Vec<f64>,
    pub flow: Vec<[f64; 4]>,
    pub camera_score: Vec<f64>,
    pub frame: Vec<f64>,
    pub track: Vec<f64>,
    /// Pixels.
    pub xy: Vec<[[f64; 2]; POINTS]>,
    /// Metres away from us.
    pub z: Vec<[f64; POINTS]>,
    pub score: Vec<[f64; POINTS]>,
    pub boxes: Vec<[f64; 4]>,
}

/// Footage that is in order: every row has its picture, nothing is read where nothing was seen, and a mirror is turned back.
#[derive(Clone, Debug, Default)]
pub struct Data {
    pub t: Vec<f64>,
    pub size: [f64; 2],
    pub shot: Vec<i64>,
    pub flow: Vec<[f64; 4]>,
    pub camera_score: Vec<f64>,
    pub frame: Vec<usize>,
    pub track: Vec<i64>,
    pub xy: Vec<[[f64; 2]; POINTS]>,
    pub z: Vec<[f64; POINTS]>,
    pub score: Vec<[f64; POINTS]>,
    pub boxes: Vec<[f64; 4]>,
}

/// `numpy`'s `astype(int64)` of a float that has no fraction: what does not fit becomes the smallest number.
fn whole(x: f64) -> i64 {
    num::trunc(x).ok().and_then(|x| i64::try_from(x).ok()).unwrap_or(i64::MIN)
}

/// The footage as it may be used; `None`: it is not in order.
pub fn checked(given: Footage, mirrored: bool) -> Option<Data> {
    let Footage { t, size, shot, mut flow, mut camera_score, frame, track, mut xy, mut z, mut score, boxes } = given;
    let (n, m) = (t.len(), frame.len());
    if [shot.len(), flow.len(), camera_score.len()] != [n; 3] || [track.len(), xy.len(), z.len(), score.len(), boxes.len()] != [m; 5] {
        return None;
    }
    let rising = t.iter().zip(t.iter().skip(1)).all(|(a, b)| b - a > 0.0);
    if n < 2
        || !t.iter().all(|t| t.is_finite())
        || !rising
        || !boxes.iter().flatten().all(|x| x.is_finite())
        || !size.iter().all(|x| *x > 0.0)
    {
        return None;
    }
    let fraction = |v: &[f64]| v.iter().any(|x| *x != x.floor());
    if fraction(&frame)
        || fraction(&track)
        || fraction(&shot)
        || track.iter().any(|t| *t <= 0.0)
        || frame.iter().any(|f| *f < 0.0 || *f >= n as f64)
    {
        return None;
    }
    let frame: Vec<usize> = frame.iter().map(|&f| index(f, n)).collect();
    let track: Vec<i64> = track.into_iter().map(whole).collect();
    let mut pairs: Vec<(usize, i64)> = frame.iter().copied().zip(track.iter().copied()).collect();
    pairs.sort_unstable();
    pairs.dedup();
    if pairs.len() != m {
        return None;
    }
    for ((xy, z), score) in xy.iter_mut().zip(&mut z).zip(&mut score) {
        for ((xy, z), score) in xy.iter_mut().zip(z.iter_mut()).zip(score.iter_mut()) {
            if !(xy[0].is_finite() && xy[1].is_finite() && z.is_finite() && score.is_finite()) {
                (*xy, *z, *score) = ([0.0; 2], 0.0, 0.0);
            }
        }
    }
    for (flow, score) in flow.iter_mut().zip(&mut camera_score) {
        if !(flow.iter().all(|x| x.is_finite()) && score.is_finite()) {
            (*flow, *score) = ([0.0; 4], 0.0);
        }
    }
    let mut data = Data { t, size, shot: shot.into_iter().map(whole).collect(), flow, camera_score, frame, track, xy, z, score, boxes };
    if mirrored {
        turned(&mut data);
    }
    Some(data)
}

/// What a mirror showed, as it was.
fn turned(d: &mut Data) {
    let wide = d.size[1];
    for xy in &mut d.xy {
        *xy = skeleton::swapped(xy).map(|[x, y]| [wide - x, y]);
    }
    for z in &mut d.z {
        *z = skeleton::swapped(z);
    }
    for score in &mut d.score {
        *score = skeleton::swapped(score);
    }
    for b in &mut d.boxes {
        *b = [wide - b[2], b[1], wide - b[0], b[3]];
    }
    for flow in &mut d.flow {
        let [x, y, grown, turn] = *flow;
        *flow = [-x, y, grown, -turn];
    }
}

/// A member as one video shows them, a row a frame of the song.
#[derive(Clone, Debug, Default)]
pub struct Person {
    pub member: String,
    /// The rows of the data between which the frame lies, and the track they are of; nothing where `have` is false.
    pub a: Vec<usize>,
    pub b: Vec<usize>,
    pub track: Vec<i64>,
    pub have: Vec<bool>,
    /// Two tracks of this member at once.
    pub dup: Vec<bool>,
    /// May be somebody else.
    pub doubt: Vec<bool>,
    /// As `doubt` was before another video cleared any of it.
    pub suspect: Vec<bool>,
    pub hidden: Vec<bool>,
    pub touch: Vec<bool>,
    /// Points from the middle of the picture, in shares of its height.
    pub body: Vec<[[f64; 2]; BODY]>,
    pub conf: Vec<[f64; BODY]>,
    pub boxes: Vec<[f64; 4]>,
    /// How far away each foot is, L and R.
    pub deep: Vec<[f64; 2]>,
    /// How high they would stand.
    pub tall: Vec<f64>,
    /// Where they are followed without a break.
    pub runs: Vec<(usize, usize)>,
    pub foot: Vec<[[f64; 2]; 2]>,
    pub still: Vec<[bool; 2]>,
    pub sees: Vec<[bool; 2]>,
    /// Which of `runs` a frame is in, -1: none.
    pub piece: Vec<i64>,
}

/// How a camera became known.
#[derive(Clone, Copy, Debug)]
pub struct How {
    pub how: &'static str,
    pub rms: f64,
    pub contacts: usize,
}

/// What a camera can be fitted to: points of the picture, the places of the floor they show and the pictures they are of.
#[derive(Debug, Default)]
pub struct Contacts {
    pub px: Vec<[f64; 2]>,
    pub places: Vec<V3>,
    pub rows: Vec<usize>,
    /// The runs in which a foot stood.
    pub count: usize,
}

#[derive(Debug, Default)]
pub struct Clip {
    pub id: String,
    pub kind: Kind,
    pub mirrored: bool,
    pub data: Data,
    /// Seconds of the song at every picture.
    pub time: Vec<f64>,
    /// Frames of the song.
    pub n: usize,
    /// Who the tracks are, as far as they are of the cast.
    pub named: Vec<(i64, String)>,
    /// Track: the row from which it may be somebody else.
    pub doubtful: BTreeMap<i64, usize>,
    /// Of every picture: its shot, and its link, a stretch of a shot in which the movement of the camera is known from one picture to
    /// the next; that movement, and whether it was measured.
    pub row_shot: Vec<i64>,
    pub row_link: Vec<i64>,
    pub row_moves: Vec<[f64; 4]>,
    pub row_known: Vec<bool>,
    /// Of every frame of the song: the pictures around it.
    pub valid: Vec<bool>,
    pub low: Vec<usize>,
    pub high: Vec<usize>,
    pub part: Vec<f64>,
    pub link: Vec<i64>,
    pub shot: Vec<i64>,
    pub moves: Vec<[f64; 4]>,
    pub known: Vec<bool>,
    /// Somebody is there whom nobody has named.
    pub stray: Vec<bool>,
    /// Every link with its frames.
    pub links: Vec<(i64, usize, usize)>,
    pub turn: Vec<Z>,
    pub back: Vec<Z>,
    /// In the order of the cast.
    pub people: Vec<Person>,
    /// The camera at every frame: lens, turn, place and the miss of its fit.
    pub f: Vec<f64>,
    pub r: Vec<M3>,
    pub c: Vec<V3>,
    pub rms: Vec<f64>,
    /// By link: why it has no camera, and how it got one.
    pub why: Vec<(i64, &'static str)>,
    pub how: Vec<(i64, How)>,
}

fn set<T>(of: &mut Vec<(i64, T)>, key: i64, value: T) {
    match of.iter_mut().find(|(k, _)| *k == key) {
        Some(entry) => entry.1 = value,
        None => of.push((key, value)),
    }
}

/// Between `a` and `b` at `part` of the way.
pub fn mix(a: f64, b: f64, part: f64) -> f64 {
    a * (1.0 - part) + b * part
}

fn mix_of<const N: usize>(a: [f64; N], b: [f64; N], part: f64) -> [f64; N] {
    let mut out = a;
    out.iter_mut().zip(b).for_each(|(a, b)| *a = mix(*a, b, part));
    out
}

/// What share of the smaller box lies in the other.
pub fn share(a: [f64; 4], b: [f64; 4]) -> f64 {
    let wide = maximum(0.0, minimum(a[2], b[2]) - maximum(a[0], b[0]));
    let high = maximum(0.0, minimum(a[3], b[3]) - maximum(a[1], b[1]));
    let size = |q: [f64; 4]| (q[2] - q[0]) * (q[3] - q[1]);
    wide * high / maximum(minimum(size(a), size(b)), 1e-9)
}

fn centre(b: [f64; 4]) -> [f64; 2] {
    [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0]
}

fn hips(body: &[[f64; 2]]) -> [f64; 2] {
    let [a, b] = HIPS.map(|i| at(body, i));
    [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]
}

/// Whether the two hips are seen.
pub fn hips_seen(conf: &[f64]) -> bool {
    HIPS.into_iter().all(|i| at(conf, i) > SEEN)
}

/// How high somebody would stand in a picture, from the bones: they are never seen longer than they are. Only a measure for
/// shivers.
pub fn tall(body: &[[f64; 2]; BODY], conf: &[f64; BODY], [_, top, _, bottom]: [f64; 4]) -> f64 {
    let long = |p: [f64; 2], q: [f64; 2]| series::norm(series::sub(p, q));
    let good = |i: usize| at(conf, i) > SEEN;
    let mut seen = [0.0; 9];
    let bones = skeleton::BONES.iter().flat_map(|&(from, to, long)| [(from[0], to[0], long), (from[1], to[1], long)]);
    for (seen, (i, j, average)) in seen.iter_mut().zip(bones) {
        if good(i) && good(j) {
            *seen = long(at(body, i), at(body, j)) / average;
        }
    }
    let shoulders = {
        let [a, b] = [5, 6].map(|i| at(body, i));
        [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]
    };
    if [5, 6, 11, 12].into_iter().all(good) {
        seen.iter_mut().skip(8).for_each(|seen| *seen = long(hips(body), shoulders) / 0.48);
    }
    series::sort(&mut seen);
    let tall = at(&seen, 7) * TALL;
    if tall > 0.0 { tall } else { maximum(bottom - top, 1e-3) }
}

impl Clip {
    /// Why a source is not used, or the source in the time of the song.
    pub fn new(source: Source, members: &[String], frames: usize, log: &mut Vec<Conflict>) -> Result<Clip, &'static str> {
        Self::read(source, members, frames, log, Policy::Parity)
    }

    pub(super) fn read(
        source: Source,
        members: &[String],
        frames: usize,
        log: &mut Vec<Conflict>,
        policy: Policy,
    ) -> Result<Clip, &'static str> {
        let kind = source.kind.as_deref().and_then(Kind::of).ok_or("kind")?;
        let (Some(offset), Some(tracks)) = (source.offset.filter(|o| o.is_finite()), source.tracks) else {
            return Err("offset_or_tracks");
        };
        let data = source.data.and_then(|data| checked(data, source.mirrored)).ok_or("data")?;
        let mut named: Vec<(i64, String)> = Vec::with_capacity(tracks.len());
        for (track, member) in tracks {
            set(&mut named, track, member);
        }
        let time: Vec<f64> = data.t.iter().map(|t| t - offset).collect();
        let mut clip = Clip { id: source.id, kind, mirrored: source.mirrored, data, time, n: frames, named, ..Clip::default() };
        for (track, member) in &clip.named {
            if !members.contains(member) {
                log.push(Conflict { track: Some(*track), ..clip.note("member", 0, frames, std::slice::from_ref(member)) });
            }
        }
        clip.named.retain(|(_, member)| members.contains(member));
        clip.cut_for(log, policy);
        clip.sample(policy);
        clip.people = members.iter().filter_map(|m| clip.person_for(m, log, policy)).collect();
        clip.f = vec![f64::NAN; frames];
        clip.r = vec![[[f64::NAN; 3]; 3]; frames];
        clip.c = vec![[f64::NAN; 3]; frames];
        clip.rms = vec![0.0; frames];
        Ok(clip)
    }

    fn note(&self, kind: &str, from: usize, till: usize, members: &[String]) -> Conflict {
        Conflict { kind: kind.to_owned(), source: self.id.clone(), members: members.to_vec(), from, till, ..Conflict::default() }
    }

    /// The frame of the song at picture `row`.
    fn frame(&self, row: usize) -> usize {
        index(at(&self.time, row) * FPS as f64, self.n)
    }

    /// A point of the picture from its middle, in shares of its height.
    fn middle(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [h, w] = self.data.size;
        [(x - w / 2.0) / h, (y - h / 2.0) / h]
    }

    pub fn why_of(&self, link: i64) -> Option<&'static str> {
        self.why.iter().find(|(k, _)| *k == link).map(|(_, why)| *why)
    }
}

/// A row that has no default of its own.
fn at_of<T: Copy + Zero>(v: &[T], i: usize) -> T {
    v.get(i).copied().unwrap_or(T::ZERO)
}

trait Zero {
    const ZERO: Self;
}

impl Zero for Z {
    const ZERO: Self = Z { re: 0.0, im: 0.0 };
}

impl<const N: usize, T: Copy + Zero> Zero for [T; N] {
    const ZERO: Self = [T::ZERO; N];
}

impl Zero for f64 {
    const ZERO: Self = 0.0;
}

impl Zero for bool {
    const ZERO: Self = false;
}
