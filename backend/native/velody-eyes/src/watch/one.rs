//! The dancer in the centre, window by window of a video. A window becomes one `.npz`: `t` seconds, `xy` pixels, `z` metres (coarse),
//! `score`, `box`, `who` (the number of the dancer who is followed; another number is another dancer) and `size`. Beside it lie small
//! pictures of the dancer, named by their hundredths of a second, and of each hand that is seen: `HUNDREDTHS-91.png` for the left
//! hand and `-112` for the right.

use super::pool::{self, Answer, Pool};
use super::video::{Video, failed};
use super::{Watcher, broken, lower, picture, save_jpeg, single, span, tell, took};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::Instant;
use velody_logic::cv::{Bgr, resize, warp};
use velody_logic::dance_watch::{self as rules, Body, FINGERS, FPS, HANDS, LOOK, POINTS};
use velody_logic::np::N;
use velody_logic::py::num::{self, to_f32};
use velody_logic::series;
use velody_logic::sys;
use velody_logic::watch;
use velody_pil::encode::encode_png;
use velody_store::npz::{self, Named};
use velody_work::dance::sync::Failed;

/// Pictures that wait for the reader of bodies, and those that wait for the reader of hands.
const AHEAD: usize = 12;

/// The dancer at one picture: when it is shown, who is followed (-1 for nobody), and where.
#[derive(Clone, Copy)]
struct Sight {
    t: f64,
    who: i64,
    at: [f64; 4],
}

/// Everybody at every look.
struct Looks {
    /// Numbers of the pictures.
    at: Vec<usize>,
    boxes: Vec<Vec<[f64; 4]>>,
    worn: Vec<Vec<Vec<f32>>>,
    /// Lines and columns.
    size: (usize, usize),
}

/// A picture in which people are looked for.
struct View {
    n: usize,
    /// Lines and columns.
    size: (usize, usize),
    small: Bgr,
    k: f64,
    framed: (Vec<f32>, f32),
}

struct Cut {
    n: usize,
    second: f64,
    picture: Bgr,
    data: Vec<f32>,
    corner: [f64; 2],
    k: f64,
}

/// `HUNDREDTHS` of a second, as the files are named.
fn hundredths(second: f64) -> String {
    format!("{:06}", num::round_half_even(second * 100.0))
}

/// Between two looks the dancer moves on a straight line; when somebody else is followed at the next one, nobody knows where to.
fn sights(at: &[usize], whom: &[i64], boxes: &[[f64; 4]]) -> Vec<Sight> {
    let count = at.last().map_or(0, |last| last.saturating_add(LOOK));
    let mut out = vec![Sight { t: 0.0, who: -1, at: [0.0; 4] }; count];
    let looks: Vec<_> = at.iter().zip(whom).zip(boxes).map(|((&n, &who), &at)| (n, who, at)).collect();
    for (i, &(n, who, here)) in looks.iter().enumerate() {
        let before = i.checked_sub(1).and_then(|i| looks.get(i));
        let (earlier, later) = (n.checked_sub(1), n.checked_add(1));
        for (n, far, other) in [(earlier, 1.0, before), (Some(n), 0.0, None), (later, 1.0, looks.get(i.saturating_add(1)))] {
            let Some(sight) = n.and_then(|n| out.get_mut(n)) else { continue };
            sight.who = who;
            sight.at = here;
            if let Some((_, _, there)) = other.filter(|other| other.1 == who) {
                for ((to, &from), there) in sight.at.iter_mut().zip(&here).zip(there) {
                    *to = from + (there - from) * far / LOOK as f64;
                }
            }
        }
    }
    out
}

impl Watcher {
    pub(super) fn windows(&self, ask: &Value, video: &Path) -> Result<(), Failed> {
        let missing = |name: &str| Failed { name: "KeyError", words: name.to_owned() };
        let windows = ask.get("windows").and_then(Value::as_array).ok_or_else(|| missing("windows"))?;
        let out = Path::new(ask.get("out").and_then(Value::as_str).ok_or_else(|| missing("out"))?);
        let video = Video::open(video);
        std::fs::create_dir_all(out)?;
        for window in windows {
            let since = Instant::now();
            let told = video.as_ref().map(|video| self.window(video, span(window)?, out)).transpose()?.flatten();
            let mut row = json!({"window": window, "file": null});
            if let (Some(row), Some(Value::Object(told))) = (row.as_object_mut(), told) {
                row.extend(told);
                row.insert("took".to_owned(), json!(took(since)));
            }
            tell(&row).map_err(failed)?;
        }
        Ok(())
    }

    fn view(&self, (n, _, picture): (usize, f64, Bgr)) -> Result<View, Failed> {
        let size = (picture.high(), picture.wide());
        let (less, k) = lower(&picture)?;
        let small = less.unwrap_or(picture);
        Ok(View { n, size, k, framed: self.framed(&small)?, small })
    }

