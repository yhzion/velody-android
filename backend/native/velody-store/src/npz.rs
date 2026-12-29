//! `.npz`, a zip of `.npy` arrays, both ways: what `numpy.load` reads (stored or deflated, each checked against its sum) and
//! what `numpy.savez_compressed` writes.

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use std::io::{self, Read, Write};

/// One array of the file: its shape and its numbers, row by row.
pub struct Array {
    pub shape: Vec<usize>,
    /// `i`, `u`, `f` or `b`, as `numpy` calls it.
    kind: char,
    big_endian: bool,
    size: usize,
    bytes: Vec<u8>,
}

impl Array {
    /// Whether `numpy` calls them `i` or `u`.
    #[must_use]
    pub fn is_whole(&self) -> bool {
        matches!(self.kind, 'i' | 'u')
    }

    /// The bytes of one number, the lowest first, and filled up to eight as its sign says.
    fn wide(&self) -> impl Iterator<Item = [u8; 8]> + '_ {
        self.bytes.chunks_exact(self.size).map(|chunk| {
            let negative = self.kind == 'i' && if self.big_endian { chunk.first() } else { chunk.last() }.is_some_and(|b| *b >= 0x80);
            let mut wide = [if negative { 0xff } else { 0 }; 8];
            for (to, from) in wide.iter_mut().zip(chunk) {
                *to = *from;
            }
            if self.big_endian {
                // The number's own bytes stand first; turned around they are its low ones.
                if let Some(low) = wide.get_mut(..chunk.len()) {
                    low.reverse();
                }
            }
            wide
        })
    }

    /// `array.astype(numpy.int64)`; nothing for what holds no whole numbers.
    #[must_use]
    pub fn int64(&self) -> Vec<i64> {
        if !self.is_whole() {
            return Vec::new();
        }
        self.wide().map(i64::from_le_bytes).collect()
    }

    /// `array.astype(numpy.float64)`, of any of the kinds.
    #[must_use]
    pub fn floats(&self) -> Vec<f64> {
        let (kind, size) = (self.kind, self.size);
        self.wide()
            .map(|wide| {
                let [a, b, c, d, ..] = wide;
                match (kind, size) {
                    ('f', 2) => half_value(u16::from_le_bytes([a, b])),
                    ('f', 4) => f64::from(f32::from_le_bytes([a, b, c, d])),
                    ('f', _) => f64::from_le_bytes(wide),
                    ('i', _) => i64::from_le_bytes(wide) as f64,
                    _ => u64::from_le_bytes(wide) as f64,
                }
            })
            .collect()
    }
}

/// `numpy.float16`, from its bits.
fn half_value(bits: u16) -> f64 {
    let sign = if bits >> 15 == 0 { 1.0 } else { -1.0 };
    let (power, part) = (i32::from((bits >> 10) & 0x1f), f64::from(bits & 0x3ff));
    sign * match power {
        0 => part * 2.0_f64.powi(-24),
        31 if part == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        _ => (1024.0 + part) * 2.0_f64.powi(power.saturating_sub(25)),
    }
}

/// `array.astype(numpy.float16)` of a `float64`: the nearest, of two as near the even one.
#[must_use]
pub fn half(x: f64) -> u16 {
    let bits = x.to_bits();
    let sign = if x.is_sign_negative() { 0x8000_u16 } else { 0 };
    if x.is_nan() {
        return sign | 0x7e00;
    }
    let power = i32::try_from((bits >> 52) & 0x7ff).unwrap_or(0).saturating_sub(1023);
    if power > 15 {
        return sign | 0x7c00;
    }
    if power < -25 {
        return sign;
    }
    let full = (bits & 0x000f_ffff_ffff_ffff) | if power == -1023 { 0 } else { 1 << 52 };
    // how many of the 52 places fall away: more below the smallest normal number
    let drop = u32::try_from(42_i32.saturating_add((-14_i32).saturating_sub(power).max(0))).unwrap_or(63).min(63);
    let kept = full >> drop;
    let rest = full & ((1_u64 << drop).wrapping_sub(1));
    let middle = 1_u64 << drop.saturating_sub(1);
    let kept = kept.wrapping_add(u64::from(rest > middle || (rest == middle && kept & 1 == 1)));
    // `kept` has the hidden one at place 10 where there is one; adding it to the exponent below carries over as it should.
    let base = u64::try_from(power.saturating_add(14).max(0)).unwrap_or(0) << 10;
    let all = base.wrapping_add(kept).min(0x7c00);
    sign | u16::try_from(all).unwrap_or(0x7c00)
}

