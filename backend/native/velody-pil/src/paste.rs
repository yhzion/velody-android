//! `ImagingPaste` (opaque and `L`-mask blends), `AlphaComposite`, and
//! the per-byte `difference` chop.

use super::convert::shift_div255;
use super::{Picture, PilError, Result, need};

fn blend(dest: u8, src: u8, mask: u8) -> u8 {
    // BLEND(a, in1, in2) in Paste.c: dest * (255 - mask) + src * mask.
    let v =
        (dest as u32).wrapping_mul(255u32.wrapping_sub(mask as u32)).wrapping_add((src as u32).wrapping_mul(mask as u32)).wrapping_add(128);
    shift_div255(v) as u8
}

/// Paste `src` at `at` (source size appended, as in `Image.paste`), with an
/// optional `L` mask the same size as `src`. `src` must already be in
/// `dest`'s mode. Clipping follows `ImagingPaste`.
pub fn paste(dest: &Picture, src: &Picture, at: (i32, i32), mask: Option<&Picture>) -> Result<Picture> {
    let mut out = dest.clone();
    paste_into(&mut out, src, at, mask)?;
    Ok(out)
}

/// [`paste`] onto the picture itself.
pub fn paste_into(dest: &mut Picture, src: &Picture, at: (i32, i32), mask: Option<&Picture>) -> Result<()> {
    let (mut dx0, mut dy0) = at;
    let mut sx0: i32 = 0;
    let mut sy0: i32 = 0;
    let mut xsize = src.width as i32;
    let mut ysize = src.height as i32;
    if dx0 < 0 {
        xsize += dx0;
        sx0 = -dx0;
        dx0 = 0;
    }
    if dx0.checked_add(xsize).map(|v| v > dest.width as i32).unwrap_or(false) {
        xsize = dest.width as i32 - dx0;
    }
    if dy0 < 0 {
        ysize += dy0;
        sy0 = -dy0;
        dy0 = 0;
    }
    if dy0.checked_add(ysize).map(|v| v > dest.height as i32).unwrap_or(false) {
        ysize = dest.height as i32 - dy0;
    }
    if xsize <= 0 || ysize <= 0 {
        return Ok(());
    }
    let bands = dest.mode.bands();
    for oy in 0..ysize as usize {
        let sy = need(sy0.checked_add(oy as i32).map(|v| v as usize), PilError::BadSize)?;
        let dy = need(dy0.checked_add(oy as i32).map(|v| v as usize), PilError::BadSize)?;
        for ox in 0..xsize as usize {
            let sx = need(sx0.checked_add(ox as i32).map(|v| v as usize), PilError::BadSize)?;
            let dx = need(dx0.checked_add(ox as i32).map(|v| v as usize), PilError::BadSize)?;
            let Some(src_pix) = src.pixel(sx, sy) else { continue };
            let Some(dst_pix) = dest.pixel_mut(dx, dy) else { continue };
            match mask {
                None => dst_pix.copy_from_slice(src_pix),
                Some(m) => {
                    let mval = m.pixel(sx, sy).and_then(|p| p.first().copied()).unwrap_or(0);
                    for (c, slot) in dst_pix.iter_mut().enumerate().take(bands) {
                        if let Some(&sv) = src_pix.get(c) {
                            *slot = blend(*slot, sv, mval);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// `ImagingAlphaComposite`: `src` over `dst`, both `RGBA` same size.
pub fn alpha_composite(dst: &Picture, src: &Picture) -> Result<Picture> {
    if dst.mode != super::Mode::RGBA || src.mode != super::Mode::RGBA || dst.width != src.width || dst.height != src.height {
        return Err(PilError::BadValue);
    }
    let mut out = Picture::zeros(super::Mode::RGBA, dst.width, dst.height)?;
    for y in 0..dst.height as usize {
        for x in 0..dst.width as usize {
            let Some(d) = dst.pixel(x, y) else { continue };
            let Some(s) = src.pixel(x, y) else { continue };
            let Some(&da) = d.last() else { continue };
            let Some(&sa) = s.last() else { continue };
            if sa == 0 {
                if let Some(p) = out.pixel_mut(x, y) {
                    p.copy_from_slice(d);
                }
                continue;
            }
            let blend_v = (da as u32).wrapping_mul(255u32.wrapping_sub(sa as u32));
            let outa255 = (sa as u32).wrapping_mul(255).wrapping_add(blend_v);
            let coef1 = (sa as u32).wrapping_mul(255).wrapping_mul(255).wrapping_mul(1 << 7) / outa255;
            let coef2 = 255u32.wrapping_mul(1 << 7).wrapping_sub(coef1);
            let mut vals = [0u8; 4];
            for ((slot, sc), dc) in vals.iter_mut().take(3).zip(s.iter().take(3)).zip(d.iter().take(3)) {
                let v = (*sc as u32).wrapping_mul(coef1).wrapping_add((*dc as u32).wrapping_mul(coef2)).wrapping_add(0x80 << 7);
                *slot = (shift_div255(v) >> 7) as u8;
            }
            vals[3] = shift_div255(outa255.wrapping_add(0x80)) as u8;
            if let Some(p) = out.pixel_mut(x, y) {
                p.copy_from_slice(&vals);
            }
        }
    }
    Ok(out)
}

/// Per-byte absolute difference (`Chops.c` difference).
pub fn difference(a: &Picture, b: &Picture) -> Result<Picture> {
    if a.mode != b.mode || a.width != b.width || a.height != b.height {
        return Err(PilError::BadValue);
    }
    let mut data = Vec::with_capacity(a.data.len());
    for (x, y) in a.data.iter().zip(b.data.iter()) {
        data.push(x.abs_diff(*y));
    }
    Picture::new(a.mode, a.width, a.height, data)
}
