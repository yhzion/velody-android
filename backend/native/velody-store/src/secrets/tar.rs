//! The regular files of a tar archive, as Python's `tarfile` in mode `r:` finds them: ustar, GNU long names and pax headers.
//! Sparse files are not read: such an archive counts as closed.

use super::{Closed, Looked, Source};
use std::collections::HashMap;
use std::io::{Read, SeekFrom};

const BLOCK: u64 = 512;
/// So many extension headers may stand before one member.
const CHAIN: u32 = 32;

pub(super) struct Member {
    pub name: String,
    /// Where its bytes begin, and how many they are.
    pub at: u64,
    pub size: u64,
}

struct Header {
    name: String,
    size: u64,
    kind: u8,
}

/// Why no header could be read where one should stand.
enum Bad {
    /// Nothing there, or a block of zeros: the end, unless it is the first.
    End {
        zeros: bool,
    },
    Invalid,
}

fn padded(size: u64) -> Looked<u64> {
    size.checked_next_multiple_of(BLOCK).ok_or(Closed)
}

/// `nts`: to the first NUL.
fn words(field: &[u8]) -> &[u8] {
    field.split(|byte| *byte == 0).next().unwrap_or_default()
}

/// `nti`: a number in octal, or in base 256.
fn number(field: &[u8]) -> Result<u64, Bad> {
    match field.split_first() {
        Some((0o200, rest)) => rest.iter().try_fold(0_u64, |n, byte| n.checked_mul(256).map(|n| n | u64::from(*byte))).ok_or(Bad::Invalid),
        Some((0o377, _)) => Err(Bad::Invalid), // below zero: nothing that an archive of files holds
        _ => {
            let written = std::str::from_utf8(words(field)).ok().filter(|written| written.is_ascii()).ok_or(Bad::Invalid)?.trim();
            if written.is_empty() {
                return Ok(0);
            }
            u64::from_str_radix(written, 8).map_err(|_why| Bad::Invalid)
        }
    }
}

fn header(source: &mut dyn Source, at: u64, followed: bool) -> Result<Header, Bad> {
    source.seek(SeekFrom::Start(at)).map_err(|_why| Bad::Invalid)?;
    let mut block = Vec::with_capacity(512);
    Read::take(&mut *source, BLOCK).read_to_end(&mut block).map_err(|_why| Bad::Invalid)?;
    if block.len() != 512 {
        return Err(Bad::End { zeros: false });
    }
    if block.iter().all(|byte| *byte == 0) {
        return Err(Bad::End { zeros: true });
    }
    let field = |from: usize, to: usize| block.get(from..to).unwrap_or_default();
    let checksum = number(field(148, 156))?;
    let summed = |signed: bool| {
        block.iter().enumerate().fold(0_i64, |sum, (at, byte)| {
            let byte = if (148..156).contains(&at) { b' ' } else { *byte };
            sum.saturating_add(if signed { i64::from(byte.cast_signed()) } else { i64::from(byte) })
        })
    };
    let checksum = i64::try_from(checksum).map_err(|_why| Bad::Invalid)?;
    if checksum != summed(false) && checksum != summed(true) {
        return Err(Bad::Invalid);
    }
    for (from, to) in [(100, 108), (108, 116), (116, 124), (136, 148), (329, 337), (337, 345)] {
        number(field(from, to))?;
    }
    let mut name = String::from_utf8_lossy(words(field(0, 100))).into_owned();
    let size = number(field(124, 136))?;
    let mut kind = *block.get(156).ok_or(Bad::Invalid)?;
    if !followed && kind == 0 && name.ends_with('/') {
        kind = b'5';
    }
    if kind == b'5' {
        name.truncate(name.trim_end_matches('/').len());
    }
    let prefix = words(field(345, 500));
    if !prefix.is_empty() && !matches!(kind, b'L' | b'K' | b'S') {
        name = format!("{}/{name}", String::from_utf8_lossy(prefix));
    }
    Ok(Header { name, size, kind })
}

