//! How well somebody can be read from a video: a look every other second, every fifth of a second for cuts, and a sheet of twelve
//! pictures for whoever judges it.

use super::pool;
use super::video::Video;
use super::{Watcher, broken, lower, repr, save_jpeg, single, span};
use serde_json::{Value, json};
use std::path::Path;
use velody_logic::cv::{Bgr, Gray, colour, draw, resize};
use velody_logic::dance_watch as rules;
use velody_logic::py::num::{round_to, to_f32};
use velody_logic::series::{self, pairwise, py_min};
use velody_logic::sys;
use velody_work::dance::sync::Failed;

/// Pictures for the judge, four in a row.
const SHEET: usize = 12;
const ACROSS: usize = 4;
const TILE: (usize, usize) = (480, 270);

/// `np.mean` of what has the precision of the pictures.
fn mean(v: &[f32]) -> f32 {
    pairwise(v, |a, b| a + b) / v.len() as f32
}

fn deviation(v: &[f32]) -> f32 {
    let middle = mean(v);
    mean(&v.iter().map(|x| (x - middle) * (x - middle)).collect::<Vec<_>>()).sqrt()
}

/// How much of the light has changed that is not the same everywhere, beside how much there is; a cut from 0.45 on.
fn changed(now: &[f32], before: &[f32]) -> f32 {
    let bare = |v: &[f32]| {
        let (pixels, _) = v.as_chunks::<3>();
        let sums = pixels.iter().fold([0.0; 3], |sums: [f32; 3], pixel| [sums[0] + pixel[0], sums[1] + pixel[1], sums[2] + pixel[2]]);
        let [b, g, r] = sums.map(|sum| sum / pixels.len() as f32);
        pixels.iter().flat_map(|pixel| [pixel[0] - b, pixel[1] - g, pixel[2] - r]).collect::<Vec<f32>>()
    };
    let apart: Vec<f32> = bare(now).iter().zip(bare(before)).map(|(now, before)| (now - before).abs()).collect();
    mean(&apart) / (deviation(now) + deviation(before) + 8.0)
}

/// One picture of the sheet: who is read, and when.
#[expect(clippy::cast_possible_truncation, reason = "the place of a pixel")]
fn tile(small: &Bgr, at: [f32; 4], second: f64) -> Result<Bgr, Failed> {
    let mut whole = small.clone();
    draw::frame(&mut whole, at.map(|v| v as i64), [0, 255, 0]);
    let k = py_min(TILE.0 as f64 / whole.wide() as f64, TILE.1 as f64 / whole.high() as f64);
    let mut tile = resize::area_by(&whole, k).ok_or_else(broken)?;
    draw::label(&mut tile, &format!("{second:.0}s"), (6, 24), [0, 255, 255]);
    Ok(tile)
}

/// `np.linspace(0, count - 1, SHEET).astype(int)`.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "the number of a picture")]
fn chosen(count: usize) -> impl Iterator<Item = usize> {
    let last = SHEET.saturating_sub(1);
    let step = count.saturating_sub(1) as f64 / last as f64;
    (0..SHEET).map(move |i| if i == last { count.saturating_sub(1) } else { (i as f64 * step) as usize })
}

fn sheet(tiles: &[Bgr]) -> Result<Bgr, Failed> {
    let (wide, high) = TILE;
    let lines = SHEET.div_ceil(ACROSS).saturating_mul(high);
    let mut out = Bgr::filled(ACROSS.saturating_mul(wide), lines, [0; 3]).ok_or_else(broken)?;
    for (i, tile) in chosen(tiles.len()).enumerate().filter_map(|(i, k)| Some((i, tiles.get(k)?))) {
        let (down, right) = (i.div_euclid(ACROSS).saturating_mul(high), i.rem_euclid(ACROSS).saturating_mul(wide));
        for (line, row) in out.rows_mut().skip(down).zip(tile.rows()) {
            for (to, from) in line.iter_mut().skip(right).zip(row) {
                *to = *from;
            }
        }
    }
    Ok(out)
}

