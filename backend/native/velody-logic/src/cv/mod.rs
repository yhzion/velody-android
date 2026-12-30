//! What OpenCV 5.1 does to the pictures of a video (`dance_watch.py`, `group_watch.py`), each number rounded where it is rounded
//! there.

pub mod colour;
pub mod draw;
pub mod features;
pub mod flow;
pub mod resize;
pub mod warp;

/// A picture of `C` bytes a pixel, line by line. It has at least one pixel.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Image<const C: usize> {
    wide: usize,
    high: usize,
    bytes: Vec<u8>,
}

/// Blue, green and red.
pub type Bgr = Image<3>;
pub type Gray = Image<1>;

impl<const C: usize> Image<C> {
    /// Nothing for bytes that are no picture of that size.
    #[must_use]
    pub fn new(wide: usize, high: usize, bytes: Vec<u8>) -> Option<Self> {
        let all = wide.checked_mul(high)?.checked_mul(C)?;
        (all != 0 && all == bytes.len()).then_some(Self { wide, high, bytes })
    }

    #[must_use]
    pub fn filled(wide: usize, high: usize, with: [u8; C]) -> Option<Self> {
        Self::new(wide, high, with.repeat(wide.checked_mul(high)?))
    }

    #[must_use]
    pub fn wide(&self) -> usize {
        self.wide
    }

    #[must_use]
    pub fn high(&self) -> usize {
        self.high
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    fn stride(&self) -> usize {
        self.wide.saturating_mul(C)
    }

    pub fn rows(&self) -> impl ExactSizeIterator<Item = &[[u8; C]]> + Clone {
        self.bytes.chunks_exact(self.stride()).map(|row| row.as_chunks().0)
    }

    pub fn rows_mut(&mut self) -> impl ExactSizeIterator<Item = &mut [[u8; C]]> {
        let stride = self.stride();
        self.bytes.chunks_exact_mut(stride).map(|row| row.as_chunks_mut().0)
    }

    /// One line; nothing outside of the picture.
    #[must_use]
    pub fn row(&self, y: usize) -> &[[u8; C]] {
        let from = y.saturating_mul(self.stride());
        self.bytes.get(from..from.saturating_add(self.stride())).unwrap_or_default().as_chunks().0
    }

    /// `picture[top:bottom, left:right]`; nothing when no pixel lies there.
    #[must_use]
    pub fn part(&self, [top, bottom, left, right]: [usize; 4]) -> Option<Self> {
        let (bottom, right) = (bottom.min(self.high), right.min(self.wide));
        let (wide, high) = (right.checked_sub(left)?, bottom.checked_sub(top)?);
        let lines = self.rows().take(bottom).skip(top).filter_map(|row| row.get(left..right));
        Self::new(wide, high, lines.flat_map(<[[u8; C]]>::as_flattened).copied().collect())
    }
}

/// `saturate_cast<uchar>`: to the nearest, to the even one of two.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a cast of a float stops at the ends of a byte")]
fn byte(x: f32) -> u8 {
    // half of the numbers that have no place for a fraction: what is added to it is rounded by the processor itself
    const WHOLE: f32 = 12_582_912.0;
    ((x + WHOLE) - WHOLE) as u8
}

/// `a * b + c`, rounded once: `a` and `b` have 24 bits each, and a `f64` holds their product whole.
fn fused(a: f32, b: f32, c: f32) -> f32 {
    crate::py::num::to_f32(f64::from(a) * f64::from(b) + f64::from(c))
}

/// `cvRound`.
#[expect(clippy::cast_possible_truncation, reason = "weights and places in a picture are far from the ends of an i32")]
fn whole(x: f32) -> i32 {
    x.round_ties_even() as i32
}

/// `cvFloor`, and what is left of it.
#[expect(clippy::cast_possible_truncation, reason = "a cast of a float stops at the ends of the integer")]
fn floor(x: f64) -> (isize, f64) {
    let down = x.floor();
    (down as isize, x - down)
}

/// The line or column of a picture of `size` that stands for one outside of it: mirrored without repeating the edge
/// (`BORDER_REFLECT_101`).
fn mirrored(at: isize, size: usize) -> usize {
    let last = size.saturating_sub(1);
    if last == 0 {
        return 0;
    }
    let turn = last.saturating_mul(2);
    let at = at.rem_euclid(isize::try_from(turn).unwrap_or(isize::MAX)).unsigned_abs();
    if at > last { turn.saturating_sub(at) } else { at }
}
