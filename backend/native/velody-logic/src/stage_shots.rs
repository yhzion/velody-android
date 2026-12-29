//! Moments worth looking at in how a performance was filmed (`backend/stage/stage_shots.py`). Two things that never mix:
//!
//! - `camera`: what a real camera did, the rail and the cuts that `formation.recover()` has measured on the stage.
//! - `subject-framing`: how large and where the dancer is in the picture of a video of the dance. The dancer may have walked and the
//!   camera stood still, or the other way round: it is a box that was followed, and says nothing about a camera.
//!
//! Here is what is reckoned; keeping it is `velody_store::shots`. Arrays of the Python are rows or flat runs of numbers here.

use crate::editions::Manifest;
use crate::formation::{clip::tall, runs};
use crate::py::{
    num,
    raised::{Raised, Result},
    value,
};
use crate::series::{self, py_max, py_min};
use crate::skeleton::{ANKLE, HIP, KNEE};
use serde::Serialize;
use serde_json::{Map, Value};
use std::ops::Range;

/// One more whenever `framing` reckons otherwise: what was sampled before is sampled again.
pub const RULES: u32 = 1;
const CAMERA: &str = "camera";
pub const SUBJECT: &str = "subject-framing";
/// A window of less confidence is not active.
const SURE: f64 = 0.6;
/// Confidence of a cut that only the leap of everybody has shown.
const INFERRED: f64 = 0.6;
/// How far something has to go, one way, to be a movement: degrees, logarithm of the range, standing heights.
fn rail_least() -> [(&'static str, f64); 7] {
    [("azimuth", 6.0), ("elevation", 4.0), ("roll", 3.0), ("range", 1.15_f64.ln()), ("aim_x", 0.2), ("aim_y", 0.15), ("aim_z", 0.2)]
}
/// The same for the picture: logarithm of the size, share of the picture's width, steps of `SHOWN`.
fn frame_least() -> [(&'static str, f64); 3] {
    [("size", 1.25_f64.ln()), ("across", 0.15), ("crop", 1.0)]
}
/// How far down the dancer is seen.
const SHOWN: [&str; 4] = ["bust", "hips", "knees", "full"];
/// Of a phrase, whose tempo is not kept beside the dance.
const COUNT_S: f64 = 0.5;
/// That are looked at before and after a phrase.
const AROUND_S: f64 = 1.0;
/// Between two pictures: more is a gap.
const GAP_S: f64 = 0.1;
const SUDDEN_S: f64 = 0.1;
/// Pictures whose middle value counts: a limb that is read wrongly for a moment is no change.
const HALF: usize = 7;
const STEADY: usize = 2 * HALF + 1;
// of `formation.py`
const FPS: f64 = crate::skeleton::FPS;
const SEEN: f64 = 0.3;
const MISFIT: f64 = 0.012;
const CONTACTS: f64 = 6.0;
/// Points of the body and the feet.
pub const BODY: usize = 23;
/// Shoulders and hips.
const TRUNK: [usize; 4] = [5, 6, 11, 12];

/// (first, last) of every way up or down by `least` or more, without the rest before and after it. A smaller way back does not end it.
/// An `IndexError` where a way has no length that can be shared out (only when `least` is not above 0).
pub fn swings(v: &[f64], least: f64) -> Result<Vec<(usize, usize)>> {
    let at = |i: usize| v.get(i).copied().unwrap_or(f64::NAN);
    let mut ways = Vec::new();
    let (mut low, mut high, mut way) = (0, 0, 0_i8);
    for (i, &x) in v.iter().enumerate().skip(1) {
        if way >= 0 && x > at(high) {
            high = i;
        }
        if way <= 0 && x < at(low) {
            low = i;
        }
        if way == 0 && at(high) - at(low) >= least {
            way = if high > low { 1 } else { -1 };
        } else if way > 0 && at(high) - x >= least {
            ways.push((low, high));
            (low, way) = (i, -1);
        } else if way < 0 && x - at(low) >= least {
            ways.push((high, low));
            (high, way) = (i, 1);
        }
    }
    if way != 0 {
        ways.push(if way > 0 { (low, high) } else { (high, low) });
    }
    ways.into_iter()
        .map(|(a, z)| {
            let part = v.get(a..=z).unwrap_or_default();
            let (from, span) = (at(a), at(z) - at(a));
            let done = |x: f64| (x - from) / span;
            let first = part.iter().rposition(|&x| done(x) <= 0.05).ok_or(Raised::Python("IndexError"))?;
            let rest = part.get(first..).and_then(|part| part.iter().position(|&x| done(x) >= 0.95)).unwrap_or(0);
            let first = a.saturating_add(first);
            Ok((first, first.saturating_add(rest)))
        })
        .collect()
}

/// The places at which the point of a dance was seen, in seconds of the song. Where it is only sung again nobody has looked.
pub fn phrases(head: &Map<String, Value>) -> Result<Vec<(f64, f64)>> {
    let wrong = || Raised::Python("TypeError");
    let field = |map: &Map<String, Value>, key: &str| map.get(key).cloned().ok_or(Raised::Python("KeyError"));
    let Some(parts) = head.get("parts").filter(|parts| value::truthy(parts)) else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for part in parts.as_array().ok_or_else(wrong)? {
        let part = part.as_object().ok_or_else(wrong)?;
        let places = match field(part, "places")? {
            Value::Array(places) => places,
            // what is empty is gone through without a fault
            Value::Object(places) if places.is_empty() => Vec::new(),
            Value::String(places) if places.is_empty() => Vec::new(),
            _ => return Err(wrong()),
        };
        for place in places {
            let place = place.as_object().ok_or_else(wrong)?;
            if field(place, "why")?.as_str() == Some("seen") {
                let at = value::number(&field(place, "at")?).ok_or_else(wrong)?;
                let counts = value::number(&field(part, "counts")?).ok_or_else(wrong)?;
                out.push((at, at + counts * COUNT_S));
            }
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ what the camera did

/// The way of the camera of `formation.recover()`: yaw, elevation, roll in degrees and range, and the aim, for every frame.
pub struct Rail<'a> {
    pub source: &'a str,
    pub rail: &'a [[f64; 4]],
    pub aim: &'a [[f64; 3]],
    pub observed: &'a [bool],
}

/// One stretch of a source that was reckoned as one.
pub struct Link<'a> {
    pub from: usize,
    pub till: usize,
    pub shot: i64,
    pub how: Option<&'a str>,
    pub rms: Option<f64>,
    pub contacts: usize,
}

pub struct Read<'a> {
    pub id: &'a str,
    pub kind: Option<&'a str>,
    pub geometry: Vec<Link<'a>>,
}

pub struct Blocker<'a> {
    pub scope: &'a str,
    pub id: Option<&'a str>,
    pub from: usize,
    pub till: usize,
    pub why: &'a str,
}

pub struct Conflict<'a> {
    pub kind: &'a str,
    pub source: &'a str,
    pub against: Option<&'a str>,
    pub from: usize,
    pub till: usize,
    pub settled: Option<bool>,
}

