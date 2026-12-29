//! `ImageDraw` in a picture it replaces pixels in: a filled ellipse (`Draw.c`) and rectangle, and a white number in
//! Pillow's default font at 20.

use crate::convert::shift_div255;
use crate::{Picture, PilError, Result};

/// The numbers 1 to 99 as Pillow draws them around their middle (anchor "mm"): per number `dx`, `dy`, width, height and the
/// coverage of each pixel. Made by `W3/outside/finder/make_labels.py` of the port.
const LABELS: &[u8] = include_bytes!("labels.bin");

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

/// `ImageDraw.rectangle((left, top, right, bottom), fill=colour)`: both corners belong to it, what lies outside is cut off.
pub fn rectangle(picture: &mut Picture, (left, top, right, bottom): (i64, i64, i64, i64), colour: &[u8]) {
    let bands = picture.mode.bands();
    for y in top.max(0)..=bottom.min(i64::from(picture.height) - 1) {
        for x in left.max(0)..=right.min(i64::from(picture.width) - 1) {
            if let Some(pixel) = picture.pixel_mut(x as usize, y as usize) {
                pixel.copy_from_slice(&colour[..bands]);
            }
        }
    }
}

/// `ImageDraw.text((x, y), str(number), fill="white", anchor="mm")` on an "RGB" picture.
pub fn number(picture: &mut Picture, number: usize, (x, y): (i64, i64)) -> Result<()> {
    let mut rest = LABELS;
    let mut seen = 1;
    let (dx, dy, wide, high, mask) = loop {
        let &[dx, dy, wide, high, ref body @ ..] = rest else { return Err(PilError::BadValue) };
        let length = usize::from(wide) * usize::from(high);
        let mask = body.get(..length).ok_or(PilError::BadData)?;
        if seen == number {
            break (i64::from(dx as i8), i64::from(dy as i8), usize::from(wide), usize::from(high), mask);
        }
        seen += 1;
        rest = body.get(length..).ok_or(PilError::BadData)?;
    };
    for row in 0..high {
        for column in 0..wide {
            let (px, py) = (x + dx + column as i64, y + dy + row as i64);
            if px < 0 || py < 0 || px >= i64::from(picture.width) || py >= i64::from(picture.height) {
                continue;
            }
            let cover = u32::from(mask[row * wide + column]);
            if let Some(pixel) = picture.pixel_mut(px as usize, py as usize) {
                for value in pixel {
                    *value = shift_div255(u32::from(*value) * (255 - cover) + 255 * cover + 128) as u8;
                }
            }
        }
    }
    Ok(())
}
