//! A WOFF2 file taken apart: the tables as they are, and the glyphs of a transformed `glyf` read straight into outlines
//! (<https://www.w3.org/TR/WOFF2/>). Google's typefaces, which the stage serves to the page as they came, are packed so.

use super::font::{Broken, Component, Glyph, Result};
use std::io::Read;

/// No typeface of the stage is nearly as large when unpacked.
const LARGEST: usize = 64 << 20;
const TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm", b"glyf", b"loca", b"prep", b"CFF ", b"VORG",
    b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern", b"LTSH", b"PCLT", b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC",
    b"JSTF", b"MATH", b"CBDT", b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar", b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc",
    b"feat", b"fmtx", b"fvar", b"gvar", b"hsty", b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat",
    b"Gloc", b"Feat", b"Sill",
];

/// Bytes read one value after the other.
#[derive(Clone, Copy)]
pub(super) struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    pub(super) fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(n).ok_or(Broken("cut short"))?;
        self.0 = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.take(N)?.try_into().map_err(|_short| Broken("cut short"))
    }

    pub(super) fn u8(&mut self) -> Result<u8> {
        Ok(u8::from_be_bytes(self.array()?))
    }

    pub(super) fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub(super) fn i16(&mut self) -> Result<i16> {
        Ok(i16::from_be_bytes(self.array()?))
    }

    pub(super) fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    fn size(&mut self) -> Result<usize> {
        usize::try_from(self.u32()?).map_err(|_large| Broken("too large"))
    }

    /// `255UInt16`.
    fn short(&mut self) -> Result<u16> {
        Ok(match self.u8()? {
            253 => self.u16()?,
            255 => u16::from(self.u8()?).saturating_add(253),
            254 => u16::from(self.u8()?).saturating_add(506),
            code => u16::from(code),
        })
    }

    /// `UIntBase128`.
    fn base128(&mut self) -> Result<usize> {
        let mut value = 0_u32;
        for i in 0..5 {
            let byte = self.u8()?;
            if i == 0 && byte == 0x80 || value & 0xFE00_0000 != 0 {
                break;
            }
            value = value << 7 | u32::from(byte & 0x7F);
            if byte & 0x80 == 0 {
                return usize::try_from(value).map_err(|_large| Broken("too large"));
            }
        }
        Err(Broken("no number"))
    }
}

pub(super) struct Unpacked {
    pub data: Vec<u8>,
    /// Where in `data` each table lies.
    pub tables: Vec<([u8; 4], usize, usize)>,
    /// The glyphs, when `glyf` was transformed.
    pub glyphs: Option<Vec<Glyph>>,
    /// `hmtx` was transformed: left side bearings that are the box's left edge are left out.
    pub short_metrics: bool,
}

pub(super) fn unpack(file: &[u8]) -> Result<Unpacked> {
    let mut header = Bytes(file);
    if header.take(4)? != b"wOF2" {
        return Err(Broken("no WOFF2"));
    }
    if header.u32()? == u32::from_be_bytes(*b"ttcf") {
        return Err(Broken("a collection of typefaces"));
    }
    header.u32()?; // length
    let count = header.u16()?;
    header.take(6)?; // reserved, totalSfntSize
    let compressed = header.size()?;
    header.take(24)?; // version, metadata, private data
    let mut tables = Vec::with_capacity(usize::from(count));
    let (mut transformed, mut short_metrics, mut total) = (false, false, 0_usize);
    for _ in 0..count {
        let flags = header.u8()?;
        let tag = match TAGS.get(usize::from(flags & 0x3F)) {
            Some(tag) => **tag,
            None => header.array()?,
        };
        let version = flags >> 6;
        let mut length = header.base128()?;
        let outlines = &tag == b"glyf" || &tag == b"loca";
        if outlines && version == 0 || !outlines && version != 0 {
            length = header.base128()?;
            if outlines {
                transformed = true;
            } else if &tag == b"hmtx" && version == 1 {
                short_metrics = true;
            } else {
                return Err(Broken("an unknown transform"));
            }
        }
        tables.push((tag, total, length));
        total = total.checked_add(length).filter(|&total| total <= LARGEST).ok_or(Broken("too large"))?;
    }
    let mut data = Vec::with_capacity(total);
    let limit = u64::try_from(total).map_err(|_large| Broken("too large"))?;
    brotli_decompressor::Decompressor::new(header.take(compressed)?, 4096)
        .take(limit)
        .read_to_end(&mut data)
        .map_err(|_wrong| Broken("not unpacked"))?;
    if data.len() != total {
        return Err(Broken("cut short"));
    }
    let slice = |tag: &[u8; 4]| {
        let &(_, from, length) = tables.iter().find(|(name, _, _)| name == tag)?;
        data.get(from..from.saturating_add(length))
    };
    let glyphs = if transformed { Some(glyphs(slice(b"glyf").ok_or(Broken("no glyf"))?)?) } else { None };
    Ok(Unpacked { data, tables, glyphs, short_metrics })
}

