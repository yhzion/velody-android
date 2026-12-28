//! B7, his papers as they are shown (`paper.py`): the pages of a PDF as pictures, a picture or a page of HTML as it is (the
//! server gives those out shut in), and of the rest the words and the tables. What is made to be fetched lies in the shelf
//! (`DATA/papers`), by what the file was when it was read. The rules are in `velody_logic::paper`.

#![allow(dead_code, reason = "asked by the cards (S12) and the server's upkeep (S2), which are not ported yet")]

use serde::Serialize;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};
use velody_logic::paper::{self as rules, Block, Cut, Drawn, Element, How, Parts};
use velody_logic::sys;
use velody_out::run::{self, CollectSpec, CommandSpec, StdinSpec};
use velody_serve::{Cancel, until};

/// XML nests no deeper than this: what a document writes is far flatter.
const DEPTH: usize = 2000;

/// What there is to see of a file.
#[derive(Debug, Serialize)]
pub(crate) struct Shown {
    pub name: String,
    #[serde(flatten)]
    pub there: There,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum There {
    Note { note: &'static str },
    Drawn(Drawn),
    Read(Cut),
}

/// An exception that `shown` does not catch, by its class: a cell that names shared words that are not there, a part that is
/// encrypted or does not unpack.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Raised(pub &'static str);

/// Why a file is not shown: what Python catches and answers with `UNSHOWN`, or what it lets through.
#[derive(Debug)]
enum Stop {
    Unshown(String),
    Raised(&'static str),
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Unshown(format!("OSError: {error}"))
    }
}

fn unshown(why: &str) -> Stop {
    Stop::Unshown(why.to_owned())
}

// ------------------------------------------------------------------ a packed file, as `zipfile` reads it

struct Entry {
    method: u16,
    flags: u16,
    crc: u32,
    packed: u64,
    size: u64,
    /// Where the local header is, in the file.
    at: u64,
    /// Where the next one, or the directory, begins.
    end: u64,
    written: Vec<u8>,
}

struct Packed {
    file: File,
    length: u64,
    names: Vec<String>,
    /// The last entry of a name.
    entries: HashMap<String, Entry>,
}

fn bad(why: &str) -> Stop {
    Stop::Unshown(format!("BadZipFile: {why}"))
}

fn little(bytes: &[u8], at: usize, width: usize) -> Result<u64, Stop> {
    let part = at.checked_add(width).and_then(|end| bytes.get(at..end)).ok_or_else(|| bad("cut short"))?;
    Ok(part.iter().rev().fold(0, |value, &b| value << 8 | u64::from(b)))
}

fn short(bytes: &[u8], at: usize) -> Result<u16, Stop> {
    Ok(u16::try_from(little(bytes, at, 2)?).unwrap_or(u16::MAX))
}

fn place(value: u64) -> Result<usize, Stop> {
    usize::try_from(value).map_err(|_large| bad("too large"))
}

/// The upper half of code page 437, in which a name without the UTF-8 mark is written.
const CP437: &str =
    "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";

fn decoded(name: &[u8], flags: u16) -> Result<String, Stop> {
    if flags & 0x800 != 0 {
        return String::from_utf8(name.to_vec()).map_err(|_wrong| unshown("UnicodeDecodeError"));
    }
    let upper = |b: u8| usize::from(b).checked_sub(128).and_then(|at| CP437.chars().nth(at)).unwrap_or(char::from(b));
    Ok(name.iter().map(|&b| upper(b)).collect())
}

impl Packed {
    fn open(path: &Path) -> Result<Self, Stop> {
        let mut file = File::open(path)?;
        let length = file.seek(SeekFrom::End(0))?;
        // the end of the directory: at the very end, or before a comment of at most 65535 bytes
        let from = length.saturating_sub((1 << 16) + 22);
        file.seek(SeekFrom::Start(from))?;
        let mut tail = Vec::new();
        (&mut file).take((1 << 16) + 22).read_to_end(&mut tail)?;
        let last = tail.len().checked_sub(22).ok_or_else(|| bad("File is not a zip file"))?;
        let plain = tail.get(last..).is_some_and(|end| end.starts_with(b"PK\x05\x06") && end.ends_with(b"\0\0"));
        let found = if plain { Some(last) } else { tail.windows(4).rposition(|w| w == b"PK\x05\x06") };
        let found = found.filter(|&at| at <= last).ok_or_else(|| bad("File is not a zip file"))?;
        let end = tail.get(found..).unwrap_or_default();
        let (mut directory_size, mut offset) = (little(end, 12, 4)?, little(end, 16, 4)?);
        let mut ends_at = from.saturating_add(u64::try_from(found).unwrap_or(0));
        // the 64-bit end of the directory, whose locator stands just before
        if let Some(locator) = ends_at.checked_sub(20) {
            file.seek(SeekFrom::Start(locator))?;
            let mut mark = [0; 20];
            file.read_exact(&mut mark)?;
            if mark.starts_with(b"PK\x06\x07")
                && let Some(record) = locator.checked_sub(56)
            {
                file.seek(SeekFrom::Start(record))?;
                let mut wide = [0; 56];
                file.read_exact(&mut wide)?;
                if wide.starts_with(b"PK\x06\x06") {
                    (directory_size, offset) = (little(&wide, 40, 8)?, little(&wide, 48, 8)?);
                    ends_at = record;
                }
            }
        }
        // bytes before the archive move everything
        let before = ends_at.checked_sub(directory_size).and_then(|at| at.checked_sub(offset)).ok_or_else(|| bad("Bad offset"))?;
        let start = offset.saturating_add(before);
        file.seek(SeekFrom::Start(start))?;
        let mut directory = Vec::new();
        (&mut file).take(directory_size).read_to_end(&mut directory)?;
        let mut names = Vec::new();
        let mut listed: Vec<(String, Entry)> = Vec::new();
        let mut at = 0_usize;
        while u64::try_from(at).is_ok_and(|at| at < directory_size) {
            let head = directory.get(at..).unwrap_or_default();
            if head.len() < 46 || !head.starts_with(b"PK\x01\x02") {
                return Err(bad("Bad magic number for central directory"));
            }
            if head.get(6).is_some_and(|&version| version > 63) {
                return Err(Stop::Raised("NotImplementedError"));
            }
            let flags = short(head, 8)?;
            let (name_length, extra_length, comment) =
                (place(little(head, 28, 2)?)?, place(little(head, 30, 2)?)?, place(little(head, 32, 2)?)?);
            let name_end = name_length.saturating_add(46);
            // a name or a field that runs past the directory is read as far as it goes
            let upto = |from: usize, to: usize| head.get(from.min(head.len())..to.min(head.len())).unwrap_or_default();
            let written = upto(46, name_end);
            let extra = upto(name_end, name_end.saturating_add(extra_length));
            let (mut size, mut packed, mut header) = (little(head, 24, 4)?, little(head, 20, 4)?, little(head, 42, 4)?);
            // 64-bit values stand in the extra field for those that are all ones
            let mut field = 0_usize;
            while field.saturating_add(4) <= extra.len() {
                let (id, length) = (little(extra, field, 2)?, place(little(extra, field.saturating_add(2), 2)?)?);
                let body = field.saturating_add(4);
                let data = extra.get(body..body.saturating_add(length)).ok_or_else(|| bad("Corrupt extra field"))?;
                if id == 1 {
                    let mut next = 0;
                    for value in [&mut size, &mut packed, &mut header] {
                        if *value == 0xFFFF_FFFF {
                            *value = little(data, next, 8).map_err(|_short| bad("Corrupt zip64 extra field"))?;
                            next = next.saturating_add(8);
                        }
                    }
                }
                field = body.saturating_add(length);
            }
            let mut name = decoded(written, flags)?;
            if let Some(null) = name.find('\0') {
                name.truncate(null);
            }
            let entry = Entry {
                method: short(head, 10)?,
                flags,
                crc: u32::try_from(little(head, 16, 4)?).unwrap_or(0),
                packed,
                size,
                at: header.saturating_add(before),
                end: 0,
                written: written.to_vec(),
            };
            names.push(name.clone());
            listed.push((name, entry));
            at = at.saturating_add(name_end).saturating_add(extra_length).saturating_add(comment);
        }
        // each entry ends where the next begins; of two at one place, the earlier in the list ends where it begins
        let mut order: Vec<usize> = (0..listed.len()).collect();
        order.sort_by_key(|&i| listed.get(i).map_or(0, |(_, entry)| entry.at));
        let mut end = start;
        for i in order.into_iter().rev() {
            if let Some((_, entry)) = listed.get_mut(i) {
                entry.end = end;
                end = entry.at;
            }
        }
        let entries = listed.into_iter().collect();
        Ok(Self { file, length, names, entries })
    }

    /// `_part`: the XML of one entry.
    fn part(&mut self, name: &str) -> Result<Element, Stop> {
        let entry = self.entries.get(name).ok_or_else(|| unshown("KeyError"))?;
        if rules::too_large(entry.size) {
            return Err(unshown("too large"));
        }
        self.file.seek(SeekFrom::Start(entry.at))?;
        let mut head = [0; 30];
        self.file.read_exact(&mut head).map_err(|_short| bad("Truncated file header"))?;
        if !head.starts_with(b"PK\x03\x04") {
            return Err(bad("Bad magic number for file header"));
        }
        let (name_length, extra) = (little(&head, 26, 2)?, little(&head, 28, 2)?);
        let mut written = vec![0; place(name_length)?];
        self.file.read_exact(&mut written).map_err(|_short| bad("Truncated file header"))?;
        if entry.flags & 0x60 != 0 {
            return Err(Stop::Raised("NotImplementedError"));
        }
        if written != entry.written {
            return Err(bad("File name in directory and header differ"));
        }
        let from = self.file.seek(SeekFrom::Current(i64::try_from(extra).unwrap_or(i64::MAX)))?;
        if from.checked_add(entry.packed).is_none_or(|end| end > entry.end) {
            return Err(bad("Overlapped entries"));
        }
        if entry.flags & 1 != 0 {
            return Err(Stop::Raised("RuntimeError"));
        }
        // the file ends before the packed bytes do: `zipfile` finds that out when it needs more of them
        let cut_off = from.saturating_add(entry.packed) > self.length;
        let stored = (&mut self.file).take(entry.packed);
        let mut data = Vec::new();
        let ran_out = match entry.method {
            0 => {
                stored.take(entry.size).read_to_end(&mut data)?;
                u64::try_from(data.len()).unwrap_or(u64::MAX) < entry.size.min(entry.packed)
            }
            8 => inflate(stored, entry.size, &mut data)?,
            _ => return Err(Stop::Raised("NotImplementedError")),
        };
        if cut_off && ran_out {
            return Err(Stop::Raised("EOFError"));
        }
        let mut crc = flate2::Crc::new();
        crc.update(&data);
        if crc.sum() != entry.crc {
            return Err(bad("Bad CRC-32"));
        }
        element(&data)
    }
}

/// The first `size` bytes of a raw deflate stream. The whole of it is unpacked, as `zipfile` does: what is wrong further on
/// is `zlib.error`. Whether the stream ran out before its end.
fn inflate(packed: impl Read, size: u64, data: &mut Vec<u8>) -> Result<bool, Stop> {
    let mut stream = flate2::read::DeflateDecoder::new(packed);
    let read = (&mut stream).take(size).read_to_end(data).and_then(|_| io::copy(&mut stream.take(1 << 31), &mut io::sink()));
    match read {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(true),
        Err(_) => Err(Stop::Raised("error")),
    }
}

/// `ElementTree.fromstring`: tags and attribute names with their namespace in braces, `text` what stands before the first child.
fn element(data: &[u8]) -> Result<Element, Stop> {
    let parse_error = || unshown("ParseError");
    let wide = |order: fn([u8; 2]) -> u16, rest: &[u8]| {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|&pair| order(pair)).collect();
        String::from_utf16(&units).map_err(|_wrong| parse_error())
    };
    let (written, sixteen) = match data {
        [0xFF, 0xFE, rest @ ..] => (wide(u16::from_le_bytes, rest)?, true),
        [0xFE, 0xFF, rest @ ..] => (wide(u16::from_be_bytes, rest)?, true),
        _ => {
            let bytes = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
            (std::str::from_utf8(bytes).map_err(|_wrong| parse_error())?.to_owned(), false)
        }
    };
    // a declaration that names another family of encodings than the bytes are in is refused
    if declared(&written).is_some_and(|name| name.to_ascii_lowercase().starts_with("utf-16") != sixteen) {
        return Err(parse_error());
    }
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..roxmltree::ParsingOptions::default() };
    let document = roxmltree::Document::parse_with_options(&written, options).map_err(|_wrong| parse_error())?;
    let braced = |namespace: Option<&str>, name: &str| match namespace {
        Some(space) => format!("{{{space}}}{name}"),
        None => name.to_owned(),
    };
    let made = |node: roxmltree::Node<'_, '_>| Element {
        tag: braced(node.tag_name().namespace(), node.tag_name().name()),
        text: node.children().take_while(|c| !c.is_element()).filter(|c| c.is_text()).filter_map(|c| c.text()).collect(),
        attributes: node.attributes().map(|a| (braced(a.namespace(), a.name()), a.value().to_owned())).collect(),
        children: Vec::new(),
    };
    // built without recursion: each open element with its children still to come
    let root = document.root_element();
    let mut open = vec![(made(root), root.children().filter(roxmltree::Node::is_element))];
    loop {
        let Some((_, rest)) = open.last_mut() else { return Err(parse_error()) };
        if let Some(child) = rest.next() {
            if open.len() >= DEPTH {
                return Err(unshown("RecursionError"));
            }
            open.push((made(child), child.children().filter(roxmltree::Node::is_element)));
        } else {
            let Some((done, _)) = open.pop() else { return Err(parse_error()) };
            match open.last_mut() {
                Some((parent, _)) => parent.children.push(done),
                None => return Ok(done),
            }
        }
    }
}

