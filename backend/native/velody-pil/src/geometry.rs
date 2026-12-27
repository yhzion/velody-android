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

    fn swaps(self) -> bool {
        matches!(self, Self::Rotate90 | Self::Rotate270 | Self::Transpose | Self::Transverse)
    }
}

pub fn transpose(pic: &Picture, op: TransposeOp) -> Result<Picture> {
    let (w, h) = if op.swaps() { (pic.height, pic.width) } else { (pic.width, pic.height) };
    let mut out = Picture::zeros(pic.mode, w, h)?;
    for y in 0..pic.height as usize {
        for x in 0..pic.width as usize {
            let Some(src) = pic.pixel(x, y) else { continue };
            let (dx, dy) = match op {
                TransposeOp::FlipLeftRight => (pic.width as usize - 1 - x, y),
                TransposeOp::FlipTopBottom => (x, pic.height as usize - 1 - y),
                TransposeOp::Rotate90 => (y, pic.width as usize - 1 - x),
                TransposeOp::Rotate180 => (pic.width as usize - 1 - x, pic.height as usize - 1 - y),
                TransposeOp::Rotate270 => (pic.height as usize - 1 - y, x),
                TransposeOp::Transpose => (y, x),
                TransposeOp::Transverse => (pic.height as usize - 1 - y, pic.width as usize - 1 - x),
            };
            if let Some(dst) = out.pixel_mut(dx, dy) {
                dst.copy_from_slice(src);
            }
        }
    }
    Ok(out)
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
    for sy in y0..y1 {
        for sx in x0..x1 {
            let Some(src) = pic.pixel(sx, sy) else { continue };
            let dx = (sx as i32 - left) as usize;
            let dy = (sy as i32 - top) as usize;
            if let Some(dst) = out.pixel_mut(dx, dy) {
                dst.copy_from_slice(src);
            }
        }
    }
    Ok(out)
}
