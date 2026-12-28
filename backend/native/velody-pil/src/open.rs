//! `Image.open(..)` with its `load()`: PNG, JPEG and WebP, the kinds this product stores, in the modes Pillow gives
//! them; and `convert` to the two modes anything here works in.

use crate::convert::muldiv255;
use crate::{Mode, Picture, PilError, Result, jpeg, png, webp};

/// Pillow refuses a picture of more pixels than twice its `MAX_IMAGE_PIXELS`.
const MOST_PIXELS: u64 = 2 * 89_478_485;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Png,
    Jpeg,
    Webp,
}

/// The mode Pillow opens a picture in (`1`, `L`, `LA`, `P`, `RGB`, `RGBA`, `CMYK`, `I;16`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Bit,
    L,
    La,
    P,
    Rgb,
    Rgba,
    Cmyk,
    I16,
}

impl Kind {
    /// Bytes of a pixel in [`Source::data`].
    pub(crate) fn bytes(self) -> usize {
        match self {
            Self::Bit | Self::L | Self::P => 1,
            Self::La | Self::I16 => 2,
            Self::Rgb => 3,
            Self::Rgba | Self::Cmyk => 4,
        }
    }
}

/// `info["transparency"]`: what is see-through in a picture without a band for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Trans {
    /// One grey value, or one entry of the palette.
    One(u16),
    Colour([u16; 3]),
    /// An alpha for each entry of the palette.
    Palette(Vec<u8>),
}

/// What of `info` outlives a picture's pixels.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Meta {
    pub exif: Option<Vec<u8>>,
    /// A PNG's `Raw profile type exif`, in hex: read only where there is no other exif.
    pub profile: Option<Vec<u8>>,
    /// The XMP of a PNG under Adobe's own key.
    pub adobe: Option<Vec<u8>>,
    pub xmp: Option<Vec<u8>>,
    /// `info["xmp"]` is text, as a PNG's own `xmp` key makes it: Python cannot search it and fails.
    pub xmp_is_text: bool,
    pub icc: Option<Vec<u8>>,
    pub comment: Option<Vec<u8>>,
    /// Exif that cannot be read is passed over, not refused.
    pub lenient: bool,
}

/// An opened picture.
#[derive(Clone, Debug)]
pub struct Source {
    pub format: Format,
    pub kind: Kind,
    pub width: u32,
    pub height: u32,
    /// Pixels row by row; a `1` picture holds 0 and 255, an `I;16` one two bytes, low first. Empty until loaded.
    pub data: Vec<u8>,
    /// Red, green and blue of each entry of a `P` picture.
    pub palette: Vec<u8>,
    pub trans: Option<Trans>,
    pub meta: Meta,
}

impl Source {
    pub(crate) fn new(format: Format, kind: Kind, width: u32, height: u32) -> Result<Self> {
        let pixels = u64::from(width.max(1)).saturating_mul(u64::from(height.max(1)));
        if pixels > MOST_PIXELS {
            return Err(PilError::TooLarge);
        }
        if width == 0 || height == 0 {
            return Err(PilError::BadSize);
        }
        Ok(Self { format, kind, width, height, data: Vec::new(), palette: Vec::new(), trans: None, meta: Meta::default() })
    }

    /// The bytes that [`Source::data`] has once it is loaded.
    pub(crate) fn len(&self) -> usize {
        self.width as usize * self.height as usize * self.kind.bytes()
    }

    /// `Image.has_transparency_data`.
    pub fn has_transparency(&self) -> bool {
        matches!(self.kind, Kind::La | Kind::Rgba) || self.trans.is_some()
    }

    fn picture(self, mode: Mode, data: Vec<u8>) -> Result<Picture> {
        Picture::new(mode, self.width, self.height, data)
    }

    /// `convert("RGB")`.
    pub fn into_rgb(mut self) -> Result<Picture> {
        let data = std::mem::take(&mut self.data);
        let data = match self.kind {
            Kind::Rgb => data,
            Kind::Rgba => narrowed(data, |[r, g, b, _]| [r, g, b]),
            Kind::Cmyk => narrowed(data, |cmyk| {
                let [r, g, b, _] = from_cmyk(cmyk);
                [r, g, b]
            }),
            Kind::Bit | Kind::L => spread(&data, 1, |v| [v[0]; 3]),
            Kind::La => spread(&data, 2, |v| [v[0]; 3]),
            Kind::I16 => spread(&data, 2, |v| [clipped(v); 3]),
            Kind::P => spread(&data, 1, |v| {
                let at = usize::from(v[0]) * 3;
                let mut colour = [0; 3];
                if let Some(entry) = self.palette.get(at..at + 3) {
                    colour.copy_from_slice(entry);
                }
                colour
            }),
        };
        self.picture(Mode::RGB, data)
    }

