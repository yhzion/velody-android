//! `velody-eyes watch`: the eye for dancers, `backend/stage/dance_watch.py`. It follows the one in the centre through a video and
//! reads the body, 133 points a picture. Requests are rows of JSON on stdin, answers rows of JSON on stdout, and it gives the
//! graphics memory back by ending with its input. All seconds are those of the pictures' own time stamps, counted from the first.
//!
//! - `{"video", "windows": [[from, to], …], "out": folder}` → a row for every window in the order asked, then `{"done"}` ([`one`]).
//! - `{"surveys": [{"video", "spans", "sheet"}, …]}` → how well somebody can be read from each ([`survey`]).
//! - `{"pictures": [file, …]}` → `{"boxes"}` of everybody, in shares of the picture.
//! - `{"group": {"video", "out", "span"}}` → everybody in a video of a group ([`group`]).

mod gate;
mod group;
mod install;
mod one;
mod pool;
mod survey;
mod video;

use crate::asked::say;
use crate::onnx::{Net, Outputs, Runtime};
use gate::Gate;
use serde_json::{Value, json};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;
use velody_logic::cv::{Bgr, resize, warp};
use velody_logic::dance_watch::{self as rules, Aim, Body, FINGERS, HANDS, POINTS, Points};
use velody_logic::np::N;
use velody_logic::py::num::{self, to_f32};
use velody_logic::py::text;
use velody_logic::series;
use velody_logic::sys;
use velody_logic::watch::Place;
use velody_pil::encode::encode_jpeg;
use velody_pil::{Mode, Picture, geometry, open};
use velody_work::dance::sync::Failed;
use video::failed;

/// Bytes that a model may take of the graphics card.
const CARD: usize = 3 << 30;

/// One model, asked by one at a time: two at once take twice the memory, and are no faster.
struct Network {
    net: Mutex<Net>,
    /// Lines and columns of its pictures.
    tall: usize,
    wide: usize,
}

impl Network {
    fn load(runtime: &Runtime, file: &Path) -> Result<Self, String> {
        let net = runtime.on_card(file, 2, CARD)?;
        let (tall, wide) = net.picture().ok_or_else(|| format!("{}: it takes no pictures of one size", file.display()))?;
        Ok(Self { net: Mutex::new(net), tall, wide })
    }

    /// Columns and lines.
    fn size(&self) -> (usize, usize) {
        (self.wide, self.tall)
    }
}

struct Watcher {
    people: Network,
    body: Network,
    hand: Network,
    gate: Arc<Gate>,
}

fn broken() -> Failed {
    failed("a picture without pixels")
}

/// The picture for people and bodies when it has to be smaller, and how much smaller it is.
fn lower(picture: &Bgr) -> Result<(Option<Bgr>, f64), Failed> {
    match rules::lower(picture) {
        Some(k) => Ok((Some(resize::area_by(picture, k).ok_or_else(broken)?), k)),
        None => Ok((None, 1.0)),
    }
}

/// For the writers of files, which take red first.
fn picture(of: &Bgr) -> Result<Picture, Failed> {
    let side = |n: usize| u32::try_from(n).map_err(failed);
    let data = of.rows().flatten().flat_map(|&[blue, green, red]| [red, green, blue]).collect();
    Picture::new(Mode::RGB, side(of.wide())?, side(of.high())?, data).map_err(failed)
}

fn save_jpeg(file: &Path, of: &Bgr, quality: i32) -> Result<(), Failed> {
    Ok(sys::replace_file_unsynced(file, 0o666, &encode_jpeg(&picture(of)?, quality).map_err(failed)?)?)
}

/// `cv2.imread`; nothing for what is no picture.
fn read(file: &Path) -> Option<Bgr> {
    let source = open::open(&std::fs::read(file).ok()?).ok()?;
    let turn = source.turn().ok()?;
    let mut picture = source.into_rgb().ok()?;
    if let Some(turn) = turn {
        picture = geometry::transpose(&picture, turn).ok()?;
    }
    let side = |n: u32| usize::try_from(n).ok();
    let (pixels, _) = picture.data.as_chunks::<3>();
    let bytes = pixels.iter().flat_map(|&[red, green, blue]| [blue, green, red]).collect();
    Bgr::new(side(picture.width)?, side(picture.height)?, bytes)
}

