//! `velody-eyes road`: Velody's eyes on a way, `tools/eyes/server.py`. What stands on the road before the phone's camera, how far, the
//! lane lines, and the colour of a traffic light; the stage places what is found.
//!
//! - `POST /see`, a JPEG, `X-Turn`: degrees it is turned clockwise to stand upright, a multiple of 90 → `{"size", "objects": [{"kind",
//!   "score", "box", "depth", "light"}], "lanes": [[[u, v, depth], …]], "thumb": base64 JPEG, 320 pixels wide}`
//! - `GET /health`
//!
//! Nothing that it is given is kept.

mod lanes;
mod torch;

use crate::depth::processor;
use crate::local::{self, Failure, Route, Site, Size, dumps};
use base64::{Engine, engine::general_purpose::STANDARD};
use hyper::body::Bytes;
use hyper::header::HeaderMap;
use hyper::{Method, StatusCode};
use lanes::Lanes;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use velody_logic::py::num::{self, round_to};
use velody_logic::{reading, series, sys};
use velody_pil::encode::encode_jpeg;
use velody_pil::{Picture, geometry, open, rotate, thumbnail};

const SURE: f64 = 0.55;
/// The longer side of the thing the depth model takes, before it is fitted to the picture.
const DEPTH_SIDE: f64 = 518.0;
/// Pixels of the square the detector takes.
const THINGS_SIDE: u32 = 640;
const LOST: Failure = Failure(StatusCode::NOT_FOUND, "no such thing");
const UNSEEN: Failure = Failure(StatusCode::INTERNAL_SERVER_ERROR, "not seen");

/// The names of the detector, and what the stage calls them.
const KINDS: [(&str, &str); 10] = [
    ("car", "car"),
    ("truck", "truck"),
    ("bus", "bus"),
    ("motorbike", "motorcycle"), // what this detector says
    ("motorcycle", "motorcycle"),
    ("bicycle", "bicycle"),
    ("person", "person"),
    ("traffic light", "traffic_light"),
    ("stop sign", "stop_sign"),
    ("dog", "dog"),
];

/// Something the detector is sure of; the corners x0 y0 x1 y1 in pixels of the picture.
#[derive(Clone, Copy, Debug, Default)]
struct Found {
    score: f32,
    label: usize,
    corners: [f32; 4],
}

/// Metres of every pixel, line by line.
struct Depth {
    wide: usize,
    metres: Vec<f32>,
}

impl Depth {
    fn at(&self, u: i64, v: i64) -> Option<f32> {
        let (u, v) = (usize::try_from(u).ok()?, usize::try_from(v).ok()?);
        if u >= self.wide { None } else { self.metres.get(v.checked_mul(self.wide)?.checked_add(u)?).copied() }
    }

    /// `np.median` of the middle of a box; nothing for one without a pixel.
    fn core(&self, [x0, y0, x1, y1]: [i64; 4]) -> Option<f64> {
        let high = self.metres.len().checked_div(self.wide)?;
        let part = |from: i64, till: i64, size: usize| {
            let quarter = till.saturating_sub(from).div_euclid(4);
            sliced(from.saturating_add(quarter), till.saturating_sub(quarter).saturating_add(1), size)
        };
        let ((left, right), (top, bottom)) = (part(x0, x1, self.wide), part(y0, y1, high));
        let lines = self.metres.chunks_exact(self.wide).take(bottom).skip(top);
        let mut core: Vec<f64> = lines.filter_map(|line| line.get(left..right)).flatten().map(|&v| f64::from(v)).collect();
        // the two in the middle are added in their own precision
        (!core.is_empty()).then(|| f64::from(num::to_f32(series::median(&mut core))))
    }
}

/// `of[from:till]` of so many: a number below 0 counts from the end.
fn sliced(from: i64, till: i64, size: usize) -> (usize, usize) {
    let place = |at: i64| {
        let at = if at < 0 { at.saturating_add_unsigned(size as u64) } else { at };
        usize::try_from(at).unwrap_or(0).min(size)
    };
    (place(from), place(till))
}

fn rounded(x: f64, digits: i64) -> f64 {
    round_to(x, digits).unwrap_or(x)
}

struct Eyes {
    graphs: torch::Graphs,
    /// What the detector calls each of its labels.
    labels: Vec<String>,
    lanes: Lanes,
}

impl Eyes {
    fn load(folder: &Path, lanes: &Path) -> Result<Self, String> {
        let labels = std::fs::read(folder.join("labels.json")).map_err(|why| format!("labels.json: {why}"))?;
        let labels = serde_json::from_slice(&labels).map_err(|why| format!("labels.json: {why}"))?;
        Ok(Self { graphs: torch::Graphs::load(folder)?, labels, lanes: Lanes::load(lanes)? })
    }