/// How far one point of the transformed form is from the one before it.
fn triplet(flag: u8, bytes: &mut Bytes<'_>) -> Result<(i32, i32)> {
    let flag = i32::from(flag & 0x7F);
    let signed = |sign: i32, value: i32| if sign & 1 == 1 { value } else { value.saturating_neg() };
    let next = |bytes: &mut Bytes<'_>| bytes.u8().map(i32::from);
    // the parts are bits of the flag and whole bytes, which never carry into each other
    let sum = |a: i32, b: i32| a.saturating_add(b);
    Ok(if flag < 10 {
        (0, signed(flag, sum((flag & 14) << 7, next(bytes)?)))
    } else if flag < 20 {
        (signed(flag, sum((flag.saturating_sub(10) & 14) << 7, next(bytes)?)), 0)
    } else if flag < 84 {
        let b0 = flag.saturating_sub(20);
        let b1 = next(bytes)?;
        (signed(flag, sum(1 | (b0 & 0x30), b1 >> 4)), signed(flag >> 1, sum(1 | (b0 & 0x0C) << 2, b1 & 0x0F)))
    } else if flag < 120 {
        let b0 = flag.saturating_sub(84);
        let x = next(bytes)?;
        let y = next(bytes)?;
        let (high, low) = (b0.checked_div(12).unwrap_or(0), b0.checked_rem(12).unwrap_or(0));
        (signed(flag, sum(1 | high << 8, x)), signed(flag >> 1, sum(1 | (low >> 2) << 8, y)))
    } else if flag < 124 {
        let (a, b, c) = (next(bytes)?, next(bytes)?, next(bytes)?);
        (signed(flag, a << 4 | b >> 4), signed(flag >> 1, (b & 0x0F) << 8 | c))
    } else {
        let (a, b, c, d) = (next(bytes)?, next(bytes)?, next(bytes)?, next(bytes)?);
        (signed(flag, a << 8 | b), signed(flag >> 1, c << 8 | d))
    })
}

fn glyphs(table: &[u8]) -> Result<Vec<Glyph>> {
    let mut header = Bytes(table);
    header.take(4)?; // reserved, optionFlags
    let count = usize::from(header.u16()?);
    header.u16()?; // indexFormat
    let mut sizes = [0; 7];
    for size in &mut sizes {
        *size = header.size()?;
    }
    let mut streams = [Bytes(&[]); 7];
    for (stream, size) in streams.iter_mut().zip(sizes) {
        *stream = Bytes(header.take(size)?);
    }
    let [mut contour_counts, mut point_counts, mut flags, mut coordinates, mut composites, mut boxes, _] = streams;
    let boxed = boxes.take(count.div_ceil(32).saturating_mul(4))?;
    let mut glyphs = Vec::with_capacity(count);
    for glyph in 0..count {
        let contours = contour_counts.i16()?;
        let has_box = boxed.get(glyph >> 3).is_some_and(|byte| byte & (0x80 >> (glyph & 7)) != 0);
        let mut x_min = None;
        let read_box = |boxes: &mut Bytes<'_>| -> Result<i32> {
            let x = boxes.i16()?;
            boxes.take(6)?;
            Ok(i32::from(x))
        };
        glyphs.push(if contours == 0 {
            Glyph::Empty
        } else if contours < 0 {
            if has_box {
                x_min = Some(read_box(&mut boxes)?);
            }
            let (parts, instructed) = Component::read_all(&mut composites)?;
            if instructed {
                coordinates.short()?;
            }
            Glyph::Composite { x_min: x_min.ok_or(Broken("a composite without a box"))?, parts }
        } else {
            let mut ends = Vec::new();
            let mut total = 0_usize;
            for _ in 0..contours {
                total = total.saturating_add(usize::from(point_counts.short()?));
                ends.push(total.checked_sub(1).ok_or(Broken("an empty contour"))?);
            }
            let marks = flags.take(total)?;
            let (mut x, mut y) = (0_i32, 0_i32);
            let mut points = Vec::with_capacity(total);
            let mut on = Vec::with_capacity(total);
            for &mark in marks {
                let (dx, dy) = triplet(mark, &mut coordinates)?;
                x = x.saturating_add(dx);
                y = y.saturating_add(dy);
                points.push((x, y));
                on.push(u8::from(mark >> 7 == 0));
            }
            coordinates.short()?; // the length of the instructions, which are not drawn
            if has_box {
                x_min = Some(read_box(&mut boxes)?);
            }
            let x_min = x_min.or_else(|| points.iter().map(|p| p.0).min()).unwrap_or(0);
            Glyph::Simple { x_min, ends, points, flags: on }
        });
    }
    Ok(glyphs)
}