/// What `record` needs of an answer of `formation.recover()`.
pub struct Recovered<'a> {
    pub fps: f64,
    pub frames: usize,
    pub edition: Option<&'a str>,
    pub camera: Option<Rail<'a>>,
    pub sources: Vec<Read<'a>>,
    pub conflicts: Vec<Conflict<'a>>,
    pub blockers: Vec<Blocker<'a>>,
}

/// A row of `shot_camera`, without its recording and edition.
#[derive(Debug)]
pub struct CameraRow {
    pub first: i64,
    pub till: i64,
    pub kind: &'static str,
    pub source: String,
    pub kind_of_source: String,
    pub begins: Option<f64>,
    pub before: String,
    pub after: String,
    pub confidence: f64,
    pub why: Option<String>,
}

pub struct CameraRows<'a> {
    pub recording: &'a str,
    pub edition: &'a str,
    pub rows: Vec<CameraRow>,
}

fn four(x: f64) -> Result<f64> {
    num::round_to(x, 4).map_err(|_why| Raised::Python("OverflowError"))
}

/// `json.dumps` of a float.
fn json_float(x: f64) -> String {
    if x.is_nan() {
        "NaN".to_owned()
    } else if x.is_infinite() {
        if x > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
    } else {
        num::float_str(x)
    }
}

