//! `ImagingReduce` (`Reduce.c`): every scale uses the generic
//! `division_UINT32` multiplier and `amend`, which the specialized
//! power-of-two paths agree with exactly.

use super::convert;
use super::geometry::crop;
use super::{Picture, PilError, Result};

fn division_uint32(divider: u32) -> u32 {
    let max_int: f32 = (1 << 30) as f32 * 4.0;
    let max_dividend: f32 = ((1 << 8) as u32).checked_mul(divider).map(|n| n as f32).unwrap_or(0.0);
    (max_int / max_dividend) as u32
}

/// Average one block of `bw` x `bh` source pixels into one output pixel.
/// `divider` is `bw * bh` for the block, `multiplier` its `division_UINT32`.
fn average_block(src: &Picture, x0: usize, y0: usize, bw: usize, bh: usize, divider: u32, multiplier: u32) -> Result<[u8; 4]> {
    let bands = src.mode.bands();
    let mut sums = [0u32; 4];
    for y in y0..y0.checked_add(bh).ok_or(PilError::BadSize)? {
        for x in x0..x0.checked_add(bw).ok_or(PilError::BadSize)? {
            let Some(pix) = src.pixel(x, y) else { return Err(PilError::BadSize) };
            for (c, s) in sums.iter_mut().enumerate().take(bands) {
                if let Some(&v) = pix.get(c) {
                    *s = s.wrapping_add(v as u32);
                }
            }
        }
    }
    let amend = divider / 2;
    let mut out = [0u8; 4];
    for (c, s) in sums.iter().enumerate().take(bands) {
        out[c] = s.wrapping_add(amend).wrapping_mul(multiplier).wrapping_shr(24) as u8;
    }
    Ok(out)
}

pub(crate) fn core_reduce(pic: &Picture, xscale: u32, yscale: u32, box_: (i32, i32, i32, i32)) -> Result<Picture> {
    let (left, top, right, bottom) = box_;
    if left < 0 || top < 0 || right <= left || bottom <= top || xscale == 0 || yscale == 0 {
        return Err(PilError::BadValue);
    }
    let w = (right - left) as usize;
    let h = (bottom - top) as usize;
    let out_w = (w - 1) / xscale as usize + 1;
    let out_h = (h - 1) / yscale as usize + 1;
    let bands = pic.mode.bands();
    let mut out = Picture::zeros(pic.mode, out_w as u32, out_h as u32)?;
    let xs = xscale as usize;
    let ys = yscale as usize;
    let main_x = w / xs;
    let main_y = h / ys;
    let full_div = xscale.checked_mul(yscale).ok_or(PilError::BadValue)?;
    let full_mult = division_uint32(full_div);
    let rem_x = w % xs;
    let rem_y = h % ys;

    let write_block = |out: &mut Picture, ox: usize, oy: usize, vals: [u8; 4]| {
        if let Some(pix) = out.pixel_mut(ox, oy) {
            for (c, v) in vals.iter().enumerate().take(bands) {
                if let Some(slot) = pix.get_mut(c) {
                    *slot = *v;
                }
            }
        }
    };

    for oy in 0..main_y {
        for ox in 0..main_x {
            let vals = average_block(pic, left as usize + ox * xs, top as usize + oy * ys, xs, ys, full_div, full_mult)?;
            write_block(&mut out, ox, oy, vals);
        }
    }
    if rem_x != 0 {
        let div = (rem_x as u32).checked_mul(yscale).ok_or(PilError::BadValue)?;
        let mult = division_uint32(div);
        for oy in 0..main_y {
            let vals = average_block(pic, left as usize + main_x * xs, top as usize + oy * ys, rem_x, ys, div, mult)?;
            write_block(&mut out, main_x, oy, vals);
        }
    }
    if rem_y != 0 {
        let div = xscale.checked_mul(rem_y as u32).ok_or(PilError::BadValue)?;
        let mult = division_uint32(div);
        for ox in 0..main_x {
            let vals = average_block(pic, left as usize + ox * xs, top as usize + main_y * ys, xs, rem_y, div, mult)?;
            write_block(&mut out, ox, main_y, vals);
        }
    }
    if rem_x != 0 && rem_y != 0 {
        let div = (rem_x as u32).checked_mul(rem_y as u32).ok_or(PilError::BadValue)?;
        let mult = division_uint32(div);
        let vals = average_block(pic, left as usize + main_x * xs, top as usize + main_y * ys, rem_x, rem_y, div, mult)?;
        write_block(&mut out, main_x, main_y, vals);
    }
    Ok(out)
}

/// `Image.reduce`: factor `(1, 1)` is a crop; `RGBA` is premultiplied
/// first, matching `Image.py`.
pub fn reduce(pic: &Picture, factor: (u32, u32), box_: Option<(i32, i32, i32, i32)>) -> Result<Picture> {
    let box_ = box_.unwrap_or((0, 0, pic.width as i32, pic.height as i32));
    if factor == (1, 1) {
        return crop(pic, box_);
    }
    if pic.mode == super::Mode::RGBA {
        let premult = convert::premultiply(pic)?;
        let reduced = core_reduce(&premult, factor.0, factor.1, box_)?;
        return convert::unpremultiply(&reduced);
    }
    core_reduce(pic, factor.0, factor.1, box_)
}
