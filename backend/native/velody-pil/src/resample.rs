//! Resampling: `Resample.c` fixed-point passes, plus the NEAREST path
//! through `ImagingScaleAffine` (`Geometry.c`).

use super::{Picture, PilError, Result};
use std::borrow::Cow;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ResampleFilter {
    Box,
    Bilinear,
    Hamming,
    Bicubic,
    Lanczos,
    Mks2013,
    Mks2021,
}

impl ResampleFilter {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "BOX" => Some(Self::Box),
            "BILINEAR" => Some(Self::Bilinear),
            "HAMMING" => Some(Self::Hamming),
            "BICUBIC" => Some(Self::Bicubic),
            "LANCZOS" => Some(Self::Lanczos),
            "MKS2013" => Some(Self::Mks2013),
            "MKS2021" => Some(Self::Mks2021),
            _ => None,
        }
    }

    pub fn support(self) -> f64 {
        match self {
            Self::Box => 0.5,
            Self::Bilinear | Self::Hamming => 1.0,
            Self::Bicubic => 2.0,
            Self::Lanczos => 3.0,
            Self::Mks2013 => 2.5,
            Self::Mks2021 => 4.5,
        }
    }

    fn filter(self, x: f64) -> f64 {
        match self {
            Self::Box => {
                if x > -0.5 && x <= 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            Self::Bilinear => {
                let x = x.abs();
                if x < 1.0 { 1.0 - x } else { 0.0 }
            }
            Self::Hamming => {
                let x = x.abs();
                if x == 0.0 {
                    1.0
                } else if x >= 1.0 {
                    0.0
                } else {
                    let x = x * std::f64::consts::PI;
                    // 0.54f / 0.46f are float literals in C, widened.
                    x.sin() / x * (0.54f32 as f64 + 0.46f32 as f64 * x.cos())
                }
            }
            Self::Bicubic => {
                let a = -0.5;
                let x = x.abs();
                if x < 1.0 {
                    ((a + 2.0) * x - (a + 3.0)) * x * x + 1.0
                } else if x < 2.0 {
                    (((x - 5.0) * x + 8.0) * x - 4.0) * a
                } else {
                    0.0
                }
            }
            Self::Lanczos => {
                if (-3.0..3.0).contains(&x) {
                    sinc(x) * sinc(x / 3.0)
                } else {
                    0.0
                }
            }
            Self::Mks2013 => {
                let x = x.abs();
                if x < 0.5 {
                    17.0 / 16.0 - 7.0 / 4.0 * x.powi(2)
                } else if x < 1.5 {
                    (1.0 - x) * (7.0 / 4.0 - x)
                } else if x < 2.5 {
                    -1.0 / 8.0 * (x - 5.0 / 2.0).powi(2)
                } else {
                    0.0
                }
            }
            Self::Mks2021 => {
                let x = x.abs();
                if x < 0.5 {
                    577.0 / 576.0 - 239.0 / 144.0 * x.powi(2)
                } else if x < 1.5 {
                    35.0 / 36.0 * (x - 1.0) * (x - 239.0 / 140.0)
                } else if x < 2.5 {
                    1.0 / 6.0 * (x - 2.0) * (65.0 / 24.0 - x)
                } else if x < 3.5 {
                    1.0 / 36.0 * (x - 3.0) * (x - 15.0 / 4.0)
                } else if x < 4.5 {
                    -1.0 / 288.0 * (x - 9.0 / 2.0).powi(2)
                } else {
                    0.0
                }
            }
        }
    }
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        let x = x * std::f64::consts::PI;
        x.sin() / x
    }
}

const PRECISION_BITS: u32 = 22;

/// One output position's normalized coefficients: start index, count, and
/// `ksize` coefficients in `kk` (only the first `count` are used).
struct Coeffs {
    bounds: Vec<(usize, usize)>,
    ksize: usize,
    kk: Vec<i32>,
}

