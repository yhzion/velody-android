//! `round_shape` of `tools/stage/vectors/tracer.py`: a sun or a moon behind something is still a disc.

/// Centre and radius.
pub type Disc = [f64; 3];

const TRIES: usize = 400;

/// `np.random.default_rng(0)`: PCG64 as its seed sequence starts it, drawn from in halves of 64 bits.
struct Draws {
    state: u128,
    half: Option<u32>,
}

impl Draws {
    const STEP: u128 = 0x2360_ED05_1FC6_5DA4_4385_DF64_9FCC_F645;
    const INC: u128 = 87_136_372_517_582_989_555_478_159_403_783_844_777;

    fn new() -> Self {
        Self { state: 35_399_562_948_360_463_058_890_781_895_381_311_971, half: None }
    }

    fn next(&mut self) -> u32 {
        if let Some(half) = self.half.take() {
            return half;
        }
        self.state = self.state.wrapping_mul(Self::STEP).wrapping_add(Self::INC);
        let bytes = self.state.to_le_bytes();
        let (low, high) = bytes.split_at(8);
        let word = |b: &[u8]| b.iter().rev().fold(0_u64, |n, &b| n << 8 | u64::from(b));
        let turn = bytes.last().map_or(0, |b| u32::from(b >> 2));
        let [a, b, c, d, e, f, g, h] = (word(high) ^ word(low)).rotate_right(turn).to_le_bytes();
        self.half = Some(u32::from_le_bytes([e, f, g, h]));
        u32::from_le_bytes([a, b, c, d])
    }

    /// `integers(0, bound)` for a bound that fits 32 bits (Lemire).
    fn below(&mut self, bound: u32) -> usize {
        if bound <= 1 {
            return 0;
        }
        let reject = bound.wrapping_neg().checked_rem(bound).unwrap_or(0);
        loop {
            let [a, b, c, d, high @ ..] = u64::from(self.next()).wrapping_mul(u64::from(bound)).to_le_bytes();
            if u32::from_le_bytes([a, b, c, d]) >= reject {
                return usize::try_from(u32::from_le_bytes(high)).unwrap_or(0);
            }
        }
    }
}

/// `np.linalg.lstsq` of `[2x, 2y, 1] @ s = x * x + y * y`, the smallest solution where the points do not decide one.
fn circle(points: &[[f64; 2]]) -> [f64; 3] {
    let mut columns: [Vec<f64>; 3] =
        [points.iter().map(|p| 2.0 * p[0]).collect(), points.iter().map(|p| 2.0 * p[1]).collect(), vec![1.0; points.len()]];
    let mut turn = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).fold(0.0, |sum, (a, b)| sum + a * b);
    // One-sided Jacobi: the columns are turned until they stand upright on each other.
    for _ in 0..60 {
        let mut settled = true;
        for skip in 0..3_usize {
            let [p, q] = match skip {
                0 => [0, 1],
                1 => [0, 2],
                _ => [1, 2],
            };
            let Ok([left, right]) = columns.get_disjoint_mut([p, q]) else { continue };
            let (a, b, c) = (dot(left, left), dot(right, right), dot(left, right));
            if c.abs() <= 1e-16 * (a * b).sqrt() || c == 0.0 {
                continue;
            }
            settled = false;
            let zeta = (b - a) / (2.0 * c);
            let t = 1.0_f64.copysign(zeta) / (zeta.abs() + (1.0 + zeta * zeta).sqrt());
            let cos = 1.0 / (1.0 + t * t).sqrt();
            let sin = cos * t;
            let mix = |left: &mut [f64], right: &mut [f64]| {
                for (x, y) in left.iter_mut().zip(right) {
                    (*x, *y) = (cos * *x - sin * *y, sin * *x + cos * *y);
                }
            };
            mix(left, right);
            if let Ok([left, right]) = turn.get_disjoint_mut([p, q]) {
                mix(left, right);
            }
        }
        if settled {
            break;
        }
    }
    let sizes = [0, 1, 2].map(|i: usize| columns.get(i).map_or(0.0, |c| dot(c, c).sqrt()));
    let least = sizes.iter().fold(0.0_f64, |high, s| high.max(*s)) * f64::EPSILON * points.len().max(3) as f64;
    let wanted: Vec<f64> = points.iter().map(|p| p[0] * p[0] + p[1] * p[1]).collect();
    let mut out = [0.0; 3];
    for ((column, size), row) in columns.iter().zip(sizes).zip(turn) {
        if size > least {
            let share = dot(column, &wanted) / (size * size);
            out.iter_mut().zip(row).for_each(|(out, v)| *out += share * v);
        }
    }
    out
}