/// `items[from:till]` of a Python list of `n`, for bounds that are not negative.
fn stretch(from: usize, till: usize, n: usize) -> Range<usize> {
    let till = till.min(n);
    from.min(till)..till
}

/// The place of an index of Python, which counts from the end when it is negative.
fn place(i: i64, n: usize) -> Result<usize> {
    let n = i64::try_from(n).unwrap_or(i64::MAX);
    let at = if i < 0 { i.saturating_add(n) } else { i };
    usize::try_from(at).ok().filter(|_| at < n).ok_or(Raised::Python("IndexError"))
}

/// The rows of the camera of an edition, as `record` keeps them. Every direction of the rail is looked at by itself, and only within a
/// stretch that was reckoned as one: from one stretch to the next the rail may leap though no camera moved. A `ValueError` when the
/// manifest and what was recovered are not of the same performance, clock or sources.
pub fn camera_rows<'a>(manifest: &'a Manifest, recovered: &Recovered<'_>) -> Result<CameraRows<'a>> {
    let (song, edition, n) = (&manifest.recording, manifest.evidence.edition.as_str(), recovered.frames);
    // another clock is any other number of frames a second
    let other_clock = recovered.fps != FPS;
    if other_clock || song.frames != i64::try_from(n).ok() || recovered.edition.is_some_and(|other| other != edition) {
        return Err(Raised::Ours("ValueError", "not the clock or the performance of the manifest".to_owned()));
    }
    let rail = recovered.camera.as_ref();
    let blocked: Vec<&Blocker<'_>> = recovered.blockers.iter().filter(|b| b.scope == CAMERA).collect();
    let name = rail.map_or_else(|| blocked.first().and_then(|b| b.id), |rail| Some(rail.source));
    let (mut kind_of_source, mut geometry, mut begins, mut proven) = ("", &[][..], None, false);
    if let Some(name) = name {
        let source = manifest.evidence.sources.iter().find(|s| s.id == name);
        let read = recovered.sources.iter().find(|s| s.id == name);
        let (Some(source), Some(read)) = (source, read) else {
            let words = format!("the camera is that of {}, which is no source of the manifest", crate::py::text::repr_str(name));
            return Err(Raised::Ours("ValueError", words));
        };
        begins = source.offset;
        proven = read.kind == Some(source.kind.as_str())
            && source.status == "analysed"
            && source.performance.as_deref() == Some(edition)
            && begins.is_some();
        (kind_of_source, geometry) = (&source.kind, &read.geometry);
    }
    let mut ways = vec![[f64::NAN; 7]; n];
    if let Some(rail) = rail {
        if rail.rail.len() != n || rail.aim.len() != n || rail.observed.len() != n {
            return Err(Raised::Ours("ValueError", "a rail of another length".to_owned()));
        }
        for (way, (&[yaw, up, roll, far], &[x, y, z])) in ways.iter_mut().zip(rail.rail.iter().zip(rail.aim)) {
            *way = [yaw, up, roll, far.ln(), x, y, z];
        }
    }
    let known: Vec<bool> = ways.iter().map(|way| way.iter().all(|x| x.is_finite())).collect();
    let mut disputed = vec![false; n];
    let mut inferred = Vec::new();
    for c in &recovered.conflicts {
        if matches!(c.kind, "position" | "identity") {
            let settled = c.settled.ok_or(Raised::Python("KeyError"))?;
            if !settled
                && name.is_some_and(|name| c.source == name || c.against == Some(name))
                && let Some(part) = disputed.get_mut(stretch(c.from, c.till, n))
            {
                part.fill(true);
            }
        } else if c.kind == "unmarked_cut" && name == Some(c.source) {
            let from = i64::try_from(c.from).unwrap_or(i64::MAX);
            inferred.extend([from.saturating_sub(1), from, from.saturating_add(1)]);
        }
    }

    let view = |i: i64| -> Result<String> {
        let at = place(i, n)?;
        let (Some(true), Some(rail)) = (known.get(at), rail) else { return Ok("null".to_owned()) };
        let (Some(&[yaw, up, roll, far]), Some(&[x, y, z])) = (rail.rail.get(at), rail.aim.get(at)) else {
            return Err(Raised::Python("IndexError"));
        };
        let said = [four(yaw)?, four(up)?, four(roll)?, four(far)?, four(x)?, four(y)?, four(z)?].map(json_float);
        let [yaw, up, roll, far, x, y, z] = said;
        Ok(format!(r#"{{"azimuth": {yaw}, "elevation": {up}, "roll": {roll}, "range": {far}, "aim": [{x}, {y}, {z}]}}"#))
    };

    let mut rows = Vec::new();
    let mut keep = |kind: &'static str, a: usize, z: usize, sure: f64, why: Option<&str>| -> Result<()> {
        let why = why
            .filter(|why| !why.is_empty())
            .or_else(|| (!proven).then_some("source"))
            .or_else(|| (sure < SURE || sure.is_nan()).then_some("unsure"));
        let (first, till) = (i64::try_from(a).unwrap_or(i64::MAX), i64::try_from(z).unwrap_or(i64::MAX));
        let before = view(if kind == "cut" { first.saturating_sub(1).max(0) } else { first })?;
        let after = view(till.saturating_sub(1))?;
        rows.push(CameraRow {
            first,
            till,
            kind,
            source: name.unwrap_or_default().to_owned(),
            kind_of_source: kind_of_source.to_owned(),
            begins,
            before,
            after,
            confidence: num::round_to(sure, 3).map_err(|_why| Raised::Python("OverflowError"))?,
            why: why.map(str::to_owned),
        });
        Ok(())
    };
    for b in &blocked {
        keep("unknown", b.from, b.till, 0.0, Some(b.why))?;
    }
    for g in geometry {
        if g.how.is_none() {
            continue;
        }
        let rms = g.rms.ok_or(Raised::Python("TypeError"))?;
        let fits = py_max(0.0, 1.0 - rms / (2.0 * MISFIT)) * py_min(1.0, g.contacts as f64 / CONTACTS);
        for (s, e) in runs(known.get(stretch(g.from, g.till, n)).unwrap_or_default()) {
            let (s, e) = (s.saturating_add(g.from), e.saturating_add(g.from));
            let part = ways.get(s..e).unwrap_or_default();
            for (k, (kind, least)) in rail_least().into_iter().enumerate() {
                let mut v = series::column(part, k);
                if k == 0 || k == 2 {
                    v = series::unwrap_by(&v, 360.0);
                }
                for (a, z) in swings(&v, least)? {
                    let (a, z) = (s.saturating_add(a), s.saturating_add(z).saturating_add(1));
                    // `known` holds only where there is a rail
                    let observed = rail.and_then(|rail| rail.observed.get(a..z)).unwrap_or_default();
                    let share = observed.iter().filter(|seen| **seen).count() as f64 / observed.len() as f64;
                    let contested = disputed.get(a..z).is_some_and(|part| part.contains(&true));
                    keep(kind, a, z, share * fits, contested.then_some("conflict"))?;
                }
            }
        }
    }
    for (one, two) in geometry.iter().zip(geometry.iter().skip(1)) {
        // with a hole between them nobody has seen the cut
        if one.shot != two.shot && one.till == two.from {
            let sure = if i64::try_from(two.from).is_ok_and(|from| inferred.contains(&from)) { INFERRED } else { 1.0 };
            keep("cut", two.from, two.from.saturating_add(1), sure, None)?;
        }
    }
    Ok(CameraRows { recording: &song.id, edition, rows })
}

/// What `camera` tells of a row: frames of the recording, half open, and seconds of the source.
#[derive(Debug, Serialize)]
pub struct CameraWindow {
    pub basis: &'static str,
    pub kind: String,
    pub from: i64,
    pub till: i64,
    pub source: String,
    #[serde(rename = "type")]
    pub kind_of_source: String,
    pub video_from: Option<f64>,
    pub video_till: Option<f64>,
    pub before: Value,
    pub after: Value,
    pub confidence: f64,
    pub active: bool,
    pub why: Option<String>,
}

/// A row of `shot_camera` as it is read from the database.
pub struct KeptCamera {
    pub kind: String,
    pub first: i64,
    pub till: i64,
    pub source: String,
    pub kind_of_source: String,
    pub begins: Option<f64>,
    pub before: Value,
    pub after: Value,
    pub confidence: f64,
    pub active: bool,
    pub why: Option<String>,
}

pub fn camera_window(row: KeptCamera) -> Result<CameraWindow> {
    let second = |at: i64| {
        row.begins.map(|begins| num::round_to(at as f64 / FPS + begins, 3).map_err(|_why| Raised::Python("OverflowError"))).transpose()
    };
    Ok(CameraWindow {
        basis: CAMERA,
        video_from: second(row.first)?,
        video_till: second(row.till)?,
        kind: row.kind,
        from: row.first,
        till: row.till,
        source: row.source,
        kind_of_source: row.kind_of_source,
        before: row.before,
        after: row.after,
        confidence: row.confidence,
        active: row.active,
        why: row.why,
    })
}

// ------------------------------------------------------------------ how the dancer is framed

/// The middle value of the `STEADY` around every place.
fn steady(v: &[f64]) -> Result<Vec<f64>> {
    let padded = series::pad_edge(v, HALF).map_err(|why| Raised::Python(why.name()))?;
    Ok(padded
        .windows(STEADY)
        .map(|window| {
            let mut window = window.to_vec();
            series::median(&mut window)
        })
        .collect())
}

/// Of every picture: logarithm of the standing height in heights of the picture, place from its middle in widths, number in `SHOWN`.
/// `size` is the height and width of the picture.
pub fn framed(xy: &[[[f64; 2]; BODY]], score: &[[f64; BODY]], boxes: &[[f64; 4]], [high, wide]: [f64; 2]) -> Result<Vec<[f64; 3]>> {
    let mut logs = Vec::with_capacity(xy.len());
    let mut across = Vec::with_capacity(xy.len());
    let mut there = Vec::with_capacity(xy.len());
    let mut down = Vec::with_capacity(xy.len());
    for (i, ((points, score), bounds)) in xy.iter().zip(score).zip(boxes).enumerate() {
        let body = points.map(|[x, y]| [x / high, y / high]);
        logs.push(tall(&body, score, bounds.map(|b| b / high)).ln());
        let trunk = TRUNK.map(|i| score.get(i).is_some_and(|score| *score > SEEN));
        let sides = TRUNK.map(|i| points.get(i).map_or(f64::NAN, |p| p[0]));
        let seen_sides: Vec<f64> = sides.into_iter().zip(trunk).map(|(x, seen)| x * f64::from(u8::from(seen))).collect();
        let count = trunk.into_iter().filter(|seen| *seen).count().max(1);
        across.push(series::sum(&seen_sides) / count as f64 / wide - 0.5);
        if trunk.contains(&true) {
            there.push(i);
        }
        let seen = |joint: usize| {
            points
                .get(joint)
                .zip(score.get(joint))
                .is_some_and(|(&[x, y], &score)| score > SEEN && x >= 0.0 && y >= 0.0 && x < wide && y < high)
        };
        let joint = [ANKLE, KNEE, HIP].iter().position(|pair| pair.iter().any(|&joint| seen(joint)));
        down.push(match joint {
            Some(0) => 3.0,
            Some(1) => 2.0,
            Some(_) => 1.0,
            None => 0.0,
        });
    }
    if there.is_empty() {
        return Err(Raised::Ours("ValueError", "array of sample points is empty".to_owned()));
    }
    let places: Vec<f64> = there.iter().map(|&i| i as f64).collect();
    let values: Vec<f64> = there.iter().filter_map(|&i| across.get(i).copied()).collect();
    let across: Vec<f64> = (0..across.len()).map(|i| series::interp(i as f64, &places, &values)).collect();
    let columns = [steady(&logs)?, steady(&across)?, steady(&down)?];
    let [size, place, crop] = &columns;
    Ok(size.iter().zip(place).zip(crop).map(|((&size, &place), &crop)| [size, place, crop]).collect())
}

/// What `skeleton.points()` gives of the arrays kept beside a dance: seconds, pixels, metres and shares.
pub struct Points<'a> {
    pub t: &'a [f64],
    /// 133 points of x, y, z for every picture.
    pub xyz: &'a [f64],
    /// 133 for every picture.
    pub score: &'a [f64],
    /// Four for every picture.
    pub boxes: &'a [f64],
    pub video: &'a [i64],
    pub who: &'a [i64],
    /// Height and width of every video.
    pub size: &'a [f64],
}

