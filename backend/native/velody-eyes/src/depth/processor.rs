//! The image processors of the models: Depth-Anything's DPT, and the plain one of a detector. Torchvision resizes the bytes before
//! making floats.

use velody_pil::{Picture, PilError};

const PATCH: u32 = 14;

/// Fit the side that needs less scaling (height on a tie) to `side`, then round both sides to whole patches.
pub(crate) fn size(width: u32, height: u32, side: f64) -> Result<(u32, u32), String> {
    let (x, y) = (side / f64::from(width), side / f64::from(height));
    let scale = if (1.0 - x).abs() < (1.0 - y).abs() { x } else { y };
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "whole patches along a positive WebP-sized side")]
    let patches = |side| (scale * f64::from(side) / f64::from(PATCH)).round_ties_even() as u32;
    let width = patches(width).saturating_mul(PATCH);
    let height = patches(height).saturating_mul(PATCH);
    if width == 0 || height == 0 {
        return Err(format!(
            "ValueError(\"Size must contain 'height' and 'width' keys, or 'max_height' and 'max_width', or 'shortest_edge' key. \
             Got SizeDict(height={height}, width={width}, longest_edge=None, shortest_edge=None, max_height=None, max_width=None, \
             min_pixels=None, max_pixels=None).\")"
        ));
    }
    // Attention grows quadratically. A thin panorama can otherwise make the resident run out of memory.
    if width.saturating_mul(height) > 8192 * PATCH * PATCH {
        return Err("ValueError('too many patches for depth estimation')".to_owned());
    }
    Ok((width, height))
}

/// How a pixel of the picture counts for one of the smaller, and how far away it still does.
#[derive(Clone, Copy)]
struct Filter {
    support: f64,
    weight: fn(f64) -> f64,
}

const LINEAR: Filter = Filter { support: 1.0, weight: |x| (1.0 - x.abs()).max(0.0) };
const CUBIC: Filter = Filter { support: 2.0, weight: cubic };

fn cubic(x: f64) -> f64 {
    let x = x.abs();
    if x < 1.0 {
        (1.5 * x - 2.5) * x * x + 1.0
    } else if x < 2.0 {
        ((x - 5.0) * x + 8.0) * x * -0.5 + 2.0
    } else {
        0.0
    }
}

struct Kernel {
    first: usize,
    weights: Vec<i16>,
}

/// ATen's antialiased kernel. The largest weight determines the precision for the whole axis,
/// unlike the fixed 22 fractional bits of Pillow. Each pass rounds and clips to bytes.
fn kernels(input: u32, output: u32, filter: Filter) -> (u32, Vec<Kernel>) {
    let scale = f64::from(input) / f64::from(output);
    let support = filter.support * scale.max(1.0);
    let inverse = 1.0 / scale.max(1.0);
    let mut largest = 0.0_f64;
    let mut rows = Vec::with_capacity(output as usize);
    for position in 0..output {
        let center = (f64::from(position) + 0.5) * scale;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "pixel boundary, clipped to the source picture")]
        let edge = |x: f64| ((x + 0.5) as u32).min(input);
        let (first, end) = (edge(center - support), edge(center + support));
        let mut weights: Vec<_> = (first..end).map(|i| (filter.weight)((f64::from(i) - center + 0.5) * inverse)).collect();
        let sum = weights.iter().sum::<f64>();
        for weight in &mut weights {
            *weight /= sum;
            largest = largest.max(*weight);
        }
        rows.push((first as usize, weights));
    }
    let bits = (0..=22).rev().find(|&shift| (largest * f64::from(1 << shift)).round() <= f64::from(i16::MAX)).unwrap_or(0);
    #[expect(clippy::cast_possible_truncation, reason = "the signed 16-bit weight whose precision was chosen above")]
    let fixed = |value: f64| (value * f64::from(1 << bits)).round() as i16;
    let rows = rows.into_iter().map(|(first, weights)| Kernel { first, weights: weights.into_iter().map(fixed).collect() });
    (bits, rows.collect())
}

/// Across, a sample is an RGB pixel; down, a whole row of them.
fn pass(bytes: Vec<u8>, (input, output): (u32, u32), stride: usize, filter: Filter) -> Result<Vec<u8>, PilError> {
    if input == output {
        return Ok(bytes);
    }
    let (bits, rows) = kernels(input, output, filter);
    if stride == 3 {
        return across(&bytes, input, bits, &rows);
    }
    let groups = bytes.chunks_exact(stride.saturating_mul(input as usize));
    let mut result = Vec::with_capacity(groups.len().saturating_mul(output as usize).saturating_mul(stride));
    let mut sums = vec![0_i32; stride];
    for group in groups {
        for kernel in &rows {
            sums.fill((1 << bits) >> 1);
            let from = group.get(kernel.first.saturating_mul(stride)..).ok_or(PilError::BadSize)?;
            for (&weight, sample) in kernel.weights.iter().zip(from.chunks_exact(stride)) {
                for (sum, &value) in sums.iter_mut().zip(sample) {
                    *sum = sum.wrapping_add(i32::from(weight).wrapping_mul(i32::from(value)));
                }
            }
            #[expect(clippy::cast_sign_loss, reason = "clipped byte after the fixed-point pass")]
            result.extend(sums.iter().map(|sum| (sum >> bits).clamp(0, 255) as u8));
        }
    }
    Ok(result)
}

