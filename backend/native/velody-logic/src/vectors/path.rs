//! Relative SVG commands in tenths of a pixel, as in `tools/stage/vectors/tracer.py`.

use super::curves::Cubic;
use crate::py::num;
use std::fmt::Write;

fn join(out: &mut String, values: &[i32]) -> Option<()> {
    let mut dotted = false;
    for (i, &value) in values.iter().enumerate() {
        let magnitude = value.unsigned_abs();
        let whole = magnitude.checked_div(10)?;
        let tenth = magnitude.checked_rem(10)?;
        if value < 0 {
            out.push('-');
        } else if i != 0 && !(dotted && whole == 0 && tenth != 0) {
            out.push(' ');
        }
        if whole != 0 || tenth == 0 {
            write!(out, "{whole}").ok()?;
        }
        if tenth != 0 {
            write!(out, ".{tenth}").ok()?;
        }
        dotted = tenth != 0;
    }
    Some(())
}

fn tenth(value: f64) -> Option<i32> {
    i32::try_from(num::trunc((value * 10.0).round_ties_even()).ok()?).ok()
}

pub fn path(curves: &[Vec<Cubic>]) -> Option<String> {
    let mut out = String::new();
    for curve in curves {
        let first = curve.first()?;
        out.push('M');
        join(&mut out, &[tenth(first[0])?, tenth(first[1])?])?;
        let mut last = None;
        for &[x, y, ax, ay, bx, by, ex, ey] in curve {
            let (x, y) = (tenth(x)?, tenth(y)?);
            let relative = |u, v| Some((tenth(u)?.checked_sub(x)?, tenth(v)?.checked_sub(y)?));
            let (ax, ay) = relative(ax, ay)?;
            let (bx, by) = relative(bx, by)?;
            let (ex, ey) = relative(ex, ey)?;
            let (dx, dy) = (f64::from(ex), f64::from(ey));
            let cross = |x: i32, y: i32| (dx * f64::from(y) - dy * f64::from(x)).abs();
            let flat = cross(ax, ay).max(cross(bx, by)) <= 3.0 * (dx * dx + dy * dy).sqrt();
            let (step, values): (char, &[i32]) = if flat { ('l', &[ex, ey]) } else { ('c', &[ax, ay, bx, by, ex, ey]) };
            if last != Some(step) {
                out.push(step);
            } else if *values.first()? >= 0 {
                out.push(' ');
            }
            join(&mut out, values)?;
            last = Some(step);
        }
        out.push('z');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tenths_can_touch_only_after_a_decimal_point() {
        let mut text = String::new();
        join(&mut text, &[32, -5, 10, 1, 6, -1, 0]).unwrap();
        assert_eq!(text, "3.2-.5 1 .1.6-.1 0");
    }

    #[test]
    fn rounding_precedes_the_line_decision_and_relative_offsets() {
        let curve = vec![[0.05, -0.15, 0.1, 0.1, 0.8, -0.2, 1.05, -0.15], [1.05, -0.15, 0.8, -0.2, 0.1, -0.2, 0.05, -0.15]];
        assert_eq!(path(&[curve]).as_deref(), Some("M0-.2l1 0-1 0z"));
    }
}