impl Coeffs {
    fn weights(&self, at: usize, count: usize) -> &[i32] {
        &self.kk[at * self.ksize..][..count]
    }
}

/// `precompute_coeffs` for the whole side, in doubles: per output place the first input and the weights.
pub(crate) fn weights(in_size: usize, out_size: usize, filter: ResampleFilter) -> Result<Vec<(usize, Vec<f64>)>> {
    let scale = in_size as f64 / out_size as f64;
    let filterscale = scale.max(1.0);
    let support = filter.support() * filterscale;
    (0..out_size)
        .map(|xx| {
            let center = (xx as f64 + 0.5) * scale;
            let xmin = ((center - support + 0.5) as i64).max(0) as usize;
            let xmax = ((center + support + 0.5) as i64).min(in_size as i64) as usize;
            let count = xmax.checked_sub(xmin).ok_or(PilError::BadValue)?;
            let mut weights: Vec<f64> =
                (0..count).map(|x| filter.filter((x as f64 + xmin as f64 - center + 0.5) * (1.0 / filterscale))).collect();
            let sum: f64 = weights.iter().sum();
            if sum != 0.0 {
                weights.iter_mut().for_each(|w| *w /= sum);
            }
            Ok((xmin, weights))
        })
        .collect()
}

fn precompute(in_size: usize, in0: f32, in1: f32, out_size: usize, filter: ResampleFilter) -> Result<Coeffs> {
    let scale = (in1 - in0) as f64 / out_size as f64;
    let mut filterscale = scale;
    if filterscale < 1.0 {
        filterscale = 1.0;
    }
    let support = filter.support() * filterscale;
    let ksize = support.ceil() as usize * 2 + 1;
    let inv_filterscale = 1.0 / filterscale;
    let mut bounds = Vec::with_capacity(out_size);
    let mut kk = Vec::with_capacity(out_size * ksize);
    let mut weights = Vec::with_capacity(ksize);
    for xx in 0..out_size {
        let center = in0 as f64 + (xx as f64 + 0.5) * scale;
        let mut xmin = (center - support + 0.5) as i32;
        if xmin < 0 {
            xmin = 0;
        }
        let mut xmax = (center + support + 0.5) as i32;
        if xmax > in_size as i32 {
            xmax = in_size as i32;
        }
        let count = xmax.checked_sub(xmin).ok_or(PilError::BadValue)?;
        weights.clear();
        let mut ww = 0.0;
        for x in 0..count {
            let w = filter.filter((x as f64 + xmin as f64 - center + 0.5) * inv_filterscale);
            weights.push(w);
            ww += w;
        }
        if ww != 0.0 {
            for w in weights.iter_mut() {
                *w /= ww;
            }
        }
        weights.resize(ksize, 0.0);
        kk.extend(weights.iter().map(|w| {
            let half = if *w < 0.0 { -0.5 } else { 0.5 };
            (half + w * f64::from(1 << PRECISION_BITS)) as i32
        }));
        bounds.push((xmin as usize, count as usize));
    }
    Ok(Coeffs { bounds, ksize, kk })
}

fn clip8(ss: i32) -> u8 {
    (ss >> PRECISION_BITS).clamp(0, 255) as u8
}

fn thread_count(out_h: usize) -> usize {
    let avail = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    avail.min(out_h.max(1))
}

/// Fills the rows of `out`, `row_len` bytes each, on as many threads as there are.
fn in_rows(out: &mut [u8], row_len: usize, rows: usize, row: impl Fn(usize, &mut [u8]) + Sync) -> Result<()> {
    if row_len == 0 || rows == 0 {
        return Ok(());
    }
    let fill = |first: usize, part: &mut [u8]| {
        for (at, out) in part.chunks_exact_mut(row_len).enumerate() {
            row(first + at, out);
        }
    };
    let threads = thread_count(rows);
    // A thread costs more than a small picture.
    if threads <= 1 || out.len() < 1 << 18 {
        fill(0, out);
        return Ok(());
    }
    let per = rows.div_ceil(threads);
    std::thread::scope(|scope| {
        let workers: Vec<_> =
            out.chunks_mut(row_len * per).enumerate().map(|(nth, part)| scope.spawn(move || fill(nth * per, part))).collect();
        workers.into_iter().try_for_each(|worker| worker.join().map_err(|_error| PilError::BadSize))
    })
}

