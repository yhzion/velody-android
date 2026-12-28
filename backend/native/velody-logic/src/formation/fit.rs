//! The one camera that sees points of the floor where the picture shows them. Where numpy asks LAPACK, rotations of Jacobi's do the
//! same here: an eigenvector (up to its sign, which `start` settles) and a damped step of least squares, both unique.

use super::camera::{M3, V3, Z, held, project, views};
use crate::py::num;
use crate::series::{self, median, py_max};
use crate::skeleton;

/// Share of the picture's height by which a camera may miss its points.
const MISFIT: f64 = 0.012;

/// Eigenvalues of a symmetric matrix and, as the columns of the second, their vectors of length 1.
#[expect(clippy::indexing_slicing, reason = "p, q and r run below N, the length of every row and column")]
fn eigen<const N: usize>(mut a: [[f64; N]; N]) -> ([f64; N], [[f64; N]; N]) {
    let mut v = [[0.0; N]; N];
    v.iter_mut().enumerate().for_each(|(i, row)| row[i] = 1.0); // i < N
    for sweep in 0..60 {
        if (0..N).all(|p| (p.saturating_add(1)..N).all(|q| a[p][q] == 0.0)) {
            break;
        }
        for p in 0..N {
            for q in p.saturating_add(1)..N {
                let off = a[p][q];
                let small = 100.0 * off.abs();
                if sweep > 3 && a[p][p].abs() + small == a[p][p].abs() && a[q][q].abs() + small == a[q][q].abs() {
                    (a[p][q], a[q][p]) = (0.0, 0.0);
                    continue;
                }
                if off == 0.0 {
                    continue;
                }
                let theta = (a[q][q] - a[p][p]) / (2.0 * off);
                let t = theta.signum() / (theta.abs() + theta.hypot(1.0));
                let c = 1.0 / t.hypot(1.0);
                let s = t * c;
                a[p][p] -= t * off;
                a[q][q] += t * off;
                (a[p][q], a[q][p]) = (0.0, 0.0);
                for r in (0..N).filter(|r| *r != p && *r != q) {
                    let (x, y) = (a[r][p], a[r][q]);
                    (a[r][p], a[r][q]) = (c * x - s * y, s * x + c * y);
                    (a[p][r], a[q][r]) = (a[r][p], a[r][q]);
                }
                for row in &mut v {
                    let (x, y) = (row[p], row[q]);
                    (row[p], row[q]) = (c * x - s * y, s * x + c * y);
                }
            }
        }
    }
    let mut values = [0.0; N];
    values.iter_mut().enumerate().for_each(|(i, value)| *value = a[i][i]);
    (values, v)
}

/// The shortest answer of least squares to `a x = b` for a symmetric `a`, as `np.linalg.lstsq` cuts off what is as good as nothing.
fn solve<const N: usize>(a: [[f64; N]; N], b: [f64; N]) -> [f64; N] {
    let (values, vectors) = eigen(a);
    let cut = f64::EPSILON * N as f64 * values.iter().fold(0.0, |most: f64, w| most.max(w.abs()));
    let columns = columns_of(vectors);
    let mut x = [0.0; N];
    for (w, v) in values.into_iter().zip(columns) {
        if w.abs() > cut {
            let part = series::dot(v, b) / w;
            x.iter_mut().zip(v).for_each(|(x, v)| *x += v * part);
        }
    }
    x
}

fn columns_of<const N: usize>(columns: [[f64; N]; N]) -> [[f64; N]; N] {
    let mut out = [[0.0; N]; N];
    for (c, out) in out.iter_mut().enumerate() {
        for (row, v) in columns.iter().zip(out.iter_mut()) {
            *v = row.get(c).copied().unwrap_or(f64::NAN);
        }
    }
    out
}