/// What a number of an array that is written can be.
pub trait Element: Copy {
    /// `dtype.str`
    const DESCR: &'static str;
    fn put(self, out: &mut Vec<u8>);
}

macro_rules! element {
    ($($of:ty => $descr:literal),*) => {$(
        impl Element for $of {
            const DESCR: &'static str = $descr;
            fn put(self, out: &mut Vec<u8>) {
                out.extend_from_slice(&self.to_le_bytes());
            }
        }
    )*};
}
element!(f64 => "<f8", f32 => "<f4", i64 => "<i8", i32 => "<i4", i16 => "<i2", u8 => "|u1", i8 => "|i1");

/// A `float16` by its bits, see [`half`].
#[derive(Clone, Copy)]
pub struct Half(pub u16);

impl Element for Half {
    const DESCR: &'static str = "<f2";
    fn put(self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.0.to_le_bytes());
    }
}

/// One array to be written: a name, the shape, and its numbers row by row.
pub struct Named<'a> {
    name: &'a str,
    /// The `.npy` file.
    file: Vec<u8>,
}

impl<'a> Named<'a> {
    /// The numbers have to be as many as the shape says.
    ///
    /// # Errors
    /// When they are not.
    pub fn new<T: Element>(name: &'a str, shape: &[usize], data: impl IntoIterator<Item = T>) -> io::Result<Self> {
        let count = shape.iter().try_fold(1_usize, |all, &n| all.checked_mul(n)).ok_or(io::ErrorKind::InvalidInput)?;
        let sides: Vec<String> = shape.iter().map(ToString::to_string).collect();
        let tuple = match sides.as_slice() {
            [one] => format!("({one},)"),
            _ => format!("({})", sides.join(", ")),
        };
        let mut head = format!("{{'descr': '{}', 'fortran_order': False, 'shape': {tuple}, }}", T::DESCR);
        // numpy leaves room for the first side to grow, and lines the numbers up at 64 bytes.
        if let Some(first) = sides.first() {
            head.extend(std::iter::repeat_n(' ', 21_usize.saturating_sub(first.len())));
        }
        let used = head.len().saturating_add(11) % 64;
        head.extend(std::iter::repeat_n(' ', 64_usize.saturating_sub(used)));
        head.push('\n');
        let mut file = b"\x93NUMPY\x01\x00".to_vec();
        file.extend_from_slice(&u16::try_from(head.len()).map_err(io::Error::other)?.to_le_bytes());
        file.extend_from_slice(head.as_bytes());
        let start = file.len();
        data.into_iter().for_each(|v| v.put(&mut file));
        let size = file.len().saturating_sub(start);
        let wide = T::DESCR.get(2..).and_then(|n| n.parse::<usize>().ok()).ok_or(io::ErrorKind::InvalidInput)?;
        if count.checked_mul(wide) != Some(size) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{name}: not as many numbers as its shape")));
        }
        Ok(Self { name, file })
    }
}

