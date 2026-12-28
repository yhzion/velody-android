//! JPEG as Pillow 13 reads it (`JpegImagePlugin.py`, `JpegDecode.c`) and writes it (`JpegEncode.c`), through
//! libjpeg-turbo.

#![deny(clippy::indexing_slicing, clippy::arithmetic_side_effects)]

use crate::open::{Format, Kind, Source};
use crate::{Mode, Picture, PilError, Result};

/// How libjpeg's warnings begin; after them a picture is still whole.
const WARNINGS: [&str; 6] = [
    "Corrupt JPEG data",
    "Premature end of JPEG file",
    "Unknown Adobe color transform",
    "Inconsistent progression sequence",
    "Warning: unknown JFIF revision",
    "Invalid SOS parameters",
];
/// The longest comment a marker holds.
const MOST_COMMENT: usize = 65533;

/// The marker at or after `at` and where its payload begins; bytes that are no marker are passed over.
fn marker(data: &[u8], mut at: usize) -> Option<(u8, usize)> {
    loop {
        let (&first, &second) = (data.get(at)?, data.get(at.checked_add(1)?)?);
        match (first, second) {
            (0xff, 0xff) => at = at.checked_add(1)?,
            (0xff, 0x00) => at = at.checked_add(2)?,
            (0xff, code) => return Some((code, at.checked_add(2)?)),
            _ => at = at.checked_add(1)?,
        }
    }
}

/// The payload of the segment whose length stands at `at`, and where the next one may begin.
fn segment(data: &[u8], at: usize) -> Result<(&[u8], usize)> {
    let start = at.checked_add(2).ok_or(PilError::Truncated)?;
    let length: [u8; 2] = data.get(at..start).and_then(|bytes| bytes.try_into().ok()).ok_or(PilError::Truncated)?;
    let end = at.checked_add(usize::from(u16::from_be_bytes(length))).ok_or(PilError::Truncated)?.max(start);
    Ok((data.get(start..end).ok_or(PilError::Truncated)?, end))
}

#[derive(Default)]
struct Found {
    kind: Option<(Kind, u16, u16)>,
    exif: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
    comment: Option<Vec<u8>>,
    /// The parts of a colour profile, each behind its number and count, and the profile made of them.
    icc: Vec<Vec<u8>>,
    profile: Option<Vec<u8>>,
    resolution: bool,
}

impl Found {
    /// What a marker's segment says; refused where `JpegImagePlugin.py` cannot read it.
    fn take(&mut self, code: u8, body: &[u8]) -> Result<()> {
        match code {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf | 0xde => {
                let [bits, h0, h1, w0, w1, layers, ..] = *body else { return Err(PilError::Decode) };
                let kind = match layers {
                    1 => Kind::L,
                    3 => Kind::Rgb,
                    4 => Kind::Cmyk,
                    _ => return Err(PilError::Decode),
                };
                if bits != 8 {
                    return Err(PilError::Decode);
                }
                self.kind = Some((kind, u16::from_be_bytes([w0, w1]), u16::from_be_bytes([h0, h1])));
                // The profile is made of the parts that came before the frame.
                if !self.icc.is_empty() {
                    self.profile = profile(&mut self.icc)?;
                }
            }
            0xdb => tables(body)?,
            0xe0 if body.starts_with(b"JFIF") => {
                if body.len() < 7 {
                    return Err(PilError::Decode);
                }
                self.resolution |= matches!(body.get(7), Some(1 | 2)) && body.len() >= 12;
            }
            0xe1 if body.starts_with(b"Exif\0\0") => match self.exif.as_mut() {
                Some(exif) => exif.extend_from_slice(body.get(6..).unwrap_or_default()),
                None => self.exif = Some(body.to_vec()),
            },
            0xe1 => {
                if let Some(xmp) = body.strip_prefix(b"http://ns.adobe.com/xap/1.0/\0") {
                    self.xmp = Some(xmp.to_vec());
                }
            }
            0xe2 if body.starts_with(b"ICC_PROFILE\0") => self.icc.push(body.to_vec()),
            0xee if body.starts_with(b"Adobe") && body.len() < 7 => return Err(PilError::Decode),
            0xfe => self.comment = Some(body.to_vec()),
            _ => {}
        }
        Ok(())
    }
}

/// The parts of a colour profile in their order, when all of them are there.
fn profile(parts: &mut [Vec<u8>]) -> Result<Option<Vec<u8>>> {
    parts.sort();
    let Some(first) = parts.first() else { return Ok(None) };
    let count = usize::from(*first.get(13).ok_or(PilError::Decode)?);
    Ok((count == parts.len()).then(|| parts.iter().flat_map(|part| part.get(14..).unwrap_or_default()).copied().collect()))
}

/// Quantisation tables: each a byte of precision and number, then 64 values of one byte or two.
fn tables(mut body: &[u8]) -> Result<()> {
    while let Some(&first) = body.first() {
        let length: usize = if first < 16 { 65 } else { 129 };
        body = body.get(length..).ok_or(PilError::Decode)?;
    }
    Ok(())
}