/// The `encoding` of the XML declaration.
fn declared(written: &str) -> Option<&str> {
    let declaration = written.strip_prefix("<?xml ")?.split("?>").next()?;
    let value = declaration.split_once("encoding")?.1.trim_start().strip_prefix('=')?.trim_start();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    value.get(1..)?.split(quote).next()
}

// ------------------------------------------------------------------ what is read

fn text(path: &Path) -> Result<String, Stop> {
    Ok(rules::words(&fs::read(path)?))
}

fn sent(blocks: impl IntoIterator<Item = Result<Block, Stop>>) -> Result<Cut, Stop> {
    rules::cut(blocks)?.ok_or_else(|| unshown("ValueError: nothing in it"))
}

fn sheets(path: &Path) -> Result<Cut, Stop> {
    let mut packed = Packed::open(path)?;
    let shared = if packed.names.iter().any(|name| name == "xl/sharedStrings.xml") {
        rules::shared_strings(&packed.part("xl/sharedStrings.xml")?)
    } else {
        Vec::new()
    };
    let found: Vec<String> =
        rules::numbered(packed.names.iter().map(String::as_str), Parts::Sheets).into_iter().map(str::to_owned).collect();
    let count = found.len();
    // a sheet is read only when what stands before it has room
    sent(found.into_iter().zip(1..).flat_map(|(name, number)| {
        let blocks = packed.part(&name).and_then(|part| {
            let rows = rules::sheet_rows(&part, &shared).map_err(|wrong| match wrong {
                rules::CellError::Index => Stop::Raised("IndexError"),
                rules::CellError::Value => unshown("ValueError"),
            })?;
            Ok(rules::sheet(number, count, rows))
        });
        match blocks {
            Ok(blocks) => blocks.into_iter().map(Ok).collect::<Vec<_>>(),
            Err(why) => vec![Err(why)],
        }
    }))
}