impl Watcher {
    fn load(home: &Path) -> Result<Self, String> {
        let packages = home.join("venv/lib/python3.12/site-packages");
        let runtime = Runtime::with_card(&packages)?;
        let models = home.join("models");
        let load = |name: &str| Network::load(&runtime, &models.join(name));
        let (people, body, hand) = std::thread::scope(|scope| {
            let (people, body) = (scope.spawn(|| load("people.onnx")), scope.spawn(|| load("body.onnx")));
            let hand = load("hand.onnx");
            let ended = |_panic| Err("a thread of the watcher ended".to_owned());
            (people.join().unwrap_or_else(ended), body.join().unwrap_or_else(ended), hand)
        });
        Ok(Self { people: people?, body: body?, hand: hand?, gate: gate::watched()? })
    }

    /// What a model says of so many pictures.
    fn told<T>(
        &self,
        network: &Network,
        count: usize,
        data: &[f32],
        read: impl FnOnce(&Outputs<'_>) -> Result<T, String>,
    ) -> Result<T, Failed> {
        let mut net = network.net.lock().unwrap_or_else(PoisonError::into_inner);
        self.gate.wait();
        let told = net.told(&[count, 3, network.tall, network.wide], data, read);
        drop(net);
        told.map_err(failed)
    }

    /// A picture as the finder of people takes it, and how much smaller it is there.
    fn framed(&self, picture: &Bgr) -> Result<(Vec<f32>, f32), Failed> {
        let (wide, tall) = self.people.size();
        let k = series::py_min(tall as f64 / picture.high() as f64, wide as f64 / picture.wide() as f64);
        let small = resize::linear_by(picture, k).ok_or_else(broken)?;
        let plane = tall.saturating_mul(wide);
        let mut data = vec![114.0_f32; plane.saturating_mul(3)];
        for (colour, plane) in data.chunks_exact_mut(plane.max(1)).enumerate() {
            for (line, row) in plane.chunks_exact_mut(wide.max(1)).zip(small.rows()) {
                for (to, of) in line.iter_mut().zip(row.iter().filter_map(|pixel| pixel.get(colour))) {
                    *to = f32::from(*of);
                }
            }
        }
        Ok((data, to_f32(k)))
    }

    /// x0 y0 x1 y1 of everybody in a [`Self::framed`] picture, clear ones only.
    fn found(&self, (data, k): &(Vec<f32>, f32)) -> Result<Vec<[f32; 4]>, Failed> {
        self.told(&self.people, 1, data, |output| {
            let (found, kinds) = (output.numbers::<f32>(0)?, output.numbers::<i64>(1)?);
            let clear = found.as_chunks::<5>().0.iter().zip(kinds).filter(|([.., sure], kind)| **kind == 0 && *sure > 0.35);
            Ok(clear.map(|(&[x0, y0, x1, y1, _], _)| [x0, y0, x1, y1].map(|v| v / k)).collect())
        })
    }

    fn boxes_in(&self, picture: &Bgr) -> Result<Vec<[f32; 4]>, Failed> {
        self.found(&self.framed(picture)?)
    }

    /// The body in a cut of a picture; `corner` and `k` tell where a pixel of the cut lies in the picture that is meant.
    fn read_body(&self, cut: &[f32], corner: [f64; 2], k: f64) -> Result<Body, Failed> {
        self.told(&self.body, 1, cut, |output| {
            Ok(rules::body([output.numbers(0)?, output.numbers(1)?, output.numbers(2)?], corner, k, self.body.size()))
        })
    }

    /// Somebody cut out for the reader of bodies: the cut, how it lies, and what the reader takes.
    fn cut_out(&self, picture: &Bgr, at: Place) -> Result<(Bgr, Aim, Vec<f32>), Failed> {
        let aim = rules::aim(at, self.body.size());
        let cut = warp::linear(picture, aim.cut).ok_or_else(broken)?;
        let mut data = Vec::with_capacity(cut.bytes().len());
        rules::feed(&cut, &mut data);
        Ok((cut, aim, data))
    }

    /// Both hands once more, each from a cut of its own, into the points of the body. `single`: the scores are `float32`.
    fn read_hands(&self, picture: &Bgr, xy: &mut Points, score: &mut [f64; POINTS], single: bool) -> Result<(), Failed> {
        let kept = |v: f64| if single { f64::from(to_f32(v)) } else { v };
        let clear = kept(0.3);
        let seen = score.map(|v| v > clear);
        let aims = HANDS.map(|hand| rules::hand(xy, &seen, hand, self.hand.size()));
        let mut data = Vec::new();
        for aim in &aims {
            rules::feed(&warp::linear(picture, aim.cut).ok_or_else(broken)?, &mut data);
        }
        self.told(&self.hand, aims.len(), &data, |output| {
            let (x, y) = (output.numbers::<f32>(0)?, output.numbers::<f32>(1)?);
            let half = |of: &[f32]| of.len().checked_div(aims.len()).unwrap_or(1).max(1);
            let told = x.chunks_exact(half(x)).zip(y.chunks_exact(half(y)));
            for (((first, _, _), aim), (x, y)) in HANDS.iter().zip(&aims).zip(told) {
                let part = *first..first.saturating_add(FINGERS);
                let sure = rules::grasp(xy.get_mut(part.clone()).unwrap_or_default(), [x, y], aim);
                // the reader of bodies is as sure of a hand behind the back
                let most = kept(0.1 + 2.0 * sure);
                for score in score.get_mut(part).unwrap_or_default() {
                    *score = series::minimum(*score, most);
                }
            }
            Ok(())
        })
    }

    /// The boxes in one picture, in shares of it.
    fn shares(&self, file: &Path) -> Result<Vec<[f64; 4]>, Failed> {
        let Some(picture) = read(file) else { return Ok(Vec::new()) };
        let sides = [picture.wide(), picture.high()].map(|side| side as f64);
        let share = |[x0, y0, x1, y1]: [f32; 4]| {
            [f64::from(x0) / sides[0], f64::from(y0) / sides[1], f64::from(x1) / sides[0], f64::from(y1) / sides[1]]
                .map(|v| num::round_numpy(v, 3))
        };
        Ok(self.boxes_in(&picture)?.into_iter().map(share).collect())
    }

    fn answer(&self, ask: &Value) -> Result<(), String> {
        if let Some(files) = ask.get("pictures") {
            let files: Vec<PathBuf> = serde_json::from_value(files.clone()).map_err(|why| why.to_string())?;
            let boxes = files.iter().map(|file| self.shares(file)).collect::<Result<Vec<_>, _>>().map_err(|why| repr(&why))?;
            return tell(&json!({"boxes": boxes}));
        }
        if let Some(ask) = ask.get("group") {
            let told = self.group(ask).unwrap_or_else(|why| json!({"file": null, "error": repr(&why)}));
            return tell(&json!({"group": told}));
        }
        if let Some(asks) = ask.get("surveys").and_then(Value::as_array) {
            return tell(&json!({"surveys": self.surveys(asks)?}));
        }
        let video = ask.get("video").and_then(Value::as_str).ok_or("no video is asked for")?;
        match self.windows(ask, Path::new(video)) {
            Ok(()) => tell(&json!({"done": video})),
            Err(why) => tell(&json!({"done": video, "error": repr(&why)})),
        }
    }
}

/// `repr(why)[:300]`.
fn repr(why: &Failed) -> String {
    let words = if why.words.is_empty() { String::new() } else { text::repr_str(&why.words) };
    text::slice_chars(&format!("{}({words})", why.name), None, Some(300))
}

fn tell(row: &Value) -> Result<(), String> {
    say(&num::json_dumps(row, true, false, false))
}

/// Seconds since then, as they are told.
fn took(since: Instant) -> f64 {
    let took = since.elapsed().as_secs_f64();
    num::round_to(took, 1).unwrap_or(took)
}

/// `[from, to]`, in seconds.
fn span(of: &Value) -> Result<(f64, f64), Failed> {
    let sides = of.as_array().and_then(|sides| if let [a, b] = sides.as_slice() { Some((a.as_f64()?, b.as_f64()?)) } else { None });
    sides.ok_or_else(|| Failed { name: "ValueError", words: format!("{of} are no two seconds") })
}

fn single(at: [f32; 4]) -> Place {
    at.map(|v| N::single(f64::from(v)))
}

/// Its interpreter's packages, among them the ONNX Runtime, and its models.
fn home() -> PathBuf {
    std::env::var_os("VELODY_DANCE").map_or_else(|| sys::home_dir().join(".local/share/velody/dance"), PathBuf::from)
}

/// `--install`: the models alone.
pub(crate) fn install() -> Result<(), String> {
    install::install(&home().join("models"))
}

pub(crate) fn serve() -> Result<(), String> {
    install()?;
    let since = Instant::now();
    let home = home();
    let watcher = Watcher::load(&home)?;
    tell(&json!({"loaded": took(since)}))?;
    for row in std::io::stdin().lock().lines() {
        let ask: Value = serde_json::from_str(&row.map_err(|why| why.to_string())?).map_err(|why| why.to_string())?;
        watcher.answer(&ask)?;
    }
    Ok(())
}
