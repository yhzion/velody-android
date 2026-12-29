//! The members of a zip archive, as Python's `zipfile` reads them: the end record (and zip64), the central directory, and the
//! ways it unpacks. What Python refuses, or cannot unpack, counts as closed.

use super::{Closed, Look, Looked, Program, Source, Spool};
use std::io::{self, Cursor, Read, SeekFrom, Write};

const END: &[u8] = b"PK\x05\x06";
const CENTRAL: &[u8] = b"PK\x01\x02";
const LOCAL: &[u8] = b"PK\x03\x04";

pub(super) struct Entry {
    pub name: String,
    /// As the directory names it, before what an extra field says instead.
    written: String,
    flags: u16,
    method: u16,
    crc: u32,
    packed: u64,
    size: u64,
    at: u64,
    /// Where the next member begins: no member may reach into it.
    end: u64,
}

fn bytes_at<const N: usize>(bytes: &[u8], at: usize) -> Looked<[u8; N]> {
    bytes.get(at..).and_then(|rest| rest.first_chunk::<N>()).copied().ok_or(Closed)
}

fn u16_at(bytes: &[u8], at: usize) -> Looked<u16> {
    Ok(u16::from_le_bytes(bytes_at(bytes, at)?))
}

fn u32_at(bytes: &[u8], at: usize) -> Looked<u32> {
    Ok(u32::from_le_bytes(bytes_at(bytes, at)?))
}

fn u64_at(bytes: &[u8], at: usize) -> Looked<u64> {
    Ok(u64::from_le_bytes(bytes_at(bytes, at)?))
}

fn sum(one: u64, other: u64) -> Looked<u64> {
    one.checked_add(other).ok_or(Closed)
}

fn read_at(source: &mut dyn Source, at: u64, count: u64) -> Looked<Vec<u8>> {
    source.seek(SeekFrom::Start(at))?;
    let mut held = Vec::new();
    Read::take(&mut *source, count).read_to_end(&mut held)?;
    Ok(held)
}

struct End {
    entries: u64,
    size: u64,
    offset: u64,
    disk: u32,
    start_disk: u32,
    /// Where the record stands that the directory ends at.
    location: u64,
}

impl End {
    /// Where the directory begins, when something may stand before the archive.
    fn begins(&self) -> Looked<u64> {
        self.location.checked_sub(self.size).ok_or(Closed)
    }
}

/// `_EndRecData`; `None` when there is no end record.
fn end(source: &mut dyn Source) -> Looked<Option<End>> {
    const LONGEST: u64 = (1 << 16) + 22;
    let length = source.seek(SeekFrom::End(0))?;
    let Some(last) = length.checked_sub(22) else { return Ok(None) };
    let data = read_at(source, last, 22)?;
    let (record, location) = if data.starts_with(END) && data.ends_with(b"\0\0") {
        (data, last)
    } else {
        let from = length.saturating_sub(LONGEST);
        let tail = read_at(source, from, LONGEST)?;
        let Some(found) = tail.windows(4).rposition(|at| at == END) else { return Ok(None) };
        let Some(record) = tail.get(found..).and_then(|rest| rest.first_chunk::<22>()) else { return Ok(None) };
        (record.to_vec(), sum(from, u64::try_from(found).map_err(|_why| Closed)?)?)
    };
    let mut end = End {
        disk: u32::from(u16_at(&record, 4)?),
        start_disk: u32::from(u16_at(&record, 6)?),
        entries: u64::from(u16_at(&record, 10)?),
        size: u64::from(u32_at(&record, 12)?),
        offset: u64::from(u32_at(&record, 16)?),
        location,
    };
    zip64(source, &mut end)?;
    Ok(Some(end))
}

/// `_EndRecData64`
fn zip64(source: &mut dyn Source, end: &mut End) -> Looked<()> {
    let Some(at) = end.location.checked_sub(20) else { return Ok(()) };
    let locator = read_at(source, at, 20)?;
    if locator.len() != 20 {
        return Err(Closed);
    }
    if !locator.starts_with(b"PK\x06\x07") {
        return Ok(());
    }
    if u32_at(&locator, 4)? != 0 || u32_at(&locator, 16)? > 1 {
        return Err(Closed);
    }
    let claimed = u64_at(&locator, 8)?;
    let mut offset = at.checked_sub(56).ok_or(Closed)?;
    let mut extra = offset.checked_sub(claimed).ok_or(Closed)?;
    let mut record = read_at(source, claimed, 56)?;
    if record.len() != 56 {
        return Err(Closed);
    }
    if !record.starts_with(b"PK\x06\x06") && claimed != offset {
        extra = 0;
        record = read_at(source, offset, 56)?;
    }
    if record.len() != 56 || !record.starts_with(b"PK\x06\x06") {
        return Err(Closed);
    }
    let (size, directory, start) = (u64_at(&record, 4)?, u64_at(&record, 40)?, u64_at(&record, 48)?);
    if start.checked_add(directory) != Some(claimed) || size.checked_add(12) != extra.checked_add(56) {
        return Err(Closed);
    }
    end.disk = u32_at(&record, 16)?;
    end.start_disk = u32_at(&record, 20)?;
    end.entries = u64_at(&record, 32)?;
    end.size = directory;
    end.offset = start;
    offset = offset.checked_sub(extra).ok_or(Closed)?;
    end.location = offset;
    Ok(())
}

