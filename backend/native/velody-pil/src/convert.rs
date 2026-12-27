//! Mode conversion (`Convert.c`) and the `RGBA` premultiplication pair
//! used around resampling and reducing.

use super::{Mode, Picture, PilError, Result};

pub(crate) fn shift_div255(a: u32) -> u32 {
    ((a >> 8).wrapping_add(a)) >> 8
}

pub fn muldiv255(a: u8, b: u8) -> u8 {
    shift_div255((a as u32).wrapping_mul(b as u32).wrapping_add(128)) as u8
}

fn l24(r: u8, g: u8, b: u8) -> u8 {
    ((r as u32)
        .wrapping_mul(19595)
        .wrapping_add((g as u32).wrapping_mul(38470))
        .wrapping_add((b as u32).wrapping_mul(7471))
        .wrapping_add(0x8000)
        >> 16) as u8
}

pub fn convert(pic: &Picture, target: Mode) -> Result<Picture> {
    if pic.mode == target {
        return Ok(pic.clone());
    }
    let mut data = Vec::with_capacity(pic.data.len());
    match (pic.mode, target) {
        (Mode::L, Mode::RGB) | (Mode::L, Mode::RGBA) => {
            for &v in &pic.data {
                data.push(v);
                data.push(v);
                data.push(v);
                if target == Mode::RGBA {
                    data.push(255);
                }
            }
        }
        (Mode::RGB, Mode::L) => {
            for chunk in pic.data.as_chunks::<3>().0 {
                let (Some(&r), Some(&g), Some(&b)) = (chunk.first(), chunk.get(1), chunk.get(2)) else { return Err(PilError::BadData) };
                data.push(l24(r, g, b));
            }
        }
        (Mode::RGB, Mode::RGBA) => {
            for chunk in pic.data.as_chunks::<3>().0 {
                data.extend_from_slice(chunk);
                data.push(255);
            }
        }
        (Mode::RGBA, Mode::L) => {
            for chunk in pic.data.as_chunks::<4>().0 {
                let (Some(&r), Some(&g), Some(&b)) = (chunk.first(), chunk.get(1), chunk.get(2)) else { return Err(PilError::BadData) };
                data.push(l24(r, g, b));
            }
        }
        (Mode::RGBA, Mode::RGB) => {
            for chunk in pic.data.as_chunks::<4>().0 {
                let (Some(&r), Some(&g), Some(&b)) = (chunk.first(), chunk.get(1), chunk.get(2)) else { return Err(PilError::BadData) };
                data.push(r);
                data.push(g);
                data.push(b);
            }
        }
        _ => return Err(PilError::BadMode),
    }
    Picture::new(target, pic.width, pic.height, data)
}

/// One band as an `L` picture (`getband` / `getchannel`).
pub fn band(pic: &Picture, channel: usize) -> Result<Picture> {
    if channel >= pic.mode.bands() {
        return Err(PilError::BadValue);
    }
    let data = pic.data.chunks_exact(pic.mode.bands()).filter_map(|chunk| chunk.get(channel).copied()).collect();
    Picture::new(Mode::L, pic.width, pic.height, data)
}

/// `RGBA` -> premultiplied `RGBa` (`rgbA2rgba`).
pub fn premultiply(pic: &Picture) -> Result<Picture> {
    if pic.mode != Mode::RGBA {
        return Ok(pic.clone());
    }
    let mut data = Vec::with_capacity(pic.data.len());
    for chunk in pic.data.as_chunks::<4>().0 {
        let Some(&a) = chunk.last() else { return Err(PilError::BadData) };
        for v in chunk.iter().take(3) {
            data.push(muldiv255(*v, a));
        }
        data.push(a);
    }
    Picture::new(Mode::RGBA, pic.width, pic.height, data)
}

/// Premultiplied `RGBa` -> `RGBA` (`rgba2rgbA`).
pub fn unpremultiply(pic: &Picture) -> Result<Picture> {
    if pic.mode != Mode::RGBA {
        return Ok(pic.clone());
    }
    let mut data = Vec::with_capacity(pic.data.len());
    for chunk in pic.data.as_chunks::<4>().0 {
        let Some(&a) = chunk.last() else { return Err(PilError::BadData) };
        if a == 255 || a == 0 {
            data.extend_from_slice(chunk);
        } else {
            for v in chunk.iter().take(3) {
                data.push((255u32.wrapping_mul(*v as u32) / a as u32).min(255) as u8);
            }
            data.push(a);
        }
    }
    Picture::new(Mode::RGBA, pic.width, pic.height, data)
}
