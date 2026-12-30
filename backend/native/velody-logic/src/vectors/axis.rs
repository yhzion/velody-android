//! The direction in which a region changes its colour most: `np.linalg.svd(slope, full_matrices=False)` of a 2 by 3 matrix.
//!
//! The sign of a singular vector is arbitrary, but it decides which end of a gradient is written first. LAPACK's `dgesdd`
//! takes an LQ factorization, a bidiagonal form and `dlasv2` for this shape; the same steps give the same sign here.

/// Fortran's `SIGN(a, b)`: the size of `a` with the sign of `b`.
fn signed(a: f64, b: f64) -> f64 {
    a.abs().copysign(b)
}

/// `dlarfg` for a vector of a head and its tail: the new head, the factor and the scaled tail of the reflector.
fn reflector<const N: usize>(head: f64, tail: [f64; N]) -> (f64, f64, [f64; N]) {
    let norm = tail.iter().fold(0.0_f64, |norm, x| norm.hypot(*x));
    if norm == 0.0 {
        return (head, 0.0, [0.0; N]);
    }
    let beta = -signed(head.hypot(norm), head);
    (beta, (beta - head) / beta, tail.map(|x| x / (head - beta)))
}

/// The left vector and the size of the larger singular value of `[[f, g], [0, h]]` (`dlasv2`). LAPACK puts the remaining
/// sign on the right vector, which nobody asks for here.
fn larger(f: f64, g: f64, h: f64) -> ([f64; 2], f64) {
    let swap = h.abs() > f.abs();
    let (ft, ht) = if swap { (h, f) } else { (f, h) };
    let (fa, ha, ga) = (ft.abs(), ht.abs(), g.abs());
    if ga == 0.0 {
        return (if swap { [0.0, 1.0] } else { [1.0, 0.0] }, fa);
    }
    if fa / ga < f64::EPSILON / 2.0 {
        return (if swap { [1.0, ft / g] } else { [1.0, ht / g] }, ga);
    }
    let d = fa - ha;
    let l = if d == fa { 1.0 } else { d / fa };
    let m = g / ft;
    let t = 2.0 - l;
    let mm = m * m;
    let s = (t * t + mm).sqrt();
    let r = if l == 0.0 { m.abs() } else { (l * l + mm).sqrt() };
    let a = 0.5 * (s + r);
    let t = if mm != 0.0 {
        (m / (s + t) + m / (r + l)) * (1.0 + a)
    } else if l == 0.0 {
        signed(2.0, ft) * signed(1.0, g)
    } else {
        g / signed(d, ft) + m / t
    };
    let long = (t * t + 4.0).sqrt();
    let (cos, sin) = (2.0 / long, t / long);
    (if swap { [sin, cos] } else { [(cos + sin * m) / a, (ht / ft) * sin / a] }, fa * a)
}
/// The first left singular vector of the slopes along x and y, and its singular value.
pub fn axis([along_x, along_y]: [[f64; 3]; 2]) -> ([f64; 2], f64) {
    // LQ: a reflector for every row, the first one also applied to the second row.
    let [a, b, c] = along_x;
    let (l00, tau, [v, w]) = reflector(a, [b, c]);
    let [d, e, f] = along_y;
    let shared = tau * (d + e * v + f * w);
    let (l10, e, f) = (d - shared, e - shared * v, f - shared * w);
    let (l11, _, _) = reflector(e, [f]);
    // The bidiagonal form of [[l00, 0], [l10, l11]]: one reflector from the left.
    let (d0, tau, [v]) = reflector(l00, [l10]);
    let shared = tau * v * l11;
    let (e0, d1) = (-shared, l11 - shared * v);
    // `dbdsqr` takes a tiny element off the diagonal for nothing.
    let tolerance = f64::EPSILON / 2.0 * (f64::EPSILON / 2.0).powf(-0.125).clamp(10.0, 100.0);
    let least = d0.abs().min(d1.abs() * (d0.abs() / (d0.abs() + e0.abs()))) / 2.0_f64.sqrt();
    let ([x, y], size) = if e0.abs() <= (tolerance * least).max(24.0 * f64::MIN_POSITIVE) {
        if d1.abs() > d0.abs() { ([0.0, 1.0], d1.abs()) } else { ([1.0, 0.0], d0.abs()) }
    } else {
        larger(d0, e0, d1)
    };
    let shared = tau * (x + v * y);
    ([x - shared, y - shared * v], size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_side_keeps_its_axis_and_equal_slopes_share_the_sign_of_lapack() {
        assert_eq!(axis([[-5.0, 6.0, 11.0], [0.0; 3]]).0, [1.0, 0.0]);
        assert_eq!(axis([[0.0; 3], [-0.5, -0.25, 1.0]]).0.map(f64::abs), [0.0, 1.0]);
        let ([x, y], size) = axis([[1.0, 2.0, 2.0], [2.0, 4.0, 4.0]]);
        assert!((x + 0.2_f64.sqrt()).abs() < 1e-15 && (y + 0.8_f64.sqrt()).abs() < 1e-15 && (size - 45.0_f64.sqrt()).abs() < 1e-14);
    }
}
