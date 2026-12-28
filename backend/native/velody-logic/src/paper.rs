//! The rules of `backend/stage/paper.py`: a document he has been given, made fit to be shown on his screen. Reading the file,
//! unpacking it, parsing its XML and running the program that draws a PDF belong to the caller: here is what is made of the
//! bytes, the words and the parsed parts.

use crate::py::{num, text};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Of a PDF so many pages are drawn.
pub const PAGES: usize = 20;
/// Pixels of a page: sharp on the unfolded screen.
pub const WIDTH: u32 = 1240;
/// Bytes of a file, and of one part of a packed one.
pub const LARGEST: u64 = 30_000_000;
/// Of words so many are sent.
pub const CHARS: usize = 200_000;
pub const GONE: &str = "This file is no longer there. It may have been moved or deleted.";
pub const UNSHOWN: &str = "This file can't be opened here. It is still on your computer.";

/// What there is to see of a file that is read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Block {
    P(String),
    H(String),
    Li(String),
    Table(Vec<Vec<String>>),
}

impl Block {
    /// How long Python writes it: `{'p': 'words'}`.
    fn written(&self) -> usize {
        let quoted = |words: &str| text::len_chars(&text::repr_str(words));
        // the braces, the quoted name and the colon
        match self {
            Block::P(words) | Block::H(words) => quoted(words).saturating_add(7),
            Block::Li(words) => quoted(words).saturating_add(8),
            Block::Table(rows) => {
                let list = |items: usize, inside: usize| inside.saturating_add(items.max(1).saturating_mul(2));
                let row = |cells: &Vec<String>| list(cells.len(), cells.iter().map(|cell| quoted(cell)).sum());
                list(rows.len(), rows.iter().map(row).sum()).saturating_add(11)
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Cut {
    pub blocks: Vec<Block>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

/// As much of a file as is sent; `None` when there is nothing in it. No more of `blocks` is taken than that.
pub fn cut<E>(blocks: impl IntoIterator<Item = Result<Block, E>>) -> Result<Option<Cut>, E> {
    let (mut out, mut room) = (Vec::new(), CHARS);
    for block in blocks {
        let block = block?;
        let Some(left) = room.checked_sub(block.written()) else {
            return Ok(Some(Cut { blocks: out, more: true }));
        };
        room = left;
        out.push(block);
    }
    Ok((!out.is_empty()).then_some(Cut { blocks: out, more: false }))
}

/// A text file as Python reads it: UTF-8 with or without its mark, what is none replaced, and every line ends with `\n`.
pub fn words(bytes: &[u8]) -> String {
    let read = String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes));
    read.replace("\r\n", "\n").replace('\r', "\n")
}

/// The white space at the start of `rest`, and what follows it; `None` when it starts with none.
fn after_space(rest: &str) -> Option<&str> {
    rest.starts_with(text::is_space).then(|| text::lstrip(rest))
}

/// In pieces, so that a long one is cut and not lost. A blank line, or several, ends a piece.
pub fn plain(written: &str) -> impl Iterator<Item = Block> {
    let mut rest = Some(written);
    std::iter::from_fn(move || {
        let left = rest?;
        let gap = left.match_indices('\n').find_map(|(at, _)| {
            let after = left.get(at.saturating_add(1)..)?;
            let space = after.get(..after.len().saturating_sub(text::lstrip(after).len()))?;
            space.rfind('\n').map(|last| (at, at.saturating_add(last).saturating_add(2)))
        });
        let (piece, next) = match gap {
            Some((from, to)) => (left.get(..from)?, left.get(to..)),
            None => (left, None),
        };
        rest = next;
        Some(piece)
    })
    .filter(|piece| !text::strip(piece).is_empty())
    .map(|piece| Block::P(text::rstrip(piece).to_owned()))
}

/// The words of a `#` heading and of a list entry.
fn heading(bare: &str) -> Option<&str> {
    let rest = bare.trim_start_matches('#');
    (1..=6).contains(&(bare.len().saturating_sub(rest.len()))).then(|| after_space(rest))?
}

fn entry(bare: &str) -> Option<&str> {
    if let Some(rest) = bare.strip_prefix(['-', '*', '+']) {
        return after_space(rest);
    }
    let rest = bare.trim_start_matches(|c| text::decimal_digit(c).is_some());
    let digits = bare.get(..bare.len().saturating_sub(rest.len()))?.chars().count();
    (1..=3).contains(&digits).then(|| after_space(rest.strip_prefix(['.', ')'])?))?
}

pub fn markdown(written: &str) -> Vec<Block> {
    let (mut out, mut words, mut rows) = (Vec::new(), Vec::<String>::new(), Vec::new());
    for line in text::splitlines(written).iter().map(String::as_str).chain([""]) {
        let line = line.replace("**", "").replace('`', "");
        let bare = text::strip(&line);
        let row = bare.starts_with('|');
        let (head, item) = (heading(bare), entry(bare));
        if !words.is_empty() && (row || head.is_some() || item.is_some() || bare.is_empty()) {
            out.push(Block::P(words.join(" ")));
            words.clear();
        }
        if row {
            let cells: Vec<String> = text::strip_of(bare, "|").split('|').map(|cell| text::strip(cell).to_owned()).collect();
            // the line under the names of the columns
            if !cells.iter().all(|cell| cell.chars().all(|c| matches!(c, '-' | ':' | ' '))) {
                rows.push(cells);
            }
            continue;
        }
        if !rows.is_empty() {
            out.push(Block::Table(std::mem::take(&mut rows)));
        }
        if let Some(head) = head {
            out.push(Block::H(head.to_owned()));
        } else if let Some(item) = item {
            out.push(Block::Li(item.to_owned()));
        } else if !bare.is_empty() && !bare.starts_with("```") {
            words.push(bare.to_owned());
        }
    }
    out
}

/// What Python's `csv.reader` refuses, in its words.
#[derive(Debug, PartialEq, Eq)]
pub enum CsvError {
    NewLine,
    TooLong,
}

impl CsvError {
    pub fn words(&self) -> &'static str {
        match self {
            CsvError::NewLine => "new-line character seen in unquoted field - do you need to open the file with newline=''?",
            CsvError::TooLong => "field larger than field limit (131072)",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    StartRecord,
    StartField,
    InField,
    Quoted,
    QuoteInQuoted,
    EndOfLine,
}

struct Reader {
    delimiter: char,
    state: State,
    fields: Vec<String>,
    field: String,
    length: usize,
}

impl Reader {
    fn save(&mut self) {
        self.fields.push(std::mem::take(&mut self.field));
        self.length = 0;
    }

    fn add(&mut self, c: char) -> Result<(), CsvError> {
        if self.length == 131_072 {
            return Err(CsvError::TooLong);
        }
        self.field.push(c);
        self.length = self.length.saturating_add(1);
        Ok(())
    }

    /// A field is over at `c`; `None`: at the end of the line.
    fn end(&mut self, c: Option<char>) {
        self.save();
        self.state = if c.is_none() { State::StartRecord } else { State::EndOfLine };
    }

    /// One character of a line, or its end, as `_csv.c` takes it.
    fn take(&mut self, c: Option<char>) -> Result<(), CsvError> {
        let delimits = c == Some(self.delimiter);
        match (self.state, c) {
            (State::StartRecord, None) | (State::Quoted, None) => {}
            (State::StartRecord, Some('\n' | '\r')) => self.state = State::EndOfLine,
            (State::StartField | State::InField | State::QuoteInQuoted, None | Some('\n' | '\r')) => self.end(c),
            (State::StartRecord | State::StartField, Some('"')) => self.state = State::Quoted,
            (State::Quoted, Some('"')) => self.state = State::QuoteInQuoted,
            (State::Quoted, Some(c)) => self.add(c)?,
            (State::QuoteInQuoted, Some('"')) => {
                self.add('"')?;
                self.state = State::Quoted;
            }
            (State::StartRecord | State::StartField | State::InField | State::QuoteInQuoted, Some(c)) => {
                if delimits {
                    self.save();
                    self.state = State::StartField;
                } else {
                    self.add(c)?;
                    self.state = State::InField;
                }
            }
            (State::EndOfLine, Some('\n' | '\r')) => {}
            (State::EndOfLine, None) => self.state = State::StartRecord,
            (State::EndOfLine, Some(_)) => return Err(CsvError::NewLine),
        }
        Ok(())
    }
}

/// The table of a `.csv` or `.tsv` file, as Python's `csv.reader` reads it over its lines.
pub fn separated(written: &str, delimiter: char) -> Result<Option<Block>, CsvError> {
    let mut reader = Reader { delimiter, state: State::StartRecord, fields: Vec::new(), field: String::new(), length: 0 };
    let mut rows = Vec::new();
    for line in written.split_inclusive('\n') {
        for c in line.chars() {
            reader.take(Some(c))?;
        }
        reader.take(None)?;
        if reader.state == State::StartRecord {
            rows.push(std::mem::take(&mut reader.fields));
        }
    }
    if reader.state != State::StartRecord && (reader.length != 0 || reader.state == State::Quoted) {
        reader.save();
        rows.push(reader.fields);
    }
    Ok((!rows.is_empty()).then_some(Block::Table(rows)))
}

/// An element of a parsed part of an office file, its name with the namespace in braces.
#[derive(Debug, Default)]
pub struct Element {
    pub tag: String,
    pub text: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Element>,
}

const W: &str = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}";
const S: &str = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}";
const A: &str = "{http://schemas.openxmlformats.org/drawingml/2006/main}";

impl Element {
    fn is(&self, namespace: &str, name: &str) -> bool {
        self.tag.strip_prefix(namespace) == Some(name)
    }

    /// Itself and all below it, in the order of the document.
    pub fn iter(&self) -> impl Iterator<Item = &Element> {
        let mut left = vec![self];
        std::iter::from_fn(move || {
            let next = left.pop()?;
            left.extend(next.children.iter().rev());
            Some(next)
        })
    }

    fn all<'a>(&'a self, namespace: &'a str, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |child| child.is(namespace, name))
    }

    /// The first property of that name of a paragraph.
    fn property<'a>(&'a self, name: &'a str) -> Option<&'a Element> {
        self.all(W, "pPr").flat_map(|one| one.all(W, name)).next()
    }

    fn get(&self, namespace: &str, name: &str) -> Option<&str> {
        let attribute = self.attributes.iter().find(|(key, _)| key.strip_prefix(namespace) == Some(name));
        attribute.map(|(_, value)| value.as_str())
    }

    /// The words of the elements of that name in it, itself included.
    fn joined(&self, namespace: &str, name: &str) -> String {
        self.iter().filter(|part| part.is(namespace, name)).map(|part| part.text.as_str()).collect()
    }
}

/// The words of a piece of a text document, of which `parts` are all the elements.
pub fn said<'a>(parts: impl IntoIterator<Item = &'a Element>) -> String {
    let mut out = String::new();
    for part in parts {
        match part.tag.strip_prefix(W) {
            Some("t") => out.push_str(&part.text),
            Some("tab") => out.push('\t'),
            Some("br") => out.push('\n'),
            _ => {}
        }
    }
    text::strip(&out).to_owned()
}