/// The disc an outline belongs to, when enough of the visible outline says so. `inside` are the pixels of the shape.
pub fn disc(outline: &[[i32; 2]], inside: impl Iterator<Item = [usize; 2]>) -> Option<Disc> {
    let every = outline.len().checked_div(240)?.max(1);
    let p: Vec<[f64; 2]> = outline.iter().step_by(every).map(|p| p.map(f64::from)).collect();
    let bound = u32::try_from(p.len()).ok().filter(|&n| n > 0)?;
    let mut draws = Draws::new();
    let mut corners = [[0_usize; TRIES]; 3];
    corners.iter_mut().flatten().for_each(|at| *at = draws.below(bound));
    let [first, second, third] = corners;
    let span = |k: usize| {
        let along = || p.iter().filter_map(|p| p.get(k).copied());
        along().fold(f64::NEG_INFINITY, f64::max) - along().fold(f64::INFINITY, f64::min)
    };
    let widest = 0.55 * span(0).max(span(1));

    // Circles through three points of the outline: the one most of the outline lies on.
    let mut best: (usize, Disc) = (0, [f64::NAN; 3]);
    for ((&i, &j), &k) in first.iter().zip(&second).zip(&third) {
        let (&[ax, ay], &[bx, by], &[cx, cy]) = (p.get(i)?, p.get(j)?, p.get(k)?);
        let (bx, by, cx, cy) = (bx - ax, by - ay, cx - ax, cy - ay);
        let d = 2.0 * (bx * cy - by * cx);
        let d = if d.abs() < 1e-6 { f64::INFINITY } else { d };
        let (bb, cc) = (bx * bx + by * by, cx * cx + cy * cy);
        let (x, y) = ((cy * bb - by * cc) / d + ax, (bx * cc - cx * bb) / d + ay);
        let r = (x - ax).hypot(y - ay);
        if r > widest {
            continue; // a huge circle is near to everything
        }
        let near = p.iter().filter(|p| on([x, y, r], p)).count();
        if near > best.0 {
            best = (near, [x, y, r]);
        }
    }
    let q: Vec<[f64; 2]> = p.iter().filter(|p| on(best.1, p)).copied().collect();
    if q.is_empty() {
        return None;
    }
    let [x, y, k] = circle(&q);
    let r = (k + x * x + y * y).max(1.0).sqrt();
    let mut seen: Vec<f64> = q.iter().map(|p| ((p[1] - y).atan2(p[0] - x).to_degrees() / 12.0).floor()).collect();
    seen.sort_unstable_by(f64::total_cmp);
    seen.dedup();
    let (mut all, mut within) = (0_usize, 0_usize);
    for [px, py] in inside {
        all = all.saturating_add(1);
        within = within.saturating_add(usize::from((px as f64 - x).hypot(py as f64 - y) < 1.03 * r + 2.0));
    }
    let enough = seen.len() >= 14 && q.len() as f64 > 0.25 * p.len() as f64 && within as f64 / all as f64 > 0.97;
    enough.then_some([x, y, r])
}

fn on([x, y, r]: Disc, p: &[f64; 2]) -> bool {
    ((p[0] - x).hypot(p[1] - y) - r).abs() < (0.015 * r).max(1.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_draws_are_those_of_numpy() {
        let mut draws = Draws::new();
        assert_eq!([(); 6].map(|()| draws.below(97)), [82, 61, 49, 26, 29, 3]);
    }

    #[test]
    fn points_on_one_line_have_the_smallest_solution() {
        let [x, y, k] = circle(&[[0.0, 0.0], [2.0, 0.0], [4.0, 0.0]]);
        assert!([x - 2.0, y].iter().all(|v| v.abs() < 1.0) && k.is_finite());
    }
}
