//! The one dancer who is followed: what `backend/stage/dance_watch.py` works out of what its models tell. Boxes are x0 y0 x1 y1.

use crate::cv::{Bgr, Gray, colour, features, flow, warp::Cut};
use crate::np::N;
use crate::py::num::{round_to, to_f32};
use crate::series::{self, clip, interp, py_max};
use crate::watch::{Place, Track, hidden, long2};

/// The body.
pub const FPS: f64 = 30.0;
/// People are looked for in every third picture; between two of them they move on straight lines.
pub const LOOK: usize = 3;
/// Lines of a picture that people and bodies are read from; hands are tiny, and read from all there are.
pub const PLENTY: f64 = 720.0;
/// Points of one body.
pub const POINTS: usize = 133;
/// The first point of each hand, its wrist and its elbow.
pub const HANDS: [(usize, usize, usize); 2] = [(91, 9, 7), (112, 10, 8)];
/// Points of a hand.
pub const FINGERS: usize = 21;
const Z_RANGE: f64 = 2.1744869;
/// What another dancer has to be better in the centre, summed over looks, before she is followed: 0.2 better for 3 s.
const HANDOVER: f64 = 6.0;
/// Looks for which somebody who is not seen is taken to be where they were.
const GONE: usize = 6;

pub type Points = [[f64; 2]; POINTS];

fn at<T: Copy + Default>(of: &[T], i: usize) -> T {
    of.get(i).copied().unwrap_or_default()
}

/// `pace`: every how many pictures one is read; what the video does not tell is 0.
#[must_use]
pub fn pace(fps: f64, wanted: f64) -> usize {
    crate::cv::resize::side(1, if fps == 0.0 { 30.0 } else { fps } / wanted).max(1)
}

/// How much smaller the picture for people and bodies is; nothing when it is small enough.
#[must_use]
pub fn lower(picture: &Bgr) -> Option<f64> {
    let k = PLENTY / picture.high().min(picture.wide()) as f64;
    (k < 1.0).then_some(k)
}

/// What somebody wears: hue and brightness of the middle of the box.
#[must_use]
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a cast of a float stops at the ends of the integer")]
#[expect(clippy::arithmetic_side_effects, reason = "numbers with a fraction")]
pub fn colours(picture: &Bgr, [x0, y0, x1, y1]: Place) -> Vec<f32> {
    let (w, h) = (x1 - x0, y1 - y0);
    // a slice from the end of the picture, as Python takes it for a number below 0
    let place = |x: N, size: usize| {
        let x = x.value().trunc();
        if x < 0.0 { size.saturating_sub((-x) as usize) } else { (x as usize).min(size) }
    };
    let zero = N::from(0.0);
    let rows = [place(zero.max(y0 + h * 0.15), picture.high()), place(y0 + h * 0.75, picture.high())];
    let columns = [place(zero.max(x0 + w * 0.25), picture.wide()), place(x0 + w * 0.75, picture.wide())];
    let middle = picture.part([rows[0], rows[1], columns[0], columns[1]]);
    let Some(middle) = middle.filter(|part| part.bytes().len() >= 100) else { return vec![0.0; 192] };
    let counts = colour::histogram(middle.rows().flatten());
    let all = series::pairwise(&counts, |a, b| a + b);
    let all = if all > 1.0 { all } else { 1.0 };
    counts.iter().map(|n| (n / all).sqrt()).collect()
}

