//! Bounding box, histogram, extrema, mean, and threshold.

use super::{Picture, PilError, Result};

/// `getbbox(alpha_only=True)`: `None` when nothing is set; otherwise
/// `[left, top, right, bottom)` with exclusive right/bottom.
pub fn bbox(pic: &Picture) -> Option<[u32; 4]> {
    let mut found: Option<[u32; 4]> = None;
    for y in 0..pic.height as usize {
        for x in 0..pic.width as usize {
            let Some(pix) = pic.pixel(x, y) else { continue };
            let set = match pic.mode {
                super::Mode::L => pix.first().copied().unwrap_or(0) != 0,
                super::Mode::RGB => pix.iter().take(3).any(|&v| v != 0),
                super::Mode::RGBA => pix.last().copied().unwrap_or(0) != 0,
            };
            if set {
                match &mut found {
                    None => found = Some([x as u32, y as u32, x as u32 + 1, y as u32 + 1]),
                    Some(b) => {
                        if (x as u32) < b[0] {
                            b[0] = x as u32;
                        }
                        if (y as u32) < b[1] {
                            b[1] = y as u32;
                        }
                        if x as u32 + 1 > b[2] {
                            b[2] = x as u32 + 1;
                        }
                        if y as u32 + 1 > b[3] {
                            b[3] = y as u32 + 1;
                        }
                    }
                }
            }
        }
    }
    found
}

/// Per-band 256-bin histograms concatenated in band order.
pub fn histogram(pic: &Picture) -> Vec<usize> {
    let mut hist = vec![0usize; 256 * pic.mode.bands()];
    for chunk in pic.data.chunks_exact(pic.mode.bands()) {
        for (c, &v) in chunk.iter().enumerate() {
            if let Some(slot) = hist.get_mut(c.checked_mul(256).and_then(|b| b.checked_add(v as usize)).unwrap_or(0)) {
                *slot += 1;
            }
        }
    }
    hist
}

/// Per-band `(min, max)`.
pub fn extrema(pic: &Picture) -> Vec<(u8, u8)> {
    let mut out: Vec<(u8, u8)> = Vec::with_capacity(pic.mode.bands());
    for c in 0..pic.mode.bands() {
        let mut min = u8::MAX;
        let mut max = u8::MIN;
        for chunk in pic.data.chunks_exact(pic.mode.bands()) {
            if let Some(&v) = chunk.get(c) {
                if v < min {
                    min = v;
                }
                if v > max {
                    max = v;
                }
            }
        }
        out.push((min, max));
    }
    out
}

/// Per-band mean: `sum / count` over the histogram, `0` when empty.
pub fn mean(pic: &Picture) -> Vec<f64> {
    let hist = histogram(pic);
    let mut out = Vec::with_capacity(pic.mode.bands());
    for c in 0..pic.mode.bands() {
        let mut sum = 0.0f64;
        let mut count = 0usize;
        for j in 0..256 {
            let Some(&n) = hist.get(c * 256 + j) else { break };
            sum += j as f64 * n as f64;
            count += n;
        }
        out.push(if count == 0 { 0.0 } else { sum / count as f64 });
    }
    out
}

/// `L` threshold: `255 if value > threshold else 0`.
pub fn threshold(pic: &Picture, value: u8) -> Result<Picture> {
    if pic.mode != super::Mode::L {
        return Err(PilError::BadMode);
    }
    let data = pic.data.iter().map(|&v| if v > value { 255 } else { 0 }).collect();
    Picture::new(super::Mode::L, pic.width, pic.height, data)
}
