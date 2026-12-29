//! Whether a file of the boss holds a password, a key or a token (`backend/agent_secrets.py`): such a file is not brought into a
//! box. It is looked for in every writing his files come in (`velody_logic::agent_secrets`), and in what is packed in them; what
//! cannot be looked through counts as if it held one.

mod tar;
mod zip;

use std::fs::File;
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;
use tokio::runtime::Handle;
use velody_logic::agent_reach::secret_name;
use velody_logic::agent_secrets::{base64_line, cp949, from_base64, from_quoted_printable, in_text, locked};
use velody_logic::py::text;
use velody_out::run::{self, CollectSpec, CommandSpec, OutputData, StdinSpec};

/// No writing after their head.
const SEALED: [&str; 14] =
    [".jpg", ".jpeg", ".png", ".gif", ".webp", ".heic", ".mp3", ".m4a", ".flac", ".wav", ".mp4", ".mkv", ".mov", ".gguf"];
const SEALED_WEIGHTS: &str = ".safetensors";
const OFFICE: [&str; 22] = [
    ".docx", ".xlsx", ".pptx", ".docm", ".xlsm", ".pptm", ".dotx", ".dotm", ".xltx", ".xltm", ".potx", ".potm", ".ppsx", ".ppsm", ".hwpx",
    ".odt", ".ods", ".odp", ".odg", ".ott", ".ots", ".otp",
];
/// What is attached to a mail, and often its words, stand in it packed for their way.
const MAIL: [&str; 4] = [".eml", ".emlx", ".mht", ".mhtml"];
/// Packed in a way that is not read here: 7z, rar, zstd, alz, egg, cab, lz4, lzip, lzop, lzma, compress.
const CLOSED: [&[u8]; 12] = [
    b"7z\xbc\xaf",
    b"Rar!",
    b"\x28\xb5\x2f\xfd",
    b"ALZ\x01",
    b"EGGA",
    b"MSCF",
    b"\x04\x22\x4d\x18",
    b"\x02\x21\x4c\x18",
    b"LZIP",
    b"\x89LZO\0",
    b"\x5d\0\0",
    b"\x1f\x9d",
];
/// Old Office files and .hwp, and every new Office file under a password.
const OLE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
/// So much is unpacked to be looked through, and so deep.
const UNPACKED: u64 = 256 << 20;
const DEPTH: u32 = 3;
/// So much of a member stays in memory; more goes to a file that has no name.
const IN_MEMORY: usize = 16 << 20;
/// What a mail's words and attachment each keep in memory.
const MAIL_IN_MEMORY: usize = 1 << 20;
/// A longer line of a mail is not looked through.
const LINE: u64 = 1 << 16;
const PATIENCE: Duration = Duration::from_secs(60);

/// This cannot be looked through.
struct Closed;

impl From<io::Error> for Closed {
    fn from(why: io::Error) -> Self {
        tracing::debug!("cannot be looked through: {}", why.kind());
        Self
    }
}

type Looked<T, E = Closed> = std::result::Result<T, E>;

trait Source: Read + Seek {}
impl<T: Read + Seek> Source for T {}

/// What is taken out of a packed file or a mail, in memory while it is no larger than it was said to stay, then in a file.
enum Spool {
    Memory(Cursor<Vec<u8>>, usize),
    Disk(File),
}

impl Spool {
    fn new(keep: usize) -> Self {
        Self::Memory(Cursor::new(Vec::new()), keep)
    }
}

impl Write for Spool {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Self::Memory(held, keep) = self
            && held.get_ref().len().saturating_add(bytes.len()) > *keep
        {
            let mut file = tempfile::tempfile()?;
            file.write_all(held.get_ref())?;
            *self = Self::Disk(file);
        }
        match self {
            Self::Memory(held, _) => held.write(bytes),
            Self::Disk(file) => file.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Spool {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Memory(held, _) => held.read(into),
            Self::Disk(file) => file.read(into),
        }
    }
}

impl Seek for Spool {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            Self::Memory(held, _) => held.seek(to),
            Self::Disk(file) => file.seek(to),
        }
    }
}