/// The paragraphs and tables of the body of a text document.
pub fn paragraphs(body: &Element, out: &mut Vec<Block>) {
    for child in &body.children {
        match child.tag.strip_prefix(W) {
            Some("tbl") => {
                let row = |row: &Element| row.all(W, "tc").map(|cell| said(cell.iter())).collect();
                out.push(Block::Table(child.all(W, "tr").map(row).collect()));
            }
            Some("sdt" | "sdtContent") => paragraphs(child, out),
            Some("p") => {
                let words = said(child.iter());
                if words.is_empty() {
                    continue;
                }
                let kind = child.property("pStyle").and_then(|style| style.get(W, "val")).unwrap_or("");
                let listed = child.property("numPr").is_some() || kind.starts_with("List");
                out.push(if kind.starts_with("Heading") || kind.starts_with("Title") {
                    Block::H(words)
                } else if listed {
                    Block::Li(words)
                } else {
                    Block::P(words)
                });
            }
            _ => {}
        }
    }
}

/// What `word/document.xml` shows.
pub fn word(document: &Element) -> Vec<Block> {
    let mut out = Vec::new();
    if let Some(body) = document.all(W, "body").next() {
        paragraphs(body, &mut out);
    }
    out
}

/// The numbered parts of a packed file that are shown.
#[derive(Clone, Copy, Debug)]
pub enum Parts {
    Sheets,
    Slides,
}

