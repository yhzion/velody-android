//! What Python's `wave` makes of a file, as far as a reader of all its frames sees it: where it gives up, and which bytes are the
//! sound. Its chunks do not go past the size their header gives, nor past the file.

use super::services::Unusable;

/// `KSDATAFORMAT_SUBTYPE_PCM`, as it stands in a file.
const PCM_SUBTYPE: [u8; 16] = [1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];
const PCM: u16 = 1;
const EXTENSIBLE: u16 = 0xfffe;
const SHORT: Unusable = Unusable("the format chunk ends early");

/// The outer chunk, from behind its header on.
struct Riff<'a> {
    body: &'a [u8],
    size: usize,
    at: usize,
}

impl<'a> Riff<'a> {
    fn read(&mut self, most: usize) -> &'a [u8] {
        if self.at >= self.size {
            return &[];
        }
        let rest = self.body.get(self.at..).unwrap_or_default();
        let data = rest.get(..most.min(self.size.saturating_sub(self.at)).min(rest.len())).unwrap_or_default();
        self.at = self.at.saturating_add(data.len());
        // A chunk of odd size is followed by a byte that belongs to nobody.
        if self.at == self.size && self.size % 2 == 1 && self.body.len() > self.at {
            self.at = self.at.saturating_add(1);
        }
        data
    }
}

/// A chunk inside it.
struct Chunk {
    size: usize,
    at: usize,
}

impl Chunk {
    fn read<'a>(&mut self, riff: &mut Riff<'a>, most: usize) -> &'a [u8] {
        if self.at >= self.size {
            return &[];
        }
        let data = riff.read(most.min(self.size.saturating_sub(self.at)));
        self.at = self.at.saturating_add(data.len());
        if self.at == self.size && self.size % 2 == 1 {
            self.at = self.at.saturating_add(riff.read(1).len());
        }
        data
    }

    fn skip(&self, riff: &mut Riff<'_>) -> Result<(), Unusable> {
        let left = self.size.saturating_add(self.size % 2).saturating_sub(self.at);
        let to = riff.at.saturating_add(left);
        if to > riff.size {
            return Err(Unusable("a chunk goes past the end of the file"));
        }
        riff.at = to;
        Ok(())
    }
}

fn size(bytes: &[u8]) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok()
}

/// The size of a frame and the rate, of a `fmt ` chunk.
fn format(chunk: &mut Chunk, riff: &mut Riff<'_>) -> Result<(usize, u32), Unusable> {
    let &[t0, t1, c0, c1, r0, r1, r2, r3, ..] = <&[u8; 14]>::try_from(chunk.read(riff, 14)).map_err(|_why| SHORT)?;
    let tag = u16::from_le_bytes([t0, t1]);
    if tag != PCM && tag != EXTENSIBLE {
        return Err(Unusable("an unknown format of sound"));
    }
    let bits = u16::from_le_bytes(<[u8; 2]>::try_from(chunk.read(riff, 2)).map_err(|_why| SHORT)?);
    if tag == EXTENSIBLE {
        if chunk.read(riff, 8).len() < 8 {
            return Err(SHORT);
        }
        let subtype = <[u8; 16]>::try_from(chunk.read(riff, 16)).map_err(|_why| SHORT)?;
        if subtype != PCM_SUBTYPE {
            return Err(Unusable("an unknown format of sound"));
        }
    }
    let width = usize::from(bits.div_ceil(8));
    let channels = usize::from(u16::from_le_bytes([c0, c1]));
    if width == 0 || channels == 0 {
        return Err(Unusable("a sound without width or channels"));
    }
    Ok((width.saturating_mul(channels), u32::from_le_bytes([r0, r1, r2, r3])))
}

/// The sound of a file of one channel and 16 bits that is there whole, and its rate.
pub fn whole(file: &[u8]) -> Option<(&[u8], u32)> {
    let (data, rate, frames) = read(file).ok()?;
    (!data.is_empty() && data.len() == frames.saturating_mul(2)).then_some((data, rate))
}

/// All frames of the file (`readframes(getnframes())`) and its rate.
pub(super) fn frames(file: &[u8]) -> Result<(&[u8], u32), Unusable> {
    read(file).map(|(data, rate, _)| (data, rate))
}

/// The same with how many frames the header promises.
fn read(file: &[u8]) -> Result<(&[u8], u32, usize), Unusable> {
    let no_wave = Unusable("not a WAVE file");
    let (name, rest) = file.split_first_chunk::<4>().ok_or(no_wave)?;
    let (length, body) = rest.split_first_chunk::<4>().ok_or(no_wave)?;
    if name != b"RIFF" {
        return Err(no_wave);
    }
    let mut riff = Riff { body, size: size(length).ok_or(no_wave)?, at: 0 };
    if riff.read(4) != b"WAVE" {
        return Err(no_wave);
    }
    let mut known = None;
    loop {
        let name = riff.read(4);
        if name.len() < 4 {
            break;
        }
        let Some(size) = size(riff.read(4)) else { break };
        let mut chunk = Chunk { size, at: 0 };
        if name == b"fmt " {
            known = Some(format(&mut chunk, &mut riff)?);
        } else if name == b"data" {
            let (frame, rate) = known.ok_or(Unusable("sound before its format"))?;
            let frames = size.checked_div(frame).unwrap_or(0);
            return Ok((chunk.read(&mut riff, frames.saturating_mul(frame)), rate, frames));
        }
        chunk.skip(&mut riff)?;
    }
    Err(Unusable("no format or no sound in the file"))
}
