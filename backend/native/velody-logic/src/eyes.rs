//! What the phone's camera sees on a way, from `backend/stage/eyes.py`: placed around him in metres and followed from picture to picture.

use crate::py::num::{NumError, round_to};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Closer it is the bonnet or the hand that holds the phone; farther the depth is a guess.
const NEAR_M: f64 = 1.0;
const FAR_M: f64 = 70.0;
/// Bytes of a frame.
const LARGEST: usize = 1_000_000;
/// A thing missed for this long is gone.
const KEPT_S: f64 = 0.7;
/// Of a new place that is taken at once.
const SMOOTH: f64 = 0.5;
/// Its own speed along his way, from which it is coming toward him.
const ONCOMING_MS: f64 = -3.0;

/// x and y of the corner at the top left, then of the other.
pub type Frame = (f64, f64, f64, f64);

/// What the service found in one picture.
#[derive(Deserialize)]
pub struct Seen {
    pub size: (f64, f64),
    #[serde(default)]
    pub objects: Option<Vec<Object>>,
    /// Points of lines: across, down, depth.
    #[serde(default)]
    pub lanes: Option<Vec<Vec<(f64, f64, f64)>>>,
}
#[derive(Deserialize)]
pub struct Object {
    pub kind: String,
    pub score: f64,
    #[serde(rename = "box")]
    pub frame: Frame,
    pub depth: f64,
    #[serde(default)]
    pub light: Option<String>,
    /// On this cycle somebody rides: [`place`] finds that out.
    #[serde(default)]
    pub rider: bool,
}
impl Object {
    /// One thing is often taken for two of these.
    fn is_vehicle(&self) -> bool {
        matches!(self.kind.as_str(), "car" | "truck" | "bus")
    }
}

/// A thing around him: metres to the right and ahead.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Thing {
    pub kind: String,
    pub x: f64,
    pub z: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rider: Option<bool>,
}
pub type Line = Vec<(f64, f64)>;

/// Whether a vehicle is the bonnet of his own car: from side to side along the foot of the picture, and all of it below the middle.
/// One that stands close before him reaches higher.
pub fn own((left, top, right, foot): Frame, width: f64, height: f64) -> bool {
    foot > 0.95 * height && right - left > 0.8 * width && top > 0.5 * height
}

/// How much of the second box lies in the first.
pub fn covers(a: Frame, b: Frame) -> f64 {
    let wide = (a.2.min(b.2) - a.0.max(b.0)).max(0.0);
    let high = (a.3.min(b.3) - a.1.max(b.1)).max(0.0);
    let whole = (b.2 - b.0) * (b.3 - b.1);
    wide * high / if whole == 0.0 { 1.0 } else { whole }
}

/// Things and lines of lanes around him, from what was found in one picture.
pub fn place(seen: &mut Seen, focal: f64) -> Result<(Vec<Thing>, Vec<Line>), NumError> {
    let (width, height) = seen.size;
    let at = |u: f64, depth: f64| round_to((u - width / 2.0) * depth / focal, 1);
    let near = |depth: f64| (NEAR_M..=FAR_M).contains(&depth);
    let mut sure: Vec<&mut Object> = seen.objects.iter_mut().flatten().collect();
    sure.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    let mut found: Vec<&mut Object> = Vec::new();
    for o in sure {
        let twice = |f: &&mut Object| f.is_vehicle() && covers(f.frame, o.frame) > 0.7;
        if near(o.depth) && !(o.is_vehicle() && (own(o.frame, width, height) || found.iter().any(twice))) {
            found.push(o);
        }
    }
    let mut riders = Vec::new();
    for n in 0..found.len() {
        let Some(cycle) = found.get(n).filter(|o| matches!(o.kind.as_str(), "bicycle" | "motorcycle")) else { continue };
        let on_it = |o: &Object| o.kind == "person" && (o.depth - cycle.depth).abs() < 2.0 && covers(cycle.frame, o.frame) > 0.2;
        if let Some(rider) = found.iter().enumerate().position(|(at, o)| !riders.contains(&at) && on_it(o)) {
            riders.push(rider);
            found.get_mut(n).into_iter().for_each(|cycle| cycle.rider = true);
        }
    }
    let things = found.iter().enumerate().filter(|(n, _)| !riders.contains(n)).map(|(_, o)| {
        Ok(Thing {
            kind: o.kind.clone(),
            x: at((o.frame.0 + o.frame.2) / 2.0, o.depth)?,
            z: round_to(o.depth, 1)?,
            light: o.light.clone().filter(|light| !light.is_empty()),
            rider: o.rider.then_some(true),
        })
    });
    let line = |points: &Vec<(f64, f64, f64)>| -> Result<Line, NumError> {
        points.iter().filter(|(.., depth)| near(*depth)).map(|(u, _, depth)| Ok((at(*u, *depth)?, round_to(*depth, 1)?))).collect()
    };
    let lanes: Vec<Line> = seen.lanes.iter().flatten().map(line).collect::<Result<_, _>>()?;
    Ok((things.collect::<Result<_, _>>()?, lanes.into_iter().filter(|line| line.len() > 1).collect()))
}