/// One row resampled across, for pictures of `B` bands.
fn across<const B: usize>(from: &[u8], to: &mut [u8], coeffs: &Coeffs) {
    let pixels = from.as_chunks::<B>().0;
    for (xx, (out, &(xmin, count))) in to.as_chunks_mut::<B>().0.iter_mut().zip(&coeffs.bounds).enumerate() {
        let mut sums = [1 << (PRECISION_BITS - 1); B];
        for (pixel, &k) in pixels[xmin..xmin + count].iter().zip(coeffs.weights(xx, count)) {
            for (sum, &value) in sums.iter_mut().zip(pixel) {
                *sum += i32::from(value) * k;
            }
        }
        *out = sums.map(clip8);
    }
}

fn horizontal_pass(src: &Picture, out_w: usize, out_h: usize, offset: usize, coeffs: &Coeffs) -> Result<Picture> {
    let mut out = Picture::zeros(src.mode, out_w as u32, out_h as u32)?;
    let row_len = out.stride();
    let across = match src.mode.bands() {
        1 => across::<1>,
        3 => across::<3>,
        _ => across::<4>,
    };
    let stride = src.stride();
    in_rows(&mut out.data, row_len, out_h, |yy, to| across(&src.data[(offset + yy) * stride..][..stride], to, coeffs))?;
    Ok(out)
}