/// How much somebody is the one in the centre, 0 to 1: in the middle of the picture and of the group, in front, whole, with nobody
/// before them. `others` are all, `float32`; the picture has so many lines and columns.
#[must_use]
#[expect(clippy::arithmetic_side_effects, reason = "numbers with a fraction")]
pub fn central([x0, y0, x1, y1]: Place, others: &[Place], (high, wide): (usize, usize)) -> f64 {
    let (h, w) = (high as f64, wide as f64);
    let middles: Vec<f32> = others.iter().map(|[a, _, b, _]| to_f32(((*a + *b) / 2.0).value())).collect();
    let count = middles.len();
    let mean = N::single(f64::from(series::pairwise(&middles, |a, b| a + b) / count as f32));
    let middle = if count > 2 { (N::from(w / 2.0) + mean) / 2.0 } else { N::from(w / 2.0) };
    let least = middles.iter().copied().fold(f32::INFINITY, f32::min);
    let most = middles.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let reach = if count > 1 { py_max(w * 0.25, f64::from(most - least) / 2.0) } else { w / 2.0 };
    let one = N::from(1.0);
    let inside = N::from(0.0).max(one - ((x0 + x1) / 2.0 - middle).abs() / reach);
    let tall = y1 - y0;
    let tallest = others.iter().map(|[_, top, _, bottom]| (*bottom - *top).value()).fold(f64::NEG_INFINITY, f64::max);
    let front = tall / py_max(1e-6, tallest);
    let this = [x0, y0, x1, y1];
    let behind = others.iter().filter(|[_, _, _, bottom]| *bottom > y1 + 0.01 * h).map(|other| hidden(*other, this));
    let covered = behind.reduce(py_max).unwrap_or(0.0);
    let whole = y1 < h * 0.995 && y0 > h * 0.005;
    let sum = N::from(0.6) * inside + N::from(0.4) * front;
    (sum * if whole { 1.0 } else { 0.6 } * (1.0 - 0.6 * covered) * one.min(tall / h / 0.25)).value()
}

/// Whom to follow at every look, -1 for nobody, and the box. The best way through all looks: it changes from one dancer to another
/// only for somebody who stays in the centre. `looks` are the boxes of all at every look, `float32`.
#[must_use]
pub fn centre(tracks: &[Track], looks: &[Vec<[f64; 4]>], shape: (usize, usize)) -> (Vec<i64>, Vec<[f64; 4]>) {
    let mut ways: Vec<&Track> = tracks.iter().filter(|t| t.at.len() >= 5).collect();
    if ways.is_empty() {
        ways = tracks.iter().collect();
    }
    let n = looks.len();
    let mut place = vec![vec![[0.0; 4]; n]; ways.len()];
    let mut worth = vec![vec![f64::NEG_INFINITY; n]; ways.len()];
    for ((track, place), worth) in ways.iter().zip(&mut place).zip(&mut worth) {
        let seen: Vec<f64> = track.at.iter().map(|&i| i as f64).collect();
        let sides: [Vec<f64>; 4] = std::array::from_fn(|c| track.boxes.iter().filter_map(|b| b.get(c)).copied().collect());
        let (first, last) = (at(&track.at, 0), track.at.last().copied().unwrap_or(0));
        for (i, place) in place.iter_mut().enumerate().take(last.saturating_add(1)).skip(first) {
            *place = std::array::from_fn(|c| sides.get(c).map_or(0.0, |side| interp(i as f64, &seen, side)));
        }
        for &i in &track.at {
            let others: Vec<Place> = looks.get(i).into_iter().flatten().map(|b| b.map(N::single)).collect();
            if let (Some(worth), Some(place)) = (worth.get_mut(i), place.get(i)) {
                *worth = central(place.map(N::double), &others, shape);
            }
        }
        for (&a, &b) in track.at.iter().zip(track.at.iter().skip(1)) {
            if (2..=GONE).contains(&b.saturating_sub(a)) {
                let between = series::py_min(at(worth, a), at(worth, b)) * 0.8;
                worth.get_mut(a.saturating_add(1)..b).unwrap_or_default().fill(between);
            }
        }
    }
    worth.push(vec![0.0; n]); // nobody
    place.push(vec![[0.0; 4]; n]);
    let nobody = ways.len();
    let mut best: Vec<f64> = worth.iter().map(|worth| at(worth, 0)).collect();
    let mut came = vec![vec![0_usize; best.len()]; n];
    for (i, came) in came.iter_mut().enumerate().skip(1) {
        let top = series::argmax(&best).unwrap_or(0);
        let change = at(&best, top) - HANDOVER;
        for (k, ((best, came), worth)) in best.iter_mut().zip(came).zip(&worth).enumerate() {
            *came = if *best >= change { k } else { top };
            *best = series::maximum(*best, change) + at(worth, i);
        }
    }
    let mut k = series::argmax(&best).unwrap_or(0);
    let mut out: Vec<(i64, [f64; 4])> = Vec::with_capacity(n);
    for (i, came) in came.iter().enumerate().rev() {
        let who = if k == nobody { -1 } else { i64::try_from(k).unwrap_or(-1) };
        out.push((who, place.get(k).map_or([0.0; 4], |place| at(place, i))));
        k = at(came, k);
    }
    out.into_iter().rev().unzip()
}