fn slides(path: &Path) -> Result<Cut, Stop> {
    let packed = Packed::open(path)?;
    let found: Vec<String> =
        rules::numbered(packed.names.iter().map(String::as_str), Parts::Slides).into_iter().map(str::to_owned).collect();
    let packed = std::cell::RefCell::new(packed);
    sent(found.into_iter().zip(1..).flat_map(|(name, number)| {
        // the heading stands before the slide is read
        let heading = std::iter::once_with(move || Ok(Block::H(format!("Slide {number}"))));
        let packed = &packed;
        let lines = std::iter::once_with(move || {
            let part = packed.borrow_mut().part(&name);
            match part {
                Ok(part) => rules::slide(number, &part).into_iter().skip(1).map(Ok).collect::<Vec<_>>(),
                Err(why) => vec![Err(why)],
            }
        });
        heading.chain(lines.flatten())
    }))
}

fn read(path: &Path, how: How) -> Result<Cut, Stop> {
    match how {
        How::Plain => sent(rules::plain(&text(path)?).map(Ok)),
        How::Markdown => sent(rules::markdown(&text(path)?).into_iter().map(Ok)),
        How::Commas | How::Tabs => {
            let delimiter = if how == How::Tabs { '\t' } else { ',' };
            let table = rules::separated(&text(path)?, delimiter).map_err(|wrong| unshown(wrong.words()))?;
            sent(table.map(Ok))
        }
        How::Word => {
            let document = Packed::open(path)?.part("word/document.xml")?;
            sent(rules::word(&document).into_iter().map(Ok))
        }
        How::Sheets => sheets(path),
        How::Slides => slides(path),
        How::Pdf | How::Picture | How::Page => Err(unshown("not read")),
    }
}