    /// `convert("RGBA")`.
    pub fn into_rgba(mut self) -> Result<Picture> {
        if self.kind == Kind::Rgb && self.trans.is_none() {
            return crate::convert::convert(&self.into_rgb()?, Mode::RGBA);
        }
        let data = std::mem::take(&mut self.data);
        let trans = self.trans.take();
        // The one value that is see-through, cut to a byte as `rgbT2a` cuts it.
        let clear = match trans {
            Some(Trans::One(value)) => Some([value.to_le_bytes()[0]; 3]),
            Some(Trans::Colour(colour)) => Some(colour.map(|value| value.to_le_bytes()[0])),
            Some(Trans::Palette(_)) | None => None,
        };
        let keyed = |colour: [u8; 3]| {
            let [r, g, b] = colour;
            if clear == Some(colour) { [r, g, b, 0] } else { [r, g, b, 255] }
        };
        let data = match self.kind {
            Kind::Rgba => data,
            Kind::Cmyk => {
                let mut data = data;
                for pixel in data.as_chunks_mut::<4>().0 {
                    *pixel = from_cmyk(*pixel);
                }
                data
            }
            Kind::La => spread(&data, 2, |v| [v[0], v[0], v[0], v[1]]),
            Kind::Bit | Kind::L => spread(&data, 1, |v| keyed([v[0]; 3])),
            Kind::I16 => spread(&data, 2, |v| keyed([clipped(v); 3])),
            Kind::Rgb => spread(&data, 3, |v| keyed([v[0], v[1], v[2]])),
            Kind::P => {
                let mut table = [[0, 0, 0, 255]; 256];
                for (entry, colour) in table.iter_mut().zip(self.palette.as_chunks::<3>().0) {
                    entry[..3].copy_from_slice(colour);
                }
                match &trans {
                    Some(Trans::Palette(alphas)) => {
                        for (entry, alpha) in table.iter_mut().zip(alphas) {
                            entry[3] = *alpha;
                        }
                    }
                    Some(Trans::One(index)) => {
                        if let Some(entry) = table.get_mut(usize::from(*index)) {
                            entry[3] = 0;
                        }
                    }
                    Some(Trans::Colour(_)) | None => {}
                }
                spread(&data, 1, |v| table[usize::from(v[0])])
            }
        };
        self.picture(Mode::RGBA, data)
    }
}

/// `I;16` to eight bits: what does not fit is white.
fn clipped(value: &[u8]) -> u8 {
    if value[1] == 0 { value[0] } else { 255 }
}

fn from_cmyk([c, m, y, k]: [u8; 4]) -> [u8; 4] {
    let rest = 255 - k;
    let ink = |value| rest.saturating_sub(muldiv255(value, rest));
    [ink(c), ink(m), ink(y), 255]
}

/// Four bytes a pixel to three, in place.
fn narrowed(mut data: Vec<u8>, pixel: impl Fn([u8; 4]) -> [u8; 3]) -> Vec<u8> {
    let pixels = data.len() / 4;
    for at in 0..pixels {
        let mut from = [0; 4];
        from.copy_from_slice(&data[at * 4..at * 4 + 4]);
        data[at * 3..at * 3 + 3].copy_from_slice(&pixel(from));
    }
    data.truncate(pixels * 3);
    data
}

fn spread<const N: usize>(data: &[u8], step: usize, pixel: impl Fn(&[u8]) -> [u8; N]) -> Vec<u8> {
    let mut out = vec![0; data.len() / step * N];
    for (to, from) in out.as_chunks_mut::<N>().0.iter_mut().zip(data.chunks_exact(step)) {
        *to = pixel(from);
    }
    out
}

fn read(data: &[u8], load: bool) -> Result<Source> {
    if data.starts_with(png::MAGIC) {
        png::read(data, load)
    } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
        jpeg::read(data, load)
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        webp::read(data, load)
    } else {
        Err(PilError::Decode)
    }
}

/// What `Image.open` alone finds out: kind, size and what stands before the pixels.
pub fn header(data: &[u8]) -> Result<Source> {
    read(data, false)
}

/// `Image.open` and `load`.
pub fn open(data: &[u8]) -> Result<Source> {
    read(data, true)
}
