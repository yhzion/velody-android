//! Box blur and Gaussian blur (`BoxBlur.c`), plus per-band `MaxFilter`
//! (`RankFilter.c` with `rank = size*size - 1`).

use super::convert::band;
use super::geometry::TransposeOp;
use super::{Picture, PilError, Result};

fn line_blur(line: &[u8], radius: i32, ww: u32, fw: u32) -> Vec<u8> {
    let n = line.len();
    let lastx = n.saturating_sub(1) as i32;
    let edge_a = (radius + 1).min(n as i32);
    let edge_b = (n as i32 - radius - 1).max(0);
    let mut acc: i64 = *line.first().unwrap_or(&0) as i64 * (radius + 1) as i64;
    for x in 0..edge_a.saturating_sub(1) {
        acc += *line.get(x as usize).unwrap_or(&0) as i64;
    }
    acc += *line.last().unwrap_or(&0) as i64 * (radius - edge_a + 1) as i64;
    let mut out = vec![0u8; n];
    let at = |idx: i32| -> i64 { *line.get(idx as usize).unwrap_or(&0) as i64 };
    let save = |x: i32, acc: i64, left: i32, right: i32, out: &mut [u8]| {
        let bulk = acc.wrapping_mul(ww as i64).wrapping_add((at(left) + at(right)).wrapping_mul(fw as i64));
        if let Some(slot) = out.get_mut(x as usize) {
            *slot = ((bulk + (1 << 23)) >> 24) as u8;
        }
    };
    if edge_a <= edge_b {
        for x in 0..edge_a {
            acc += at(x + radius) - at(0);
            save(x, acc, 0, x + radius + 1, &mut out);
        }
        for x in edge_a..edge_b {
            acc += at(x + radius) - at(x - radius - 1);
            save(x, acc, x - radius - 1, x + radius + 1, &mut out);
        }
        for x in edge_b..=lastx {
            acc += at(lastx) - at(x - radius - 1);
            save(x, acc, x - radius - 1, lastx, &mut out);
        }
    } else {
        for x in 0..edge_b {
            acc += at(x + radius) - at(0);
            save(x, acc, 0, x + radius + 1, &mut out);
        }
        for x in edge_b..edge_a {
            acc += at(lastx) - at(0);
            save(x, acc, 0, lastx, &mut out);
        }
        for x in edge_a..=lastx {
            acc += at(lastx) - at(x - radius - 1);
            save(x, acc, x - radius - 1, lastx, &mut out);
        }
    }
    out
}

fn horizontal_box_blur(pic: &Picture, float_radius: f32) -> Result<Picture> {
    let radius = float_radius as i32;
    let ww = ((1 << 24) as f32 / (float_radius * 2.0 + 1.0)) as u32;
    let fw = ((1 << 24) as u32 - ((radius * 2 + 1) as u32).wrapping_mul(ww)) / 2;
    let bands = pic.mode.bands();
    let mut out = Picture::zeros(pic.mode, pic.width, pic.height)?;
    for y in 0..pic.height as usize {
        let start = y.checked_mul(pic.stride()).ok_or(PilError::BadSize)?;
        let row = pic.data.get(start..start.checked_add(pic.stride()).ok_or(PilError::BadSize)?).ok_or(PilError::BadSize)?;
        let mut channels: Vec<Vec<u8>> = Vec::with_capacity(bands);
        for c in 0..bands {
            channels.push(row.chunks_exact(bands).filter_map(|chunk| chunk.get(c).copied()).collect());
        }
        for channel in channels.iter_mut() {
            *channel = line_blur(channel, radius, ww, fw);
        }
        let stride = out.stride();
        let out_start = y.checked_mul(stride).ok_or(PilError::BadSize)?;
        let out_row = out.data.get_mut(out_start..out_start.checked_add(stride).ok_or(PilError::BadSize)?).ok_or(PilError::BadSize)?;
        for (idx, chunk) in out_row.chunks_exact_mut(bands).enumerate() {
            for c in 0..bands {
                if let Some(v) = channels.get(c).and_then(|ch| ch.get(idx)).copied()
                    && let Some(slot) = chunk.get_mut(c)
                {
                    *slot = v;
                }
            }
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