// ------------------------------------------------------------------ what the page fetches for itself

/// The folder of what was drawn of the file, made when it is not there.
async fn folder(shelf: &Path, path: &Path, kind: &str, how: How, what: &str) -> Result<PathBuf, Stop> {
    let folder = shelf.join(what);
    if folder.is_dir() {
        return Ok(folder);
    }
    fs::create_dir_all(shelf)?;
    // dropped, and with it what is left in it, on every way out
    let making =
        tempfile::Builder::new().prefix(".making-").rand_bytes(8).permissions(fs::Permissions::from_mode(0o700)).tempdir_in(shelf)?;
    if how == How::Pdf {
        let argv = ["pdftoppm", "-jpeg", "-scale-to-x", &rules::WIDTH.to_string(), "-scale-to-y", "-1", "-l"];
        let mut argv: Vec<_> = argv.iter().map(Into::into).collect();
        argv.extend([(rules::PAGES + 1).to_string().into(), path.into(), making.path().join("p").into()]);
        let spec = CollectSpec {
            command: CommandSpec { argv, ..CommandSpec::default() },
            stdin: StdinSpec::Null,
            timeout: Some(Duration::from_secs(60)),
            max_bytes: Some(1 << 20),
            ..CollectSpec::default()
        };
        let done = run::collect(&spec).await.map_err(|why| Stop::Unshown(format!("SubprocessError: {why}")))?;
        if !done.exit.ok() {
            return Err(unshown("CalledProcessError"));
        }
    } else {
        let (from, to) = (path.to_owned(), making.path().join(format!("doc{kind}")));
        sys::blocking(move || -> io::Result<()> {
            let mut out = File::create(to)?;
            io::copy(&mut File::open(from)?, &mut out)?;
            out.flush()
        })
        .await
        .map_err(io::Error::other)??;
    }
    #[expect(clippy::disallowed_methods, reason = "as Python renames it: a preview that is lost is made again")]
    let renamed = fs::rename(making.path(), &folder);
    if let Err(error) = renamed
        && !folder.is_dir()
    {
        return Err(error.into()); // else another has made it meanwhile
    }
    Ok(folder)
}