    /// Who the dancer is shows only at the end of a window, so it is read twice.
    fn looks<'w>(&'w self, pictures: impl Iterator<Item = Result<(usize, f64, Bgr), Failed>>, pool: &Pool<'w>) -> Result<Looks, Failed> {
        let mut looks = Looks { at: Vec::new(), boxes: Vec::new(), worn: Vec::new(), size: (0, 0) };
        let (mut ahead, mut worn) = (VecDeque::new(), Vec::new());
        let mut pictures = pictures.fuse();
        loop {
            while ahead.len() < AHEAD
                && let Some(one) = pictures.next().transpose()?
            {
                ahead.push_back(pool.hand_in(move || self.view(one)));
            }
            let Some(ready) = ahead.pop_front() else { break };
            let View { n, size, small, k, framed } = ready.wait()?;
            let boxes = self.found(&framed)?;
            looks.size = size;
            looks.at.push(n);
            looks.boxes.push(boxes.iter().map(|at| at.map(|v| f64::from(v / to_f32(k)))).collect());
            worn.push(pool.hand_in(move || Ok(boxes.into_iter().map(|at| rules::colours(&small, single(at))).collect())));
        }
        looks.worn = worn.into_iter().map(Answer::wait).collect::<Result<_, _>>()?;
        Ok(looks)
    }

    fn prepare(&self, sight: Sight, (n, second, picture): (usize, f64, Bgr), out: &Path) -> Result<Option<Cut>, Failed> {
        if sight.who < 0 {
            return Ok(None);
        }
        let (less, k) = lower(&picture)?;
        let small = less.as_ref().unwrap_or(&picture);
        let (cut, aim, data) = self.cut_out(small, sight.at.map(|v| N::double(v * k)))?;
        if n.is_multiple_of(3) {
            save_jpeg(&out.join(hundredths(second) + ".jpg"), &resize::linear(&cut, 192, 256).ok_or_else(broken)?, 80)?;
        }
        Ok(Some(Cut { n, second, picture, data, corner: aim.corner.map(|v| v / k), k: aim.k / k }))
    }

    fn hands(&self, n: usize, second: f64, whole: &Bgr, mut body: Body, out: &Path) -> Result<(usize, Body), Failed> {
        self.read_hands(whole, &mut body.xy, &mut body.score, false)?;
        for (first, _, _) in HANDS.into_iter().filter(|_| n.is_multiple_of(3)) {
            let part = first..first.saturating_add(FINGERS);
            let mut sure = body.score.get(part.clone()).unwrap_or_default().to_vec();
            if series::median(&mut sure) > 0.45 {
                let near = warp::cubic(whole, rules::close_up(body.xy.get(part).unwrap_or_default())).ok_or_else(broken)?;
                let file = out.join(format!("{}-{first}.png", hundredths(second)));
                sys::replace_file_unsynced(&file, 0o666, &encode_png(&picture(&near)?).map_err(failed)?)?;
            }
        }
        Ok((n, body))
    }

    /// The bodies of a window. The pictures are cut while the reader reads, and the hands are read while it reads on.
    fn bodies<'w>(
        &'w self,
        pictures: impl Iterator<Item = Result<(usize, f64, Bgr), Failed>>,
        sights: &mut [Sight],
        out: &'w Path,
        pool: &Pool<'w>,
    ) -> Result<Vec<Option<Body>>, Failed> {
        let mut bodies: Vec<Option<Body>> = vec![None; sights.len()];
        let mut keep = |answer: Answer<(usize, Body)>| -> Result<(), Failed> {
            let (n, body) = answer.wait()?;
            if let Some(place) = bodies.get_mut(n) {
                *place = Some(body);
            }
            Ok(())
        };
        let (mut ahead, mut hands) = (VecDeque::new(), VecDeque::new());
        let mut pictures = pictures.fuse();
        loop {
            while ahead.len() < AHEAD
                && let Some(one) = pictures.next().transpose()?
            {
                if let Some(sight) = sights.get_mut(one.0) {
                    sight.t = one.1;
                    let sight = *sight;
                    ahead.push_back(pool.hand_in(move || self.prepare(sight, one, out)));
                }
            }
            let Some(ready) = ahead.pop_front() else { break };
            let Some(Cut { n, second, picture, data, corner, k }) = ready.wait()? else { continue };
            let body = self.read_body(&data, corner, k)?;
            hands.push_back(pool.hand_in(move || self.hands(n, second, &picture, body, out)));
            if hands.len() > AHEAD
                && let Some(first) = hands.pop_front()
            {
                keep(first)?;
            }
        }
        hands.into_iter().try_for_each(keep)?;
        Ok(bodies)
    }

    /// What is told of a window, without what every row has; nothing when nobody is there.
    fn window(&self, video: &Video, window: (f64, f64), out: &Path) -> Result<Option<Value>, Failed> {
        let step = rules::pace(video.fps, FPS);
        let glances = video.pictures(window, step, |n| n.is_multiple_of(LOOK))?;
        let pictures = video.pictures(window, step, |_| true)?;
        let (pool, queue) = pool::queue();
        let read = std::thread::scope(|scope| {
            queue.open(scope);
            let pool = pool; // the threads end when it is gone
            let looks = self.looks(glances, &pool)?;
            let seen: Vec<watch::Seen<'_>> = looks.boxes.iter().zip(&looks.worn).map(|(b, w)| (b.as_slice(), w.as_slice())).collect();
            let tracks = watch::follow(&seen, true);
            if tracks.is_empty() {
                return Ok(None);
            }
            let (whom, boxes) = rules::centre(&tracks, &looks.boxes, looks.size);
            let mut sights = sights(&looks.at, &whom, &boxes);
            let bodies = self.bodies(pictures, &mut sights, out, &pool)?;
            Ok::<_, Failed>(Some((looks, sights, bodies)))
        })?;
        let Some((looks, mut sights, mut bodies)) = read else { return Ok(None) };
        let last = sights.iter().rposition(|sight| sight.t > 0.0).unwrap_or(0).saturating_add(1);
        sights.truncate(last);
        bodies.truncate(last);
        let file = out.join(hundredths(window.0) + ".npz");
        save(&file, &sights, &bodies, looks.size)?;

        let there: Vec<&Sight> = sights.iter().filter(|sight| sight.who >= 0).collect();
        let nobody = Body { xy: [[0.0; 2]; POINTS], z: [0.0; POINTS], score: [0.0; POINTS] };
        let read = sights.iter().zip(&bodies).filter(|(sight, _)| sight.who >= 0).map(|(_, body)| body.as_ref().unwrap_or(&nobody));
        let told = rules::told(read.map(|body| (&body.xy, &body.score)), there.len() as f64 / sights.len() as f64, false);
        let mut people: Vec<f64> = looks.boxes.iter().map(|boxes| boxes.len() as f64).collect();
        let middle = |c: usize| {
            let mut side: Vec<f64> = there.iter().filter_map(|sight| sight.at.get(c).copied()).collect();
            num::int_value(num::round_half_even(series::median(&mut side)))
        };
        let dancer = (!there.is_empty()).then(|| [0, 1, 2, 3].map(middle));
        let changes = there.iter().zip(there.iter().skip(1)).filter(|(a, b)| a.who != b.who).count();
        Ok(Some(json!({
            "file": file.to_string_lossy(), "people": series::median(&mut people), "dancer": dancer,
            "seen": told.seen, "whole": told.whole, "back": told.back, "changes": changes,
        })))
    }
}