impl Watcher {
    pub(super) fn surveys(&self, asks: &[Value]) -> Result<Vec<Value>, String> {
        let (pool, queue) = pool::queue();
        std::thread::scope(|scope| {
            queue.open(scope);
            let pool = pool; // the threads end when it is gone
            let answers: Vec<_> = asks.iter().map(|ask| pool.hand_in(move || Ok(self.surveyed(ask)))).collect();
            answers.into_iter().map(|answer| answer.wait().map_err(|why| repr(&why))).collect()
        })
    }

    /// Null for a video that cannot be read: the others may do.
    fn surveyed(&self, ask: &Value) -> Value {
        let word = |name: &str| ask.get(name).and_then(Value::as_str).ok_or_else(|| Failed { name: "KeyError", words: name.to_owned() });
        let told = word("video").and_then(|video| {
            let spans = ask.get("spans").and_then(Value::as_array).into_iter().flatten().map(span).collect::<Result<Vec<_>, _>>()?;
            self.survey(Path::new(video), &spans, Path::new(word("sheet")?))
        });
        told.unwrap_or_else(|why| {
            sys::report(format_args!("{} {}", word("video").unwrap_or_default(), repr(&why)));
            Value::Null
        })
    }

    fn survey(&self, video: &Path, spans: &[(f64, f64)], onto: &Path) -> Result<Value, Failed> {
        let nobody = || Failed { name: "ValueError", words: "nobody is there".to_owned() };
        let video = Video::open(video).ok_or_else(nobody)?;
        let step = rules::pace(video.fps, 5.0);
        let (mut boxes, mut size) = (Vec::new(), (0, 0));
        let (mut cuts, mut looks) = (0_u32, 0_u32);
        let (mut shake, mut sharp, mut many, mut tall) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut read, mut tiles) = (Vec::new(), Vec::new());
        for &span in spans {
            let mut before: Option<(Vec<f32>, Gray)> = None;
            for one in video.pictures(span, step, |_| true)? {
                let (n, second, picture) = one?;
                size = (picture.wide(), picture.high());
                let (less, _) = lower(&picture)?;
                let small = less.as_ref().unwrap_or(&picture);
                let stamp = resize::area_to(small, 32, 18).ok_or_else(broken)?;
                let now: Vec<f32> = stamp.bytes().iter().copied().map(f32::from).collect();
                let plain = colour::gray(small);
                if let Some((before, gray)) = &before {
                    let cut = changed(&now, before) > 0.45;
                    cuts = cuts.saturating_add(u32::from(cut));
                    if n.rem_euclid(10) == 1 && !cut {
                        shake.push(rules::moved(gray, &plain, &boxes) / 6.0); // a picture has 1/30 s
                    }
                }
                before = Some((now, plain));
                if !n.is_multiple_of(10) {
                    continue;
                }
                let found = self.boxes_in(small)?;
                boxes = found.iter().map(|at| at.map(f64::from)).collect();
                many.push(found.len() as f64);
                looks = looks.saturating_add(1);
                let all: Vec<_> = found.iter().copied().map(single).collect();
                let worth = found.iter().map(|&at| (rules::central(single(at), &all, (small.high(), small.wide())), at));
                let Some((_, at)) = worth.reduce(|best, one| if one.0 > best.0 { one } else { best }) else { continue };
                let (cut, aim, data) = self.cut_out(small, single(at))?;
                sharp.push(f64::from(colour::sharpness(&colour::gray(&cut))));
                read.push(self.read_body(&data, aim.corner, aim.k)?);
                tall.push(f64::from((at[3] - at[1]) / small.high() as f32));
                tiles.push(tile(small, at, second)?);
            }
        }
        if read.is_empty() {
            return Err(nobody());
        }
        save_jpeg(onto, &sheet(&tiles)?, 85)?;
        let round = |x: f64, n: i64| round_to(x, n).unwrap_or(x);
        let told = rules::told(read.iter().map(|body| (&body.xy, &body.score)), read.len() as f64 / f64::from(looks), true);
        Ok(json!({
            "cuts": cuts, "shake": if shake.is_empty() { 0.0 } else { round(series::mean(&shake), 2) },
            "sharp": round(series::median(&mut sharp), 1), "people": series::median(&mut many),
            "seen": told.seen, "whole": told.whole, "back": told.back,
            "tall": round(f64::from(to_f32(series::median(&mut tall))), 2), "size": [size.0, size.1],
        }))
    }
}