/// Whether the scans that begin at `at` come to the end marker, for libjpeg waits for it and Pillow has no more to give.
fn ends(data: &[u8], mut at: usize) -> bool {
    loop {
        let Some(found) = data.get(at..).and_then(|rest| rest.iter().position(|byte| *byte == 0xff)) else { return false };
        at = at.saturating_add(found);
        let Some(&code) = data.get(at.saturating_add(1)) else { return false };
        match code {
            0xd9 => return true,
            0xff => at = at.saturating_add(1),
            0x00 | 0x01 | 0xd0..=0xd8 => at = at.saturating_add(2),
            _ => match segment(data, at.saturating_add(2)) {
                Ok((_, next)) => at = next,
                Err(_) => return false,
            },
        }
    }
}

pub(crate) fn read(data: &[u8], load: bool) -> Result<Source> {
    let mut found = Found::default();
    let mut at = 2;
    // A file that ends between its markers opens all the same; only its pixels are missing.
    let scans = loop {
        let Some((code, payload)) = marker(data, at) else { break None };
        match code {
            // Markers that carry nothing.
            0xc8 | 0xd0..=0xd9 | 0xf0..=0xfd => at = payload,
            0x01..=0xbf => return Err(PilError::Decode),
            _ => {
                let (body, next) = segment(data, payload)?;
                if code == 0xda {
                    break Some(next);
                }
                found.take(code, body)?;
                at = next;
            }
        }
    };
    let (kind, width, height) = found.kind.ok_or(PilError::Decode)?;
    let mut source = Source::new(Format::Jpeg, kind, u32::from(width), u32::from(height))?;
    source.meta.icc = found.profile;
    source.meta.lenient = !found.resolution;
    source.meta.exif = found.exif;
    source.meta.xmp = found.xmp;
    source.meta.comment = found.comment;
    if load {
        if !scans.is_some_and(|scans| ends(data, scans)) {
            return Err(PilError::Truncated);
        }
        source.data = decode(data, &source)?;
    }
    Ok(source)
}

fn decode(data: &[u8], source: &Source) -> Result<Vec<u8>> {
    let failed = |_error| PilError::Decode;
    let mut decompressor = turbojpeg::Decompressor::new().map_err(failed)?;
    decompressor.set_fast_upsample(false).map_err(failed)?;
    // libjpeg warns of much that Pillow reads all the same.
    decompressor.set_accept_warnings(true);
    let header = decompressor.read_header(data).map_err(failed)?;
    if (header.width, header.height) != (source.width as usize, source.height as usize) {
        return Err(PilError::Decode);
    }
    let format = match source.kind {
        Kind::L => turbojpeg::PixelFormat::GRAY,
        Kind::Cmyk => turbojpeg::PixelFormat::CMYK,
        _ => turbojpeg::PixelFormat::RGB,
    };
    let mut pixels = vec![0; source.len()];
    let pitch = header.width.saturating_mul(source.kind.bytes());
    let image = turbojpeg::Image { pixels: pixels.as_mut_slice(), width: header.width, pitch, height: header.height, format };
    decompressor.decompress(data, image).map_err(failed)?;
    // TurboJPEG hands a fatal error that follows a warning on as a warning, and leaves the picture unfinished.
    if decompressor.warning().is_some_and(|said| !WARNINGS.iter().any(|warning| said.starts_with(warning))) {
        return Err(PilError::Decode);
    }
    if source.kind == Kind::Cmyk {
        // Pillow takes every CMYK JPEG to be written as Adobe writes it, inks inverted.
        for byte in &mut pixels {
            *byte = !*byte;
        }
    }
    Ok(pixels)
}

/// `save(.., "JPEG", quality=quality)` of an `RGB` picture: 4:2:0, and the comment the picture was opened with.
pub(crate) fn write(pic: &Picture, quality: i32, comment: Option<&[u8]>) -> Result<Vec<u8>> {
    if pic.mode != Mode::RGB {
        return Err(PilError::BadMode);
    }
    let failed = |_error| PilError::Encode;
    let mut compressor = turbojpeg::Compressor::new().map_err(failed)?;
    compressor.set_quality(quality).map_err(failed)?;
    compressor.set_subsamp(turbojpeg::Subsamp::Sub2x2).map_err(failed)?;
    let image = turbojpeg::Image {
        pixels: pic.data.as_slice(),
        width: pic.width as usize,
        pitch: pic.stride(),
        height: pic.height as usize,
        format: turbojpeg::PixelFormat::RGB,
    };
    let mut out = compressor.compress_to_vec(image).map_err(failed)?;
    if let Some(comment) = comment.filter(|comment| !comment.is_empty()) {
        if comment.len() > MOST_COMMENT {
            return Err(PilError::TooLarge);
        }
        let length = u16::try_from(comment.len().saturating_add(2)).map_err(|_error| PilError::TooLarge)?;
        // Behind the start marker and the JFIF segment, where libjpeg writes it.
        let (_, jfif_end) = segment(&out, 4)?;
        let marked = [&[0xff, 0xfe], length.to_be_bytes().as_slice(), comment].concat();
        out.splice(jfif_end..jfif_end, marked);
    }
    Ok(out)
}