/// Those of `names` that are parts of that kind, in the order of their numbers.
pub fn numbered<'a>(names: impl IntoIterator<Item = &'a str>, parts: Parts) -> Vec<&'a str> {
    let before = match parts {
        Parts::Sheets => "xl/worksheets/sheet",
        Parts::Slides => "ppt/slides/slide",
    };
    let number = |name: &str| {
        let digits = name.strip_prefix(before)?.strip_suffix(".xml")?;
        let all = !digits.is_empty() && digits.chars().all(|c| text::decimal_digit(c).is_some());
        all.then(|| num::int_of(digits).unwrap_or(i128::MAX))
    };
    let mut found: Vec<(i128, &str)> = names.into_iter().filter_map(|name| Some((number(name)?, name))).collect();
    found.sort_by_key(|&(number, _)| number);
    found.into_iter().map(|(_, name)| name).collect()
}

/// Whether a file, or a part of a packed one, is larger than is read.
pub fn too_large(size: u64) -> bool {
    size > LARGEST
}

/// The words of `xl/sharedStrings.xml`, which cells name by their place.
pub fn shared_strings(root: &Element) -> Vec<String> {
    root.children.iter().map(|item| item.joined(S, "t")).collect()
}

/// A cell names words that are not there, or names them by no number.
#[derive(Debug, PartialEq, Eq)]
pub enum CellError {
    Index,
    Value,
}