async fn draw(shelf: &Path, path: &Path, kind: &str, how: How, stat: &fs::Metadata) -> Result<Drawn, Stop> {
    let name = path.to_str().ok_or_else(|| unshown("UnicodeEncodeError"))?;
    let modified = i128::from(stat.mtime()).saturating_mul(1_000_000_000).saturating_add(i128::from(stat.mtime_nsec()));
    let what = rules::folder_of(name, modified, stat.size());
    let folder = folder(shelf, path, kind, how, &what).await?;
    // shown now: it is kept a day longer
    let now = UNIX_EPOCH.checked_add(Duration::from_secs_f64(sys::wall_secs())).unwrap_or(UNIX_EPOCH);
    File::open(&folder)?.set_modified(now)?;
    let mut files = Vec::new();
    for entry in fs::read_dir(&folder)? {
        files.push(entry?.file_name().to_string_lossy().into_owned());
    }
    files.sort_unstable();
    rules::drawn(how, &what, &files).ok_or_else(|| unshown("ValueError: no page"))
}

/// `Path.suffix`: the leading dots of a name are no ending.
fn suffix(name: &str) -> &str {
    let bare = name.trim_start_matches('.');
    bare.rfind('.').and_then(|at| bare.get(at..)).unwrap_or("")
}

/// `name` and what there is to see of the file: `pages`, `image`, `html`, `blocks` or, when there is nothing, `note`.
pub(crate) async fn shown(shelf: &Path, path: &Path) -> Result<Shown, Raised> {
    let name = match path.components().next_back() {
        Some(Component::Normal(name)) => name.to_string_lossy().into_owned(),
        Some(Component::ParentDir) => "..".to_owned(),
        Some(Component::Prefix(_) | Component::RootDir | Component::CurDir) | None => String::new(),
    };
    let said = |there| Ok(Shown { name: name.clone(), there });
    // a link could lead anywhere
    let stat = match fs::canonicalize(path) {
        Ok(real) if real == path && real.is_file() => fs::metadata(&real).map(|stat| (real, stat)),
        Ok(_) => return said(There::Note { note: rules::GONE }),
        Err(error) => Err(error),
    };
    let Ok((path, stat)) = stat else { return said(There::Note { note: rules::GONE }) };
    let kind = suffix(&name).to_lowercase();
    let there = async {
        if rules::too_large(stat.size()) {
            return Err(unshown("too large"));
        }
        let Some(how) = rules::how(&kind) else { return Err(unshown("no reader")) };
        if matches!(how, How::Pdf | How::Picture | How::Page) {
            return draw(shelf, &path, &kind, how, &stat).await.map(There::Drawn);
        }
        let path = path.clone();
        sys::blocking(move || read(&path, how)).await.map_err(|_gone| Stop::Raised("RuntimeError"))?.map(There::Read)
    };
    match there.await {
        Ok(there) => said(there),
        // what failed is told; a kind that has no reader is not
        Err(Stop::Unshown(why)) => {
            if rules::how(&kind).is_some() || rules::too_large(stat.size()) {
                sys::report(format_args!("paper: {name} is not shown: {why}"));
            }
            said(There::Note { note: rules::UNSHOWN })
        }
        Err(Stop::Raised(class)) => Err(Raised(class)),
    }
}