/// A thing that is followed.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Track {
    pub id: i64,
    #[serde(flatten)]
    pub thing: Thing,
    /// When it was seen last.
    pub seen: f64,
    /// How fast it comes nearer or goes away.
    pub vz: f64,
    pub count: i64,
    /// How far away it was found last, before that was smoothed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
}
impl Track {
    pub fn is_oncoming(kind: &str, count: i64, vz: f64, speed: f64) -> bool {
        matches!(kind, "car" | "truck" | "bus" | "motorcycle") && count >= 3 && vz + speed < ONCOMING_MS
    }
}

/// What the page draws of a track.
#[derive(Serialize)]
pub struct Shown {
    id: i64,
    #[serde(flatten)]
    thing: Thing,
    #[serde(skip_serializing_if = "Option::is_none")]
    facing: Option<i64>,
}

/// Follows each thing: it keeps its id and moves smoothly, stays for a moment when it is missed, and a car that comes faster than he
/// goes faces him.
#[derive(Default, Deserialize, Serialize)]
pub struct Tracks {
    pub live: Vec<Track>,
    pub next: i64,
}
impl Tracks {
    pub fn update(&mut self, things: &[Thing], now: f64, speed: f64) -> Result<Vec<Shown>, NumError> {
        let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
        for (i, t) in self.live.iter().enumerate() {
            let same = things.iter().enumerate().filter(|(_, o)| o.kind == t.thing.kind);
            pairs.extend(same.map(|(j, o)| ((t.thing.x - o.x).hypot(t.thing.z - o.z), i, j)));
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        let mut matched: Vec<(usize, usize)> = Vec::new();
        for (gap, i, j) in pairs {
            let far = things.get(j).map_or(0.0, |o| (0.2 * o.z).max(2.5));
            if gap < far && !matched.iter().any(|(a, b)| *a == i || *b == j) {
                matched.push((i, j));
            }
        }
        for (j, o) in things.iter().enumerate() {
            let track = matched.iter().find(|(_, b)| *b == j).and_then(|(i, _)| self.live.get_mut(*i));
            let Some(track) = track else {
                self.next = self.next.saturating_add(1);
                self.live.push(Track { id: self.next, thing: o.clone(), seen: now, vz: 0.0, count: 0, at: None });
                continue;
            };
            let (dt, old) = ((now - track.seen).max(0.05), &mut track.thing);
            track.vz = match track.at {
                Some(at) => track.vz + 0.4 * ((o.z - at) / dt - track.vz),
                None => (o.z - old.z) / dt,
            };
            old.x = round_to(old.x + SMOOTH * (o.x - old.x), 1)?;
            old.z = round_to(old.z + SMOOTH * (o.z - old.z), 1)?;
            // what it was once seen with it keeps
            old.light = o.light.clone().or_else(|| old.light.take());
            old.rider = o.rider.or(old.rider);
            (track.at, track.seen, track.count) = (Some(o.z), now, track.count.saturating_add(1));
        }
        self.live.retain(|t| now - t.seen <= KEPT_S);
        let shown = |t: &Track| Shown {
            id: t.id,
            thing: t.thing.clone(),
            facing: Track::is_oncoming(&t.thing.kind, t.count, t.vz, speed).then_some(180),
        };
        Ok(self.live.iter().map(shown).collect())
    }
}

/// A frame of the phone: the JPEG, the pixels of its focal length and how far it is to be turned; `None` when it is none.
pub fn frame(raw: &[u8]) -> Option<(&[u8], f64, i64)> {
    #[derive(Deserialize)]
    struct Head {
        focal: Value,
        turn: Value,
    }
    if raw.len() > LARGEST {
        return None;
    }
    let (length, rest) = raw.split_first_chunk::<4>()?;
    let (head, jpeg) = rest.split_at_checked(usize::try_from(u32::from_be_bytes(*length)).ok()?)?;
    let head: Head = serde_json::from_slice(head).ok()?;
    let (focal, turn) = (head.focal.as_f64()?, head.turn.as_i64()?);
    (focal > 0.0 && !jpeg.is_empty()).then_some((jpeg, focal, turn))
}
