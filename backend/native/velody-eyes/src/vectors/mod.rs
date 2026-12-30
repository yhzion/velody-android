//! `velody-eyes vectors`: pictures into drawings, `tools/stage/vectors/server.py`. `POST /trace {"path", "parts": [names], "tag"}` → svg.
//!
//! The models only say what is where (SAM 3.1: the named things; Depth Anything V2: what lies behind what); the drawing itself is
//! made by [`velody_logic::vectors::tracer`].

mod torch;

use crate::depth::processor;
use crate::local::{self, Failure, Route, Site, Size};
use hyper::body::Bytes;
use hyper::header::HeaderMap;
use hyper::{Method, StatusCode};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;
use tokenizers::Tokenizer;
use velody_logic::sys;
use velody_logic::vectors::layers::Part;
use velody_logic::vectors::tracer::{self, trace};
use velody_pil::{Mode, Picture, PilError, convert, open};

/// Pixels of the longer side: what a phone screen can show of a picture.
const SIZE: u32 = 1280;
/// Parts in all: beyond that the most numerous kind (raindrops, leaves) stays one part together.
const MOST: usize = 40;
/// Drawings that are made at once.
const DRAWERS: usize = 3;
/// Tokens of a name: a shorter one is filled up, a longer one refused.
const WORDS: usize = 32;
/// Pixels of the square that SAM sees, and of the longer side of what the depth model takes before it is fitted to the picture.
const VIEW: u32 = 1008;
const DEPTH_SIDE: f64 = 518.0;
/// Shapes and bytes of a drawing, at most (`tracer.trace`).
const SHAPES: usize = 260;
const LIMIT: usize = 60_000;
const UNDRAWN: Failure = Failure(StatusCode::INTERNAL_SERVER_ERROR, "no drawing");

#[derive(Deserialize)]
struct Ask {
    path: PathBuf,
    parts: Vec<String>,
    tag: String,
}

/// What was seen: whose mask each is, all masks one after the other, and how near every pixel is.
struct Seen {
    owners: Vec<usize>,
    masks: Vec<bool>,
    near: Vec<f32>,
}

struct Eyes {
    graphs: Mutex<torch::Graphs>,
    words: Tokenizer,
}

fn wrong(why: PilError) -> String {
    why.to_string()
}

impl Eyes {
    fn load(folder: &Path) -> Result<Self, String> {
        let words = Tokenizer::from_file(folder.join("tokenizer.json")).map_err(|why| why.to_string())?;
        Ok(Self { graphs: Mutex::new(torch::Graphs::load(folder)?), words })
    }

    fn look(&self, picture: &Picture, names: &[String]) -> Result<Seen, String> {
        let (mut ids, mut real) = (Vec::new(), Vec::new());
        for name in names {
            let said = self.words.encode(name.as_str(), true).map_err(|why| why.to_string())?;
            if said.len() != WORDS {
                return Err("too long a name".to_owned());
            }
            ids.extend(said.get_ids().iter().map(|&id| i64::from(id)));
            real.extend(said.get_attention_mask().iter().map(|&one| i64::from(one)));
        }
        let view = if names.is_empty() { Vec::new() } else { processor::evened(picture.clone(), VIEW, VIEW).map_err(wrong)? };
        let (columns, rows) = processor::size(picture.width, picture.height, DEPTH_SIDE)?;
        let near = processor::pixel_values(picture.clone(), columns, rows).map_err(wrong)?;
        let mut graphs = self.graphs.lock().unwrap_or_else(PoisonError::into_inner);
        graphs.look(view, (ids, real), (near, rows, columns), (picture.height, picture.width))
    }

