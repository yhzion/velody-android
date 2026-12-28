//! Transposes (`Geometry.c`) and crop with Python `round` semantics.

use super::{Picture, Result};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TransposeOp {
    FlipLeftRight,
    FlipTopBottom,
    Rotate90,
    Rotate180,
    Rotate270,
    Transpose,
    Transverse,
}

impl TransposeOp {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "FLIP_LEFT_RIGHT" => Some(Self::FlipLeftRight),
            "FLIP_TOP_BOTTOM" => Some(Self::FlipTopBottom),
            "ROTATE_90" => Some(Self::Rotate90),
            "ROTATE_180" => Some(Self::Rotate180),
            "ROTATE_270" => Some(Self::Rotate270),
            "TRANSPOSE" => Some(Self::Transpose),
            "TRANSVERSE" => Some(Self::Transverse),
            _ => None,
        }
    }

    pub(crate) fn swaps(self) -> bool {
        matches!(self, Self::Rotate90 | Self::Rotate270 | Self::Transpose | Self::Transverse)
    }
}

pub fn transpose(pic: &Picture, op: TransposeOp) -> Result<Picture> {
    let (w, h) = if op.swaps() { (pic.height, pic.width) } else { (pic.width, pic.height) };
    let mut out = Picture::zeros(pic.mode, w, h)?;
    match pic.mode.bands() {
        1 => moved::<1>(pic, &mut out, op),
        3 => moved::<3>(pic, &mut out, op),
        _ => moved::<4>(pic, &mut out, op),
    }
    Ok(out)
}

fn moved<const B: usize>(pic: &Picture, out: &mut Picture, op: TransposeOp) {
    let (from, wide, high) = (pic.data.as_chunks::<B>().0, pic.width as usize, pic.height as usize);
    let across = out.width as usize;
    for (at, to) in out.data.as_chunks_mut::<B>().0.iter_mut().enumerate() {
        let (x, y) = (at % across, at / across);
        let (sx, sy) = match op {
            TransposeOp::FlipLeftRight => (wide - 1 - x, y),
            TransposeOp::FlipTopBottom => (x, high - 1 - y),
            TransposeOp::Rotate90 => (wide - 1 - y, x),
            TransposeOp::Rotate180 => (wide - 1 - x, high - 1 - y),
            TransposeOp::Rotate270 => (y, high - 1 - x),
            TransposeOp::Transpose => (y, x),
            TransposeOp::Transverse => (wide - 1 - y, high - 1 - x),
        };
        *to = from[sy * wide + sx];
    }
}

/// Python `round()` for `f64`: half-to-even, returning `i32`.
pub fn py_round(value: f64) -> i32 {
    value.round_ties_even() as i32
}

/// `Image.crop` after `Image.py` rounds each box coordinate: zero-filled
/// output, source pasted at `(-left, -top)` clipped to both bounds.
pub fn crop(pic: &Picture, box_: (i32, i32, i32, i32)) -> Result<Picture> {
    let (left, top, right, bottom) = box_;
    let w = (right - left).max(0) as u32;
    let h = (bottom - top).max(0) as u32;
    let mut out = Picture::zeros(pic.mode, w, h)?;
    let x0 = left.max(0) as usize;
    let y0 = top.max(0) as usize;
    let x1 = right.min(pic.width as i32).max(0) as usize;
    let y1 = bottom.min(pic.height as i32).max(0) as usize;
    if x0 < x1 && y0 < y1 {
        let bands = pic.mode.bands();
        let (stride, row) = (out.stride(), (x1 - x0) * bands);
        let start = (x0 as i32 - left) as usize * bands;
        for sy in y0..y1 {
            let to = (sy as i32 - top) as usize * stride + start;
            out.data[to..to + row].copy_from_slice(&pic.data[sy * pic.stride() + x0 * bands..][..row]);
        }
    }
    Ok(out)
}