fn vertical_pass(src: &Picture, out_w: usize, out_h: usize, coeffs: &Coeffs) -> Result<Picture> {
    let mut out = Picture::zeros(src.mode, out_w as u32, out_h as u32)?;
    let row_len = out.stride();
    let stride = src.stride();
    in_rows(&mut out.data, row_len, out_h, |yy, to| {
        let (ymin, count) = coeffs.bounds[yy];
        // Sums of a run of bytes at a time, small enough to stand beside the processor.
        let mut sums = [0_i32; 1024];
        for (start, out) in (0..).step_by(sums.len()).zip(to.chunks_mut(sums.len())) {
            let sums = &mut sums[..out.len()];
            sums.fill(1 << (PRECISION_BITS - 1));
            for (t, &k) in coeffs.weights(yy, count).iter().enumerate() {
                let from = &src.data[(ymin + t) * stride + start..][..sums.len()];
                for (sum, &value) in sums.iter_mut().zip(from) {
                    *sum += i32::from(value) * k;
                }
            }
            for (out, &sum) in out.iter_mut().zip(sums.iter()) {
                *out = clip8(sum);
            }
        }
    })?;
    Ok(out)
}
/// `ImagingResample` for the 8-bit modes, without the `reduce` step.
pub fn resample_core(pic: &Picture, xsize: u32, ysize: u32, filter: ResampleFilter, box_: (f32, f32, f32, f32)) -> Result<Picture> {
    let in_w = pic.width as usize;
    let in_h = pic.height as usize;
    let need_horizontal = xsize != pic.width || box_.0 != 0.0 || box_.2 != xsize as f32;
    let need_vertical = ysize != pic.height || box_.1 != 0.0 || box_.3 != ysize as f32;
    if !need_horizontal && !need_vertical {
        return Ok(pic.clone());
    }
    let dh = (in_h as i64).checked_sub(ysize as i64).unwrap_or(0);
    let dw = (in_w as i64).checked_sub(xsize as i64).unwrap_or(0);
    let horizontal_first = !(dh > 0 && dh > dw.checked_mul(2).unwrap_or(0));
    let mut vert: Option<Coeffs> = None;
    let mut horiz: Option<Coeffs> = None;
    if (need_horizontal && horizontal_first) || need_vertical {
        vert = Some(precompute(in_h, box_.1, box_.3, ysize as usize, filter)?);
    }
    let mut ybox_first = 0usize;
    let mut ybox_last = in_h;
    if need_horizontal && horizontal_first {
        let v = vert.as_ref().ok_or(PilError::BadValue)?;
        ybox_first = v.bounds.first().map(|b| b.0).unwrap_or(0);
        if let Some(last) = v.bounds.last() {
            ybox_last = last.0.checked_add(last.1).unwrap_or(in_h);
        }
        if ybox_first != 0
            && let Some(v) = vert.as_mut()
        {
            for b in v.bounds.iter_mut() {
                b.0 = b.0.saturating_sub(ybox_first);
            }
        }
    }
    if need_horizontal {
        horiz = Some(precompute(in_w, box_.0, box_.2, xsize as usize, filter)?);
    }
    let mut current = Cow::Borrowed(pic);
    if horizontal_first {
        if need_horizontal {
            let h = horiz.as_ref().ok_or(PilError::BadValue)?;
            let rows = ybox_last.checked_sub(ybox_first).ok_or(PilError::BadSize)?;
            current = Cow::Owned(horizontal_pass(&current, xsize as usize, rows, ybox_first, h)?);
        }
        if need_vertical {
            let v = vert.as_ref().ok_or(PilError::BadValue)?;
            current = Cow::Owned(vertical_pass(&current, xsize as usize, ysize as usize, v)?);
        }
    } else {
        if need_vertical {
            let v = vert.as_ref().ok_or(PilError::BadValue)?;
            current = Cow::Owned(vertical_pass(&current, in_w, ysize as usize, v)?);
        }
        if need_horizontal {
            let h = horiz.as_ref().ok_or(PilError::BadValue)?;
            current = Cow::Owned(horizontal_pass(&current, xsize as usize, ysize as usize, 0, h)?);
        }
    }
    Ok(current.into_owned())
}

/// NEAREST through `ImagingScaleAffine` (`Geometry.c`): incremental
/// `xo`/`yo`, truncation toward zero, out-of-range rows stay zero.
pub fn nearest(pic: &Picture, xsize: u32, ysize: u32, box_: (f32, f32, f32, f32)) -> Result<Picture> {
    let sx = (box_.2 - box_.0) as f64 / xsize as f64;
    let sy = (box_.3 - box_.1) as f64 / ysize as f64;
    let mut xintab: Vec<i32> = vec![0; xsize as usize];
    let mut xmin = xsize as i32;
    let mut xmax = 0i32;
    let mut xo = box_.0 as f64 + sx * 0.5;
    for (x, slot) in xintab.iter_mut().enumerate() {
        let xin = if xo < 0.0 { -1 } else { xo as i32 };
        if xin >= 0 && (xin as usize) < pic.width as usize {
            *slot = xin;
            xmax = x as i32 + 1;
            if (x as i32) < xmin {
                xmin = x as i32;
            }
        }
        xo += sx;
    }
    let mut out = Picture::zeros(pic.mode, xsize, ysize)?;
    let mut yo = box_.1 as f64 + sy * 0.5;
    for y in 0..ysize as usize {
        let yi = if yo < 0.0 { -1 } else { yo as i32 };
        yo += sy;
        if yi < 0 || yi as usize >= pic.height as usize || xmin >= xmax {
            continue;
        }
        for x in xmin..xmax {
            let Some(&xin) = xintab.get(x as usize) else { continue };
            let Some(src_pix) = pic.pixel(xin as usize, yi as usize) else { continue };
            if let Some(dst) = out.pixel_mut(x as usize, y) {
                dst.copy_from_slice(src_pix);
            }
        }
    }
    Ok(out)
}