/// Takes points so that their middle is nothing and they spread by 1: the matrix and its inverse.
fn even(v: &[[f64; 2]]) -> (M3, M3) {
    let all: Vec<f64> = v.iter().flatten().copied().collect();
    let mean = series::mean(&all);
    let squares: Vec<f64> = all.iter().map(|x| (x - mean) * (x - mean)).collect();
    let s = 1.0 / py_max(1e-9, series::mean(&squares).sqrt());
    let [x, y] = [0, 1].map(|c| series::mean(&series::column(v, c)));
    let back = 1.0 / s;
    ([[s, 0.0, -s * x], [0.0, s, -s * y], [0.0, 0.0, 1.0]], [[back, 0.0, -(-s * x * back)], [0.0, back, -(-s * y * back)], [0.0, 0.0, 1.0]])
}

/// The homography that takes `a` to `b`, up to sign and scale.
pub fn homography(a: &[[f64; 2]], b: &[[f64; 2]]) -> M3 {
    let ((one, _), (two, undo)) = (even(a), even(b));
    let mut square = [[0.0; 9]; 9];
    for (&[ax, ay], &[bx, by]) in a.iter().zip(b) {
        let [p0, p1, p2] = series::apply(one, [ax, ay, 1.0]);
        let [q0, q1, _] = series::apply(two, [bx, by, 1.0]);
        for row in [[-p0, -p1, -p2, 0.0, 0.0, 0.0, p0 * q0, p1 * q0, p2 * q0], [0.0, 0.0, 0.0, -p0, -p1, -p2, p0 * q1, p1 * q1, p2 * q1]] {
            for (line, x) in square.iter_mut().zip(row) {
                line.iter_mut().zip(row).for_each(|(sum, y)| *sum += x * y);
            }
        }
    }
    let (values, vectors) = eigen(square);
    let least = values
        .iter()
        .zip(columns_of(vectors))
        .fold(None, |best: Option<(f64, [f64; 9])>, (&w, v)| if best.is_none_or(|(low, _)| w < low) { Some((w, v)) } else { best });
    let [a, b, c, d, e, f, g, h, i] = least.map_or([f64::NAN; 9], |(_, v)| v);
    series::mul(series::mul(undo, [[a, b, c], [d, e, f], [g, h, i]]), one)
}

/// A lens, a turn and a place.
#[derive(Clone, Copy, Debug)]
pub struct Seeing {
    pub f: f64,
    pub r: M3,
    pub c: V3,
}

/// Misses of the points, x and y after each other.
fn misses(at: &[V3], p: &[[f64; 2]], seen: impl Fn(usize, V3) -> [f64; 2]) -> Vec<f64> {
    at.iter().zip(p).enumerate().flat_map(|(i, (&at, &p))| series::sub(seen(i, at), p)).collect()
}

fn squared(e: &[f64]) -> f64 {
    e.iter().fold(0.0, |sum, x| sum + x * x)
}

/// The camera that sees the floor so. Seen in a mirror it comes out below the floor.
pub fn start(h: M3, at: &[V3], p: &[[f64; 2]]) -> Seeing {
    let long = squared(h.as_flattened()).sqrt();
    let h = h.map(|row| row.map(|x| x / long));
    let [[a, b, _], [c, d, _], [e, k, _]] = h;
    // the two directions of the floor are as long as each other and at right angles; that tells the lens
    let one = [a * b + c * d, a * a + c * c - b * b - d * d];
    let two = [e * k, e * e - k * k];
    let square = -series::dot(one, two) / py_max(series::dot(one, one), 1e-12);
    let guess = (0.0025 < square && square < 11.0).then(|| square.powf(-0.5));
    let mut best: Option<(f64, Seeing)> = None;
    for f in [1.0, 2.0, 4.0].into_iter().chain(guess) {
        let mut m = [h[0].map(|x| x / f), h[1].map(|x| x / f), h[2]];
        let [x, z, _] = series::transpose(m);
        let grow = 2.0 / py_max(1e-9, series::norm(x) + series::norm(z));
        m = m.map(|row| row.map(|x| x * grow));
        let depth: Vec<f64> = at.iter().map(|at| series::dot([at[0], at[2]], [m[2][0], m[2][1]]) + m[2][2]).collect();
        if series::mean(&depth) < 0.0 {
            m = m.map(|row| row.map(|x| -x));
        }
        let [first, second, shift] = series::transpose(m);
        let x = series::unit(first);
        let z = series::unit(series::sub(second, series::scale(x, series::dot(x, second))));
        let r = series::columns(x, series::cross(z, x), z);
        let c = series::apply(series::transpose(r), shift).map(|x| -x);
        let off: Vec<f64> = misses(at, p, |_, at| project(f, &r, c, at)).iter().map(|x| x * x).collect();
        let off = series::sum(&off);
        if best.is_none_or(|(least, _)| off < least) {
            best = Some((off, Seeing { f, r, c }));
        }
    }
    best.map_or(Seeing { f: f64::NAN, r: h, c: [f64::NAN; 3] }, |(_, seeing)| seeing)
}