    fn drawing(&self, ask: &Ask) -> Result<String, String> {
        let begun = Instant::now();
        let data = std::fs::read(&ask.path).map_err(|why| why.to_string())?;
        let picture = open::thumbnail(&data, (SIZE, SIZE), "LANCZOS").map_err(wrong)?;
        let alpha = if picture.has_transparency() {
            let whole = picture.clone().into_rgba().map_err(wrong)?;
            Some(convert::band(&whole, 3).map_err(wrong)?.data)
        } else {
            None
        };
        let picture = picture.into_rgb().map_err(wrong)?;
        if alpha.as_ref().is_some_and(|alpha| alpha.iter().all(|&a| a < 128)) {
            return Err("the picture is empty".to_owned());
        }
        let seen = self.look(&picture, &ask.parts)?;
        let looked = begun.elapsed();
        let svg = drawn(&picture, alpha.as_deref(), &ask.parts, &seen, &ask.tag)?;
        let shapes = svg.matches("<path").count().saturating_add(svg.matches("<circle").count());
        let made = begun.elapsed().saturating_sub(looked).as_secs_f64();
        let name = ask.path.file_name().unwrap_or_default().display();
        let looked = looked.as_secs_f64();
        sys::report(format_args!("{name}: seen in {looked:.2}s, drawn in {made:.2}s, {shapes} shapes, {} bytes", svg.len()));
        Ok(svg)
    }
}

fn drawn(picture: &Picture, alpha: Option<&[u8]>, names: &[String], seen: &Seen, tag: &str) -> Result<String, String> {
    let masks = seen.masks.chunks_exact(seen.near.len().max(1));
    let parts = seen.owners.iter().zip(masks).filter_map(|(&owner, mask)| Some(Part { name: names.get(owner)?, mask })).collect::<Vec<_>>();
    let picture = tracer::Picture { width: picture.width as usize, rgb: picture.data.as_chunks().0, alpha, near: &seen.near };
    trace(&picture, &parts, tag, SHAPES, LIMIT).ok_or_else(|| "nothing could be traced".to_owned())
}

/// One of those who draw; the models see one picture at a time for all of them.
struct Drawer(Arc<Eyes>);

impl Site for Drawer {
    type Task = ();
    const NAME: &'static str = "vectors";
    const LONGEST: u64 = 1_000_000;
    const CONTENT: &'static str = "image/svg+xml";

    fn route(method: &Method, _path: &str, _headers: &HeaderMap, _alive: bool) -> Result<Route<()>, Failure> {
        if method == Method::POST { Ok(Route::Ask(())) } else { Err(Failure(StatusCode::NOT_IMPLEMENTED, "")) }
    }

    fn unfit((): &(), _size: Size) -> Failure {
        UNDRAWN
    }

    fn answer(&mut self, (): &(), body: &[u8]) -> Result<Bytes, Failure> {
        let ask = serde_json::from_slice::<Ask>(body).map_err(|_why| "no request".to_owned());
        ask.and_then(|ask| self.0.drawing(&ask)).map(Bytes::from).map_err(|why| {
            sys::report(format_args!("vectors: no drawing: {why}"));
            UNDRAWN
        })
    }
}

/// Wakes the models before the first request, and gives back what that took.
fn warm(eyes: &Eyes) -> Result<(), String> {
    let inside = |at: usize| (20..60).contains(&at);
    let square = (0..96).flat_map(|y| (0..96).flat_map(move |x| [if inside(y) && inside(x) { 200 } else { 0 }; 3])).collect();
    let picture = Picture::new(Mode::RGB, 96, 96, square).map_err(wrong)?;
    let names = ["square".to_owned()];
    let seen = eyes.look(&picture, &names)?;
    drawn(&picture, Some(&[255; 96 * 96]), &names, &seen, "w")?;
    eyes.graphs.lock().unwrap_or_else(PoisonError::into_inner).rest();
    Ok(())
}

pub(crate) fn serve() -> Result<(), String> {
    let port = local::port("VELODY_VECTORS_PORT", 8192)?;
    let folder =
        std::env::var_os("VELODY_VECTORS_DIR").map_or_else(|| sys::home_dir().join(".local/share/velody/vectors/native"), PathBuf::from);
    let eyes = Arc::new(Eyes::load(&folder)?);
    warm(&eyes)?;
    sys::report(format_args!("vectors: ready on {port}"));
    local::run(std::iter::repeat_n(eyes, DRAWERS).map(Drawer).collect(), port)
}