/// Of somebody who is cut out of a picture: how, and where a pixel of the cut lies in the picture (its corner, and its size).
#[derive(Clone, Copy, Debug)]
pub struct Aim {
    pub cut: Cut,
    pub corner: [f64; 2],
    pub k: f64,
}

/// `cut_out`, for a reader whose pictures have so many columns and lines.
#[must_use]
#[expect(clippy::arithmetic_side_effects, reason = "numbers with a fraction")]
pub fn aim([x0, y0, x1, y1]: Place, (wide, tall): (usize, usize)) -> Aim {
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (w, h) = ((x1 - x0) * 1.25, (y1 - y0) * 1.25);
    let (columns, lines) = (wide as f64, tall as f64);
    let k = (w / columns).max(h / lines); // pixels of the video per pixel of the cut
    let by = [N::from(columns / 2.0) - cx / k, N::from(lines / 2.0) - cy / k].map(N::value);
    let corner = [cx - k * columns / 2.0, cy - k * lines / 2.0].map(N::value);
    Aim { cut: Cut { k: (N::from(1.0) / k).value(), by, wide, high: tall }, corner, k: k.value() }
}

/// `fed`: a cut as the models take it, red first, one colour after the other.
pub fn feed(cut: &Bgr, out: &mut Vec<f32>) {
    const MEAN: [f32; 3] = [123.675, 116.28, 103.53];
    const SPREAD: [f32; 3] = [58.395, 57.12, 57.375];
    for ((c, mean), spread) in [2_usize, 1, 0].into_iter().zip(MEAN).zip(SPREAD) {
        out.extend(cut.rows().flatten().filter_map(|pixel| pixel.get(c)).map(|&v| (f32::from(v) - mean) / spread));
    }
}

/// The place of the maximum of a row, finer than a step; and the maximum.
#[must_use]
pub fn peak(heat: &[f32]) -> (f64, f32) {
    let (i, top) = heat.iter().enumerate().fold((0, f32::NEG_INFINITY), |(i, top), (n, &v)| if v > top { (n, v) } else { (i, top) });
    let j = i.clamp(1, heat.len().saturating_sub(2).max(1));
    let (a, b, c) = (at(heat, j.saturating_sub(1)), at(heat, j), at(heat, j.saturating_add(1)));
    let off = (a - c) / (2.0 * (a - 2.0 * b + c) - 1e-6);
    (j as f64 + f64::from(off.clamp(-0.5, 0.5)), top)
}

/// What the reader of bodies tells: points in pixels, metres, and how sure it is.
#[derive(Clone, Debug)]
pub struct Body {
    pub xy: Points,
    pub z: [f64; POINTS],
    pub score: [f32; POINTS],
}