/// Levenberg and Marquardt's way to the least squares of `error`.
fn refined(from: Seeing, error: impl Fn(&Seeing) -> Vec<f64>) -> Seeing {
    let made = |p: [f64; 7]| Seeing {
        f: from.f * series::clip(p[0], -3.0, 3.0).exp(),
        r: series::mul(skeleton::matrices([p[1], p[2], p[3]]), from.r),
        c: series::add(from.c, [p[4], p[5], p[6]]),
    };
    let (mut p, mut damp, h) = ([0.0; 7], 1e-3, 1e-5);
    let mut e = error(&made(p));
    for _ in 0..40 {
        let slopes: [Vec<f64>; 7] = std::array::from_fn(|k| {
            let mut near = p;
            near.iter_mut().skip(k).take(1).for_each(|x| *x += h);
            let mut there = error(&made(near));
            there.iter_mut().zip(&e).for_each(|(there, here)| *there = (*there - here) / h);
            there
        });
        let along = |a: &[f64], b: &[f64]| a.iter().zip(b).fold(0.0, |sum, (x, y)| sum + x * y);
        let mut square: [[f64; 7]; 7] = std::array::from_fn(|i| {
            std::array::from_fn(|j| match (slopes.get(i), slopes.get(j)) {
                (Some(a), Some(b)) => along(a, b),
                _ => f64::NAN,
            })
        });
        for (i, row) in square.iter_mut().enumerate() {
            row.iter_mut().skip(i).take(1).for_each(|x| *x += damp * (*x + 1e-9));
        }
        let downhill: [f64; 7] = std::array::from_fn(|i| slopes.get(i).map_or(f64::NAN, |a| -along(a, &e)));
        let step = solve(square, downhill);
        let next = series::add(p, step);
        let new = error(&made(next));
        let (before, after) = (squared(&e), squared(&new));
        if after < before {
            let done = before - after <= 1e-7 * before;
            (p, e, damp) = (next, new, damp * 0.3);
            if done {
                break;
            }
        } else {
            damp *= 5.0;
            if damp > 1e8 {
                break;
            }
        }
    }
    made(p)
}

/// The camera of a shot: the picture `g` it was reckoned for and what it saw there.
#[derive(Clone, Copy, Debug)]
pub struct Fit {
    pub g: usize,
    pub seeing: Seeing,
    pub rms: f64,
    /// How many marks it explains.
    pub count: usize,
}

/// The standard deviation of floor places across the line they lie closest to.
fn breadth(at: &[V3]) -> f64 {
    let flat: Vec<[f64; 2]> = at.iter().map(|at| [at[0], at[2]]).collect();
    let [x, y] = [0, 1].map(|c| series::mean(&series::column(&flat, c)));
    let flat: Vec<[f64; 2]> = flat.iter().map(|p| series::sub(*p, [x, y])).collect();
    let [a, b, c] = flat.iter().fold([0.0; 3], |[a, b, c], &[x, y]| [a + x * x, b + x * y, c + y * y]);
    let (sin, cos) = (0.5 * (2.0 * b).atan2(a - c)).sin_cos();
    let across: f64 = flat.iter().map(|&[x, y]| (cos * y - sin * x) * (cos * y - sin * x)).sum();
    (across / flat.len() as f64).sqrt()
}

