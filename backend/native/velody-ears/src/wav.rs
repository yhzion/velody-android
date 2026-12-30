//! `decode_wav_b64` of `backend/voice_service.py`: the base64 of Python's `binascii`, the WAV reader of Python's `wave`, the
//! samples as NumPy makes them, and the errors of all three in their words.

use crate::resample;

/// The shortest and the longest request, in samples at 16 kHz.
const SHORTEST: usize = 4_000;
const LONGEST: usize = 16_000 * 30;
/// `KSDATAFORMAT_SUBTYPE_PCM` as it lies in a file.
const PCM: [u8; 16] = [1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];

/// Mono samples at 16 kHz, at most 30 s of them, from the base64 text of a WAV file.
///
/// # Errors
/// What Python says of it (`str(e)` of the exception).
pub fn decode_wav_b64(text: &str) -> Result<Vec<f32>, String> {
    decode_wav(&base64(text)?)
}

/// [`decode_wav_b64`] of the file itself.
///
/// # Errors
/// What Python says of it.
pub fn decode_wav(file: &[u8]) -> Result<Vec<f32>, String> {
    let sound = frames(file)?;
    if sound.width != 2 {
        return Err("expected 16-bit PCM WAV".to_owned());
    }
    let (pairs, tail) = sound.data.as_chunks::<2>();
    if !tail.is_empty() {
        return Err("buffer size must be a multiple of element size".to_owned());
    }
    let samples = pairs.len();
    let channels = usize::from(sound.channels);
    if !samples.is_multiple_of(channels) {
        return Err(format!("cannot reshape array of size {samples} into shape ({channels})"));
    }
    // Validate the entire payload above, but never queue the discarded tail of a long native-rate recording. Resampling
    // still sees the input beyond the cut, since the last output samples depend on it.
    let frames = pairs.chunks_exact(channels);
    let keep = if sound.rate == 16_000 { frames.len().min(LONGEST) } else { frames.len() };
    let sample = |pair: &[u8; 2]| f32::from(i16::from_le_bytes(*pair)) / 32768.0;
    let mut mono: Vec<f32> = if channels == 1 {
        pairs.iter().take(keep).map(sample).collect()
    } else {
        let count = f32::from(sound.channels);
        let mut values = Vec::with_capacity(channels);
        frames
            .take(keep)
            .map(|frame| {
                values.clear();
                values.extend(frame.iter().map(sample));
                velody_logic::series::pairwise(&values, |a, b| a + b) / count
            })
            .collect()
    };
    if sound.rate != 16_000 {
        mono = resample::poly(&mono, sound.rate, 16_000, LONGEST)?;
    }
    if mono.len() < SHORTEST {
        return Err("audio too short".to_owned());
    }
    mono.truncate(LONGEST);
    Ok(mono)
}

/// CPython's `binascii.a2b_base64`, not strict: what is not of the alphabet is passed over.
fn base64(text: &str) -> Result<Vec<u8>, String> {
    if !text.is_ascii() {
        return Err("string argument should contain only ASCII characters".to_owned());
    }
    let mut bytes = Vec::with_capacity(text.len().div_ceil(4).saturating_mul(3));
    let (mut previous, mut count, mut pads) = (0_u8, 0_usize, 0_usize);
    for byte in text.bytes() {
        let quad = count % 4;
        if byte == b'=' {
            if quad >= 2 {
                pads = pads.saturating_add(1);
                if quad.saturating_add(pads) >= 4 {
                    return Ok(bytes);
                }
            }
            continue;
        }
        let value = match byte {
            b'A'..=b'Z' => byte.saturating_sub(b'A'),
            b'a'..=b'z' => byte.saturating_sub(b'a').saturating_add(26),
            b'0'..=b'9' => byte.saturating_sub(b'0').saturating_add(52),
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        pads = 0;
        match quad {
            0 => {}
            1 => bytes.push(previous << 2 | value >> 4),
            2 => bytes.push(previous << 4 | value >> 2),
            _ => bytes.push(previous << 6 | value),
        }
        previous = value;
        count = count.saturating_add(1);
    }
    match count % 4 {
        0 => Ok(bytes),
        1 => Err(format!("Invalid base64-encoded string: number of data characters ({count}) cannot be 1 more than a multiple of 4")),
        _ => Err("Incorrect padding".to_owned()),
    }
}

struct Sound<'a> {
    data: &'a [u8],
    rate: u32,
    width: u32,
    channels: u16,
}

