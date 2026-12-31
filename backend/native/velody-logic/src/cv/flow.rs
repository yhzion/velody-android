//! `cv2.calcOpticalFlowPyrLK`: where points of one picture are in the next, after Lucas and Kanade, from small pictures to large
//! ones. The sums are those of OpenCV's four lanes of `float32`, so that the last bits are too.

use super::{Gray, floor, mirrored, whole};

/// Rounds at most, and the step after which nothing is gained any more.
const ROUNDS: usize = 30;
const STILL: f64 = 0.01;
/// A window in which less than this can be told apart is a bare wall.
const BARE: f32 = 1e-4;
const SCALE: f32 = 1.0 / 1_048_576.0;

/// Numbers with a margin all around, line by line.
struct Field {
    stride: usize,
    margin: usize,
    cells: Vec<i32>,
}

impl Field {
    /// The picture, mirrored in its margin.
    fn of(gray: &Gray, margin: usize) -> Self {
        let from = isize::try_from(margin).unwrap_or(0).saturating_neg();
        let beyond = |size: usize| (from..0).chain((0_isize..).skip(size).take(margin)).map(move |at| mirrored(at, size));
        let columns: Vec<usize> = beyond(gray.wide).collect();
        let (left, right) = columns.split_at(margin);
        let stride = gray.wide.saturating_add(margin.saturating_mul(2));
        let mut cells = Vec::with_capacity(stride.saturating_mul(gray.high.saturating_add(margin.saturating_mul(2))));
        let lines: Vec<usize> = beyond(gray.high).collect();
        let (above, below) = lines.split_at(margin);
        for &y in above.iter().chain(&(0..gray.high).collect::<Vec<_>>()).chain(below) {
            let row = gray.row(y);
            let at = |&x: &usize| row.get(x).map_or(0, |&[v]| i32::from(v));
            cells.extend(left.iter().map(at));
            cells.extend(row.iter().map(|&[v]| i32::from(v)));
            cells.extend(right.iter().map(at));
        }
        Self { stride, margin, cells }
    }

    /// How the picture slopes to the right and down (`calcScharrDeriv`); nothing is known of that in the margin.
    fn slopes(&self) -> (Self, Self) {
        let flat = || Self { stride: self.stride, margin: self.margin, cells: vec![0; self.cells.len()] };
        let (mut across, mut down) = (flat(), flat());
        let row = |y: usize| {
            let from = y.saturating_mul(self.stride);
            self.cells.get(from..from.saturating_add(self.stride)).unwrap_or_default()
        };
        let inner = self.margin..self.stride.saturating_sub(self.margin);
        let around = inner.start.saturating_sub(1)..inner.end.saturating_add(1);
        let high = self.cells.len().checked_div(self.stride).unwrap_or(0).saturating_sub(self.margin);
        let (mut smooth, mut steep) = (Vec::with_capacity(self.stride), Vec::with_capacity(self.stride));
        let targets = across.cells.chunks_exact_mut(self.stride).zip(down.cells.chunks_exact_mut(self.stride));
        for (y, (across, down)) in targets.enumerate().take(high).skip(self.margin) {
            let sides = row(y.saturating_sub(1)).iter().zip(row(y)).zip(row(y.saturating_add(1)));
            smooth.clear();
            steep.clear();
            for ((a, m), b) in sides {
                smooth.push(a.wrapping_add(*b).wrapping_mul(3).wrapping_add(m.wrapping_mul(10)));
                steep.push(b.wrapping_sub(*a));
            }
            let (smooth, steep) = (smooth.get(around.clone()).unwrap_or_default(), steep.get(around.clone()).unwrap_or_default());
            for (to, [l, _, r]) in across.get_mut(inner.clone()).unwrap_or_default().iter_mut().zip(smooth.array_windows()) {
                *to = r.wrapping_sub(*l);
            }
            for (to, [l, m, r]) in down.get_mut(inner.clone()).unwrap_or_default().iter_mut().zip(steep.array_windows()) {
                *to = l.wrapping_add(*r).wrapping_mul(3).wrapping_add(m.wrapping_mul(10));
            }
        }
        (across, down)
    }

    /// The square of `side` at a place that lies between four pixels, weighed by `parts`, `shift` bits less.
    fn square(&self, [x, y]: [isize; 2], side: usize, [a, b, c, d]: [i32; 4], shift: u32, out: &mut Vec<i32>) {
        let place = |at: isize| usize::try_from(at.saturating_add_unsigned(self.margin)).unwrap_or(0);
        let (left, top) = (place(x), place(y));
        let line = |n: usize| {
            let from = top.saturating_add(n).saturating_mul(self.stride).saturating_add(left);
            self.cells.get(from..from.saturating_add(side).saturating_add(1)).unwrap_or_default()
        };
        let half = 1_i32 << shift.saturating_sub(1);
        out.clear();
        for n in 0..side {
            let (upper, lower) = (line(n), line(n.saturating_add(1)));
            for (upper, lower) in upper.array_windows::<2>().zip(lower.array_windows::<2>()) {
                let above = upper[0].wrapping_mul(a).wrapping_add(upper[1].wrapping_mul(b));
                let below = lower[0].wrapping_mul(c).wrapping_add(lower[1].wrapping_mul(d));
                out.push(above.wrapping_add(below).wrapping_add(half) >> shift);
            }
        }
    }
}

