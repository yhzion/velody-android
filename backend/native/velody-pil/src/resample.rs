//! Resampling: `Resample.c` fixed-point passes, plus the NEAREST path
//! through `ImagingScaleAffine` (`Geometry.c`).

use super::{Picture, PilError, Result, need};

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

const PRECISION_BITS: i64 = 22;

/// One output position's normalized coefficients: start index, count, and
/// the full `ksize` coefficient array (only the first `count` are used).
pub(crate) struct Coeffs {
    pub bounds: Vec<(usize, usize)>,
    pub kk: Vec<Vec<i32>>,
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
    let mut kk = Vec::with_capacity(out_size);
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
        let mut weights = Vec::with_capacity(ksize);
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
        let norm: Vec<i32> =
            weights
                .iter()
                .map(|w| {
                    if *w < 0.0 {
                        (-0.5 + w * (1 << PRECISION_BITS) as f64) as i32
                    } else {
                        (0.5 + w * (1 << PRECISION_BITS) as f64) as i32
                    }
                })
                .collect();
        bounds.push((xmin as usize, count as usize));
        kk.push(norm);
    }
    Ok(Coeffs { bounds, kk })
}

fn clip8(ss: i64) -> u8 {
    ss.wrapping_shr(PRECISION_BITS as u32).clamp(0, 255) as u8
}

fn accumulate(pixels: &[u8], coeffs: &[i32]) -> u8 {
    let mut ss: i64 = 1 << (PRECISION_BITS - 1);
    for (p, k) in pixels.iter().zip(coeffs.iter()) {
        ss = ss.wrapping_add((*p as i64).wrapping_mul(*k as i64));
    }
    clip8(ss)
}

fn channel_row(src: &Picture, y: usize, c: usize) -> Vec<u8> {
    let start = need(y.checked_mul(src.stride()), PilError::BadSize).unwrap_or(0);
    let row = src.data.get(start..start.checked_add(src.stride()).unwrap_or(0));
    let Some(row) = row else { return Vec::new() };
    row.chunks_exact(src.mode.bands()).filter_map(|chunk| chunk.get(c).copied()).collect()
}

fn thread_count(out_h: usize) -> usize {
    let avail = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    avail.min(out_h.max(1))
}

fn horizontal_rows(
    src: &Picture,
    offset: usize,
    yy_start: usize,
    yy_end: usize,
    out_seg: &mut [u8],
    coeffs: &Coeffs,
    row_len: usize,
) -> Result<()> {
    let bands = src.mode.bands();
    for yy in yy_start..yy_end {
        let src_y = offset.checked_add(yy).ok_or(PilError::BadSize)?;
        let rows: Vec<Vec<u8>> = (0..bands).map(|c| channel_row(src, src_y, c)).collect();
        let local = yy.checked_sub(yy_start).ok_or(PilError::BadSize)?;
        let start = local.checked_mul(row_len).ok_or(PilError::BadSize)?;
        let Some(out_row) = out_seg.get_mut(start..start.checked_add(row_len).ok_or(PilError::BadSize)?) else {
            return Err(PilError::BadSize);
        };
        for (xx, chunk) in out_row.chunks_exact_mut(bands).enumerate() {
            let Some(&(xmin, count)) = coeffs.bounds.get(xx) else { return Err(PilError::BadSize) };
            let Some(ks) = coeffs.kk.get(xx) else { return Err(PilError::BadSize) };
            let Some(k_slice) = ks.get(..count) else { return Err(PilError::BadSize) };
            for c in 0..bands {
                let Some(row) = rows.get(c) else { return Err(PilError::BadSize) };
                let Some(window) = row.get(xmin..xmin.checked_add(count).ok_or(PilError::BadSize)?) else {
                    return Err(PilError::BadSize);
                };
                if let Some(slot) = chunk.get_mut(c) {
                    *slot = accumulate(window, k_slice);
                }
            }
        }
    }
    Ok(())
}

fn horizontal_pass(src: &Picture, out_w: usize, out_h: usize, offset: usize, coeffs: &Coeffs) -> Result<Picture> {
    let bands = src.mode.bands();
    let row_len = out_w.checked_mul(bands).ok_or(PilError::BadSize)?;
    let mut out = Picture::zeros(src.mode, out_w as u32, out_h as u32)?;
    let threads = thread_count(out_h);
    if threads <= 1 || row_len == 0 {
        horizontal_rows(src, offset, 0, out_h, &mut out.data, coeffs, row_len)?;
        return Ok(out);
    }
    let per = out_h.div_ceil(threads);
    let seg_len = row_len.checked_mul(per).ok_or(PilError::BadSize)?;
    let segs: Vec<&mut [u8]> = out.data.chunks_mut(seg_len).collect();
    let mut seg_iter = segs.into_iter();
    std::thread::scope(|scope| {
        let mut start = 0usize;
        let mut hs = Vec::new();
        while start < out_h {
            let end = (start + per).min(out_h);
            let Some(seg) = seg_iter.next() else { return Err(PilError::BadSize) };
            let (src, coeffs) = (src, coeffs);
            hs.push(scope.spawn(move || horizontal_rows(src, offset, start, end, seg, coeffs, row_len)));
            start = end;
        }
        for h in hs {
            h.join().map_err(|_error| PilError::BadSize)??;
        }
        Ok::<(), PilError>(())
    })?;
    Ok(out)
}