/// A chunk as `wave._Chunk` sees it: a length it says, and where it has been read to. What is behind the end of the file is
/// not there, whatever a length says.
struct Chunk {
    size: u64,
    read: u64,
}

struct Riff<'a> {
    /// What the RIFF chunk holds, as far as its length and the file go.
    body: &'a [u8],
    /// Where it has been read to; a seek may go behind the end.
    at: u64,
}

impl<'a> Riff<'a> {
    fn take(&mut self, count: u64) -> &'a [u8] {
        let from = usize::try_from(self.at).unwrap_or(usize::MAX).min(self.body.len());
        let to = from.saturating_add(usize::try_from(count).unwrap_or(usize::MAX)).min(self.body.len());
        let got = self.body.get(from..to).unwrap_or_default();
        self.at = self.at.saturating_add(got.len() as u64);
        got
    }
}

impl Chunk {
    fn read<'a>(&mut self, from: &mut Riff<'a>, size: u64) -> &'a [u8] {
        let got = from.take(size.min(self.size.saturating_sub(self.read)));
        self.read = self.read.saturating_add(got.len() as u64);
        if self.read == self.size && self.size % 2 == 1 {
            self.read = self.read.saturating_add(from.take(1).len() as u64);
        }
        got
    }
}

fn number<const N: usize>(bytes: &[u8]) -> Result<[u8; N], String> {
    // `struct.error` becomes an `EOFError` without words.
    bytes.first_chunk::<N>().copied().ok_or_else(String::new)
}

/// `wave.open(..).readframes(getnframes())` and what the reader knows of the sound.
fn frames(file: &[u8]) -> Result<Sound<'_>, String> {
    // The outer chunk: `_Chunk` with 4 bytes of name and 4 of length, or `EOFError` without words.
    let (name, rest) = file.split_first_chunk::<4>().ok_or_else(String::new)?;
    let (length, body) = rest.split_first_chunk::<4>().ok_or_else(String::new)?;
    if name != b"RIFF" {
        return Err("file does not start with RIFF id".to_owned());
    }
    let length = u64::from(u32::from_le_bytes(*length));
    let body = body.get(..usize::try_from(length).unwrap_or(usize::MAX).min(body.len())).unwrap_or_default();
    let mut riff = Riff { body, at: 0 };
    if riff.take(4) != b"WAVE" {
        return Err("not a WAVE file".to_owned());
    }
    let mut format: Option<(u16, u32, u32)> = None;
    loop {
        let name = riff.take(4);
        if name.len() < 4 {
            break;
        }
        let Ok(size) = number::<4>(riff.take(4)) else { break };
        let mut chunk = Chunk { size: u64::from(u32::from_le_bytes(size)), read: 0 };
        if name == b"fmt " {
            format = Some(described(&mut chunk, &mut riff)?);
        } else if name == b"data" {
            let (channels, rate, width) = format.ok_or("data chunk before fmt chunk")?;
            let frame = u64::from(channels).saturating_mul(u64::from(width));
            let whole = chunk.size.saturating_sub(chunk.size.rem_euclid(frame));
            let data = chunk.read(&mut riff, whole);
            return Ok(Sound { data, rate, width, channels });
        }
        // `chunk.skip()`: past what is left of it and its padding.
        let pad = chunk.size % 2;
        let left = chunk.size.saturating_add(pad).saturating_sub(chunk.read);
        riff.at = riff.at.saturating_add(left);
        // Seeking past EOF is legal on BytesIO, but not past the declared end of its parent chunk.
        if riff.at > length {
            return Err(String::new());
        }
    }
    Err("fmt chunk and/or data chunk missing".to_owned())
}