/// `zipfile.is_zipfile`
pub(super) fn is_zip(source: &mut dyn Source) -> bool {
    let looked = (|| -> Looked<bool> {
        let Some(end) = end(source)? else { return Ok(false) };
        if end.entries == 0 && end.size == 0 && end.offset == 0 {
            return Ok(true);
        }
        if end.disk != end.start_disk || end.size < 46 {
            return Ok(false);
        }
        let first = read_at(source, end.begins()?, 46)?;
        Ok(first.len() == 46 && first.starts_with(CENTRAL))
    })();
    looked.unwrap_or(false)
}

/// A name in UTF-8, or in the code page of the first PCs, whose letters beyond ASCII no rule of ours looks for.
fn named(bytes: &[u8], utf8: bool) -> Looked<String> {
    if utf8 {
        return String::from_utf8(bytes.to_vec()).map_err(|_why| Closed);
    }
    Ok(bytes
        .iter()
        .map(|byte| if byte.is_ascii() { char::from(*byte) } else { char::from_u32(0xe000 | u32::from(*byte)).unwrap_or('?') })
        .collect())
}

/// `_sanitize_filename`: to the first NUL.
fn sanitized(mut name: String) -> String {
    if let Some(at) = name.find('\0') {
        name.truncate(at);
    }
    name
}

/// The extra fields of a member: the zip64 sizes, and a name in UTF-8 that holds instead.
fn extra(entry: &mut Entry, mut extra: &[u8], name_crc: u32) -> Looked<()> {
    while extra.len() >= 4 {
        let (kind, length) = (u16_at(extra, 0)?, usize::from(u16_at(extra, 2)?));
        let (field, rest) = extra.split_at_checked(length.saturating_add(4)).ok_or(Closed)?;
        let data = field.get(4..).unwrap_or_default();
        if kind == 1 {
            let mut wide = data.as_chunks::<8>().0.iter().map(|chunk| u64::from_le_bytes(*chunk));
            if entry.size == u64::MAX || entry.size == 0xffff_ffff {
                entry.size = wide.next().ok_or(Closed)?;
            }
            if entry.packed == 0xffff_ffff {
                entry.packed = wide.next().ok_or(Closed)?;
            }
            if entry.at == 0xffff_ffff {
                entry.at = wide.next().ok_or(Closed)?;
            }
        } else if kind == 0x7075 && data.first() == Some(&1) && u32_at(data, 1)? == name_crc {
            let instead = std::str::from_utf8(data.get(5..).unwrap_or_default()).map_err(|_why| Closed)?;
            if !instead.is_empty() {
                entry.name = sanitized(instead.to_owned());
            }
        }
        extra = rest;
    }
    Ok(())
}

fn crc_of(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

/// One entry of the central directory, and how many bytes it takes there. `before`: what stands before the archive.
fn entry(left: &[u8], before: i128) -> Looked<(Entry, usize)> {
    let head = left.first_chunk::<46>().ok_or(Closed)?;
    if !head.starts_with(CENTRAL) || head.get(6).is_some_and(|version| *version > 63) {
        return Err(Closed);
    }
    let flags = u16_at(head, 8)?;
    let name_length = usize::from(u16_at(head, 28)?);
    let extra_length = usize::from(u16_at(head, 30)?);
    let comment_length = usize::from(u16_at(head, 32)?);
    let rest = left.get(46..).unwrap_or_default();
    let (name, rest) = rest.split_at_checked(name_length).ok_or(Closed)?;
    let fields = rest.get(..extra_length).unwrap_or(rest);
    let written = named(name, flags & 0x800 != 0)?;
    let mut entry = Entry {
        name: sanitized(written.clone()),
        written,
        flags,
        method: u16_at(head, 10)?,
        crc: u32_at(head, 16)?,
        packed: u64::from(u32_at(head, 20)?),
        size: u64::from(u32_at(head, 24)?),
        at: u64::from(u32_at(head, 42)?),
        end: 0,
    };
    extra(&mut entry, fields, crc_of(name))?;
    entry.at = i128::from(entry.at).checked_add(before).and_then(|at| u64::try_from(at).ok()).ok_or(Closed)?;
    let length = [name_length, extra_length, comment_length].iter().try_fold(46_usize, |all, one| all.checked_add(*one)).ok_or(Closed)?;
    Ok((entry, length))
}

/// The central directory.
pub(super) fn entries(source: &mut dyn Source) -> Looked<Vec<Entry>> {
    let end = end(source)?.ok_or(Closed)?;
    let start = end.begins()?;
    let before = i128::from(start).checked_sub(i128::from(end.offset)).ok_or(Closed)?;
    let held = read_at(source, start, end.size)?;
    let mut left = held.as_slice();
    let mut found = Vec::new();
    let mut total = 0_u64;
    while total < end.size {
        let (entry, length) = entry(left, before)?;
        found.push(entry);
        total = sum(total, u64::try_from(length).map_err(|_why| Closed)?)?;
        left = left.get(length..).unwrap_or_default();
    }
    let mut order: Vec<(u64, usize)> = found.iter().enumerate().map(|(index, entry)| (entry.at, index)).collect();
    order.sort_by_key(|(at, _)| *at);
    let mut after = start;
    for (at, index) in order.into_iter().rev() {
        if let Some(entry) = found.get_mut(index) {
            entry.end = after;
            after = at;
        }
    }
    Ok(found)
}

/// What `zipfile` reads of one member ends at the size the directory gives it, and must have its checksum.
struct Checked<'a> {
    copy: &'a mut Spool,
    crc: flate2::Crc,
}