/// [`pass`] along the rows, a pixel at a time.
fn across(bytes: &[u8], input: u32, bits: u32, kernels: &[Kernel]) -> Result<Vec<u8>, PilError> {
    let rows = bytes.as_chunks::<3>().0.chunks_exact(input as usize);
    let mut result = Vec::with_capacity(rows.len().saturating_mul(kernels.len()).saturating_mul(3));
    for row in rows {
        for kernel in kernels {
            let mut sums = [(1 << bits) >> 1; 3];
            for (&weight, sample) in kernel.weights.iter().zip(row.get(kernel.first..).ok_or(PilError::BadSize)?) {
                for (sum, &value) in sums.iter_mut().zip(sample) {
                    *sum = i32::wrapping_add(*sum, i32::from(weight).wrapping_mul(i32::from(value)));
                }
            }
            #[expect(clippy::cast_sign_loss, reason = "clipped byte after the fixed-point pass")]
            result.extend_from_slice(&sums.map(|sum| (sum >> bits).clamp(0, 255) as u8));
        }
    }
    Ok(result)
}

fn resized(rgb: Picture, width: u32, height: u32, filter: Filter) -> Result<Vec<u8>, PilError> {
    let across = pass(rgb.data, (rgb.width, width), 3, filter)?;
    pass(across, (rgb.height, height), (width as usize).saturating_mul(3), filter)
}

/// NCHW for a detector (`RTDetrImageProcessor`): nothing but shares of 255.
pub(crate) fn shares(rgb: Picture, width: u32, height: u32) -> Result<Vec<f32>, PilError> {
    let resized = resized(rgb, width, height, LINEAR)?;
    let channel = |channel: usize| resized.iter().skip(channel).step_by(3).map(|&byte| f32::from(byte) * (1.0 / 255.0));
    Ok(channel(0).chain(channel(1)).chain(channel(2)).collect())
}

/// NCHW, with rescaling folded into the ImageNet means and standard deviations in float32.
pub(crate) fn pixel_values(rgb: Picture, width: u32, height: u32) -> Result<Vec<f32>, PilError> {
    let resized = resized(rgb, width, height, CUBIC)?;
    Ok(normalized(&resized, [(0.485, 0.229), (0.456, 0.224), (0.406, 0.225)]))
}

/// NCHW for SAM (`Sam3ImageProcessor`): from -1 to 1.
pub(crate) fn evened(rgb: Picture, width: u32, height: u32) -> Result<Vec<f32>, PilError> {
    Ok(normalized(&resized(rgb, width, height, LINEAR)?, [(0.5, 0.5); 3]))
}

fn normalized(resized: &[u8], channels: [(f32, f32); 3]) -> Vec<f32> {
    let mut values = Vec::with_capacity(resized.len());
    for (channel, (mean, deviation)) in channels.into_iter().enumerate() {
        values.extend(resized.iter().skip(channel).step_by(3).map(|&byte| (f32::from(byte) - mean * 255.0) / (deviation * 255.0)));
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;
    use velody_pil::Mode;

    #[test]
    fn aspect_and_patch_rounding() {
        assert_eq!(size(1280, 720, 392.0), Ok((700, 392)));
        assert_eq!(size(85, 167, 392.0), Ok((196, 392)));
        assert_eq!(size(224, 84, 392.0), Ok((392, 140)));
        assert_eq!(size(621, 451, 392.0), Ok((546, 392)));
        assert!(size(200, 2, 392.0).is_err());
        assert!(size(20000, 392, 392.0).is_err());
    }

    #[test]
    fn torch_uint8_rounding_differs_from_pillow() {
        let rgb = vec![114, 104, 41, 77, 130, 82, 247, 199, 163, 92, 212, 98, 122, 202, 24, 155, 237, 103];
        let expected = [
            117, 102, 38, 99, 109, 49, 72, 124, 74, 148, 158, 120, 246, 197, 162, 178, 210, 140, 90, 212, 95, 100, 204, 44, 127, 205, 28,
            147, 228, 80, 158, 240, 110,
        ];
        assert_eq!(pass(rgb, (6, 11), 3, CUBIC).unwrap(), expected);
    }

    #[test]
    fn dpt_fuses_rescaling_before_subtraction() {
        let rgb = Picture::new(Mode::RGB, 1, 1, vec![255, 0, 64]).unwrap();
        assert_eq!(pixel_values(rgb, 1, 1).unwrap(), [2.2489083, -2.0357141, -0.688976]);
    }
}
