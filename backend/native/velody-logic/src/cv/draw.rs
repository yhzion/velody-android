//! The little that is drawn: a frame around somebody, and a second beside them.

use super::Bgr;

/// `putText` in `FONT_HERSHEY_SIMPLEX`, 0.7 times as large and 2 thick: how much of the colour each pixel takes, of the ten figures
/// and of `s`. Drawn by OpenCV 5.1; every sign is as wide as [`WIDE`] with what lies beside it.
static SIGNS: &[u8] = include_bytes!("signs.bin");
const HIGH: usize = 16;
const INK: usize = 13;
const WIDE: usize = 13;
/// Where the ink begins, from the place that is asked for.
const ABOVE: usize = 15;

fn sign(of: u8) -> Option<&'static [u8]> {
    let n = match of {
        b'0'..=b'9' => usize::from(of.wrapping_sub(b'0')),
        b's' => 10,
        _ => return None,
    };
    SIGNS.as_chunks::<{ HIGH * INK }>().0.get(n).map(<[u8; HIGH * INK]>::as_slice)
}

/// Figures and `s` with their lower left at (column, line).
pub fn label(on: &mut Bgr, text: &str, (left, line): (usize, usize), colour: [u8; 3]) {
    let top = line.saturating_sub(ABOVE);
    let mut from = left;
    for sign in text.bytes().map(sign) {
        let rows = sign.unwrap_or_default().as_chunks::<INK>().0;
        for (row, ink) in on.rows_mut().skip(top).zip(rows) {
            for (pixel, &ink) in row.iter_mut().skip(from).zip(ink) {
                for (v, colour) in pixel.iter_mut().zip(colour) {
                    let (ink, bare) = (u32::from(ink), u32::from(u8::MAX.wrapping_sub(ink)));
                    let sum = u32::from(*v).wrapping_mul(bare).wrapping_add(u32::from(colour).wrapping_mul(ink));
                    *v = u8::try_from(sum.wrapping_add(127).div_euclid(255)).unwrap_or(u8::MAX);
                }
            }
        }
        from = from.saturating_add(WIDE);
    }
}

/// `cv2.rectangle(picture, (x0, y0), (x1, y1), colour, 3)`: a line of five pixels whose corners are round.
pub fn frame(on: &mut Bgr, [x0, y0, x1, y1]: [i64; 4], colour: [u8; 3]) {
    let (x0, x1, y0, y1) = (x0.min(x1), x0.max(x1), y0.min(y1), y0.max(y1));
    let beyond = |v: i64, from: i64, till: i64| from.saturating_sub(v).max(v.saturating_sub(till));
    for (y, row) in (0_i64..).zip(on.rows_mut()) {
        let down = beyond(y, y0, y1);
        for (x, pixel) in (0_i64..).zip(row) {
            let aside = beyond(x, x0, x1);
            let (out, most) = (aside.max(0).saturating_add(down.max(0)), aside.max(down));
            if (-2..=2).contains(&most) && out <= 2 {
                *pixel = colour;
            }
        }
    }
}