fn vertical_pass(src: &Picture, out_w: usize, out_h: usize, coeffs: &Coeffs) -> Result<Picture> {
    let bands = src.mode.bands();
    let mut out = Picture::zeros(src.mode, out_w as u32, out_h as u32)?;
    let row_len = out_w.checked_mul(bands).ok_or(PilError::BadSize)?;
    let threads = thread_count(out_h);
    if threads <= 1 || row_len == 0 {
        vertical_rows(src, 0, out_h, &mut out.data, coeffs, out_w, row_len)?;
        return Ok(out);
    }
    let per = out_h.div_ceil(threads);
    let seg_len = row_len.checked_mul(per).ok_or(PilError::BadSize)?;
    let segs: Vec<&mut [u8]> = out.data.chunks_mut(seg_len).collect();
    let mut seg_iter = segs.into_iter();
    std::thread::scope(|scope| {
        let mut start = 0usize;
        let mut hs = Vec::new();
        while start < out_h {
            let end = (start + per).min(out_h);
            let Some(seg) = seg_iter.next() else { return Err(PilError::BadSize) };
            let (src, coeffs) = (src, coeffs);
            hs.push(scope.spawn(move || vertical_rows(src, start, end, seg, coeffs, out_w, row_len)));
            start = end;
        }
        for h in hs {
            h.join().map_err(|_error| PilError::BadSize)??;
        }
        Ok::<(), PilError>(())
    })?;
    Ok(out)
}

fn vertical_rows(
    src: &Picture,
    yy_start: usize,
    yy_end: usize,
    out_seg: &mut [u8],
    coeffs: &Coeffs,
    _out_w: usize,
    row_len: usize,
) -> Result<()> {
    let bands = src.mode.bands();
    for yy in yy_start..yy_end {
        let Some(&(ymin, count)) = coeffs.bounds.get(yy) else { return Err(PilError::BadSize) };
        let Some(ks) = coeffs.kk.get(yy) else { return Err(PilError::BadSize) };
        let local = yy.checked_sub(yy_start).ok_or(PilError::BadSize)?;
        let start = local.checked_mul(row_len).ok_or(PilError::BadSize)?;
        let Some(out_row) = out_seg.get_mut(start..start.checked_add(row_len).ok_or(PilError::BadSize)?) else {
            return Err(PilError::BadSize);
        };
        // Source row slices for this output row's taps.
        let mut rows: Vec<&[u8]> = Vec::with_capacity(count);
        for t in 0..count {
            let sy = ymin.checked_add(t).ok_or(PilError::BadSize)?;
            let rs = sy.checked_mul(src.stride()).ok_or(PilError::BadSize)?;
            let Some(row) = src.data.get(rs..rs.checked_add(src.stride()).ok_or(PilError::BadSize)?) else {
                return Err(PilError::BadSize);
            };
            rows.push(row);
        }
        for (xx, chunk) in out_row.chunks_exact_mut(bands).enumerate() {
            for c in 0..bands {
                let idx = xx.checked_mul(bands).ok_or(PilError::BadSize)?.checked_add(c).ok_or(PilError::BadSize)?;
                let mut ss: i64 = 1 << (PRECISION_BITS - 1);
                for (t, k) in ks.iter().enumerate().take(count) {
                    if let Some(&p) = rows.get(t).and_then(|r| r.get(idx)) {
                        ss = ss.wrapping_add((p as i64).wrapping_mul(*k as i64));
                    }
                }
                if let Some(slot) = chunk.get_mut(c) {
                    *slot = clip8(ss);
                }
            }
        }
    }
    Ok(())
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
    let mut current = pic.clone();
    if horizontal_first {
        if need_horizontal {
            let h = horiz.as_ref().ok_or(PilError::BadValue)?;
            current =
                horizontal_pass(&current, xsize as usize, ybox_last.checked_sub(ybox_first).ok_or(PilError::BadSize)?, ybox_first, h)?;
        }
        if need_vertical {
            let v = vert.as_ref().ok_or(PilError::BadValue)?;
            current = vertical_pass(&current, xsize as usize, ysize as usize, v)?;
        }
    } else {
        if need_vertical {
            let v = vert.as_ref().ok_or(PilError::BadValue)?;
            current = vertical_pass(&current, in_w, ysize as usize, v)?;
        }
        if need_horizontal {
            let h = horiz.as_ref().ok_or(PilError::BadValue)?;
            current = horizontal_pass(&current, xsize as usize, ysize as usize, 0, h)?;
        }
    }
    Ok(current)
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