/// The rows of a sheet, every cell in its column.
pub fn sheet_rows(sheet: &Element, shared: &[String]) -> Result<Vec<Vec<String>>, CellError> {
    let mut rows = Vec::new();
    for row in sheet.iter().filter(|one| one.is(S, "row")) {
        let mut cells = Vec::new();
        for cell in row.all(S, "c") {
            let letters = cell.get("", "r").unwrap_or("").chars().take_while(char::is_ascii_uppercase);
            let column = letters.fold(0_u32, |column, letter| {
                column.saturating_mul(26).saturating_add(u32::from(letter).saturating_sub(u32::from('A')).saturating_add(1))
            });
            // the empty ones before it are not written down
            let before = usize::try_from(column.min(200).saturating_sub(1)).unwrap_or_default();
            if before > cells.len() {
                cells.resize(before, String::new());
            }
            let written = cell.all(S, "v").next().map_or("", |value| value.text.as_str());
            let value = if written.is_empty() { cell.joined(S, "t") } else { written.to_owned() };
            cells.push(if cell.get("", "t") == Some("s") && !value.is_empty() {
                let at = num::int_of(&value).map_err(|_wrong| CellError::Value)?;
                let from_end = usize::try_from(at.unsigned_abs()).map_err(|_wrong| CellError::Index)?;
                let at = if at < 0 { shared.len().checked_sub(from_end) } else { Some(from_end) };
                at.and_then(|at| shared.get(at)).ok_or(CellError::Index)?.clone()
            } else {
                value
            });
        }
        rows.push(cells);
    }
    Ok(rows)
}

/// What is shown of the sheet with that number, of `sheets` in all.
pub fn sheet(number: usize, sheets: usize, rows: Vec<Vec<String>>) -> Vec<Block> {
    if rows.is_empty() {
        return Vec::new();
    }
    let head = (sheets > 1).then(|| Block::H(format!("Sheet {number}")));
    head.into_iter().chain([Block::Table(rows)]).collect()
}

/// What is shown of the slide with that number.
pub fn slide(number: usize, part: &Element) -> Vec<Block> {
    let lines = part.iter().filter(|one| one.is(A, "p")).filter_map(|line| {
        let words = text::strip(&line.joined(A, "t")).to_owned();
        (!words.is_empty()).then_some(Block::P(words))
    });
    std::iter::once(Block::H(format!("Slide {number}"))).chain(lines).collect()
}

/// How a file is made fit to be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// The page fetches it: a PDF as pictures of its pages, a picture or a page of HTML as it is.
    Pdf,
    Picture,
    Page,
    /// The rest is read.
    Plain,
    Markdown,
    Commas,
    Tabs,
    Word,
    Sheets,
    Slides,
}

/// By the ending of its name, `.pdf`; `None`: it is not shown.
pub fn how(suffix: &str) -> Option<How> {
    Some(match text::lower(suffix).as_str() {
        ".pdf" => How::Pdf,
        ".png" | ".jpg" | ".jpeg" | ".webp" | ".gif" => How::Picture,
        ".html" | ".htm" => How::Page,
        ".md" => How::Markdown,
        ".txt" | ".srt" | ".ics" => How::Plain,
        ".csv" => How::Commas,
        ".tsv" => How::Tabs,
        ".docx" => How::Word,
        ".xlsx" => How::Sheets,
        ".pptx" => How::Slides,
        _ => return None,
    })
}

