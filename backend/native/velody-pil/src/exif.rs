//! The turn a picture's tags ask for (`Image.getexif` and `ImageOps.exif_transpose` of Pillow 13). Only the orientation
//! is read, but as Pillow reads it: a tag that cannot be read ends the reading, a header that is none refuses the picture.

#![deny(clippy::indexing_slicing, clippy::arithmetic_side_effects)]

use crate::geometry::TransposeOp;
use crate::open::Meta;
use crate::{PilError, Result};

const ORIENTATION: u16 = 0x0112;

/// How the picture has to be turned to stand as it was taken; none when it stands already.
pub(crate) fn turn(meta: &Meta) -> Result<Option<TransposeOp>> {
    let decoded;
    let exif = match (meta.exif.as_deref(), meta.profile.as_deref()) {
        (None, Some(profile)) => {
            decoded = from_hex(profile)?;
            Some(decoded.as_slice())
        }
        (exif, _) => exif,
    };
    let found = match exif {
        Some(data) => match tag(data) {
            Ok(found) => found,
            // Pillow looks at the tags of a JPEG without a resolution while opening it, and forgets what went wrong.
            Err(_) if meta.lenient => return Ok(None),
            Err(why) => return Err(why),
        },
        None => None,
    };
    let value = match found {
        Some(found) => Some(found),
        None => turn_of_xmp(meta)?.map(f64::from),
    };
    Ok(match value {
        Some(2.0) => Some(TransposeOp::FlipLeftRight),
        Some(3.0) => Some(TransposeOp::Rotate180),
        Some(4.0) => Some(TransposeOp::FlipTopBottom),
        Some(5.0) => Some(TransposeOp::Transpose),
        Some(6.0) => Some(TransposeOp::Rotate270),
        Some(7.0) => Some(TransposeOp::Transverse),
        Some(8.0) => Some(TransposeOp::Rotate90),
        _ => None,
    })
}

/// `_getmp`: how many pictures an `MPF` index names, when its entries are all there.
pub(crate) fn pictures(index: &[u8]) -> Option<u32> {
    let order = match index.get(..4)? {
        b"II*\0" => Order { little: true },
        b"MM\0*" => Order { little: false },
        _ => return None,
    };
    let at = usize::try_from(order.u32(index, 4)?).ok()?;
    let entries = usize::from(order.u16(index, at)?);
    let entry = |tag: u16| {
        (0..entries)
            .filter_map(|nth| {
                let from = at.checked_add(2)?.checked_add(nth.checked_mul(12)?)?;
                index.get(from..from.checked_add(12)?)
            })
            .find(|entry| order.u16(entry, 0) == Some(tag))
    };
    let number = entry(0xb001)?;
    let count = match (order.u16(number, 2)?, order.u32(number, 4)?) {
        (3, 1) => u32::from(order.u16(number, 8)?),
        (4, 1) => order.u32(number, 8)?,
        _ => return None,
    };
    let list = entry(0xb002)?;
    let length = usize::try_from(order.u32(list, 4)?).ok()?;
    if length > 4 {
        let from = usize::try_from(order.u32(list, 8)?).ok()?;
        index.get(from..from.checked_add(length)?)?;
    }
    (u64::from(count).checked_mul(16)? <= u64::try_from(length).ok()?).then_some(count)
}

/// `bytes.fromhex` of all lines after the third.
fn from_hex(profile: &[u8]) -> Result<Vec<u8>> {
    let digits: Vec<u8> =
        profile.split(|byte| *byte == b'\n').skip(3).flatten().copied().filter(|byte| !byte.is_ascii_whitespace()).collect();
    let value = |digit: u8| char::from(digit).to_digit(16).and_then(|value| u8::try_from(value).ok()).ok_or(PilError::Exif);
    digits
        .chunks(2)
        .map(|pair| match *pair {
            [high, low] => Ok((value(high)? << 4) | value(low)?),
            _ => Err(PilError::Exif),
        })
        .collect()
}

fn turn_of_xmp(meta: &Meta) -> Result<Option<u8>> {
    let given = |xmp: &Option<Vec<u8>>| xmp.as_deref().filter(|xmp| !xmp.is_empty()).map(from_xmp);
    if let Some(found) = given(&meta.adobe) {
        return Ok(found);
    }
    match given(&meta.xmp) {
        Some(_) if meta.xmp_is_text => Err(PilError::Exif),
        found => Ok(found.flatten()),
    }
}