/// The one camera that sees floor points `at` as `p` in the pictures `row` of a shot, or why there is none. `p`, `at` and `row` are
/// as long as each other, every row is a picture of `moves`, and `least` is 2 or more.
pub fn fitted(p: &[[f64; 2]], at: &[V3], row: &[usize], moves: &[[f64; 4]], least: usize) -> Result<Fit, &'static str> {
    if p.len() < least {
        return Err("few_points");
    }
    if breadth(at) < 0.12 {
        return Err("flat_points"); // all on a line: any elevation would do
    }
    let mut rows: Vec<f64> = row.iter().map(|&r| r as f64).collect();
    let g = num::trunc(median(&mut rows)).ok().and_then(|g| usize::try_from(g).ok()).unwrap_or(0);
    let (s, b) = held(moves);
    let of = |v: &[Z], i: usize| v.get(i).copied().unwrap_or(Z { re: f64::NAN, im: f64::NAN });
    let still: Vec<[f64; 2]> = p
        .iter()
        .zip(row)
        .map(|(&p, &r)| {
            let z = Z::of(p).times(of(&s, r).negated().exp()).minus(of(&b, r)).plus(of(&b, g)).times(of(&s, g).exp());
            [z.re, z.im]
        })
        .collect();
    let mut keep = vec![true; p.len()];
    let mut off = Vec::new();
    let mut seeing = Seeing { f: f64::NAN, r: [[f64::NAN; 3]; 3], c: [f64::NAN; 3] };
    for _ in 0..3 {
        let flat: Vec<[f64; 2]> = kept(at, &keep).iter().map(|at| [at[0], at[2]]).collect();
        let (seen_at, seen_as) = (kept(at, &keep), kept(&still, &keep));
        seeing = start(homography(&flat, &seen_as), &seen_at, &seen_as);
        if seeing.c[1] < 0.0 {
            return Err("mirrored");
        }
        let error = |at: &[V3], p: &[[f64; 2]], row: &[usize], seeing: &Seeing| {
            let (lens, turn) = views(seeing.f, seeing.r, g, moves);
            misses(at, p, |i, at| match row.get(i).and_then(|&r| Some((lens.get(r)?, turn.get(r)?))) {
                Some((&f, r)) => project(f, r, seeing.c, at),
                None => [f64::NAN; 2],
            })
        };
        let (kept_p, kept_row) = (kept(p, &keep), kept(row, &keep));
        seeing = refined(seeing, |seeing| error(&seen_at, &kept_p, &kept_row, seeing));
        off = error(at, p, row, &seeing).as_chunks::<2>().0.iter().map(|&miss| series::norm(miss)).collect();
        let mut sorted = off.clone();
        let bound = py_max(3.0 * median(&mut sorted), MISFIT / 2.0);
        let good: Vec<bool> = off.iter().map(|off| *off <= bound).collect();
        let count = good.iter().filter(|g| **g).count();
        if (count as f64) < py_max(least as f64, 0.7 * p.len() as f64) {
            return Err("camera_residual");
        }
        let same = good == keep;
        keep = good;
        if same {
            break;
        }
    }
    let squares: Vec<f64> = kept(&off, &keep).iter().map(|x| x * x).collect();
    let rms = series::mean(&squares).sqrt();
    if !rms.is_finite() || rms > MISFIT {
        return Err("camera_residual");
    }
    if !(0.3..=20.0).contains(&seeing.f) || seeing.c[1] < 0.05 {
        return Err("camera_lens");
    }
    Ok(Fit { g, seeing, rms, count: squares.len() })
}

fn kept<T: Copy>(of: &[T], keep: &[bool]) -> Vec<T> {
    of.iter().zip(keep).filter(|(_, keep)| **keep).map(|(v, _)| *v).collect()
}