/// `wave._read_fmt_chunk`: channels, rate and bytes per sample.
fn described(chunk: &mut Chunk, riff: &mut Riff<'_>) -> Result<(u16, u32, u32), String> {
    let [t0, t1, c0, c1, r0, r1, r2, r3, ..] = number::<14>(chunk.read(riff, 14))?;
    let tag = u16::from_le_bytes([t0, t1]);
    let channels = u16::from_le_bytes([c0, c1]);
    let rate = u32::from_le_bytes([r0, r1, r2, r3]);
    if tag != 1 && tag != 0xfffe {
        return Err(format!("unknown format: {tag}"));
    }
    let bits = u16::from_le_bytes(number::<2>(chunk.read(riff, 2))?);
    if tag == 0xfffe {
        number::<8>(chunk.read(riff, 8))?;
        let sub = number::<16>(chunk.read(riff, 16))?;
        if sub != PCM {
            return Err(format!("unknown extended format: {}", uuid(sub)));
        }
    }
    let width = u32::from(bits).div_ceil(8);
    if width == 0 {
        return Err("bad sample width".to_owned());
    }
    if channels == 0 {
        return Err("bad # of channels".to_owned());
    }
    Ok((channels, rate, width))
}

/// `str(uuid.UUID(bytes_le=...))`.
fn uuid(b: [u8; 16]) -> String {
    let [a0, a1, a2, a3, b0, b1, c0, c1, d0, d1, e0, e1, e2, e3, e4, e5] = b;
    format!(
        "{a3:02x}{a2:02x}{a1:02x}{a0:02x}-{b1:02x}{b0:02x}-{c1:02x}{c0:02x}-{d0:02x}{d1:02x}-{e0:02x}{e1:02x}{e2:02x}{e3:02x}{e4:02x}{e5:02x}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut file = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0".to_vec();
        file.extend(channels.to_le_bytes());
        file.extend(rate.to_le_bytes());
        file.extend([0; 6]);
        file.extend(bits.to_le_bytes());
        file.extend(b"data");
        file.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
        file.extend(data);
        let length = u32::try_from(file.len().checked_sub(8).unwrap()).unwrap();
        file[4..8].copy_from_slice(&length.to_le_bytes());
        file
    }

    #[test]
    fn refusals_are_said_as_python_says_them() {
        for (text, said) in [
            ("abc", "Incorrect padding"),
            ("abcde", "Invalid base64-encoded string: number of data characters (5) cannot be 1 more than a multiple of 4"),
            ("é", "string argument should contain only ASCII characters"),
            ("", ""),
        ] {
            assert_eq!(decode_wav_b64(text), Err(said.to_owned()), "{text:?}");
        }
        for (file, said) in [
            (b"RIFX\x04\0\0\0WAVE".to_vec(), "file does not start with RIFF id"),
            (b"RIFF\x04\0\0\0WAVX".to_vec(), "not a WAVE file"),
            (b"RIFF\x04\0\0\0WAVE".to_vec(), "fmt chunk and/or data chunk missing"),
            (b"RIFF\x0c\0\0\0WAVEJUNK\xff\xff\xff\xff".to_vec(), ""),
            (wave(1, 0, 16, &[0; 8000]), "up and down must be >= 1"),
            (wave(1, 400_001, 16, &[0; 8000]), "this sample rate is not supported"),
            (wave(1, 16_000, 8, &[0; 9000]), "expected 16-bit PCM WAV"),
            (wave(1, 16_000, 16, &[0; 7999]), "audio too short"),
            (wave(3, 16_000, 16, &[0; 9004]), "audio too short"),
            (wave(0, 16_000, 16, &[0; 9000]), "bad # of channels"),
        ] {
            assert_eq!(decode_wav(&file), Err(said.to_owned()));
        }
    }

    #[test]
    fn truncated_data_is_not_a_partial_sample_or_channel() {
        let mut file = wave(2, 16_000, 16, &[0; 16_004]);
        file.pop();
        assert_eq!(decode_wav(&file), Err("buffer size must be a multiple of element size".to_owned()));
        file.pop();
        assert_eq!(decode_wav(&file), Err("cannot reshape array of size 8001 into shape (2)".to_owned()));
    }

    #[test]
    fn samples_are_those_of_numpy() {
        let data: Vec<u8> = [-32768_i16, 32767, 100, -100].repeat(2000).iter().flat_map(|s| s.to_le_bytes()).collect();
        let mono = decode_wav(&wave(2, 16_000, 16, &data)).unwrap();
        assert_eq!((mono.len(), mono[0], mono[1]), (4000, -1.0 / 65536.0, 0.0));
        let long: Vec<u8> = vec![0; 2 * 16_000 * 31];
        assert_eq!(decode_wav(&wave(1, 16_000, 16, &long)).unwrap().len(), 480_000);
    }
}