/// `cv2.pyrDown`.
fn halved(gray: &Gray) -> Option<Gray> {
    const BELL: [u32; 5] = [1, 4, 6, 4, 1];
    let half = |size: usize| size.saturating_add(1) >> 1;
    let (wide, high) = (half(gray.wide), half(gray.high));
    let around = |n: usize, size: usize| {
        let middle = isize::try_from(n.saturating_mul(2)).unwrap_or(isize::MAX);
        [-2_isize, -1, 0, 1, 2].map(|off| mirrored(middle.saturating_add(off), size))
    };
    let columns: Vec<[usize; 5]> = (0..wide).map(|x| around(x, gray.wide)).collect();
    let lines: Vec<Vec<u32>> = gray
        .rows()
        .map(|row| {
            let at = |x: usize| row.get(x).map_or(0, |&[v]| u32::from(v));
            columns.iter().map(|near| near.iter().zip(BELL).map(|(&x, part)| at(x).wrapping_mul(part)).sum()).collect()
        })
        .collect();
    let mut bytes = Vec::with_capacity(wide.saturating_mul(high));
    let mut sums = vec![0_u32; wide];
    for y in 0..high {
        sums.fill(128);
        for (y, part) in around(y, gray.high).into_iter().zip(BELL) {
            for (sum, v) in sums.iter_mut().zip(lines.get(y).into_iter().flatten()) {
                *sum = sum.wrapping_add(v.wrapping_mul(part));
            }
        }
        bytes.extend(sums.iter().map(|sum| u8::try_from(sum >> 8).unwrap_or(u8::MAX)));
    }
    Gray::new(wide, high, bytes)
}

/// One size of a picture, and how it slopes.
struct Level {
    size: (usize, usize),
    pixels: Field,
    across: Field,
    down: Field,
}

impl Level {
    fn new(gray: &Gray, margin: usize) -> Self {
        let pixels = Field::of(gray, margin);
        let (across, down) = pixels.slopes();
        Self { size: (gray.wide, gray.high), pixels, across, down }
    }

    /// The pixel at the upper left of a window, or nothing when it lies too far outside; and the weights of the four around it.
    fn corner(&self, [x, y]: [f32; 2], side: usize) -> Option<([isize; 2], [i32; 4])> {
        let ((left, _), (top, _)) = (floor(f64::from(x)), floor(f64::from(y)));
        let least = isize::try_from(side).unwrap_or(isize::MAX).saturating_neg();
        let inside = |at: isize, size: usize| at >= least && isize::try_from(size).is_ok_and(|size| at < size);
        if !inside(left, self.size.0) || !inside(top, self.size.1) {
            return None;
        }
        let (a, b) = (x - left as f32, y - top as f32);
        let part = |share: f32| whole(share * 16384.0);
        let (first, second, third) = (part((1.0 - a) * (1.0 - b)), part(a * (1.0 - b)), part((1.0 - a) * b));
        let rest = 16384_i32.wrapping_sub(first).wrapping_sub(second).wrapping_sub(third);
        Some(([left, top], [first, second, third, rest]))
    }
}