/// A row of `shot_framing` without its recording and basis.
#[derive(Debug, Serialize)]
pub struct FramingRow {
    pub start_ms: i64,
    pub end_ms: i64,
    pub kind: &'static str,
    pub video: Value,
    pub begins: f64,
    pub mirrored: bool,
    pub before: String,
    pub after: String,
    pub confidence: f64,
}

/// Why phrases were not looked at, in the order in which each came up first: "conflict" (another dancer or video comes in), "gap",
/// "unsure".
pub type Refused = Vec<(&'static str, i64)>;

fn refuse(refused: &mut Refused, why: &'static str) {
    match refused.iter_mut().find(|(known, _)| *known == why) {
        Some((_, count)) => *count = count.saturating_add(1),
        None => refused.push((why, 1)),
    }
}

impl Points<'_> {
    fn point(&self, picture: usize, point: usize) -> Result<([f64; 2], f64)> {
        let at = picture.saturating_mul(133).saturating_add(point);
        let xy = at.saturating_mul(3);
        let (Some(&x), Some(&y), Some(&score)) = (self.xyz.get(xy), self.xyz.get(xy.saturating_add(1)), self.score.get(at)) else {
            return Err(Raised::Python("IndexError"));
        };
        Ok(([x, y], score))
    }
}

/// What the dancer's size, place and crop in the pictures `there` were told as, and the windows in which one of them changes.
fn windows(points: &Points<'_>, there: &[usize], sure: &[f64], videos: &[Value], rows: &mut Vec<FramingRow>) -> Result<()> {
    let index = || Raised::Python("IndexError");
    let &first = there.first().ok_or_else(index)?;
    let video = *points.video.get(first).ok_or_else(index)?;
    let source = videos.get(place(video, videos.len())?).ok_or_else(index)?;
    let mut xy = Vec::with_capacity(there.len());
    let mut score = Vec::with_capacity(there.len());
    let mut boxes = Vec::with_capacity(there.len());
    for &i in there {
        let (mut body, mut sureness) = ([[0.0; 2]; BODY], [0.0; BODY]);
        for (k, (point, sure)) in body.iter_mut().zip(sureness.iter_mut()).enumerate() {
            (*point, *sure) = points.point(i, k)?;
        }
        xy.push(body);
        score.push(sureness);
        let four = points.boxes.get(i.saturating_mul(4)..).and_then(|rest| rest.first_chunk::<4>()).ok_or_else(index)?;
        boxes.push(*four);
    }
    let (sizes, _) = points.size.as_chunks::<2>();
    let size = sizes.get(place(video, sizes.len())?).ok_or_else(index)?;
    let v = framed(&xy, &score, &boxes, *size)?;
    let mut told = Vec::with_capacity(v.len());
    for &[size, across, crop] in &v {
        let size = json_float(num::round_to(size.exp(), 3).map_err(|_why| Raised::Python("OverflowError"))?);
        let across = json_float(num::round_to(across, 3).map_err(|_why| Raised::Python("OverflowError"))?);
        let crop = num::trunc(crop).ok().and_then(|crop| usize::try_from(crop).ok()).and_then(|crop| SHOWN.get(crop));
        let crop = crop.ok_or(Raised::Python("ValueError"))?;
        told.push(format!(r#"{{"size": {size}, "across": {across}, "crop": "{crop}"}}"#));
    }
    for (column, (kind, least)) in frame_least().into_iter().enumerate() {
        for (b, e) in swings(&series::column(&v, column), least)? {
            let around = stretch(b.saturating_sub(HALF), e.saturating_add(HALF).saturating_add(1), there.len());
            let mut around: Vec<f64> = there.get(around).unwrap_or_default().iter().filter_map(|&i| sure.get(i).copied()).collect();
            let trust = series::median(&mut around);
            if trust < SURE || trust.is_nan() {
                continue;
            }
            let moment = |at: usize| -> Result<i64> {
                let at = points.t.get(first.saturating_add(at)).ok_or_else(index)?;
                let ms = num::round(at * 1000.0).map_err(|_why| Raised::Python("ValueError"))?;
                i64::try_from(ms).map_err(|_long| Raised::Python("OverflowError"))
            };
            let field = |key: &str| source.as_object().and_then(|source| source.get(key));
            let offset = field("offset").ok_or(Raised::Python("KeyError"))?;
            rows.push(FramingRow {
                start_ms: moment(b)?,
                end_ms: moment(e)?,
                kind,
                video: field("id").ok_or(Raised::Python("KeyError"))?.clone(),
                begins: value::number(offset).ok_or(Raised::Python("TypeError"))?,
                mirrored: field("mirrored").is_some_and(value::truthy),
                before: told.get(b).cloned().ok_or_else(index)?,
                after: told.get(e).cloned().ok_or_else(index)?,
                confidence: num::round_to(trust, 3).map_err(|_why| Raised::Python("OverflowError"))?,
            });
        }
    }
    Ok(())
}

/// Rows of `shot_framing` for the phrases, and why phrases were refused.
pub fn changes(points: &Points<'_>, phrases: &[(f64, f64)], videos: &[Value]) -> Result<(Vec<FramingRow>, Refused)> {
    let t = points.t;
    let n = t.len();
    if points.video.len() != n || points.who.len() != n || points.score.len() != n.saturating_mul(133) {
        return Err(Raised::Python("ValueError"));
    }
    // another dancer or video between this picture and the next
    let other: Vec<bool> = points
        .video
        .iter()
        .zip(points.video.iter().skip(1))
        .zip(points.who.iter().zip(points.who.iter().skip(1)))
        .map(|((a, b), (c, d))| a != b || c != d)
        .collect();
    let mut piece = Vec::with_capacity(n);
    let mut pieces = 0_usize;
    piece.push(0);
    for ((&a, &b), &other) in t.iter().zip(t.iter().skip(1)).zip(&other) {
        pieces = pieces.saturating_add(usize::from(other || b - a > GAP_S));
        piece.push(pieces);
    }
    // the shoulders are in every picture that shows a dancer
    let mut sure = Vec::with_capacity(n);
    for i in 0..n {
        sure.push((points.point(i, 5)?.1 + points.point(i, 6)?.1) / 2.0);
    }
    let mut ordered = phrases.to_vec();
    ordered.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    ordered.dedup();
    let mut good: Vec<(usize, Vec<(f64, f64)>)> = Vec::new();
    let mut refused = Refused::new();
    for (a, z) in ordered {
        let inside: Vec<usize> = (0..n).filter(|&i| t.get(i).is_some_and(|&t| t >= a && t <= z)).collect();
        let (first, last) = (inside.first().copied(), inside.last().copied());
        if first.zip(last).is_some_and(|(first, last)| other.get(first..last).is_some_and(|between| between.contains(&true))) {
            refuse(&mut refused, "conflict");
            continue;
        }
        let at = |i: usize| t.get(i).copied().unwrap_or(f64::NAN);
        let holed = first.zip(last).is_some_and(|(first, last)| at(first) - a > GAP_S || z - at(last) > GAP_S);
        let Some((first, _)) = first.zip(last).filter(|&(first, last)| piece.get(first) == piece.get(last) && !holed) else {
            refuse(&mut refused, "gap");
            continue;
        };
        let mut scores: Vec<f64> = inside.iter().filter_map(|&i| sure.get(i).copied()).collect();
        let weak = scores.iter().filter(|&&score| score <= SEEN).count() as f64 / scores.len() as f64;
        if series::median(&mut scores) < SURE || weak > 0.1 {
            refuse(&mut refused, "unsure");
            continue;
        }
        let k = piece.get(first).copied().unwrap_or_default();
        let spans = match good.iter().position(|(known, _)| *known == k) {
            Some(found) => found,
            None => {
                good.push((k, Vec::new()));
                good.len().saturating_sub(1)
            }
        };
        let Some((_, spans)) = good.get_mut(spans) else { continue };
        match spans.last_mut() {
            // two phrases next to each other show the same change once
            Some(span) if a - AROUND_S <= span.1 => span.1 = py_max(span.1, z + AROUND_S),
            _ => spans.push((a - AROUND_S, z + AROUND_S)),
        }
    }
    let mut rows = Vec::new();
    for (k, spans) in good {
        for (a, z) in spans {
            let there: Vec<usize> = (0..n).filter(|&i| piece.get(i) == Some(&k) && t.get(i).is_some_and(|&t| t >= a && t <= z)).collect();
            windows(points, &there, &sure, videos, &mut rows)?;
        }
    }
    Ok((rows, refused))
}

// ------------------------------------------------------------------ what is told of the framing

/// A row of `shot_framing` as it is read from the database.
pub struct KeptFraming {
    pub basis: String,
    pub kind: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub video: String,
    pub begins: f64,
    pub mirrored: bool,
    pub before: Value,
    pub after: Value,
    pub confidence: f64,
}

/// How the framing of the dancer changes: seconds of the song and of the video; `mirrored` when the video shows a mirror and was
/// turned back for these numbers.
#[derive(Debug, Serialize)]
pub struct SubjectWindow {
    pub basis: String,
    pub kind: String,
    pub start: f64,
    pub end: f64,
    pub sudden: bool,
    pub video: String,
    pub video_from: f64,
    pub video_till: f64,
    pub mirrored: bool,
    pub before: Value,
    pub after: Value,
    pub confidence: f64,
}

pub fn subject_window(row: KeptFraming) -> Result<SubjectWindow> {
    let second = |ms: i64| num::round_to(ms as f64 / 1000.0 + row.begins, 3).map_err(|_why| Raised::Python("OverflowError"));
    Ok(SubjectWindow {
        start: row.start_ms as f64 / 1000.0,
        end: row.end_ms as f64 / 1000.0,
        sudden: row.end_ms.saturating_sub(row.start_ms) as f64 <= SUDDEN_S * 1000.0,
        video_from: second(row.start_ms)?,
        video_till: second(row.end_ms)?,
        basis: row.basis,
        kind: row.kind,
        video: row.video,
        mirrored: row.mirrored,
        before: row.before,
        after: row.after,
        confidence: row.confidence,
    })
}

#[cfg(test)]
mod tests {
    use super::swings;

    #[test]
    fn a_smaller_way_back_does_not_end_a_way_and_the_rest_at_both_ends_is_left_out() {
        let v = [0.0, 0.0, 1.0, 5.0, 4.5, 9.0, 10.0, 10.0, 3.0];
        assert_eq!(swings(&v, 6.0).ok(), Some(vec![(1, 6), (7, 8)]));
        assert_eq!(swings(&v, 11.0).ok(), Some(Vec::new()));
    }
}