/// `read_body`, of the three answers for the 133 points, each point in rows as long as the answer says.
#[must_use]
pub fn body([x, y, z]: [&[f32]; 3], [left, top]: [f64; 2], k: f64, (wide, tall): (usize, usize)) -> Body {
    let row = |of: &[f32]| of.len().checked_div(POINTS).unwrap_or(1).max(1);
    let deep = row(z);
    let half = if deep == tall.saturating_mul(2) { tall } else { wide } as f64 / 2.0;
    let mut out = Body { xy: [[0.0; 2]; POINTS], z: [0.0; POINTS], score: [0.0; POINTS] };
    let points = out.xy.iter_mut().zip(&mut out.z).zip(&mut out.score);
    let told = x.chunks_exact(row(x)).zip(y.chunks_exact(row(y))).zip(z.chunks_exact(deep));
    for (((xy, metres), score), ((x, y), z)) in points.zip(told) {
        let ((x, sure_x), (y, sure_y)) = (peak(x), peak(y));
        *xy = [x / 2.0 * k + left, y / 2.0 * k + top];
        let (far, _) = z.iter().enumerate().fold((0, f32::NEG_INFINITY), |(i, top), (n, &v)| if v > top { (n, v) } else { (i, top) });
        *metres = (f64::from(u32::try_from(far).unwrap_or(0)) / 2.0 / half - 1.0) * Z_RANGE;
        *score = if sure_y < sure_x { sure_y } else { sure_x };
    }
    out
}

fn span(points: &[[f64; 2]]) -> ([f64; 2], [f64; 2]) {
    let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for point in points {
        for ((low, high), &v) in low.iter_mut().zip(&mut high).zip(point) {
            (*low, *high) = (low.min(v), high.max(v));
        }
    }
    (low, high)
}

/// The middle of the points, and how far they reach along the longer side.
fn hold(points: &[[f64; 2]]) -> ([f64; 2], f64) {
    let ([x0, y0], [x1, y1]) = span(points);
    ([(x1 + x0) / 2.0, (y1 + y0) / 2.0], series::maximum(x1 - x0, y1 - y0))
}

/// `read_hands`: a cut of its own for the hand that begins at point `first`, for a reader of so many columns and lines. `seen` tells
/// of every point of the body whether it is clear.
#[must_use]
pub fn hand(xy: &Points, seen: &[bool], (first, wrist, elbow): (usize, usize, usize), (wide, tall): (usize, usize)) -> Aim {
    let point = |i: usize| at(xy, i);
    let trunk: [f64; 2] = std::array::from_fn(|c| {
        let v = |i: usize| at(&point(i), c);
        (v(5) + v(6) - v(11) - v(12)) / 2.0
    });
    let trunk = long2(trunk);
    let there: Vec<[f64; 2]> = xy.iter().zip(seen).skip(first).take(FINGERS).filter(|(_, seen)| **seen).map(|(point, _)| *point).collect();
    let (from, to) = (point(elbow), point(wrist));
    let fore = [to[0] - from[0], to[1] - from[1]];
    let long = py_max(1.0, long2(fore));
    let mut middle = [to[0] + fore[0] / long * trunk * 0.18, to[1] + fore[1] / long * trunk * 0.18];
    let mut half = trunk * 0.24;
    if there.len() > 8 {
        let reach;
        (middle, reach) = hold(&there);
        half = py_max(half, reach * 0.62);
    }
    half = py_max(8.0, series::py_min(half, trunk * 0.42));
    let k = wide as f64 / 2.0 / half;
    let by = [wide as f64 / 2.0 - middle[0] * k, tall as f64 / 2.0 - middle[1] * k];
    Aim { cut: Cut { k, by, wide, high: tall }, corner: [middle[0] - half, middle[1] - half], k: 1.0 / k }
}

/// What the reader of hands tells of one, into the points of the body: how clear it is. A hidden or blurred hand keeps its points.
pub fn grasp(points: &mut [[f64; 2]], [x, y]: [&[f32]; 2], aim: &Aim) -> f64 {
    let row = |of: &[f32]| of.len().checked_div(FINGERS).unwrap_or(1).max(1);
    let read = x.chunks_exact(row(x)).zip(y.chunks_exact(row(y))).map(|(x, y)| (peak(x), peak(y)));
    let read: Vec<_> = read.collect();
    let mut sure: Vec<f64> = read.iter().map(|((_, x), (_, y))| f64::from(if y < x { *y } else { *x })).collect();
    let clear = series::median(&mut sure);
    let part = clip((clear - 0.12) / 0.15, 0.0, 1.0);
    for (point, ((x, _), (y, _))) in points.iter_mut().zip(read) {
        for ((v, read), corner) in point.iter_mut().zip([x, y]).zip(aim.corner) {
            *v += (read / 2.0 * aim.k + corner - *v) * part;
        }
    }
    clear
}

