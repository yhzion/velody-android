//! PNG as Pillow 13 reads and writes it (`PngImagePlugin.py`, `ZipDecode.c`, `ZipEncode.c`).
//!
//! What is written has Pillow's chunks and Pillow's filtered rows. The deflated bytes are not the same: Pillow holds
//! zlib-ng 2.3.3, this crate its port zlib-rs, which chooses other matches. Linking zlib-ng here would change the zlib
//! of every other crate of the workspace.

#![deny(clippy::indexing_slicing, clippy::arithmetic_side_effects)]

use crate::open::{Format, Kind, Source, Trans};
use crate::{Mode, Picture, PilError, Result};
use zlib_rs::{Deflate, DeflateConfig, DeflateFlush, Inflate, InflateFlush, Status, Strategy};

pub(crate) const MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
/// The most a compressed text or profile may unpack to.
const MOST_TEXT: usize = 1 << 20;
const MOST_TEXTS: usize = 64 * MOST_TEXT;
/// Start column and row, step across and down of the seven passes of Adam7.
const PASSES: [(usize, usize, usize, usize); 7] =
    [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)];

#[derive(Clone, Copy)]
struct Chunk<'a> {
    name: [u8; 4],
    /// Shorter than the chunk says when the file is cut.
    body: &'a [u8],
    length: usize,
    next: usize,
}

impl Chunk<'_> {
    fn whole(&self) -> Result<()> {
        if self.body.len() == self.length { Ok(()) } else { Err(PilError::Truncated) }
    }
}

/// The chunk that begins at `at`; none when there is no header of one.
fn chunk(data: &[u8], at: usize) -> Option<Chunk<'_>> {
    let start = at.checked_add(8)?;
    let head = data.get(at..start)?;
    let (length, name) = head.split_at_checked(4)?;
    let length = usize::try_from(u32::from_be_bytes(length.try_into().ok()?)).ok()?;
    let name: [u8; 4] = name.try_into().ok()?;
    if !name.iter().all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_') {
        return None;
    }
    let end = start.checked_add(length)?;
    let body = data.get(start..end.min(data.len()))?;
    Some(Chunk { name, body, length, next: end.checked_add(4)? })
}

struct Header {
    depth: u8,
    colour: u8,
    interlaced: bool,
}