    fn see(&mut self, jpeg: &[u8], turn: i32) -> Result<Value, String> {
        let wrong = |why: velody_pil::PilError| why.to_string();
        let mut picture = open::open(jpeg).and_then(open::Source::into_rgb).map_err(wrong)?;
        if turn != 0 {
            picture = rotate(&picture, turn.saturating_neg()).map_err(wrong)?;
        }
        let (wide, high) = (picture.width, picture.height);
        let things = processor::shares(picture.clone(), THINGS_SIDE, THINGS_SIDE).map_err(wrong)?;
        let (columns, rows) = processor::size(wide, high, DEPTH_SIDE)?;
        let values = processor::pixel_values(picture.clone(), columns, rows).map_err(wrong)?;
        let (found, depth) = self.graphs.see(things, (values, rows, columns), (high, wide))?;
        self.lanes.draw(&picture);
        let mut objects = Vec::new();
        for one in &found {
            objects.extend(object(&self.labels, &picture, &depth, one).map_err(wrong)?);
        }
        let near = |&(u, v): &(i64, i64)| Some(json!([u, v, rounded(f64::from(depth.at(u, v)?), 1)]));
        // drawn in another picture: one that was held another way has other pixels
        let lanes: Vec<Vec<Value>> = self.lanes.last().iter().filter_map(|line| line.iter().map(near).collect()).collect();
        let small = thumbnail(&picture, (320.0, 320.0), "BICUBIC", Some(2.0)).map_err(wrong)?;
        let thumb = STANDARD.encode(encode_jpeg(&small, 60).map_err(wrong)?);
        Ok(json!({"size": [wide, high], "objects": objects, "lanes": lanes, "thumb": thumb}))
    }
}

/// Nothing for what is none of the road's things, and for what has no pixel in the picture.
fn object(labels: &[String], picture: &Picture, depth: &Depth, found: &Found) -> Result<Option<Value>, velody_pil::PilError> {
    let label = labels.get(found.label).map_or("", String::as_str);
    let Some((_, kind)) = KINDS.iter().find(|(name, _)| *name == label) else { return Ok(None) };
    let corners = found.corners.map(|v| geometry::py_round(f64::from(v)));
    let Some(metres) = depth.core(corners.map(i64::from)) else { return Ok(None) };
    let mut thing = Map::new();
    thing.insert("kind".to_owned(), json!(kind));
    thing.insert("score".to_owned(), json!(rounded(f64::from(found.score), 2)));
    thing.insert("box".to_owned(), json!(corners));
    thing.insert("depth".to_owned(), json!(rounded(metres, 1)));
    if *kind == "traffic_light" {
        let light = geometry::crop(picture, corners.into())?;
        let light = reading::light_colour(light.data.as_chunks().0);
        if !light.is_empty() {
            thing.insert("light".to_owned(), json!(light));
        }
    }
    Ok(Some(Value::Object(thing)))
}

impl Site for Eyes {
    /// The turn; nothing when none can be read.
    type Task = Option<i32>;
    const NAME: &'static str = "road";
    const LONGEST: u64 = 2_000_000;

    fn route(method: &Method, path: &str, headers: &HeaderMap, _alive: bool) -> Result<Route<Self::Task>, Failure> {
        match (method, path) {
            (&Method::GET, "/health") => Ok(Route::Told(dumps(&json!({"ok": true})))),
            (&Method::POST, "/see") => {
                let turn = headers.get("x-turn").map_or(Some(""), |turn| turn.to_str().ok());
                let turn = turn.and_then(|turn| if turn.is_empty() { Some(0) } else { num::int_of(turn).ok() });
                Ok(Route::Ask(turn.and_then(|turn| i32::try_from(turn.rem_euclid(360)).ok())))
            }
            _ => Err(LOST),
        }
    }

    fn unfit(_task: &Self::Task, _size: Size) -> Failure {
        LOST
    }

    fn answer(&mut self, task: &Self::Task, body: &[u8]) -> Result<Bytes, Failure> {
        let seen = task.ok_or_else(|| "a turn that is no number".to_owned()).and_then(|turn| self.see(body, turn));
        seen.map(|seen| dumps(&seen)).map_err(|why| {
            sys::report(format_args!("road: not seen: {why}"));
            UNSEEN
        })
    }
}

pub(crate) fn serve() -> Result<(), String> {
    let port = local::port("VELODY_EYES_PORT", 8132)?;
    let home = sys::home_dir().join(".local/share/velody/eyes");
    let place = |key: &str, or: &str| std::env::var_os(key).map_or_else(|| home.join(or), PathBuf::from);
    let (folder, lanes) = (place("VELODY_EYES_DIR", "native"), place("VELODY_EYES_LANES", "yolop-640-640.onnx"));
    let devices = sys::env_var("VELODY_EYES_DEVICE").unwrap_or_else(|_unset| "cuda:0,cpu".to_owned());
    local::run(vec![local::somewhere("road", &folder, &devices, |folder| Eyes::load(folder, &lanes))?], port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_motorcycle_is_one_by_either_name_of_a_detector() {
        let labels = ["motorbike", "motorcycle", "sofa"].map(str::to_owned);
        let picture = Picture::new(velody_pil::Mode::RGB, 8, 8, vec![0; 192]).unwrap();
        let depth = Depth { wide: 8, metres: vec![7.0; 64] };
        let told = |label| object(&labels, &picture, &depth, &Found { score: 0.9, label, corners: [1.0, 1.0, 6.0, 6.0] }).unwrap();
        for label in [0, 1] {
            let thing = json!({"kind": "motorcycle", "score": 0.9, "box": [1, 1, 6, 6], "depth": 7.0});
            assert_eq!(told(label), Some(thing), "a motorcycle is left out of the road");
        }
        assert_eq!(told(2), None);
    }

    #[test]
    fn the_middle_of_a_box_is_told_as_numpy_slices_it() {
        let depth = Depth { wide: 8, metres: (0..64_u8).map(f32::from).collect() };
        assert_eq!(depth.core([0, 0, 8, 8]), Some(36.0));
        assert_eq!(depth.core([2, 2, 3, 3]), Some(22.5));
        // beyond the left side: from the end of the line
        assert_eq!(depth.core([-3, 0, 2, 0]), None);
        assert_eq!(depth.core([-1, 0, 7, 0]), Some(3.0));
        assert_eq!(depth.core([9, 9, 12, 12]), None);
    }
}