/// `tiff:Orientation="6"` or `<tiff:Orientation>6<`, the first of either.
fn from_xmp(xmp: &[u8]) -> Option<u8> {
    const NAME: &[u8] = b"tiff:Orientation";
    xmp.windows(NAME.len()).enumerate().filter(|(_, window)| *window == NAME).find_map(|(at, _)| {
        let rest = xmp.get(at.checked_add(NAME.len())?..)?;
        let rest = rest.strip_prefix(b"=\"").or_else(|| rest.strip_prefix(b">"))?;
        rest.first().filter(|digit| digit.is_ascii_digit()).map(|digit| digit.wrapping_sub(b'0'))
    })
}

#[derive(Clone, Copy)]
struct Order {
    little: bool,
}

impl Order {
    fn u16(self, data: &[u8], at: usize) -> Option<u16> {
        let bytes: [u8; 2] = data.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.little { u16::from_le_bytes(bytes) } else { u16::from_be_bytes(bytes) })
    }

    fn u32(self, data: &[u8], at: usize) -> Option<u32> {
        let bytes: [u8; 4] = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.little { u32::from_le_bytes(bytes) } else { u32::from_be_bytes(bytes) })
    }
}

/// The orientation among the first directory of a TIFF header, as a number; NaN for a value that is no number.
fn tag(mut data: &[u8]) -> Result<Option<f64>> {
    for _ in 0..2 {
        data = data.strip_prefix(b"Exif\0\0").unwrap_or(data);
    }
    if data.is_empty() {
        return Ok(None);
    }
    let order = match data.get(..4) {
        Some(b"MM\0*" | b"MM*\0") => Order { little: false },
        Some(b"II*\0" | b"II\0*") => Order { little: true },
        // A big TIFF with its eight bytes of header only fails in Pillow too.
        Some(b"MM\0+") => Order { little: false },
        _ => return Err(PilError::Exif),
    };
    let first = order.u32(data, 4).ok_or(PilError::Exif)?;
    let Ok(mut at) = usize::try_from(first) else { return Ok(None) };
    let Some(count) = order.u16(data, at) else { return Ok(None) };
    at = at.saturating_add(2);
    let mut total = 0_usize;
    let mut found = None;
    for _ in 0..count {
        let Some(entry) = data.get(at..at.saturating_add(12)) else { break };
        at = at.saturating_add(12);
        let (Some(name), Some(kind), Some(count)) = (order.u16(entry, 0), order.u16(entry, 2), order.u32(entry, 4)) else { break };
        if name == ORIENTATION && found.is_some() {
            continue;
        }
        let unit: usize = match kind {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 | 16 => 8,
            _ => continue,
        };
        let Some(size) = usize::try_from(count).ok().and_then(|count| count.checked_mul(unit)) else { break };
        let value = if size > 4 {
            total = total.saturating_add(size);
            if total > data.len() {
                continue;
            }
            let Some(offset) = order.u32(entry, 8).and_then(|offset| usize::try_from(offset).ok()) else { break };
            // Pillow stops reading the whole directory at a value that the data does not hold.
            let Some(value) = data.get(offset..offset.saturating_add(size)) else { break };
            value
        } else {
            entry.get(8..8_usize.saturating_add(size)).unwrap_or_default()
        };
        if name == ORIENTATION && !value.is_empty() {
            found = Some(number(order, kind, value));
        }
    }
    Ok(found)
}

/// The first of the values, as Python compares it with the numbers 2 to 8.
fn number(order: Order, kind: u16, value: &[u8]) -> f64 {
    let short = |at| order.u16(value, at);
    let long = |at| order.u32(value, at);
    let wide = |at: usize| {
        let (low, high) = (long(at)?, long(at.saturating_add(4))?);
        let (first, second) = if order.little { (high, low) } else { (low, high) };
        Some((u64::from(first) << 32) | u64::from(second))
    };
    let found = match kind {
        3 => short(0).map(f64::from),
        4 | 13 => long(0).map(f64::from),
        6 => value.first().map(|byte| f64::from(byte.cast_signed())),
        8 => short(0).map(|short| f64::from(short.cast_signed())),
        9 => long(0).map(|long| f64::from(long.cast_signed())),
        11 => long(0).map(|bits| f64::from(f32::from_bits(bits))),
        12 => wide(0).map(f64::from_bits),
        16 => wide(0).map(|wide| u32::try_from(wide).map_or(f64::NAN, f64::from)),
        5 => long(0).zip(long(4)).map(|(over, under)| f64::from(over) / f64::from(under)),
        10 => long(0).zip(long(4)).map(|(over, under)| f64::from(over.cast_signed()) / f64::from(under.cast_signed())),
        // Bytes and text are never a turn.
        _ => None,
    };
    found.unwrap_or(f64::NAN)
}