impl Header {
    fn samples(&self) -> usize {
        match self.colour {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }

    fn kind(&self) -> Option<Kind> {
        match (self.depth, self.colour) {
            (1, 0) => Some(Kind::Bit),
            (2 | 4 | 8, 0) => Some(Kind::L),
            (16, 0) => Some(Kind::I16),
            (8 | 16, 2) => Some(Kind::Rgb),
            (1 | 2 | 4 | 8, 3) => Some(Kind::P),
            (8, 4) => Some(Kind::La),
            (16, 4) | (8 | 16, 6) => Some(Kind::Rgba),
            _ => None,
        }
    }
}

pub(crate) fn read(data: &[u8], load: bool) -> Result<Source> {
    let mut at = MAGIC.len();
    let mut found: Option<(Source, Header)> = None;
    let mut early = Vec::new();
    let mut texts = 0;
    let first = loop {
        let part = chunk(data, at).ok_or(PilError::Truncated)?;
        match &part.name {
            b"IDAT" => break at,
            b"IEND" => return Err(PilError::Decode),
            _ => {}
        }
        part.whole()?;
        // Every chunk before the pixels is checked against its sum.
        let sum = data.get(part.next.saturating_sub(4)..part.next).and_then(|sum| sum.try_into().ok());
        if sum.map(u32::from_be_bytes) != Some(zlib_rs::crc32::crc32(zlib_rs::crc32::crc32(0, &part.name), part.body)) {
            return Err(PilError::Decode);
        }
        if &part.name == b"IHDR" {
            found = Some(ihdr(part.body)?);
        } else {
            match found.as_mut() {
                Some((source, header)) => take(source, header, part, &mut texts)?,
                None => early.push(part),
            }
        }
        at = part.next;
    };
    let (mut source, header) = found.ok_or(PilError::Decode)?;
    for part in early {
        take(&mut source, &header, part, &mut texts)?;
    }
    if load {
        let end = pixels(&mut source, &header, data, first)?;
        rest(&mut source, &header, data, end, &mut texts)?;
    }
    Ok(source)
}

fn ihdr(body: &[u8]) -> Result<(Source, Header)> {
    let [w0, w1, w2, w3, h0, h1, h2, h3, depth, colour, _, filters, interlace, ..] = *body else {
        return Err(PilError::Decode);
    };
    let header = Header { depth, colour, interlaced: interlace != 0 };
    let kind = header.kind().filter(|_| filters == 0).ok_or(PilError::Decode)?;
    let source = Source::new(Format::Png, kind, u32::from_be_bytes([w0, w1, w2, w3]), u32::from_be_bytes([h0, h1, h2, h3]))?;
    Ok((source, header))
}

fn short(body: &[u8], at: usize) -> Option<u16> {
    let bytes = body.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

/// What a chunk other than the pixels says about the picture.
fn take(source: &mut Source, header: &Header, part: Chunk<'_>, texts: &mut usize) -> Result<()> {
    let body = part.body;
    let need = |length| if body.len() >= length { Ok(()) } else { Err(PilError::Decode) };
    match &part.name {
        b"PLTE" if source.kind == Kind::P => source.palette = body.to_vec(),
        b"tRNS" => match header.colour {
            3 => source.trans = Some(palette_trans(body)),
            0 => {
                need(2)?;
                let value = short(body, 0).ok_or(PilError::Decode)?;
                let value = if header.depth == 1 { if value == 0 { 0 } else { 255 } } else { value };
                source.trans = Some(Trans::One(value));
            }
            2 => {
                need(6)?;
                let value = |at| short(body, at).ok_or(PilError::Decode);
                source.trans = Some(Trans::Colour([value(0)?, value(2)?, value(4)?]));
            }
            _ => {}
        },
        b"eXIf" => source.meta.exif = Some([b"Exif\0\0".as_slice(), body].concat()),
        b"iCCP" => {
            let zero = body.iter().position(|byte| *byte == 0).ok_or(PilError::Decode)?;
            let packed = body.get(zero.saturating_add(1)..).and_then(<[u8]>::split_first);
            let Some((&0, packed)) = packed else { return Err(PilError::Decode) };
            source.meta.icc = unpacked(packed)?;
        }
        b"tEXt" => {
            let (key, value) = split_at_zero(body).unwrap_or((body, &[]));
            text(source, key, Text::Latin(value), texts)?;
        }
        b"zTXt" => {
            let (key, value) = split_at_zero(body).unwrap_or((body, &[]));
            let packed = match value.split_first() {
                Some((&0, packed)) => packed,
                Some(_) => return Err(PilError::Decode),
                None => value,
            };
            let value = unpacked(packed)?.unwrap_or_default();
            text(source, key, Text::Latin(&value), texts)?;
        }
        b"iTXt" => international(source, body, texts)?,
        b"gAMA" => need(4)?,
        b"cHRM" => need(32)?,
        b"sRGB" => need(1)?,
        b"pHYs" => need(9)?,
        b"acTL" => need(8)?,
        _ => {}
    }
    Ok(())
}

/// One see-through entry is its number; anything else is an alpha for each entry.
fn palette_trans(body: &[u8]) -> Trans {
    let mut zeros = body.iter().enumerate().filter(|(_, alpha)| **alpha != 255);
    match (zeros.next(), zeros.next()) {
        (Some((index, 0)), None) => u16::try_from(index).map_or_else(|_| Trans::Palette(body.to_vec()), Trans::One),
        _ => Trans::Palette(body.to_vec()),
    }
}

fn split_at_zero(body: &[u8]) -> Option<(&[u8], &[u8])> {
    let zero = body.iter().position(|byte| *byte == 0)?;
    Some((body.get(..zero)?, body.get(zero.checked_add(1)?..)?))
}

/// A zlib stream of a text or a profile: none when it is no such stream, refused when it unpacks to too much.
fn unpacked(packed: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut inflate = Inflate::new(true, 15);
    let mut out = vec![0; 4096];
    loop {
        let (read, written) = (inflate.total_in(), inflate.total_out());
        let input = usize::try_from(read).ok().and_then(|read| packed.get(read..)).unwrap_or_default();
        let at = usize::try_from(written).unwrap_or(out.len());
        let Some(room) = out.get_mut(at..) else { return Err(PilError::TooLarge) };
        let Ok(status) = inflate.decompress(input, room, InflateFlush::NoFlush) else { return Ok(None) };
        let done = usize::try_from(inflate.total_out()).map_err(|_error| PilError::TooLarge)?;
        if done > MOST_TEXT {
            return Err(PilError::TooLarge);
        }
        // A stream that stops short gives what it holds, as `decompressobj` does.
        if status == Status::StreamEnd || (inflate.total_in() == read && inflate.total_out() == written && done < out.len()) {
            out.truncate(done);
            return Ok(Some(out));
        }
        if done == out.len() {
            out.resize(out.len().saturating_mul(4).min(MOST_TEXT.saturating_add(1)), 0);
        }
    }
}

enum Text<'a> {
    Latin(&'a [u8]),
    Utf(&'a str),
}

/// The keys of `info` that are asked for later.
fn text(source: &mut Source, key: &[u8], value: Text<'_>, texts: &mut usize) -> Result<()> {
    let length = match value {
        Text::Latin(value) => value.len(),
        Text::Utf(value) => value.chars().count(),
    };
    *texts = texts.saturating_add(length);
    if *texts > MOST_TEXTS {
        return Err(PilError::TooLarge);
    }
    // Python holds these as text and writes them as UTF-8.
    let utf = || match value {
        Text::Latin(value) => value.iter().map(|byte| char::from(*byte)).collect::<String>().into_bytes(),
        Text::Utf(value) => value.as_bytes().to_vec(),
    };
    match key {
        b"comment" => source.meta.comment = Some(utf()),
        b"XML:com.adobe.xmp" => source.meta.adobe = Some(utf()),
        b"xmp" => (source.meta.xmp, source.meta.xmp_is_text) = (Some(utf()), true),
        b"exif" => {
            if let Text::Latin(value) = value {
                source.meta.exif = Some(value.to_vec());
            }
        }
        b"Raw profile type exif" => source.meta.profile = Some(utf()),
        _ => {}
    }
    Ok(())
}

fn international(source: &mut Source, body: &[u8], texts: &mut usize) -> Result<()> {
    let Some((key, rest)) = split_at_zero(body) else { return Ok(()) };
    let [packed, method, rest @ ..] = rest else { return Ok(()) };
    let Some((_, rest)) = split_at_zero(rest) else { return Ok(()) };
    let Some((_, value)) = split_at_zero(rest) else { return Ok(()) };
    let plain;
    let value = if *packed == 0 {
        value
    } else if *method == 0 {
        match unpacked(value)? {
            Some(value) => {
                plain = value;
                &plain
            }
            None => return Ok(()),
        }
    } else {
        return Ok(());
    };
    if key == b"XML:com.adobe.xmp" {
        (source.meta.xmp, source.meta.xmp_is_text) = (Some(value.to_vec()), false);
    }
    match std::str::from_utf8(value) {
        Ok(value) => text(source, key, Text::Utf(value), texts),
        Err(_) => Ok(()),
    }
}

/// The bytes of one row of `width` pixels, without its filter byte.
fn row_bytes(width: usize, bits: usize) -> usize {
    width.saturating_mul(bits).div_ceil(8)
}

/// The passes of the picture as (columns, rows, start column, start row, step across, step down).
fn passes(header: &Header, width: usize, height: usize) -> impl Iterator<Item = (usize, usize, usize, usize, usize, usize)> {
    let all: &[_] = if header.interlaced { &PASSES } else { &[(0, 0, 1, 1)] };
    all.iter().filter_map(move |&(col, row, across, down)| {
        let columns = width.saturating_sub(col).div_ceil(across);
        let rows = height.saturating_sub(row).div_ceil(down);
        (columns > 0 && rows > 0).then_some((columns, rows, col, row, across, down))
    })
}

/// Inflates the rows, undoes their filters and puts the pixels in their places. Returns where the chunk after the one
/// that held the last row begins.
fn pixels(source: &mut Source, header: &Header, data: &[u8], first: usize) -> Result<usize> {
    let (width, height) = (source.width as usize, source.height as usize);
    let bits = header.samples().saturating_mul(usize::from(header.depth));
    let size = passes(header, width, height)
        .fold(0_usize, |size, (columns, rows, ..)| size.saturating_add(row_bytes(columns, bits).saturating_add(1).saturating_mul(rows)));
    let mut raw = vec![0; size];
    let mut rows =
        passes(header, width, height).flat_map(|(columns, rows, ..)| std::iter::repeat_n(row_bytes(columns, bits).saturating_add(1), rows));
    let mut row_end = rows.next().unwrap_or(0);
    let mut inflate = Inflate::new(true, 15);
    let mut at = first;
    let mut ended = false;
    let mut done = 0;
    let mut end = data.len();
    while done < size && !ended {
        let Some(part) = chunk(data, at).filter(|part| matches!(&part.name, b"IDAT" | b"DDAT")) else { break };
        at = part.next;
        end = part.next;
        // Pillow hands the inflater a chunk in blocks of 64 KiB and asks for one row at a time. A stream that ends
        // short of the last row is taken only when its end comes in the very call that fills a row.
        for mut input in part.body.chunks(1 << 16) {
            while !input.is_empty() && done < size && !ended {
                let (read, written) = (inflate.total_in(), inflate.total_out());
                let Some(room) = raw.get_mut(done..row_end) else { return Err(PilError::Decode) };
                let status = inflate.decompress(input, room, InflateFlush::NoFlush).map_err(|_error| PilError::Decode)?;
                let read = usize::try_from(inflate.total_in().saturating_sub(read)).map_err(|_error| PilError::Decode)?;
                done = usize::try_from(inflate.total_out()).map_err(|_error| PilError::Decode)?;
                input = input.get(read..).unwrap_or_default();
                if done == row_end {
                    ended = status == Status::StreamEnd;
                    row_end = row_end.saturating_add(rows.next().unwrap_or(0));
                } else if read == 0 && inflate.total_out() == written {
                    break;
                }
            }
        }
    }
    let mut out = vec![0; source.len()];
    let pixel = source.kind.bytes();
    let step = bits.div_ceil(8);
    let mut start = 0_usize;
    for (columns, rows, col, row, across, down) in passes(header, width, height) {
        let length = row_bytes(columns, bits);
        let mut above = vec![0; length];
        let mut line = vec![0; length];
        for y in 0..rows {
            let stop = start.saturating_add(length).saturating_add(1);
            if stop > done {
                // A stream that ends at the end of a row leaves the rest of the picture black.
                if ended && start == done && done > 0 {
                    source.data = out;
                    return Ok(end);
                }
                return Err(PilError::Truncated);
            }
            let Some((&filter, filtered)) = raw.get(start..stop).and_then(<[u8]>::split_first) else { return Err(PilError::Decode) };
            start = stop;
            line.copy_from_slice(filtered);
            unfilter(filter, step, &mut line, &above)?;
            let first = row.saturating_add(y.saturating_mul(down)).saturating_mul(width).saturating_add(col).saturating_mul(pixel);
            let to = out.get_mut(first..).unwrap_or_default();
            unpack(header, &line, to, columns, across.saturating_mul(pixel));
            std::mem::swap(&mut above, &mut line);
        }
    }
    source.data = out;
    Ok(end)
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let (a, b, c) = (i16::from(left), i16::from(up), i16::from(corner));
    let to_left = b.wrapping_sub(c).wrapping_abs();
    let to_up = a.wrapping_sub(c).wrapping_abs();
    let to_corner = a.wrapping_add(b).wrapping_sub(c.wrapping_mul(2)).wrapping_abs();
    if to_left <= to_up && to_left <= to_corner {
        left
    } else if to_up <= to_corner {
        up
    } else {
        corner
    }
}

#[expect(clippy::indexing_slicing, reason = "every index is below the length of the row, and the row above is as long")]
fn unfilter(filter: u8, step: usize, line: &mut [u8], above: &[u8]) -> Result<()> {
    let length = line.len();
    let above = above.get(..length).ok_or(PilError::Decode)?;
    let first = step.min(length);
    let half = |left: u8, up: u8| (u16::from(left).wrapping_add(u16::from(up)) >> 1).to_le_bytes()[0];
    match filter {
        0 => {}
        1 => {
            for at in first..length {
                line[at] = line[at].wrapping_add(line[at.wrapping_sub(step)]);
            }
        }
        2 => {
            for (byte, up) in line.iter_mut().zip(above) {
                *byte = byte.wrapping_add(*up);
            }
        }
        3 => {
            for at in 0..first {
                line[at] = line[at].wrapping_add(above[at] >> 1);
            }
            for at in first..length {
                line[at] = line[at].wrapping_add(half(line[at.wrapping_sub(step)], above[at]));
            }
        }
        4 => {
            for at in 0..first {
                line[at] = line[at].wrapping_add(above[at]);
            }
            for at in first..length {
                let back = at.wrapping_sub(step);
                line[at] = line[at].wrapping_add(paeth(line[back], above[at], above[back]));
            }
        }
        _ => return Err(PilError::Decode),
    }
    Ok(())
}

/// The samples of a row as the bytes of the picture's mode, `stride` apart.
fn unpack(header: &Header, line: &[u8], to: &mut [u8], columns: usize, stride: usize) {
    let targets = to.chunks_mut(stride).take(columns);
    match (header.depth, header.colour) {
        (1 | 2 | 4, colour) => {
            let depth = usize::from(header.depth);
            let mask = (1_u8 << depth).wrapping_sub(1);
            // Grey is stretched over the byte; an entry of the palette stays its number.
            let scale = if colour == 0 { u8::MAX.checked_div(mask).unwrap_or(1) } else { 1 };
            let per = 8_usize.checked_div(depth).unwrap_or(1);
            let values =
                line.iter().flat_map(|byte| (1..=per).map(move |nth| (byte >> 8_usize.saturating_sub(nth.saturating_mul(depth))) & mask));
            for (target, value) in targets.zip(values) {
                if let Some(first) = target.first_mut() {
                    *first = value.wrapping_mul(scale);
                }
            }
        }
        (8, _) => {
            let samples = header.samples();
            for (target, from) in targets.zip(line.chunks_exact(samples)) {
                if let Some(target) = target.get_mut(..samples) {
                    target.copy_from_slice(from);
                }
            }
        }
        (_, 0) => {
            for (target, from) in targets.zip(line.as_chunks::<2>().0) {
                if let Some(target) = target.get_mut(..2) {
                    target.copy_from_slice(&[from[1], from[0]]);
                }
            }
        }
        // Grey with alpha in sixteen bits opens as RGBA.
        (_, 4) => {
            for (target, &[grey, _, alpha, _]) in targets.zip(line.as_chunks::<4>().0) {
                if let Some(target) = target.get_mut(..4) {
                    target.copy_from_slice(&[grey, grey, grey, alpha]);
                }
            }
        }
        _ => {
            let samples = header.samples();
            for (target, from) in targets.zip(line.chunks_exact(samples.saturating_mul(2))) {
                for (byte, pair) in target.iter_mut().zip(from.as_chunks::<2>().0) {
                    *byte = pair[0];
                }
            }
        }
    }
}

/// `load_end`: what stands after the pixels, up to the end chunk.
fn rest(source: &mut Source, header: &Header, data: &[u8], mut at: usize, texts: &mut usize) -> Result<()> {
    while let Some(part) = chunk(data, at) {
        match &part.name {
            b"IEND" | b"fcTL" => break,
            b"IDAT" => part.whole()?,
            _ => {
                part.whole()?;
                take(source, header, part, texts)?;
            }
        }
        at = part.next;
    }
    Ok(())
}

fn put(out: &mut Vec<u8>, name: &[u8; 4], body: &[u8]) -> Result<()> {
    let length = u32::try_from(body.len()).map_err(|_error| PilError::TooLarge)?;
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(name);
    out.extend_from_slice(body);
    out.extend_from_slice(&zlib_rs::crc32::crc32(zlib_rs::crc32::crc32(0, name), body).to_be_bytes());
    Ok(())
}

/// A zlib stream that is written onto the end of a buffer.
struct Packer {
    deflate: Deflate,
    start: usize,
}

impl Packer {
    fn new(config: DeflateConfig, out: &[u8]) -> Self {
        Self { deflate: Deflate::new_with_config(config), start: out.len() }
    }

    fn end(&self) -> usize {
        self.start.saturating_add(usize::try_from(self.deflate.total_out()).unwrap_or(usize::MAX))
    }

    fn pump(&mut self, mut input: &[u8], flush: DeflateFlush, out: &mut Vec<u8>) -> Result<()> {
        loop {
            let at = self.end();
            if out.len().saturating_sub(at) < 1 << 14 {
                out.resize(at.saturating_add(out.len().max(1 << 16)), 0);
            }
            let read = self.deflate.total_in();
            let room = out.get_mut(at..).ok_or(PilError::Encode)?;
            let status = self.deflate.compress(input, room, flush).map_err(|_error| PilError::Encode)?;
            let read = usize::try_from(self.deflate.total_in().saturating_sub(read)).map_err(|_error| PilError::TooLarge)?;
            input = input.get(read..).unwrap_or_default();
            let done = match flush {
                DeflateFlush::Finish => status == Status::StreamEnd,
                // With room left over there is nothing more to hand out.
                _ => input.is_empty() && self.end() < out.len(),
            };
            if done {
                return Ok(());
            }
        }
    }

    fn finish(mut self, out: &mut Vec<u8>) -> Result<()> {
        self.pump(&[], DeflateFlush::Finish, out)?;
        out.truncate(self.end());
        Ok(())
    }
}

/// The sum of a row's bytes as signed distances from zero.
fn weight(row: &[u8]) -> u64 {
    row.iter().map(|byte| u64::from(byte.cast_signed().unsigned_abs())).fold(0, u64::wrapping_add)
}

/// Puts `row` behind its filter byte into `out`: every byte less what `guess` gives for its place.
fn tagged(out: &mut Vec<u8>, tag: u8, row: &[u8], guess: impl Fn(usize) -> u8) {
    out.clear();
    out.push(tag);
    out.extend(row.iter().enumerate().map(|(at, byte)| byte.wrapping_sub(guess(at))));
}

/// Leaves in `best` the row behind the filter byte that Pillow chooses for it: none, up, left or Paeth, the first of the
/// lightest. `tried` is room to work in.
fn filtered(row: &[u8], above: &[u8], step: usize, best: &mut Vec<u8>, tried: &mut Vec<u8>) {
    let left = |row: &[u8], at: usize| at.checked_sub(step).and_then(|back| row.get(back)).copied().unwrap_or(0);
    let up = |at: usize| above.get(at).copied().unwrap_or(0);
    tagged(best, 0, row, |_| 0);
    let mut sum = weight(row);
    for tag in [2, 1, 4] {
        if sum == 0 {
            break;
        }
        match tag {
            2 => tagged(tried, tag, row, up),
            1 => tagged(tried, tag, row, |at| left(row, at)),
            _ => tagged(tried, tag, row, |at| paeth(left(row, at), up(at), left(above, at))),
        }
        let weighed = weight(tried.get(1..).unwrap_or_default());
        if weighed < sum {
            std::mem::swap(best, tried);
            sum = weighed;
        }
    }
}

/// `save(.., "PNG")` of an `L`, `RGB` or `RGBA` picture, with its colour profile when it has one.
pub(crate) fn write(pic: &Picture, icc: Option<&[u8]>) -> Result<Vec<u8>> {
    if pic.width == 0 || pic.height == 0 {
        return Err(PilError::BadSize);
    }
    let colour = match pic.mode {
        Mode::L => 0,
        Mode::RGB => 2,
        Mode::RGBA => 6,
    };
    let mut out = MAGIC.to_vec();
    let [w0, w1, w2, w3] = pic.width.to_be_bytes();
    let [h0, h1, h2, h3] = pic.height.to_be_bytes();
    put(&mut out, b"IHDR", &[w0, w1, w2, w3, h0, h1, h2, h3, 8, colour, 0, 0, 0])?;
    if let Some(icc) = icc.filter(|icc| !icc.is_empty()) {
        let mut body = b"ICC Profile\0\0".to_vec();
        let mut packer = Packer::new(DeflateConfig::new(6), &body);
        packer.pump(icc, DeflateFlush::NoFlush, &mut body)?;
        packer.finish(&mut body)?;
        put(&mut out, b"iCCP", &body)?;
    }
    let mut packed = Vec::new();
    let config = DeflateConfig { level: 6, window_bits: 15, mem_level: 9, strategy: Strategy::Filtered, ..DeflateConfig::default() };
    let mut packer = Packer::new(config, &packed);
    let zero = vec![0; pic.stride()];
    let mut above: &[u8] = &zero;
    let (mut best, mut tried) = (Vec::new(), Vec::new());
    for row in pic.data.chunks_exact(pic.stride()) {
        filtered(row, above, pic.mode.bands(), &mut best, &mut tried);
        packer.pump(&best, DeflateFlush::NoFlush, &mut packed)?;
        above = row;
    }
    packer.finish(&mut packed)?;
    put(&mut out, b"IDAT", &packed)?;
    put(&mut out, b"IEND", &[])?;
    Ok(out)
}
