//! What is read out of the pictures of the road without a model, from `tools/eyes/reading.py`: the lane lines of a mask, and the
//! colour of a traffic light.

/// Of the lower part of the picture, where the road is.
const ROWS: i64 = 28;
/// Of the height: above it there is sky, and the lines there are too thin to place.
const FOOT: f64 = 0.45;
/// Of the width: a line goes on in the next row this close to where it was.
const NEAR: f64 = 0.06;
/// Points of a line that is one.
const SHORTEST: usize = 4;
/// Marks this close in a row are one.
const TOGETHER: i64 = 3;

/// `(u, v)` from the bottom up.
pub type Line = Vec<(i64, i64)>;

/// Every line in `mask`, row by row and true on a marking; `None` when it is no picture of that width.
#[must_use]
pub fn lane_lines(width: usize, mask: &[bool]) -> Option<Vec<Line>> {
    let rows: Vec<&[bool]> = mask.chunks_exact(width.max(1)).collect();
    if rows.len().checked_mul(width)? != mask.len() {
        return None;
    }
    let height = f64::from(u32::try_from(rows.len()).ok()?);
    let near = f64::from(u32::try_from(width).ok()?) * NEAR;
    let (foot, step) = (whole(height * FOOT), whole(height * (1.0 - FOOT)).checked_div(ROWS)?.max(1));
    let mut lines: Vec<Line> = Vec::new();
    for (v, row) in rows.iter().enumerate().rev().step_by(usize::try_from(step).ok()?) {
        let v = i64::try_from(v).ok()?;
        if v <= foot {
            break;
        }
        for u in marks(row) {
            let ahead = lines
                .iter_mut()
                .filter_map(|line| {
                    let &(at, below) = line.last()?;
                    let up = below.checked_sub(v)?;
                    if up <= 0 || up > step.checked_mul(2)? {
                        return None;
                    }
                    // Where the line would be here, going on as it went.
                    let before = line.iter().rev().nth(1).map_or(at, |&(before, _)| before);
                    Some((u.checked_sub(at.checked_mul(2)?.checked_sub(before)?)?.checked_abs()?, line))
                })
                .min_by_key(|&(gap, _)| gap);
            match ahead {
                Some((gap, line)) if f64::from(u32::try_from(gap).ok()?) < near => line.push((u, v)),
                _ => lines.push(vec![(u, v)]),
            }
        }
    }
    lines.retain(|line| line.len() >= SHORTEST);
    Some(lines)
}

/// `int()` of a number that counts rows.
#[expect(clippy::cast_possible_truncation, reason = "a part of a height that fits into 32 bits")]
const fn whole(value: f64) -> i64 {
    value as i64
}

/// The middle of each marking in a row.
fn marks(row: &[bool]) -> Vec<i64> {
    let mut middles = Vec::new();
    let (mut sum, mut count, mut last) = (0_i64, 0_i64, 0_i64);
    for (u, _) in (0_i64..).zip(row).filter(|&(_, &marked)| marked) {
        if count > 0 && u.saturating_sub(last) > TOGETHER {
            middles.extend(sum.checked_div(count));
            (sum, count) = (0, 0);
        }
        (sum, count, last) = (sum.saturating_add(u), count.saturating_add(1), u);
    }
    middles.extend(sum.checked_div(count)); // nothing for a row without a mark
    middles
}

/// `red`, `yellow` or `green` of the lamp that burns in the cut-out of a traffic light; nothing when none can be told.
#[must_use]
pub fn light_colour(rgb: &[[u8; 3]]) -> &'static str {
    let mut burning = 0_u32;
    let (mut red, mut yellow, mut green) = (0_u32, 0_u32, 0_u32);
    for &pixel in rgb {
        let [r, g, b] = pixel.map(|value| f32::from(value) / 255.0);
        let (top, low) = (r.max(g).max(b), r.min(g).min(b));
        let range = top - low;
        if !(top > 0.6 && range > 0.45 * top) {
            continue;
        }
        burning = burning.saturating_add(1);
        let sixth = if r >= g && r >= b {
            let turn = (g - b) / range;
            if turn < 0.0 { turn + 6.0 } else { turn }
        } else if g >= b {
            (b - r) / range + 2.0
        } else {
            (r - g) / range + 4.0
        };
        let hue = sixth * 60.0;
        let count = if (0.0..18.0).contains(&hue) || (335.0..361.0).contains(&hue) {
            &mut red
        } else if (18.0..70.0).contains(&hue) {
            &mut yellow
        } else if (80.0..200.0).contains(&hue) {
            &mut green
        } else {
            continue;
        };
        *count = count.saturating_add(1);
    }
    let size = u32::try_from(rgb.len()).unwrap_or(u32::MAX);
    if f64::from(burning) < (f64::from(size) * 0.02).max(4.0) {
        return "";
    }
    match red.max(yellow).max(green) {
        0 => "",
        most if most == red => "red",
        most if most == yellow => "yellow",
        _ => "green",
    }
}
