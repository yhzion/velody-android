//! What `numpy.load` reads of a `.npz`: a zip of `.npy` arrays, stored or deflated, each checked against its sum.

use flate2::Crc;
use flate2::read::DeflateDecoder;
use std::io::Read;

/// One array of the file: its shape, and the whole numbers in it, when it holds whole numbers.
pub(crate) struct Array {
    pub(crate) shape: Vec<usize>,
    /// The bytes of the numbers, when `numpy` calls them `i` or `u`.
    whole: Option<Whole>,
}

struct Whole {
    signed: bool,
    big_endian: bool,
    size: usize,
    bytes: Vec<u8>,
}

impl Array {
    pub(crate) fn is_whole(&self) -> bool {
        self.whole.is_some()
    }

    /// `array.astype(numpy.int64)`; nothing for what holds no whole numbers.
    pub(crate) fn int64(&self) -> Vec<i64> {
        let Some(whole) = &self.whole else { return Vec::new() };
        whole
            .bytes
            .chunks_exact(whole.size)
            .map(|chunk| {
                let negative = whole.signed && if whole.big_endian { chunk.first() } else { chunk.last() }.is_some_and(|b| *b >= 0x80);
                let mut wide = [if negative { 0xff } else { 0 }; 8];
                for (to, from) in wide.iter_mut().zip(chunk) {
                    *to = *from;
                }
                if whole.big_endian {
                    // The number's own bytes stand first; turned around they are its low ones.
                    if let Some(low) = wide.get_mut(..chunk.len()) {
                        low.reverse();
                    }
                }
                i64::from_le_bytes(wide)
            })
            .collect()
    }
}

fn two(bytes: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(bytes.get(at..)?.first_chunk().copied()?)))
}

fn four(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..)?.first_chunk().copied()?))
}

fn place(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(four(bytes, at)?).ok()
}

/// The member of this name, unpacked and checked. The last of a name counts, as `zipfile` has it.
fn member(zip: &[u8], name: &str) -> Option<Vec<u8>> {
    let end =
        (0..=zip.len().checked_sub(22)?).rev().take(1 << 16).find(|&at| zip.get(at..).is_some_and(|z| z.starts_with(b"PK\x05\x06")))?;
    let mut at = place(zip, end.checked_add(16)?)?;
    let mut found = None;
    for _ in 0..two(zip, end.checked_add(10)?)? {
        if !zip.get(at..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let (named, extra, comment) = (two(zip, at.checked_add(28)?)?, two(zip, at.checked_add(30)?)?, two(zip, at.checked_add(32)?)?);
        let start = at.checked_add(46)?;
        if zip.get(start..start.checked_add(named)?)? == name.as_bytes() {
            found = Some(at);
        }
        at = start.checked_add(named)?.checked_add(extra)?.checked_add(comment)?;
    }
    let entry = found?;
    let method = two(zip, entry.checked_add(10)?)?;
    let (sum, packed, size) =
        (four(zip, entry.checked_add(16)?)?, place(zip, entry.checked_add(20)?)?, place(zip, entry.checked_add(24)?)?);
    let local = place(zip, entry.checked_add(42)?)?;
    if !zip.get(local..)?.starts_with(b"PK\x03\x04") {
        return None;
    }
    let start = local.checked_add(30)?.checked_add(two(zip, local.checked_add(26)?)?)?.checked_add(two(zip, local.checked_add(28)?)?)?;
    let packed = zip.get(start..start.checked_add(packed)?)?;
    let data = match method {
        0 => packed.get(..size)?.to_vec(),
        8 => {
            let mut data = Vec::new();
            DeflateDecoder::new(packed).take(u64::try_from(size).ok()?).read_to_end(&mut data).ok()?;
            data
        }
        _ => return None,
    };
    let mut crc = Crc::new();
    crc.update(&data);
    (data.len() == size && crc.sum() == sum).then_some(data)
}

/// What stands after `'key':` in the head of an array.
fn value<'a>(head: &'a str, key: &str) -> Option<&'a str> {
    let (_, after) = head.split_once(&format!("'{key}':"))?;
    Some(after.trim_start())
}

/// `numpy.load(file)[name]`; `None` for whatever cannot be read.
pub(crate) fn load(zip: &[u8], name: &str) -> Option<Array> {
    let file = member(zip, &format!("{name}.npy"))?;
    let rest = file.strip_prefix(b"\x93NUMPY")?;
    let (length, start) = match rest.first()? {
        1 => (two(rest, 2)?, 4_usize),
        2 | 3 => (place(rest, 2)?, 6),
        _ => return None,
    };
    let head = std::str::from_utf8(rest.get(start..start.checked_add(length)?)?).ok()?;
    let data = rest.get(start.checked_add(length)?..)?;
    let (descr, _) = value(head, "descr")?.strip_prefix('\'')?.split_once('\'')?;
    let (shape, _) = value(head, "shape")?.strip_prefix('(')?.split_once(')')?;
    let shape: Vec<usize> = shape.split(',').map(str::trim).filter(|n| !n.is_empty()).map(|n| n.parse().ok()).collect::<Option<_>>()?;
    let mut chars = descr.chars();
    let (order, kind) = (chars.next()?, chars.next()?);
    let size: usize = chars.as_str().parse().ok()?;
    let count = shape.iter().try_fold(1_usize, |all, &n| all.checked_mul(n))?;
    let bytes = data.get(..count.checked_mul(size)?)?;
    let whole = match (order, kind, size) {
        ('<' | '>' | '|' | '=', 'i' | 'u', 1 | 2 | 4 | 8) => {
            Some(Whole { signed: kind == 'i', big_endian: order == '>', size, bytes: bytes.to_vec() })
        }
        // Numbers with a fraction and truth values are read and then refused for their kind.
        ('<' | '>' | '|' | '=', 'f' | 'b', _) => None,
        _ => return None,
    };
    Some(Array { shape, whole })
}

#[cfg(test)]
mod tests {
    use super::Array;

    #[test]
    fn whole_numbers_of_any_width_and_order_read_as_int64() {
        let of = |signed, big_endian, size, bytes: &[u8]| {
            Array { shape: Vec::new(), whole: Some(super::Whole { signed, big_endian, size, bytes: bytes.to_vec() }) }.int64()
        };
        assert_eq!(of(true, false, 2, &[0xfe, 0xff, 1, 1]), [-2, 257]);
        assert_eq!(of(false, false, 2, &[0xfe, 0xff]), [65534]);
        assert_eq!(of(true, true, 2, &[0xff, 0xfe, 1, 0]), [-2, 256]);
    }
}