/// A program that reads `input` and writes what is in it, to at most `room` bytes.
struct Program {
    argv: Vec<String>,
}

impl Program {
    fn new<const N: usize>(argv: [&str; N]) -> Self {
        Self { argv: argv.map(str::to_owned).into() }
    }

    /// What it writes of `input`, and whether it said nothing against it; nothing when it ended badly. `Closed` when it could not be run.
    fn run(&self, runtime: &Handle, input: &mut dyn Source, room: u64) -> Looked<Option<(Vec<u8>, bool)>> {
        let mut copy = tempfile::NamedTempFile::new()?;
        io::copy(input, &mut copy)?;
        let spec = CollectSpec {
            command: CommandSpec { argv: self.argv.iter().map(Into::into).collect(), ..CommandSpec::default() },
            stdin: StdinSpec::File(copy.path().to_path_buf()),
            timeout: Some(PATIENCE),
            max_bytes: Some(usize::try_from(room).unwrap_or(usize::MAX)),
            ..CollectSpec::default()
        };
        let done = runtime.block_on(run::collect(&spec)).map_err(|_why| Closed)?;
        let bytes = |data| match data {
            Some(OutputData::Bytes(bytes) | OutputData::OsBytes(bytes)) => bytes,
            Some(OutputData::Text(said)) => said.into_bytes(),
            None => Vec::new(),
        };
        if !done.exit.ok() {
            return Ok(None);
        }
        let quiet = bytes(done.stderr).is_empty();
        Ok(Some((bytes(done.stdout), quiet)))
    }
}

/// What a PDF says, nothing when the program cannot read it. That program gets a box of its own with nothing in it but the document.
fn pdf_text(runtime: &Handle, source: &mut dyn Source) -> Looked<Option<Vec<u8>>> {
    let program = Program::new([
        "bwrap",
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--clearenv",
        "--ro-bind",
        "/usr",
        "/usr",
        "--symlink",
        "usr/bin",
        "/bin",
        "--symlink",
        "usr/lib",
        "/lib",
        "--symlink",
        "usr/lib64",
        "/lib64",
        "--ro-bind-try",
        "/etc/ld.so.cache",
        "/etc/ld.so.cache",
        "--ro-bind-try",
        "/etc/fonts",
        "/etc/fonts",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--size",
        "1073741824",
        "--tmpfs",
        "/tmp",
        "/bin/bash",
        "-o",
        "pipefail",
        "-c",
        "cat > /tmp/in.pdf && ulimit -v 4000000 && exec /usr/bin/pdftotext -q -layout /tmp/in.pdf - | head -c 50000000",
    ]);
    source.seek(SeekFrom::Start(0))?;
    Ok(program.run(runtime, source, 50_000_000)?.and_then(|(said, quiet)| quiet.then_some(said)))
}

/// Whether this reads as text to its end: UTF-8 with no zero byte and nothing locked, as a program is that only writes files of a kind.
fn plain_text(source: &mut dyn Source) -> Looked<bool> {
    const LOCK: &[u8] = b"/Encrypt";
    source.seek(SeekFrom::Start(0))?;
    let mut held = Vec::new();
    loop {
        let before = held.len();
        if Read::take(&mut *source, 1 << 20).read_to_end(&mut held)? == 0 {
            // The overlap for LOCK may contain complete characters. Only a cut character is invalid at EOF.
            return Ok(std::str::from_utf8(&held).is_ok());
        }
        if held.get(before..).unwrap_or_default().contains(&0) || held.windows(LOCK.len()).any(|at| at == LOCK) {
            return Ok(false);
        }
        // the whole signs are done with; a sign that is cut, and the end where the word could begin, go on to the next piece
        let whole = match std::str::from_utf8(&held) {
            Ok(said) => said.len(),
            Err(why) if why.error_len().is_none() => why.valid_up_to(),
            Err(_) => return Ok(false),
        };
        let mut done = whole.saturating_sub(LOCK.len());
        while done > 0 && held.get(done).is_some_and(|byte| byte & 0xc0 == 0x80) {
            done = done.saturating_sub(1);
        }
        held.drain(..done);
    }
}