/// The sum of products over a window: whole eights in four lanes, each half after the other or, `folded`, both at once; what is
/// left of the lines one by one.
fn total(side: usize, a: &[i32], b: &[i32], folded: bool) -> f32 {
    let (mut lanes, mut rest) = ([0.0_f32; 4], 0.0_f32);
    for (a, b) in a.chunks_exact(side.max(1)).zip(b.chunks_exact(side.max(1))) {
        let ((a, last_a), (b, last_b)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
        for (a, b) in a.iter().zip(b) {
            let mut products = [0; 8];
            for ((product, a), b) in products.iter_mut().zip(a).zip(b) {
                *product = a.wrapping_mul(*b);
            }
            let (first, second) = products.split_at(4);
            for ((lane, first), second) in lanes.iter_mut().zip(first).zip(second) {
                if folded {
                    *lane += first.wrapping_add(*second) as f32;
                } else {
                    *lane = *lane + *first as f32 + *second as f32;
                }
            }
        }
        for (a, b) in last_a.iter().zip(last_b) {
            rest += a.wrapping_mul(*b) as f32;
        }
    }
    let [a, b, c, d] = lanes;
    (rest + ((a + c) + (b + d))) * SCALE
}

/// What is told of a point: where it is, and whether it was found.
pub type Seen = ([f32; 2], bool);

struct Window {
    side: usize,
    one: Vec<i32>,
    across: Vec<i32>,
    down: Vec<i32>,
    other: Vec<i32>,
}

impl Window {
    /// One size: `next` is where the point is thought to be, and better afterwards. Whether it could be looked for.
    fn follow(&mut self, level: &Level, into: &Field, [x, y]: [f32; 2], next: &mut [f32; 2]) -> bool {
        let half = self.side.saturating_sub(1) as f32 * 0.5;
        let Some((corner, parts)) = level.corner([x - half, y - half], self.side) else { return false };
        level.pixels.square(corner, self.side, parts, 9, &mut self.one);
        level.across.square(corner, self.side, parts, 14, &mut self.across);
        level.down.square(corner, self.side, parts, 14, &mut self.down);
        let sum = |a: &[i32], b: &[i32]| total(self.side, a, b, false);
        let (xx, xy, yy) = (sum(&self.across, &self.across), sum(&self.across, &self.down), sum(&self.down, &self.down));
        let whole = xx * yy - xy * xy;
        let cells = self.side.saturating_mul(self.side).saturating_mul(2) as f32;
        let least = (yy + xx - ((xx - yy) * (xx - yy) + 4.0 * xy * xy).sqrt()) / cells;
        if least < BARE || whole < f32::EPSILON {
            return false;
        }
        let over = 1.0 / whole;
        let mut at = [next[0] - half, next[1] - half];
        let mut before = [0.0_f32; 2];
        for round in 0..ROUNDS {
            let Some((corner, parts)) = level.corner(at, self.side) else { return false };
            into.square(corner, self.side, parts, 9, &mut self.other);
            for (other, one) in self.other.iter_mut().zip(&self.one) {
                *other = other.wrapping_sub(*one);
            }
            let [a, b] = [&self.across, &self.down].map(|slope| total(self.side, &self.other, slope, true));
            let step = [(xy * b - yy * a) * over, (xy * a - xx * b) * over];
            at = [at[0] + step[0], at[1] + step[1]];
            *next = [at[0] + half, at[1] + half];
            let [dx, dy] = step.map(f64::from);
            if dx * dx + dy * dy <= STILL * STILL {
                break;
            }
            // to and fro
            if round > 0 && f64::from((step[0] + before[0]).abs()) < STILL && f64::from((step[1] + before[1]).abs()) < STILL {
                *next = [next[0] - step[0] * 0.5, next[1] - step[1] * 0.5];
                break;
            }
            before = step;
        }
        true
    }
}

/// A picture that is ready to be compared: as it is, and halved a few times.
pub struct Sizes {
    side: usize,
    /// The largest first.
    levels: Vec<Level>,
}

impl Sizes {
    /// To look for points in windows of `side` by `side` pixels and in pictures halved `levels` times at most.
    #[must_use]
    pub fn new(gray: &Gray, side: usize, levels: usize) -> Self {
        let mut out = vec![Level::new(gray, side)];
        let mut last = halved(gray);
        for _ in 0..levels {
            let Some(gray) = last.filter(|gray| gray.wide > side && gray.high > side) else { break };
            out.push(Level::new(&gray, side));
            last = halved(&gray);
        }
        Self { side, levels: out }
    }
}

/// Where `points` of `one` are in `other`. Nothing for two pictures of different sizes.
#[must_use]
pub fn flow(one: &Sizes, other: &Sizes, points: &[[f32; 2]]) -> Option<Vec<Seen>> {
    let sizes = |of: &Sizes| of.levels.iter().map(|level| level.size).collect::<Vec<_>>();
    let side = one.side;
    if side != other.side || sizes(one) != sizes(other) {
        return None;
    }
    let mut out: Vec<Seen> = points.iter().map(|_| ([0.0; 2], true)).collect();
    let mut window = Window { side, one: Vec::new(), across: Vec::new(), down: Vec::new(), other: Vec::new() };
    let top = one.levels.len().saturating_sub(1);
    for (n, (level, into)) in one.levels.iter().zip(&other.levels).enumerate().rev() {
        let shrunk = 0.5_f32.powi(i32::try_from(n).unwrap_or(i32::MAX));
        for (point, (next, found)) in points.iter().zip(&mut out) {
            let point = point.map(|v| v * shrunk);
            *next = if n == top { point } else { next.map(|v| v * 2.0) };
            let seen = window.follow(level, &into.pixels, point, next);
            if n == 0 {
                let half = side.saturating_sub(1) as f32 * 0.5;
                *found = seen && level.corner([next[0] - half, next[1] - half], side).is_some();
            }
        }
    }
    Some(out)
}
