//! A filled ellipse as `ImageDraw.ellipse` paints one (`Draw.c`), in a picture it replaces pixels in.

use crate::Picture;

/// `ellipse((cx - radius, cy - radius, cx + radius, cy + radius), colour)`, for a circle.
///
/// Pillow walks one quarter of the rim from the right end to the top on a grid of steps of two, always to the point that
/// lies closest to the rim, and fills each row as far as the first point it came to in it.
pub(crate) fn disc(pic: &mut Picture, (cx, cy): (i64, i64), radius: i64, colour: &[u8]) {
    let axis = radius * 2;
    let square = axis * axis;
    let off = |x: i64, y: i64| (square * y * y + square * x * x - square * square).abs();
    let (mut x, mut y) = (axis, axis % 2);
    let mut filled = None;
    loop {
        if filled != Some(y) {
            filled = Some(y);
            let (left, right) = (cx + (-x + axis) / 2 - radius, cx + (x + axis) / 2 - radius);
            for row in [cy + (y + axis) / 2 - radius, cy + (-y + axis) / 2 - radius] {
                span(pic, (left, right), row, colour);
            }
        }
        if x == axis % 2 && y == axis {
            return;
        }
        let (mut next, mut least) = ((x, y + 2), off(x, y + 2));
        if x > 1 {
            for step in [(x - 2, y + 2), (x - 2, y)] {
                let distance = off(step.0, step.1);
                if least > distance {
                    (next, least) = (step, distance);
                }
            }
        }
        (x, y) = next;
    }
}

fn span(pic: &mut Picture, (left, right): (i64, i64), row: i64, colour: &[u8]) {
    let Ok(row) = usize::try_from(row) else { return };
    for x in left.max(0)..=right.min(i64::from(pic.width) - 1) {
        let Ok(x) = usize::try_from(x) else { continue };
        if let Some(pixel) = pic.pixel_mut(x, row) {
            pixel.copy_from_slice(colour);
        }
    }
}
