//! Who is who between one look at a video and the next: the part of `backend/stage/dance_watch.py` that needs no model and no
//! `OpenCV`, which `group_watch.py` runs for a group. Boxes are x0 y0 x1 y1 in pixels.

use crate::series::{py_max, py_min};

/// Looks after which somebody who comes back is somebody new.
const LOST: usize = 15;

fn shared([a0, a1, a2, a3]: [f64; 4], [b0, b1, b2, b3]: [f64; 4]) -> f64 {
    py_max(0.0, py_min(a2, b2) - py_max(a0, b0)) * py_max(0.0, py_min(a3, b3) - py_max(a1, b1))
}

fn area([a0, a1, a2, a3]: [f64; 4]) -> f64 {
    (a2 - a0) * (a3 - a1)
}

/// What share of the smaller one lies in the other.
#[must_use]
pub fn overlap(a: [f64; 4], b: [f64; 4]) -> f64 {
    shared(a, b) / py_max(1e-6, py_min(area(a), area(b)))
}

/// How much two boxes are the same, each a third larger all around, so that somebody who jumps aside is still near.
#[must_use]
pub fn near(a: [f64; 4], b: [f64; 4]) -> f64 {
    let wider = |[x0, y0, x1, y1]: [f64; 4]| {
        let (w, h) = ((x1 - x0) * 0.3, (y1 - y0) * 0.3);
        [x0 - w, y0 - h, x1 + w, y1 + h]
    };
    let (a, b) = (wider(a), wider(b));
    let both = shared(a, b);
    both / py_max(1e-6, area(a) + area(b) - both)
}

fn at<T: Copy + Default>(of: &[T], i: usize) -> T {
    of.get(i).copied().unwrap_or_default()
}

fn put<T>(of: &mut [T], i: usize, value: T) {
    if let Some(place) = of.get_mut(i) {
        *place = value;
    }
}

fn add(of: &mut [f64], i: usize, more: f64) {
    if let Some(place) = of.get_mut(i) {
        *place += more;
    }
}

/// Who of the rows goes with whom of the columns so that they are worth most together (the Hungarian way); nobody for nothing.
/// `worth` has `columns` numbers in every row.
fn pairs(worth: &[f64], rows: usize, columns: usize) -> Vec<(usize, usize)> {
    if worth.is_empty() {
        return Vec::new();
    }
    if rows > columns {
        let turned: Vec<f64> = (0..columns).flat_map(|c| worth.iter().skip(c).step_by(columns).copied()).collect();
        return pairs(&turned, columns, rows).into_iter().map(|(c, r)| (r, c)).collect();
    }
    let (n, m) = (rows, columns);
    let of_row = |r: usize, c: usize| at(worth, r.saturating_mul(columns).saturating_add(c));
    let (mut u, mut v) = (vec![0.0; n.saturating_add(1)], vec![0.0; m.saturating_add(1)]);
    let (mut of, mut way) = (vec![0_usize; m.saturating_add(1)], vec![0_usize; m.saturating_add(1)]);
    for i in 1..=n {
        put(&mut of, 0, i);
        let mut j = 0;
        let (mut least, mut done) = (vec![f64::INFINITY; m.saturating_add(1)], vec![false; m.saturating_add(1)]);
        while at(&of, j) != 0 {
            put(&mut done, j, true);
            let row = at(&of, j);
            for k in 1..=m {
                let cost = -of_row(row.saturating_sub(1), k.saturating_sub(1)) - at(&u, row) - at(&v, k);
                if !at(&done, k) && cost < at(&least, k) {
                    put(&mut least, k, cost);
                    put(&mut way, k, j);
                }
            }
            // the first of the least, of those that are not done
            let mut next = 0;
            let mut step = f64::INFINITY;
            for k in 0..=m {
                if !at(&done, k) && at(&least, k) < step {
                    (next, step) = (k, at(&least, k));
                }
            }
            for k in 0..=m {
                if at(&done, k) {
                    let row = at(&of, k);
                    add(&mut u, row, step);
                    add(&mut v, k, -step);
                } else {
                    add(&mut least, k, -step);
                }
            }
            j = next;
        }
        while j != 0 {
            let from = at(&way, j);
            let moved = at(&of, from);
            put(&mut of, j, moved);
            j = from;
        }
    }
    (1..=m)
        .filter_map(|j| {
            let row = at(&of, j).checked_sub(1)?;
            (of_row(row, j.saturating_sub(1)) > 0.0).then(|| (row, j.saturating_sub(1)))
        })
        .collect()
}

fn centre([x0, y0, x1, y1]: [f64; 4]) -> [f64; 2] {
    [(x0 + x1) / 2.0, (y0 + y1) / 2.0]
}

/// `a @ b` of two numbers each, as BLAS adds them: the second product fused with the sum.
pub(crate) fn dot2([a, b]: [f64; 2], [c, d]: [f64; 2]) -> f64 {
    b.mul_add(d, a * c)
}

/// `np.linalg.norm` of a line of two.
pub(crate) fn long2(v: [f64; 2]) -> f64 {
    dot2(v, v).sqrt()
}

/// `worn @ worn`, of two `float32` lines.
#[must_use]
pub fn alike(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).fold(0.0, |sum, (a, b)| a.mul_add(*b, sum))
}