/// The records of a pax header, `"%d %s=%s\n"`.
fn records(mut said: &[u8], into: &mut HashMap<String, String>) -> Looked<()> {
    while said.first().is_some_and(|byte| *byte != 0) {
        let digits = said.iter().take(21).take_while(|byte| byte.is_ascii_digit()).count();
        if digits == 0 || digits > 20 || said.get(digits) != Some(&b' ') {
            return Err(Closed);
        }
        let length = std::str::from_utf8(said.get(..digits).ok_or(Closed)?).ok().and_then(|n| n.parse::<usize>().ok()).ok_or(Closed)?;
        if length < 5 || length > said.len() {
            return Err(Closed);
        }
        let (record, rest) = said.split_at(length);
        let pair = record.get(digits.saturating_add(1)..length.saturating_sub(1)).ok_or(Closed)?;
        let mut halves = pair.splitn(2, |byte| *byte == b'=');
        let (Some(key), Some(value)) = (halves.next(), halves.next()) else { return Err(Closed) };
        if key.is_empty() || record.last() != Some(&b'\n') {
            return Err(Closed);
        }
        into.insert(String::from_utf8_lossy(key).into_owned(), String::from_utf8_lossy(value).into_owned());
        said = rest;
    }
    Ok(())
}

/// Every regular file of the archive, in the order it stands.
pub(super) fn members(source: &mut dyn Source) -> Looked<Vec<Member>> {
    let length = source.seek(SeekFrom::End(0))?;
    let mut global: HashMap<String, String> = HashMap::new();
    let mut found = Vec::new();
    let mut at = 0_u64;
    loop {
        if at > length {
            return Err(Closed); // unexpected end of data
        }
        let first = at == 0;
        let head = match header(source, at, false) {
            Ok(head) => head,
            Err(Bad::End { zeros: true }) => return Ok(found),
            Err(Bad::End { zeros: false } | Bad::Invalid) if !first => return Ok(found),
            Err(_) => return Err(Closed),
        };
        let mut head = head;
        let mut data = at.checked_add(BLOCK).ok_or(Closed)?;
        // What the headers before a member say of it: the outermost holds over those inside.
        let mut said: Vec<(Option<String>, Option<u64>)> = Vec::new();
        let mut chain = 0_u32;
        while matches!(head.kind, b'L' | b'K' | b'x' | b'X' | b'g') {
            chain = chain.saturating_add(1);
            if chain > CHAIN {
                return Err(Closed);
            }
            source.seek(SeekFrom::Start(data))?;
            let mut held = Vec::new();
            Read::take(&mut *source, padded(head.size)?).read_to_end(&mut held)?;
            match head.kind {
                b'L' => said.push((Some(String::from_utf8_lossy(words(&held)).into_owned()), None)),
                b'K' => {}
                kind => {
                    let mut own = global.clone();
                    records(&held, if kind == b'g' { &mut global } else { &mut own })?;
                    if kind != b'g' {
                        let size = own.get("size").map(|size| size.trim().parse::<u64>().unwrap_or(0));
                        said.push((own.get("path").map(|path| path.trim_end_matches('/').to_owned()), size));
                    }
                }
            }
            let next = data.checked_add(padded(head.size)?).ok_or(Closed)?;
            head = header(source, next, true).map_err(|_why| Closed)?;
            data = next.checked_add(BLOCK).ok_or(Closed)?;
        }
        if head.kind == b'S' || global.keys().any(|key| key.starts_with("GNU.sparse.")) {
            return Err(Closed);
        }
        let regular = matches!(head.kind, b'0' | 0 | b'7');
        let supported = regular || matches!(head.kind, b'1' | b'2' | b'3' | b'4' | b'5' | b'6');
        let mut name = global.get("path").map_or(head.name, |path| path.trim_end_matches('/').to_owned());
        let mut size = global.get("size").map_or(head.size, |size| size.trim().parse().unwrap_or(0));
        let mut skipped = if regular || !supported { head.size } else { 0 };
        for (path, sized) in said.into_iter().rev() {
            if let Some(path) = path {
                name = path;
            }
            if let Some(sized) = sized {
                size = sized;
                if regular || !supported {
                    skipped = sized;
                }
            }
        }
        if regular {
            found.push(Member { name, at: data, size });
        }
        at = data.checked_add(padded(skipped)?).ok_or(Closed)?;
    }
}