/// `Path(name).name`
fn file_name(name: &str) -> &str {
    name.rsplit('/').find(|part| !part.is_empty() && *part != ".").unwrap_or_default()
}

/// The suffix of the Python that runs the gateway (3.14): from the last dot behind the leading ones, so `server.pem.` ends in
/// `.` and its stem is `server.pem`.
fn dot_suffix(last: &str) -> &str {
    let rest = last.trim_start_matches('.');
    rest.rfind('.').and_then(|at| rest.get(at..)).unwrap_or_default()
}

/// `Path(name).suffix.lower()`
fn suffix(name: &str) -> String {
    text::lower(dot_suffix(file_name(name)))
}

/// `Path(name).stem`
fn stem(name: &str) -> &str {
    let last = file_name(name);
    last.strip_suffix(dot_suffix(last)).unwrap_or(last)
}

/// A tar; one of the old kind says what it is only by the sum over its first head.
fn is_tar(head: &[u8]) -> bool {
    if head.get(257..262) == Some(b"ustar") {
        return true;
    }
    let Some((first, field)) = head.get(..512).zip(head.get(148..156)) else { return false };
    let said: Vec<u8> =
        field.iter().copied().skip_while(|byte| matches!(byte, b' ' | 0)).take_while(|byte| !matches!(byte, b' ' | 0)).collect();
    let summed =
        first.iter().enumerate().map(|(at, byte)| if (148..156).contains(&at) { u64::from(b' ') } else { u64::from(*byte) }).sum::<u64>();
    std::str::from_utf8(&said)
        .ok()
        .filter(|said| said.bytes().all(|byte| matches!(byte, b'0'..=b'7')))
        .and_then(|said| u64::from_str_radix(said, 8).ok())
        == Some(summed)
}