impl Checked<'_> {
    fn put(&mut self, look: &mut Look<'_>, bytes: &[u8]) -> Looked<()> {
        look.take(bytes.len())?;
        self.crc.update(bytes);
        Ok(self.copy.write_all(bytes)?)
    }

    fn pour(&mut self, from: &mut dyn Read, look: &mut Look<'_>) -> Looked<()> {
        let mut piece = vec![0; 1 << 20];
        loop {
            let count = match from.read(&mut piece) {
                Ok(count) => count,
                Err(why) if why.kind() == io::ErrorKind::Interrupted => continue,
                Err(why) => return Err(why.into()),
            };
            if count == 0 {
                return Ok(());
            }
            self.put(look, piece.get(..count).unwrap_or_default())?;
        }
    }
}

impl Entry {
    pub(super) fn encrypted(&self) -> bool {
        self.flags & 1 != 0
    }

    /// The bytes of a name that the directory does not call UTF-8, to the first NUL.
    pub(super) fn bytes(&self) -> Option<Vec<u8>> {
        // beyond ASCII, `named` keeps a byte as U+E000 and the byte
        (self.flags & 0x800 == 0)
            .then(|| self.written.chars().take_while(|c| *c != '\0').filter_map(|c| u8::try_from(u32::from(c) & 0xff).ok()).collect())
    }

    /// Where the packed bytes begin, after a header of its own that names the same member.
    fn data(&self, source: &mut dyn Source) -> Looked<u64> {
        let head = read_at(source, self.at, 30)?;
        if head.len() != 30 || !head.starts_with(LOCAL) {
            return Err(Closed);
        }
        let flags = u16_at(&head, 6)?;
        let name_length = u64::from(u16_at(&head, 26)?);
        let after_head = sum(self.at, 30)?;
        let name = read_at(source, after_head, name_length)?;
        // compressed patched data, and strong encryption
        if self.flags & (0x20 | 0x40) != 0 || named(&name, flags & 0x800 != 0)? != self.written {
            return Err(Closed);
        }
        let data = sum(sum(after_head, name_length)?, u64::from(u16_at(&head, 28)?))?;
        if sum(data, self.packed)? > self.end && self.end != self.at {
            return Err(Closed); // overlapped entries
        }
        Ok(data)
    }

    /// The bytes of this member into `copy`.
    pub(super) fn copy(&self, source: &mut dyn Source, look: &mut Look<'_>, copy: &mut Spool) -> Looked<()> {
        let data = self.data(source)?;
        source.seek(SeekFrom::Start(data))?;
        let mut packed = Read::take(&mut *source, self.packed);
        let mut into = Checked { copy, crc: flate2::Crc::new() };
        match self.method {
            0 => into.pour(&mut Read::take(packed, self.size), look)?,
            8 => into.pour(&mut Read::take(flate2::read::DeflateDecoder::new(packed), self.size), look)?,
            method => {
                let mut held = Vec::new();
                packed.read_to_end(&mut held)?;
                let (program, input) = match method {
                    12 => (Program::new(["bzip2", "-dc"]), held),
                    93 => (Program::new(["zstd", "-dc"]), held),
                    14 => (Program::new(["xz", "--format=lzma", "-dc"]), self.alone(&held)?),
                    _ => return Err(Closed),
                };
                let room = self.size.min(look.left.saturating_add(1));
                let (said, _) = program.run(look.runtime, &mut Cursor::new(input), room)?.ok_or(Closed)?;
                into.put(look, &said)?;
            }
        }
        if into.crc.sum() != self.crc {
            return Err(Closed);
        }
        Ok(())
    }

    /// The LZMA of a zip as a `.lzma` file has it: its properties, then the size, then the stream.
    fn alone(&self, held: &[u8]) -> Looked<Vec<u8>> {
        let length = usize::from(u16_at(held, 2)?);
        let (properties, stream) = held.get(4..).and_then(|rest| rest.split_at_checked(length)).ok_or(Closed)?;
        Ok([properties, &self.size.to_le_bytes(), stream].concat())
    }
}