/// The picture of a hand that is seen, 112 by 112, for whoever judges its shape.
#[must_use]
pub fn close_up(points: &[[f64; 2]]) -> Cut {
    let (middle, reach) = hold(points);
    let half = py_max(16.0, reach * 0.85);
    Cut { k: 56.0 / half, by: middle.map(|v| 56.0 - v * 56.0 / half), wide: 112, high: 112 }
}

/// `np.median`, whose middle two are added in the precision of the numbers.
fn median(v: &mut [f64], single: bool) -> f64 {
    let middle = series::median(v);
    if single { f64::from(to_f32(middle)) } else { middle }
}

/// How well somebody was seen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Told {
    pub seen: f64,
    pub whole: f64,
    /// How long the left shoulder is on the left.
    pub back: f64,
}

/// `told`, of the bodies of the pictures in which somebody is; `there` is the share of these pictures. `single`: the scores are
/// `float32`, not such numbers in an array of `float64`.
pub fn told<'a>(bodies: impl Iterator<Item = (&'a Points, &'a [f32; POINTS])>, there: f64, single: bool) -> Told {
    let (mut scores, mut whole, mut back, mut count) = (Vec::new(), 0_u32, 0_u32, 0_u32);
    let clear = if single { f64::from(0.4_f32) } else { 0.4 };
    for (xy, score) in bodies {
        count = count.saturating_add(1);
        scores.extend(score.iter().take(23).copied().map(f64::from));
        let feet = score.get(15..17).unwrap_or_default();
        whole = whole.saturating_add(u32::from(feet.iter().all(|&v| f64::from(v) > clear)));
        back = back.saturating_add(u32::from(at(xy, 5)[0] < at(xy, 6)[0]));
    }
    if count == 0 {
        return Told::default();
    }
    let round = |x: f64| round_to(x, 3).unwrap_or(x);
    let share = |of: u32| round(f64::from(of) / f64::from(count));
    Told { seen: round(there * median(&mut scores, single)), whole: share(whole), back: share(back) }
}

/// By how many pixels what stands behind the dancers has moved between two pictures; nothing where a bare wall tells nothing.
#[must_use]
#[expect(clippy::cast_possible_truncation, reason = "a cast of a float stops at the ends of the integer")]
pub fn moved(one: &Gray, other: &Gray, boxes: &[[f64; 4]]) -> f64 {
    let mut still = vec![255_u8; one.bytes().len()];
    for boxed in boxes {
        let [x0, y0, x1, y1] = boxed.map(|v| v as i64);
        let place = |v: i64| usize::try_from(v).unwrap_or(0);
        let (top, bottom) = (place(y0.saturating_sub(10)), place(y1.saturating_add(10)));
        let (left, right) = (place(x0.saturating_sub(10)).min(one.wide()), place(x1.saturating_add(10)).min(one.wide()));
        for line in still.chunks_exact_mut(one.wide()).take(bottom).skip(top) {
            line.get_mut(left..right).unwrap_or_default().fill(0);
        }
    }
    let points = features::features(one, 120, 0.02, 8.0, &still);
    if points.len() < 8 {
        return 0.0;
    }
    let there = flow::flow(one, other, &points, 21, 3).unwrap_or_default();
    let mut far: Vec<f64> = points
        .iter()
        .zip(&there)
        .filter(|(_, (_, found))| *found)
        .map(|(a, (b, _))| {
            let (x, y) = (b[0] - a[0], b[1] - a[1]);
            f64::from((x * x + y * y).sqrt())
        })
        .collect();
    if far.len() >= 8 { median(&mut far, true) } else { 0.0 }
}