/// What was drawn more than a day before `now` (seconds since 1970) is taken away.
pub(crate) fn prune(shelf: &Path, now: f64) -> io::Result<()> {
    let Ok(entries) = fs::read_dir(shelf) else { return Ok(()) };
    for entry in entries.filter_map(Result::ok) {
        let Ok(name) = entry.file_name().into_string() else { continue };
        let folder = entry.path();
        if !rules::stale(&name, folder.is_dir(), 0.0, f64::MAX) {
            continue;
        }
        let stat = fs::metadata(&folder)?;
        let modified = stat.mtime() as f64 + stat.mtime_nsec() as f64 * 1e-9;
        if rules::stale(&name, true, modified, now) && !entry.file_type()?.is_symlink() {
            // what cannot be taken away stays, and is tried again in an hour
            drop(fs::remove_dir_all(&folder));
        }
    }
    Ok(())
}

/// Prunes the shelf every hour, until the server ends.
pub(crate) async fn cleanup(shelf: PathBuf, cancel: &Cancel) {
    loop {
        let folder = shelf.clone();
        match sys::blocking(move || prune(&folder, sys::wall_secs())).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => sys::report(format_args!("paper: preview cleanup: {}", error.kind())),
            Err(error) => sys::report(format_args!("paper: preview cleanup: {error}")),
        }
        if until(cancel, tokio::time::sleep(Duration::from_secs(3600))).await.is_err() {
            return;
        }
    }
}
