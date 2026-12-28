//! The camera. Pictures are measured from their middle, in shares of their height, x to the right and y down. A camera is a lens `f`
//! in the same unit, a turn `R` whose rows are its right, its down and its forward on the stage, and its place `C`.

use crate::series::{self, maximum, minimum};
use crate::skeleton;

pub use crate::series::{M3, V3};

/// A complex number: a point of the picture, or the movement of the background as a shift of the logarithm of the scale and a turn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Z {
    pub re: f64,
    pub im: f64,
}

impl Z {
    pub fn of([re, im]: [f64; 2]) -> Z {
        Z { re, im }
    }

    pub fn exp(self) -> Z {
        let long = self.re.exp();
        // as C does it: a real number stays one, also where it grows past every number
        if self.im == 0.0 {
            return Z { re: long, im: self.im };
        }
        let (sin, cos) = self.im.sin_cos();
        Z { re: long * cos, im: long * sin }
    }

    pub fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    pub fn scale(self, by: f64) -> Z {
        Z { re: self.re * by, im: self.im * by }
    }

    pub fn plus(self, other: Z) -> Z {
        Z { re: self.re + other.re, im: self.im + other.im }
    }

    pub fn minus(self, other: Z) -> Z {
        Z { re: self.re - other.re, im: self.im - other.im }
    }

    pub fn times(self, other: Z) -> Z {
        Z { re: self.re * other.re - self.im * other.im, im: self.re * other.im + self.im * other.re }
    }

    pub fn negated(self) -> Z {
        Z { re: -self.re, im: -self.im }
    }
}

/// Where a place of the stage is seen.
pub fn project(f: f64, r: &M3, c: V3, at: V3) -> [f64; 2] {
    let from = series::sub(at, c);
    let [x, y, z] = r.map(|row| series::dot(row, from)); // numpy's einsum, not its `@`
    let deep = maximum(z, 0.05);
    [x / deep * f, y / deep * f]
}

/// The direction on the stage in which a point of the picture is seen.
pub fn ray(f: f64, r: &M3, [x, y]: [f64; 2]) -> V3 {
    let seen = [x / f, y / f, 1.0];
    series::unit(series::transpose(*r).map(|column| series::dot(column, seen)))
}

/// Where a ray meets the floor; nan for one that hardly goes down.
pub fn floor(c: V3, d: V3) -> V3 {
    let down = d[1];
    if down < -0.02 {
        let steep = minimum(down, -0.02);
        [0, 1, 2].map(|i| pick(c, i) - pick(d, i) * c[1] / steep)
    } else {
        [f64::NAN; 3]
    }
}

fn pick(v: V3, i: usize) -> f64 {
    v.get(i).copied().unwrap_or(f64::NAN)
}

/// Lens and turn in every picture of a shot, from those in picture `g` and from how the background moves while the camera turns and
/// zooms. `g` is one of the pictures.
pub fn views(f: f64, r: M3, g: usize, moves: &[[f64; 4]]) -> (Vec<f64>, Vec<M3>) {
    if !moves.iter().flatten().any(|v| *v != 0.0) {
        return (vec![f; moves.len()], vec![r; moves.len()]);
    }
    let mut sum = 0.0;
    let logs: Vec<f64> = moves
        .iter()
        .map(|m| {
            sum += m[2];
            sum
        })
        .collect();
    let anchor = logs.get(g).copied().unwrap_or(f64::NAN);
    let lens: Vec<f64> = logs.iter().map(|log| f * (log - anchor).exp()).collect();
    let mut way: Vec<M3> = Vec::with_capacity(moves.len());
    for (m, &lens) in moves.iter().zip(&lens) {
        let next = match way.last() {
            None => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            Some(&last) => series::mul(skeleton::matrices([-m[1] / lens, m[0] / lens, m[3]]), last),
        };
        way.push(next);
    }
    let back = series::transpose(way.get(g).copied().unwrap_or([[f64::NAN; 3]; 3]));
    for turn in &mut way {
        *turn = series::mul(series::mul(*turn, back), r);
    }
    (lens, way)
}

/// `(s, b)`: a background point `z` stays at `z * exp(-s) - b`.
pub fn held(moves: &[[f64; 4]]) -> (Vec<Z>, Vec<Z>) {
    let (mut s, mut b) = (Z::default(), Z::default());
    moves
        .iter()
        .map(|m| {
            s = s.plus(Z { re: m[2], im: m[3] });
            b = b.plus(Z { re: m[0], im: m[1] }.times(s.negated().exp()));
            (s, b)
        })
        .unzip()
}