fn save(file: &Path, sights: &[Sight], bodies: &[Option<Body>], (high, wide): (usize, usize)) -> Result<(), Failed> {
    let count = sights.len();
    let nobody = Body { xy: [[0.0; 2]; POINTS], z: [0.0; POINTS], score: [0.0; POINTS] };
    let bodies = || bodies.iter().map(|body| body.as_ref().unwrap_or(&nobody));
    let side = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
    let arrays = [
        Named::new("t", &[count], sights.iter().map(|sight| sight.t))?,
        Named::new("xy", &[count, POINTS, 2], bodies().flat_map(|body| body.xy.as_flattened()).map(|&v| to_f32(v)))?,
        Named::new("z", &[count, POINTS], bodies().flat_map(|body| &body.z).map(|&v| to_f32(v)))?,
        Named::new("score", &[count, POINTS], bodies().flat_map(|body| &body.score).map(|&v| to_f32(v)))?,
        Named::new("box", &[count, 4], sights.iter().flat_map(|sight| sight.at).map(to_f32))?,
        Named::new("who", &[count], sights.iter().map(|sight| sight.who))?,
        Named::new("size", &[2], [side(high), side(wide)])?,
    ];
    let mut out = BufWriter::new(File::create(file)?);
    npz::save(&mut out, &arrays)?;
    Ok(out.flush()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn between_two_looks_she_moves_and_towards_somebody_else_she_stays() {
        let told = sights(&[0, 3, 6], &[4, 4, 7], &[[0.0; 4], [3.0; 4], [90.0; 4]]);
        let at: Vec<_> = told.iter().map(|sight| (sight.who, sight.at[0])).collect();
        assert_eq!(at, [(4, 0.0), (4, 1.0), (4, 2.0), (4, 3.0), (4, 3.0), (7, 90.0), (7, 90.0), (7, 90.0), (-1, 0.0)]);
    }
}
