//! `/sound`: the share of frames in which each sound can be heard.

use super::{Error, SOUNDS, torch::Graphs};
use velody_logic::py::num::round_to;

const MAX_PCM_BYTES: usize = 30 * 24_000 * 2;
pub(super) const HOP: usize = 1_920;

pub(super) fn sound(graphs: &mut Graphs, pcm: &[u8]) -> Result<[f64; 9], Error> {
    let mut audio = waveform(pcm)?;
    let frames = graphs.sound(&mut audio)?;
    shares(&frames)
}

fn waveform(pcm: &[u8]) -> Result<Vec<f32>, Error> {
    let pcm = pcm.get(..MAX_PCM_BYTES).unwrap_or(pcm);
    let (samples, rest) = pcm.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(Error::Bad("buffer size must be a multiple of element size".to_owned()));
    }
    if samples.len() < 12_000 {
        return Err(Error::Bad("too short".to_owned()));
    }

    // At twice the rate, np.interp inserts midpoints and holds the last sample.
    let len = samples.len().saturating_mul(2);
    let padded = len.next_multiple_of(HOP);
    let mut wide = Vec::with_capacity(padded);
    let mut audio = samples.iter().map(|&bytes| f32::from(i16::from_le_bytes(bytes)) / 32_768.0).peekable();
    while let Some(here) = audio.next() {
        let next = audio.peek().copied().unwrap_or(here);
        wide.extend([here, (here + next) * 0.5]);
    }
    // Reflection starts one sample before the edge and never needs a full hop.
    for offset in 0..padded.saturating_sub(len) {
        let at = len.saturating_sub(2).saturating_sub(offset);
        wide.push(*wide.get(at).ok_or(Error::Model)?);
    }
    Ok(wide)
}

fn shares(frames: &[[f32; SOUNDS.len()]]) -> Result<[f64; 9], Error> {
    if frames.is_empty() || frames.as_flattened().iter().any(|score| !score.is_finite()) {
        return Err(Error::Model);
    }
    let mut counts = [0.0_f32; SOUNDS.len()];
    for frame in frames {
        for (count, &score) in counts.iter_mut().zip(frame) {
            if score > 0.0 {
                *count += 1.0;
            }
        }
    }
    // Tensor.mean is float32. Only tolist widens the result for Python's round.
    let total = frames.len() as f32;
    let mut shares = [0.0; SOUNDS.len()];
    for (share, count) in shares.iter_mut().zip(counts) {
        *share = round_to(f64::from(count / total), 2).map_err(|_why| Error::Model)?;
    }
    Ok(shares)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_bytes_fail_before_the_duration_check() {
        for bytes in [1, 23_999, 24_001, 1_439_999] {
            assert!(matches!(waveform(&vec![0; bytes]), Err(Error::Bad(why)) if why == "buffer size must be a multiple of element size"));
        }
        for bytes in [0, 23_998] {
            assert!(matches!(waveform(&vec![0; bytes]), Err(Error::Bad(why)) if why == "too short"));
        }
    }

    #[test]
    fn half_a_second_is_interpolated_then_reflected_to_the_next_hop() -> Result<(), Error> {
        let mut pcm = i16::MAX.to_le_bytes().to_vec();
        pcm.resize(23_040, 0);
        pcm.extend(16_384_i16.to_le_bytes());
        pcm.resize(23_996, 0);
        pcm.extend(i16::MIN.to_le_bytes());
        pcm.extend(16_384_i16.to_le_bytes());
        let wide = waveform(&pcm)?;
        assert_eq!(wide.len(), 24_960);
        assert!(wide.starts_with(&[32_767.0 / 32_768.0, 32_767.0 / 65_536.0, 0.0]));
        assert_eq!(wide.get(23_995..24_005), Some([-0.5, -1.0, -0.25, 0.5, 0.5, 0.5, -0.25, -1.0, -0.5, 0.0].as_slice()));
        assert!(wide.ends_with(&[0.25, 0.5, 0.25]));
        Ok(())
    }

    #[test]
    fn clip_before_decoding_and_do_not_pad_a_whole_hop() -> Result<(), Error> {
        let mut pcm = vec![0; 1_439_998];
        pcm.extend(i16::MIN.to_le_bytes());
        pcm.extend([0, 64, 1]);
        let wide = waveform(&pcm)?;
        assert_eq!(wide.len(), 1_440_000);
        assert!(wide.ends_with(&[0.0, -0.5, -1.0, -1.0]));
        Ok(())
    }

    #[test]
    fn positive_shares_round_after_the_float32_mean() -> Result<(), Error> {
        // 5/40 and 15/40 are exact ties. 3/40 and 9/40 land on opposite sides in f32 and f64.
        let scores: [[f32; 9]; 40] = std::array::from_fn(|i| {
            [0, 3, 5, 9, 15, 25, 35, 39, 40].map(|n| {
                if i < n {
                    0.01
                } else if i == n {
                    0.0
                } else {
                    -1.0
                }
            })
        });
        assert_eq!(shares(&scores)?, [0.0, 0.08, 0.12, 0.22, 0.38, 0.62, 0.88, 0.98, 1.0]);
        Ok(())
    }

    #[test]
    fn no_valid_classification_without_finite_frames() {
        assert!(matches!(shares(&[]), Err(Error::Model)));
        assert!(matches!(shares(&[[f32::NAN; 9]]), Err(Error::Model)));
        assert!(matches!(shares(&[[f32::INFINITY; 9]]), Err(Error::Model)));
    }
}