/// Whether a part of this path is hidden or called like a secret. An office package keeps one such member of its own.
fn telling(name: &str, office: bool) -> Looked<bool> {
    if office && name == "_rels/.rels" {
        return Ok(false);
    }
    for part in name.split(['/', '\\']).filter(|part| !part.is_empty() && *part != ".") {
        if part.starts_with('.') && part != ".." || secret_name(part).map_err(|_why| Closed)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What one look has to go on with.
struct Look<'a> {
    runtime: &'a Handle,
    /// How much may still be unpacked.
    left: u64,
}

impl Look<'_> {
    fn text(source: &mut dyn Source, sealed: bool, office: bool, columns: bool) -> Looked<bool> {
        let mut source = source;
        Ok(in_text(&mut source, sealed, office, columns)?)
    }

    /// Whether there is a secret in a file of this name, or in what is packed in it.
    fn through(&mut self, source: &mut dyn Source, name: &str, depth: u32, office: bool) -> Looked<bool> {
        let kind = suffix(name);
        if MAIL.contains(&kind.as_str()) && source.seek(SeekFrom::End(0))? > UNPACKED {
            return Err(Closed);
        }
        source.seek(SeekFrom::Start(0))?;
        let mut head = Vec::with_capacity(1024);
        Read::take(&mut *source, 1024).read_to_end(&mut head)?;
        source.seek(SeekFrom::Start(0))?;
        if CLOSED.iter().any(|sign| head.starts_with(sign)) || head.starts_with(OLE) && locked(&mut &mut *source)? {
            return Err(Closed);
        }
        source.seek(SeekFrom::Start(0))?;
        // Only what begins as such a file does is a picture or a sound, whose head alone is looked at: a text of such a name is read to its end.
        let sealed = (SEALED.contains(&kind.as_str()) || kind == SEALED_WEIGHTS) && head.contains(&0) && !head.starts_with(b"PK");
        if Self::text(source, sealed, office, false)? {
            return Ok(true);
        }
        source.seek(SeekFrom::Start(0))?;
        if MAIL.contains(&kind.as_str()) {
            return self.mail(source, depth);
        }
        if head.starts_with(b"\x1f\x8b") {
            return self.gzip(source, name, depth);
        }
        if head.starts_with(b"BZh") {
            return self.program(source, name, depth, Program::new(["bzip2", "-dc"]));
        }
        if head.starts_with(b"\xfd7zXZ") {
            return self.program(source, name, depth, Program::new(["xz", "-dc"]));
        }
        if is_tar(&head) {
            return self.tar(source, depth);
        }
        // `pdftotext` reads one that does not begin with this, too. A plain text that only names it, a program that writes such files for
        // instance, is none.
        if head.windows(5).any(|at| at == b"%PDF-") && !head.starts_with(b"PK") {
            match pdf_text(self.runtime, source)? {
                Some(said) => {
                    if Self::text(&mut Cursor::new(said), false, false, true)? {
                        return Ok(true);
                    }
                }
                None if head.starts_with(b"%PDF-") || !plain_text(source)? => return Err(Closed),
                None => {}
            }
        }
        if zip::is_zip(source) {
            return self.zip(source, &kind, depth);
        }
        // a zip without its end: its first files can still be got out
        if head.starts_with(b"PK\x03\x04") {
            return Err(Closed);
        }
        Ok(false)
    }

    /// Decodes whole fours of base64 onto `part`, taking them off what may still be unpacked. Whether they held anything.
    fn decoded(&mut self, packed: &[u8], part: &mut Spool) -> Looked<bool> {
        let pads = packed.iter().rev().take(2).take_while(|byte| **byte == b'=').count();
        self.take((packed.len() >> 2).saturating_mul(3).saturating_sub(pads))?;
        let held = from_base64(packed).ok_or(Closed)?;
        part.write_all(&held)?;
        Ok(!held.is_empty())
    }

    /// The last letters of a block, fewer than four, whose padding is missing or incomplete: they hold a byte or two as well.
    fn last_letters(&mut self, carry: &mut Vec<u8>, part: &mut Spool) -> Looked<bool> {
        let letters = carry.iter().take_while(|byte| **byte != b'=').count();
        carry.truncate(letters);
        let mut any = false;
        if letters > 1 {
            carry.resize(4, b'=');
            any = self.decoded(carry, part)?;
        }
        carry.clear();
        Ok(any)
    }

    /// The words of a mail and what is attached to it, decoded line by line: nothing keeps the whole message in memory, and what
    /// is decoded comes off what may still be unpacked before it is kept. Stricter than `_mail` of the Python, which drops the end
    /// of a block whose lines are not broken at a multiple of four letters, and with it the end of a password.
    fn mail(&mut self, source: &mut dyn Source, depth: u32) -> Looked<bool> {
        Self::deeper(depth)?;
        let mut rows = BufReader::new(source);
        let (mut row, mut said, mut carry) = (Vec::new(), Vec::new(), Vec::new());
        let (mut words, mut part, mut attached) = (Spool::new(MAIL_IN_MEMORY), Spool::new(MAIL_IN_MEMORY), false);
        let mut padded = false; // the line before ended in padding: only more of it still belongs to the block
        loop {
            row.clear();
            if Read::take(&mut rows, LINE + 1).read_until(b'\n', &mut row)? == 0 {
                break;
            }
            if u64::try_from(row.len()).map_err(|_why| Closed)? > LINE {
                return Err(Closed);
            }
            said.clear();
            from_quoted_printable(&row, &mut said);
            self.take(said.len())?;
            words.write_all(&said)?;
            let bare = row.trim_ascii();
            let padding = !carry.is_empty() && matches!(bare, b"=" | b"==");
            let line = if padding { Some(bare) } else { base64_line(&row) };
            if !padding && (padded || line.is_none()) {
                attached |= self.last_letters(&mut carry, &mut part)?;
                if attached {
                    if self.through(&mut part, "", depth.saturating_add(1), false)? {
                        return Ok(true);
                    }
                    (part, attached) = (Spool::new(MAIL_IN_MEMORY), false);
                }
            }
            padded = line.is_some_and(|line| line.ends_with(b"="));
            if let Some(line) = line {
                carry.extend_from_slice(line);
                let end = carry.len() & !3;
                if end > 0 {
                    attached |= self.decoded(carry.get(..end).unwrap_or_default(), &mut part)?;
                    carry.drain(..end);
                }
            }
        }
        attached |= self.last_letters(&mut carry, &mut part)?;
        if attached && self.through(&mut part, "", depth.saturating_add(1), false)? {
            return Ok(true);
        }
        self.through(&mut words, "", depth.saturating_add(1), false)
    }

    /// A member of a packed file: by its name, then by what `write` takes out of it.
    fn member(&mut self, name: &str, office: bool, depth: u32, write: impl FnOnce(&mut Self, &mut Spool) -> Looked<()>) -> Looked<bool> {
        if telling(name, office)? {
            return Ok(true);
        }
        let mut copy = Spool::new(IN_MEMORY);
        write(self, &mut copy)?;
        self.through(&mut copy, name, depth.saturating_add(1), office)
    }
    /// Copies all of `inner` to `copy`, taking it off what may still be unpacked.
    fn unpack(&mut self, inner: &mut dyn Read, copy: &mut Spool) -> Looked<()> {
        let mut piece = vec![0; 1 << 20];
        loop {
            let count = inner.read(&mut piece)?;
            if count == 0 {
                return Ok(());
            }
            self.take(count)?;
            copy.write_all(piece.get(..count).unwrap_or_default())?;
        }
    }

    fn take(&mut self, count: usize) -> Looked<()> {
        self.left = self.left.checked_sub(u64::try_from(count).map_err(|_why| Closed)?).ok_or(Closed)?;
        Ok(())
    }

    fn deeper(depth: u32) -> Looked<()> {
        if depth >= DEPTH {
            return Err(Closed);
        }
        Ok(())
    }

    fn gzip(&mut self, source: &mut dyn Source, name: &str, depth: u32) -> Looked<bool> {
        Self::deeper(depth)?;
        self.member(stem(name), false, depth, |look, copy| {
            let mut packed = BufReader::new(source);
            loop {
                let mut member = flate2::bufread::GzDecoder::new(packed);
                look.unpack(&mut member, copy)?;
                packed = member.into_inner();
                // zeros may pad a member
                loop {
                    let held = packed.fill_buf()?;
                    if held.is_empty() {
                        return Ok(());
                    }
                    let zeros = held.iter().take_while(|byte| **byte == 0).count();
                    let all = zeros == held.len();
                    packed.consume(zeros);
                    if !all {
                        break;
                    }
                }
            }
        })
    }

    fn program(&mut self, source: &mut dyn Source, name: &str, depth: u32, program: Program) -> Looked<bool> {
        Self::deeper(depth)?;
        self.member(stem(name), false, depth, |look, copy| {
            let (said, _) = program.run(look.runtime, source, look.left.saturating_add(1))?.ok_or(Closed)?;
            look.take(said.len())?;
            Ok(copy.write_all(&said)?)
        })
    }

    fn tar(&mut self, source: &mut dyn Source, depth: u32) -> Looked<bool> {
        let members = tar::members(source)?;
        Self::deeper(depth)?;
        for member in members {
            let found = self.member(&member.name, false, depth, |look, copy| {
                source.seek(SeekFrom::Start(member.at))?;
                let mut inner = Read::take(&mut *source, member.size);
                let before = look.left;
                look.unpack(&mut inner, copy)?;
                if before.saturating_sub(look.left) != member.size {
                    return Err(Closed); // the archive ends early
                }
                Ok(())
            })?;
            if found {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn zip(&mut self, source: &mut dyn Source, kind: &str, depth: u32) -> Looked<bool> {
        let entries = zip::entries(source)?;
        if entries.iter().any(|entry| entry.encrypted()) {
            return Err(Closed);
        }
        // a locked file of LibreOffice or Hancom says it here
        for entry in entries.iter().filter(|entry| entry.name == "META-INF/manifest.xml") {
            let (mut copy, left) = (Spool::new(IN_MEMORY), self.left);
            entry.copy(source, self, &mut copy)?;
            self.left = left;
            copy.seek(SeekFrom::Start(0))?;
            let mut said = Vec::new();
            Read::take(&mut copy, 1 << 20).read_to_end(&mut said)?;
            if said.windows(15).any(|at| at == b"encryption-data") {
                return Err(Closed);
            }
        }
        // what is attached to a mail has no name here
        let office = OFFICE.contains(&kind)
            || kind.is_empty() && entries.iter().any(|entry| matches!(entry.name.as_str(), "[Content_Types].xml" | "mimetype"));
        // A zip of a Korean Windows names its files in cp949 and says nothing of it.
        for raw in entries.iter().filter(|entry| !entry.name.ends_with('/')).filter_map(zip::Entry::bytes) {
            if telling(&cp949(&raw, true), office)? {
                return Ok(true);
            }
        }
        Self::deeper(depth)?;
        for entry in entries.iter().filter(|entry| !entry.name.ends_with('/')) {
            let found = self.member(&entry.name, office, depth, |look, copy| entry.copy(source, look, copy))?;
            if found {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Whether there is a secret in what `source` holds, a file of this name. Blocking: called away from the thread that answers,
/// with the runtime that starts what reads a PDF or an archive out.
pub fn has_secret(source: &mut (impl Read + Seek), name: impl AsRef<Path>, runtime: &Handle) -> bool {
    let name = name.as_ref().to_string_lossy();
    let mut look = Look { runtime, left: UNPACKED };
    look.through(source, &name, 0, false).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_a_password_at_the_end_of_a_mail_is_found_however_its_base64_is_broken_into_lines() {
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let held = |mail: &[u8]| has_secret(&mut Cursor::new(mail.to_vec()), "x.eml", runtime.handle());
        let head = b"Content-Transfer-Encoding: base64\r\n\r\n";
        // 39 times "a", then "password: abcd12"
        let whole = format!("{}cGFzc3dvcmQ6IGFiY2QxMg==", "YWFh".repeat(13));
        for block in [whole.as_str(), whole.trim_end_matches('=')] {
            for width in 1..=76 {
                let mut mail = head.to_vec();
                for line in block.as_bytes().chunks(width) {
                    mail.extend_from_slice(line);
                    mail.extend_from_slice(b"\r\n");
                }
                assert!(held(&mail), "{} letters in lines of {width}", block.len());
                mail.extend_from_slice(b"--b--\r\n");
                assert!(held(&mail), "{} letters in lines of {width}, then a boundary", block.len());
            }
        }
        for words in ["meeting\nnotes\nagain\n", "abc12=\nhello\nthere\n", "Title\n==\nsome words\n"] {
            assert!(!held(words.as_bytes()), "{words:?} holds no secret");
        }
    }

    #[test]
    fn a_pdf_reference_is_plain_text_only_with_complete_unlocked_utf8() {
        for (writing, want) in [
            (b"".as_slice(), true),
            (b"%", true),
            (b"print('%PDF-')", true),
            ("문서 %PDF-".as_bytes(), true),
            (b"note %PDF- /Encrypt", false),
            (b"note %PDF-\0", false),
            (b"note %PDF-\xff", false),
            (b"note %PDF-\xe2\x82", false),
        ] {
            assert!(matches!(plain_text(&mut Cursor::new(writing)), Ok(found) if found == want), "{writing:?}");
        }
    }

    #[test]
    fn plain_documents_pass_but_confidential_or_unreadable_ones_do_not() -> io::Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        for (name, writing, want) in [
            ("notes.txt", "회의 일정 안내".as_bytes(), false),
            ("notes.txt", "비밀번호: abcd1234".as_bytes(), true),
            ("form.csv", b"name,password\n", false),
            ("form.csv", b"name,password\nexample,1234\n", true),
            ("broken.zip", b"PK\x03\x04", true),
        ] {
            assert_eq!(has_secret(&mut Cursor::new(writing), name, runtime.handle()), want, "{name}");
        }
        Ok(())
    }
}