/// The folder of what is made to be fetched, by what the file was when it was read.
pub fn folder_of(path: &str, modified_ns: i128, size: u64) -> String {
    let digest = Sha256::digest(format!("{path}\0{modified_ns}\0{size}").as_bytes());
    digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Drawn {
    Pages { pages: Vec<String>, more: bool },
    Image { image: String },
    Html { html: String },
}

/// What the page fetches for itself: the `files` of its `folder`, in the order of their names. `None`: there is no page.
pub fn drawn(how: How, folder: &str, files: &[String]) -> Option<Drawn> {
    let url = |file: &String| format!("media/papers/{folder}/{file}");
    let first = files.first().map(url)?;
    Some(match how {
        How::Pdf => Drawn::Pages { pages: files.iter().take(PAGES).map(url).collect(), more: files.len() > PAGES },
        How::Picture => Drawn::Image { image: first },
        _ => Drawn::Html { html: first },
    })
}

/// Whether a folder of what was drawn is old enough to be taken away. `modified` and `now` in seconds.
pub fn stale(name: &str, is_dir: bool, modified: f64, now: f64) -> bool {
    let of_ours = name.len() == 32 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        || name.strip_prefix(".making-").is_some_and(|rest| !rest.contains('\n'));
    of_ours && is_dir && modified < now - 86400.0
}

#[cfg(test)]
mod tests {
    use super::{
        Block, CellError, Drawn, Element, How, Parts, S, W, drawn, folder_of, numbered, sheet, sheet_rows, slide, stale, word, words,
    };

    fn element(tag: String, text: &str, attributes: &[(&str, &str)], children: Vec<Element>) -> Element {
        let attributes = attributes.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        Element { tag, text: text.to_owned(), attributes, children }
    }

    // What opens a packed file cannot be asked through the door, so what is made of its parts is judged here.
    #[test]
    fn a_cell_stands_in_its_column_and_names_shared_words() {
        let value = |v: &str| element(format!("{S}v"), v, &[], Vec::new());
        let cell = |r: &str, t: &str, v: &str| element(format!("{S}c"), "", &[("r", r), ("t", t)], vec![value(v)]);
        let sheet_of = |cells| element(format!("{S}worksheet"), "", &[], vec![element(format!("{S}row"), "", &[], cells)]);
        let shared = ["항목".to_owned(), "값".to_owned()];
        let rows = sheet_rows(&sheet_of(vec![cell("A1", "s", "0"), cell("C1", "s", "-1"), cell("D1", "n", "36")]), &shared);
        assert_eq!(rows, Ok(vec![vec!["항목".to_owned(), String::new(), "값".to_owned(), "36".to_owned()]]));
        assert_eq!(sheet_rows(&sheet_of(vec![cell("A1", "s", "2")]), &shared), Err(CellError::Index));
        assert_eq!(sheet_rows(&sheet_of(vec![cell("A1", "s", "x")]), &shared), Err(CellError::Value));
        assert_eq!(sheet(2, 3, vec![vec![]]), [Block::H("Sheet 2".to_owned()), Block::Table(vec![vec![]])]);
        assert_eq!(sheet(1, 1, Vec::new()), []);
    }

    #[test]
    fn a_body_and_a_slide_are_read_and_their_parts_are_in_the_order_of_their_numbers() {
        let text = |ns: &str, words| element(format!("{ns}t"), words, &[], Vec::new());
        let para = element(format!("{W}p"), "", &[], vec![element(format!("{W}r"), "", &[], vec![text(W, " 계획 ")])]);
        let inside = element(format!("{W}sdt"), "", &[], vec![element(format!("{W}sdtContent"), "", &[], vec![para])]);
        let body = element(format!("{W}body"), "", &[], vec![inside]);
        assert_eq!(word(&element(format!("{W}document"), "", &[], vec![body])), [Block::P("계획".to_owned())]);
        let a = super::A;
        let line = element(format!("{a}p"), "", &[], vec![text(a, "하나"), text(a, " 둘 ")]);
        let shown = slide(3, &element("sld".to_owned(), "", &[], vec![line]));
        assert_eq!(shown, [Block::H("Slide 3".to_owned()), Block::P("하나 둘".to_owned())]);
        let names = ["ppt/slides/slide10.xml", "ppt/slides/slide2.xml", "ppt/slides/slide.xml", "xl/worksheets/sheet1.xml"];
        assert_eq!(numbered(names, Parts::Slides), ["ppt/slides/slide2.xml", "ppt/slides/slide10.xml"]);
    }

    #[test]
    fn a_text_file_is_read_and_what_was_drawn_is_kept_for_a_day() {
        assert_eq!(words(b"\xef\xbb\xbfa\r\nb\rc\xff"), "a\nb\nc\u{fffd}");
        assert_eq!(folder_of("/a.pdf", 5, 7).len(), 32);
        let files = ["p-01.jpg".to_owned()];
        assert_eq!(drawn(How::Pdf, "f", &files), Some(Drawn::Pages { pages: vec!["media/papers/f/p-01.jpg".to_owned()], more: false }));
        assert_eq!(drawn(How::Picture, "f", &[]), None);
        assert!(stale(".making-x", true, 0.0, 86401.0) && !stale(".making-x", true, 0.0, 86400.0));
        assert!(stale(&"a0".repeat(16), true, 0.0, 1e9) && !stale("kept.html", true, 0.0, 1e9) && !stale(".making-x", false, 0.0, 1e9));
    }
}
