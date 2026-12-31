//! Box blur and Gaussian blur (`BoxBlur.c`), plus per-band `MaxFilter`
//! (`RankFilter.c` with `rank = size*size - 1`).

use super::convert::band;
use super::geometry::TransposeOp;
use super::{Picture, PilError, Result};

/// One band of a row. `wide` has `radius` + 1 more of its first and of its last value on either side, for the edge goes on as it is.
fn line_blur<'a>(wide: &[u8], radius: usize, ww: u32, fw: u32, out: impl Iterator<Item = &'a mut u8>) {
    let mut acc: u32 = wide.iter().skip(1).take(radius * 2 + 1).map(|&v| u32::from(v)).sum();
    for (slot, around) in out.zip(wide.windows(radius * 2 + 3)) {
        let [left, leaves, .., right] = around else { return };
        let ends = u32::from(*left) + u32::from(*right);
        *slot = (acc.wrapping_mul(ww).wrapping_add(ends.wrapping_mul(fw)).wrapping_add(1 << 23) >> 24) as u8;
        acc = acc + u32::from(*right) - u32::from(*leaves);
    }
}

fn horizontal_box_blur(pic: &Picture, float_radius: f32) -> Result<Picture> {
    let radius = float_radius as usize;
    let ww = ((1 << 24) as f32 / (float_radius * 2.0 + 1.0)) as u32;
    let fw = ((1 << 24) as u32 - ((radius * 2 + 1) as u32).wrapping_mul(ww)) / 2;
    let bands = pic.mode.bands();
    let mut out = Picture::zeros(pic.mode, pic.width, pic.height)?;
    let mut wide = Vec::with_capacity(pic.width as usize + radius * 2 + 2);
    for (row, into) in pic.data.chunks_exact(pic.stride()).zip(out.data.chunks_exact_mut(pic.stride())) {
        for c in 0..bands {
            let mut values = row.iter().skip(c).step_by(bands).copied();
            let (Some(first), Some(&last)) = (values.next(), row.get(row.len() - bands + c)) else { return Err(PilError::BadSize) };
            wide.clear();
            wide.resize(radius + 2, first);
            wide.extend(values);
            wide.resize(wide.len() + radius + 1, last);
            line_blur(&wide, radius, ww, fw, into.iter_mut().skip(c).step_by(bands));
        }
    }
    Ok(out)
}

fn box_blur(pic: &Picture, xradius: f32, yradius: f32, passes: usize) -> Result<Picture> {
    if pic.width == 0 || pic.height == 0 {
        return Ok(pic.clone());
    }
    let mut current = pic.clone();
    if xradius != 0.0 {
        for _ in 0..passes {
            current = horizontal_box_blur(&current, xradius)?;
        }
    }
    if yradius != 0.0 {
        let mut transposed = super::geometry::transpose(&current, TransposeOp::Transpose)?;
        for _ in 0..passes {
            transposed = horizontal_box_blur(&transposed, yradius)?;
        }
        current = super::geometry::transpose(&transposed, TransposeOp::Transpose)?;
    }
    Ok(current)
}

fn gaussian_blur_radius(radius: f32, passes: usize) -> f32 {
    let sigma2 = radius * radius / passes as f32;
    let l_float = ((12.0f32 * sigma2 + 1.0f32).sqrt() - 1.0f32) / 2.0f32;
    let l = l_float.floor();
    let a = (2.0f32 * l + 1.0f32) * (l * (l + 1.0f32) - 3.0f32 * sigma2) / (6.0f32 * (sigma2 - (l + 1.0f32) * (l + 1.0f32)));
    l + a
}

/// `ImageFilter.GaussianBlur` with the default three passes.
pub fn gaussian_blur(pic: &Picture, radius: f32) -> Result<Picture> {
    box_blur(pic, gaussian_blur_radius(radius, 3), gaussian_blur_radius(radius, 3), 3)
}

/// `ImageFilter.MaxFilter(size)`: per band, max over the `size` x `size`
/// neighbourhood with edge replication (equivalent to `expand` +
/// `rankfilter` for rank `size*size - 1`).
pub fn max_filter(pic: &Picture, size: usize) -> Result<Picture> {
    if size == 0 {
        return Err(PilError::BadValue);
    }
    let margin = size / 2;
    let mut result = Picture::zeros(pic.mode, pic.width, pic.height)?;
    for c in 0..pic.mode.bands() {
        let band_pic = band(pic, c)?;
        for y in 0..band_pic.height as usize {
            for x in 0..band_pic.width as usize {
                let mut best = 0u8;
                for yy in y.saturating_sub(margin)..=(y + margin).min(band_pic.height as usize - 1) {
                    for xx in x.saturating_sub(margin)..=(x + margin).min(band_pic.width as usize - 1) {
                        if let Some(v) = band_pic.pixel(xx, yy).and_then(|p| p.first().copied())
                            && v > best
                        {
                            best = v;
                        }
                    }
                }
                if let Some(pix) = result.pixel_mut(x, y)
                    && let Some(slot) = pix.get_mut(c)
                {
                    *slot = best;
                }
            }
        }
    }
    Ok(result)
}