/// One person's way through the looks. A small Kalman filter guesses the next box; who was hidden for a while is guessed anew from
/// where they were seen before and after, not from where the filter had drifted to.
#[derive(Debug)]
pub struct Track {
    /// The looks at which they were seen, rising.
    pub at: Vec<usize>,
    pub boxes: Vec<[f64; 4]>,
    /// What they wear.
    pub worn: Vec<f32>,
    /// Place and speed; how unsure both are: xx, xv, vv.
    x: [f64; 4],
    v: [f64; 4],
    p: [f64; 3],
}

impl Track {
    fn new(i: usize, found: [f64; 4], worn: &[f32]) -> Self {
        Self { at: vec![i], boxes: vec![found], worn: worn.to_vec(), x: found, v: [0.0; 4], p: [1.0, 0.0, 1.0] }
    }

    fn on(&mut self) {
        let [a, b, c] = self.p;
        self.x.iter_mut().zip(self.v).for_each(|(x, v)| *x += v);
        self.p = [a + 2.0 * b + c + 0.05, b + c, c + 0.05];
    }

    fn seen(&mut self, found: [f64; 4]) {
        let [a, b, c] = self.p;
        let (k, l) = (a / (a + 0.2), b / (a + 0.2));
        for ((x, v), found) in self.x.iter_mut().zip(self.v.iter_mut()).zip(found) {
            let off = found - *x;
            *x += k * off;
            *v += l * off;
        }
        self.p = [(1.0 - k) * a, (1.0 - k) * b, c - l * b];
    }

    fn last(&self) -> (usize, [f64; 4]) {
        (self.at.last().copied().unwrap_or_default(), self.boxes.last().copied().unwrap_or_default())
    }

    fn guess(&self, i: usize) -> [f64; 4] {
        let since = i.saturating_sub(self.last().0) as f64;
        let mut out = self.x;
        out.iter_mut().zip(self.v).for_each(|(x, v)| *x += v * since);
        out
    }

    /// Whether this lies where they were going, -1 to 1.
    fn way(&self, found: [f64; 4]) -> f64 {
        let back = self.boxes.get(self.boxes.len().saturating_sub(4)).copied().unwrap_or_default();
        let (from, last, to) = (centre(back), centre(self.last().1), centre(found));
        let (went, goes) = ([last[0] - from[0], last[1] - from[1]], [to[0] - last[0], to[1] - last[1]]);
        let far = long2(went) * long2(goes);
        let tall = 0.05 * (found[3] - found[1]);
        if far > tall * tall { dot2(went, goes) / far } else { 0.0 }
    }

    fn worth(&self, found: [f64; 4], worn: &[f32], place: [f64; 4]) -> f64 {
        let close = near(place, found);
        let last = self.last().1;
        let ratio = (found[3] - found[1]) / py_max(1.0, last[3] - last[1]);
        if close < 0.12 || !(ratio > 0.55 && ratio < 1.8) {
            return 0.0;
        }
        py_max(0.0, close + 0.2 * self.way(found) + 0.8 * f64::from(alike(&self.worn, worn)) - 0.6)
    }

    fn add(&mut self, i: usize, found: [f64; 4], worn: &[f32], alone: bool) {
        let (before, last) = self.last();
        let gap = i.saturating_sub(before);
        for n in 1..=gap {
            self.on();
            let mut between = last;
            between.iter_mut().zip(found).for_each(|(a, b)| *a += (b - *a) * n as f64 / gap as f64);
            self.seen(between);
        }
        self.at.push(i);
        self.boxes.push(found);
        // two in one box wear the colours of both
        if alone {
            self.worn.iter_mut().zip(worn).for_each(|(mine, new)| *mine = *mine * 0.9 + new * 0.1);
        }
    }
}

/// One look: the boxes of the people, and what each of them wears.
pub type Seen<'a> = (&'a [[f64; 4]], &'a [Vec<f32>]);

/// Everybody's way through the looks: first by where they should be by now, then by where they were
/// last seen.
#[must_use]
pub fn follow(looks: &[Seen<'_>]) -> Vec<Track> {
    let mut tracks: Vec<Track> = Vec::new();
    for (i, &(boxes, worn)) in looks.iter().enumerate() {
        let mut left: Vec<usize> = (0..boxes.len()).collect();
        let mut open: Vec<usize> =
            (0..tracks.len()).filter(|&t| tracks.get(t).is_some_and(|t| i.saturating_sub(t.last().0) <= LOST)).collect();
        for by_guess in [true, false] {
            let mut worth = Vec::with_capacity(open.len().saturating_mul(left.len()));
            for track in open.iter().filter_map(|&t| tracks.get(t)) {
                let place = if by_guess { track.guess(i) } else { track.last().1 };
                worth.extend(left.iter().map(|&n| track.worth(at(boxes, n), worn.get(n).map_or(&[], Vec::as_slice), place)));
            }
            let taken: Vec<(usize, usize)> =
                pairs(&worth, open.len(), left.len()).into_iter().map(|(k, c)| (at(&open, k), at(&left, c))).collect();
            for &(t, n) in &taken {
                let found = at(boxes, n);
                let alone = boxes.iter().enumerate().filter(|(m, _)| *m != n).all(|(_, &b)| overlap(found, b) < 0.2);
                if let Some(track) = tracks.get_mut(t) {
                    track.add(i, found, worn.get(n).map_or(&[], Vec::as_slice), alone);
                }
            }
            open.retain(|t| !taken.iter().any(|(taken, _)| taken == t));
            left.retain(|n| !taken.iter().any(|(_, taken)| taken == n));
        }
        tracks.extend(left.into_iter().map(|n| Track::new(i, at(boxes, n), worn.get(n).map_or(&[], Vec::as_slice))));
    }
    tracks
}