/// `numpy.savez_compressed(out, **arrays)`. Nothing of the time or the machine is in the file.
///
/// # Errors
/// When `out` takes nothing, or an array is beyond 4 GiB.
pub fn save(out: &mut impl Write, arrays: &[Named<'_>]) -> io::Result<()> {
    const PLAIN: [u8; 4] = [20, 0, 0, 0]; // version needed, flags
    const DEFLATED: [u8; 6] = [8, 0, 0, 0, 0x21, 0]; // method, time, date: 1980-01-01
    let long = |n: usize| u32::try_from(n).map_err(io::Error::other);
    let short = |n: usize| u16::try_from(n).map_err(io::Error::other);
    let (mut at, mut listed) = (0_usize, Vec::new());
    for array in arrays {
        let name = format!("{}.npy", array.name);
        let mut packer = DeflateEncoder::new(Vec::new(), Compression::default());
        packer.write_all(&array.file)?;
        let packed = packer.finish()?;
        let mut crc = Crc::new();
        crc.update(&array.file);
        let mut common = Vec::with_capacity(22);
        common.extend_from_slice(&DEFLATED);
        common.extend_from_slice(&crc.sum().to_le_bytes());
        common.extend_from_slice(&long(packed.len())?.to_le_bytes());
        common.extend_from_slice(&long(array.file.len())?.to_le_bytes());
        common.extend_from_slice(&short(name.len())?.to_le_bytes());
        for part in [b"PK\x03\x04".as_slice(), &PLAIN, &common, &[0, 0], name.as_bytes(), &packed] {
            out.write_all(part)?;
        }
        listed.extend_from_slice(b"PK\x01\x02");
        listed.extend_from_slice(&[20, 3]); // made by: unix
        listed.extend_from_slice(&PLAIN);
        listed.extend_from_slice(&common);
        listed.extend_from_slice(&[0; 8]); // extra, comment, disk, inner attributes
        listed.extend_from_slice(&(0o100_600_u32 << 16).to_le_bytes());
        listed.extend_from_slice(&long(at)?.to_le_bytes());
        listed.extend_from_slice(name.as_bytes());
        at = at.saturating_add(30).saturating_add(name.len()).saturating_add(packed.len());
    }
    let count = short(arrays.len())?.to_le_bytes();
    let tail = [b"PK\x05\x06".as_slice(), &[0; 4], &count, &count, &long(listed.len())?.to_le_bytes(), &long(at)?.to_le_bytes(), &[0, 0]];
    out.write_all(&listed)?;
    tail.iter().try_for_each(|part| out.write_all(part))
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
#[must_use]
pub fn load(zip: &[u8], name: &str) -> Option<Array> {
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
    if !matches!(
        (order, kind, size),
        ('<' | '>' | '|' | '=', 'i' | 'u', 1 | 2 | 4 | 8) | ('<' | '>' | '|' | '=', 'f', 2 | 4 | 8) | ('<' | '>' | '|' | '=', 'b', 1)
    ) {
        return None;
    }
    Some(Array { shape, kind, big_endian: order == '>', size, bytes: bytes.to_vec() })
}

#[cfg(test)]
mod tests {
    use super::{Array, Half, Named, half, half_value, load, save};

    #[test]
    fn whole_numbers_of_any_width_and_order_read_as_int64() {
        let of = |kind, big_endian, size, bytes: &[u8]| Array { shape: Vec::new(), kind, big_endian, size, bytes: bytes.to_vec() }.int64();
        assert_eq!(of('i', false, 2, &[0xfe, 0xff, 1, 1]), [-2, 257]);
        assert_eq!(of('u', false, 2, &[0xfe, 0xff]), [65534]);
        assert_eq!(of('i', true, 2, &[0xff, 0xfe, 1, 0]), [-2, 256]);
        assert_eq!(of('f', false, 4, &[0, 0, 0x80, 0x3f]), [0_i64; 0]);
    }

    #[test]
    fn what_is_written_reads_back() -> std::io::Result<()> {
        let mut file = Vec::new();
        let arrays = [
            Named::new("t", &[2], [0.5_f64, -1.25])?,
            Named::new("xy", &[1, 2], [3.5_f32, -0.0])?,
            Named::new("way", &[3], [Half(half(1.0)), Half(half(-0.1)), Half(half(70000.0))])?,
            Named::new("none", &[0, 133], std::iter::empty::<i32>())?,
        ];
        save(&mut file, &arrays)?;
        let of = |name| load(&file, name).map(|a| (a.shape.clone(), a.floats()));
        assert_eq!(of("t"), Some((vec![2], vec![0.5, -1.25])));
        assert_eq!(of("xy"), Some((vec![1, 2], vec![3.5, -0.0])));
        assert_eq!(of("way"), Some((vec![3], vec![1.0, -0.099_975_585_937_5, f64::INFINITY])));
        assert_eq!(of("none"), Some((vec![0, 133], Vec::new())));
        assert!(Named::new("short", &[3], [1_u8]).is_err());
        Ok(())
    }

    #[test]
    fn a_half_is_the_nearest_and_of_two_the_even_one() {
        for bits in 0..=u16::MAX {
            let x = half_value(bits);
            if !x.is_nan() {
                assert_eq!(half(x), bits, "{x}");
            }
        }
        // between 1 and the next half, and between that and the one after
        let step = 2.0_f64.powi(-10);
        assert_eq!(half(1.0 + step / 2.0), half(1.0));
        assert_eq!(half(1.0 + step * 1.5), half(1.0 + step * 2.0));
        assert_eq!(half(65520.0), 0x7c00);
        assert_eq!(half(65519.0), 0x7bff);
        assert_eq!(half(2.0_f64.powi(-25)), 0);
        assert_eq!(half(2.0_f64.powi(-25) * 1.001), 1);
        assert_eq!(half(-2.0_f64.powi(-14)), 0x8400);
    }
}
