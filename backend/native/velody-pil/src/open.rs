//! `Image.open(..)` with its `load()`: PNG, JPEG and WebP, the kinds this product stores, in the modes Pillow gives
//! them; and `convert` to the two modes anything here works in.

use crate::convert::muldiv255;
use crate::geometry::TransposeOp;
use crate::resample::{self, ResampleFilter};
use crate::{Mode, Picture, PilError, Result, exif, jpeg, png, webp};

/// Pillow refuses a picture of more pixels than twice its `MAX_IMAGE_PIXELS`.
const MOST_PIXELS: u64 = 2 * 89_478_485;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Png,
    Jpeg,
    /// A JPEG that names more pictures in an `MPF` segment, as a phone camera writes it.
    Mpo,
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
    /// Of a JPEG that was decoded smaller: how large it is, and how many of its pixels became one along a side.
    pub(crate) drafted: Option<((u32, u32), u32)>,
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
        Ok(Self { format, kind, width, height, data: Vec::new(), palette: Vec::new(), trans: None, meta: Meta::default(), drafted: None })
    }

    /// The bytes that [`Source::data`] has once it is loaded.
    pub(crate) fn len(&self) -> usize {
        self.width as usize * self.height as usize * self.kind.bytes()
    }

    /// The turn `ImageOps.exif_transpose` gives this picture; none when it stands already.
    pub fn turn(&self) -> Result<Option<TransposeOp>> {
        exif::turn(&self.meta)
    }

    /// What `WebPImagePlugin` makes of a picture before it saves it: `RGB` and `RGBA` stay, the rest is converted to one of
    /// them, `RGBA` where it has transparency.
    pub fn into_webp_frame(self) -> Result<Picture> {
        match self.kind {
            Kind::Rgb => self.into_rgb(),
            Kind::Rgba => self.into_rgba(),
            Kind::Bit | Kind::L | Kind::La | Kind::P | Kind::Cmyk | Kind::I16 => {
                if self.has_transparency() {
                    self.into_rgba()
                } else {
                    self.into_rgb()
                }
            }
        }
    }

    /// `Image.thumbnail((wide, high))` with a reducing gap of 2, of a picture that was drafted before. The picture stays in its mode: `1`
    /// and `P` are sampled nearest, `LA` and `RGBA` premultiplied, `CMYK` band by band.
    pub fn thumbnail(mut self, wide: u32, high: u32, filter: &str) -> Result<Self> {
        let (width, height) = (self.width, self.height);
        let (whole, scale) = self.drafted.unwrap_or(((width, height), 1));
        let Some(size) = crate::thumbnail_size(whole, (f64::from(wide), f64::from(high))) else { return Ok(self) };
        if size == (width, height) {
            return Ok(self);
        }
        // the edge of a drafted picture may lie within its last pixels
        let side = |side: u32| (f64::from(side) / f64::from(scale)) as f32;
        let part = Some((0.0, 0.0, side(whole.0), side(whole.1)));
        let fit = |pic: &Picture, filter: &str| crate::resize(pic, size, filter, part, Some(2.0));
        let data = std::mem::take(&mut self.data);
        let (shrunk, data) = match self.kind {
            Kind::Bit | Kind::P | Kind::L => {
                let filter = if self.kind == Kind::L { filter } else { "NEAREST" };
                let small = fit(&Picture::new(Mode::L, width, height, data)?, filter)?;
                ((small.width, small.height), small.data)
            }
            Kind::Rgb => {
                let small = fit(&Picture::new(Mode::RGB, width, height, data)?, filter)?;
                ((small.width, small.height), small.data)
            }
            Kind::Rgba => {
                let small = fit(&Picture::new(Mode::RGBA, width, height, data)?, filter)?;
                ((small.width, small.height), small.data)
            }
            Kind::La => {
                let spread = spread(&data, 2, |v| [v[0], v[0], v[0], v[1]]);
                let small = fit(&Picture::new(Mode::RGBA, width, height, spread)?, filter)?;
                ((small.width, small.height), small.data.as_chunks::<4>().0.iter().flat_map(|&[v, _, _, a]| [v, a]).collect())
            }
            // Nothing is multiplied by the fourth band.
            Kind::Cmyk => {
                let whole = Picture::new(Mode::RGBA, width, height, data)?;
                let [c, m, y, k] = [0, 1, 2, 3].map(|band| fit(&crate::convert::band(&whole, band)?, filter));
                let (c, m, y, k) = (c?, m?, y?, k?);
                let data = (0..c.data.len()).flat_map(|at| [c.data[at], m.data[at], y.data[at], k.data[at]]).collect();
                ((c.width, c.height), data)
            }
            Kind::I16 => (size, deep_thumbnail((width, height), data, size, ResampleFilter::from_name(filter).ok_or(PilError::BadValue)?)?),
        };
        (self.width, self.height) = shrunk;
        self.data = data;
        Ok(self)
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

/// `thumbnail` of `I;16`: Pillow cannot reduce it, and resamples its 16 bits in doubles.
fn deep_thumbnail((width, height): (u32, u32), data: Vec<u8>, (w, h): (u32, u32), filter: ResampleFilter) -> Result<Vec<u8>> {
    if (f64::from(width) / f64::from(w) / 2.0) as u32 > 1 || (f64::from(height) / f64::from(h) / 2.0) as u32 > 1 {
        return Err(PilError::BadMode);
    }
    let across = resample::weights(width as usize, w as usize, filter)?;
    let down = resample::weights(height as usize, h as usize, filter)?;
    let value = |sum: f64| (if sum >= 0.0 { sum + 0.5 } else { sum - 0.5 } as i64).clamp(0, 65535) as u16;
    // The pass that leaves less to do goes first, as in `ImagingResample`.
    let downward_first = i64::from(height) - i64::from(h) > 0 && i64::from(height) - i64::from(h) > (i64::from(width) - i64::from(w)) * 2;
    let columns = |from: &[u16], wide: usize, high: usize| -> Vec<u16> {
        (0..high)
            .flat_map(|row| across.iter().map(move |(first, k)| (row, first, k)))
            .map(|(row, first, k)| value(k.iter().enumerate().map(|(i, k)| f64::from(from[row * wide + first + i]) * k).sum()))
            .collect()
    };
    let rows = |from: &[u16], wide: usize| -> Vec<u16> {
        down.iter()
            .flat_map(|(first, k)| (0..wide).map(move |column| (first, k, column)))
            .map(|(first, k, column)| value(k.iter().enumerate().map(|(i, k)| f64::from(from[(first + i) * wide + column]) * k).sum()))
            .collect()
    };
    let data: Vec<u16> = data.as_chunks::<2>().0.iter().map(|&two| u16::from_le_bytes(two)).collect();
    let out = if downward_first {
        let half = if h == height { data } else { rows(&data, width as usize) };
        if w == width { half } else { columns(&half, width as usize, h as usize) }
    } else {
        let half = if w == width { data } else { columns(&data, width as usize, height as usize) };
        if h == height { half } else { rows(&half, w as usize) }
    };
    Ok(out.into_iter().flat_map(u16::to_le_bytes).collect())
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

fn read(data: &[u8], load: bool, draft: Option<(u32, u32)>) -> Result<Source> {
    if data.starts_with(png::MAGIC) {
        png::read(data, load)
    } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
        jpeg::read(data, load, draft)
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        webp::read(data, load)
    } else {
        Err(PilError::Decode)
    }
}

/// What `Image.open` alone finds out: kind, size and what stands before the pixels.
pub fn header(data: &[u8]) -> Result<Source> {
    read(data, false, None)
}

/// `Image.open` and `load`.
pub fn open(data: &[u8]) -> Result<Source> {
    read(data, true, None)
}

/// `Image.open`, `draft("RGB", size)` and `load`: a JPEG is decoded no larger than this size asks for; the others heed
/// no draft.
pub fn open_drafted(data: &[u8], size: (u32, u32)) -> Result<Source> {
    // from here on the picture is as large as it was decoded
    Ok(Source { drafted: None, ..read(data, true, Some(size))? })
}

/// `Image.open` and `thumbnail(size)`, which drafts by itself and does not forget how large the picture is.
pub fn thumbnail(data: &[u8], (wide, high): (u32, u32), filter: &str) -> Result<Source> {
    read(data, true, Some((wide.saturating_mul(2), high.saturating_mul(2))))?.thumbnail(wide, high, filter)
}
