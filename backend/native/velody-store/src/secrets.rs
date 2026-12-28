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
use velody_logic::agent_secrets::in_text;
use velody_logic::py::text;
use velody_out::run::{self, CollectSpec, CommandSpec, OutputData, StdinSpec};

/// No writing after their head.
const SEALED: [&str; 14] =
    [".jpg", ".jpeg", ".png", ".gif", ".webp", ".heic", ".mp3", ".m4a", ".flac", ".wav", ".mp4", ".mkv", ".mov", ".gguf"];
const SEALED_WEIGHTS: &str = ".safetensors";
const OFFICE: [&str; 7] = [".docx", ".xlsx", ".pptx", ".hwpx", ".odt", ".ods", ".odp"];
/// So much is unpacked to be looked through, and so deep.
const UNPACKED: u64 = 256 << 20;
const DEPTH: u32 = 3;
/// So much of a member stays in memory; more goes to a file that has no name.
const IN_MEMORY: usize = 16 << 20;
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

/// What is taken out of a packed file, in memory while it is small.
enum Spool {
    Memory(Cursor<Vec<u8>>),
    Disk(File),
}

impl Spool {
    fn new() -> Self {
        Self::Memory(Cursor::new(Vec::new()))
    }
}

impl Write for Spool {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Self::Memory(held) = self
            && held.get_ref().len().saturating_add(bytes.len()) > IN_MEMORY
        {
            let mut file = tempfile::tempfile()?;
            file.write_all(held.get_ref())?;
            *self = Self::Disk(file);
        }
        match self {
            Self::Memory(held) => held.write(bytes),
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
            Self::Memory(held) => held.read(into),
            Self::Disk(file) => file.read(into),
        }
    }
}

impl Seek for Spool {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            Self::Memory(held) => held.seek(to),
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

    /// What it writes of `input`, and whether it ended well and said nothing against it.
    fn run(&self, runtime: &Handle, input: &mut dyn Source, room: u64) -> Looked<(Vec<u8>, bool)> {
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
            return Err(Closed);
        }
        let quiet = bytes(done.stderr).is_empty();
        Ok((bytes(done.stdout), quiet))
    }
}

/// What a PDF says. The program that reads it out gets a box of its own with nothing in it but the document.
fn pdf_text(runtime: &Handle, source: &mut dyn Source) -> Looked<Vec<u8>> {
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
    match program.run(runtime, source, 50_000_000)? {
        (said, true) => Ok(said),
        (_, false) => Err(Closed),
    }
}

/// `Path(name).suffix.lower()`
fn suffix(name: &str) -> String {
    let last = name.rsplit('/').find(|part| !part.is_empty() && *part != ".").unwrap_or_default();
    match last.rfind('.') {
        Some(at) if at > 0 && at < last.len().saturating_sub(1) => text::lower(last.get(at..).unwrap_or_default()),
        _ => String::new(),
    }
}

/// `Path(name).stem`
fn stem(name: &str) -> &str {
    let last = name.rsplit('/').find(|part| !part.is_empty() && *part != ".").unwrap_or_default();
    match last.rfind('.') {
        Some(at) if at > 0 && at < last.len().saturating_sub(1) => last.get(..at).unwrap_or(last),
        _ => last,
    }
}

/// Whether a part of this path is hidden or called like a secret.
fn telling(name: &str) -> Looked<bool> {
    for part in name.split('/').filter(|part| !part.is_empty() && *part != ".") {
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
    fn text(source: &mut dyn Source, sealed: bool, office: bool) -> Looked<bool> {
        let mut source = source;
        Ok(in_text(&mut source, sealed, office)?)
    }

    /// Whether there is a secret in a file of this name, or in what is packed in it.
    fn through(&mut self, source: &mut dyn Source, name: &str, depth: u32, office: bool) -> Looked<bool> {
        let kind = suffix(name);
        let sealed = SEALED.contains(&kind.as_str()) || kind == SEALED_WEIGHTS;
        source.seek(SeekFrom::Start(0))?;
        let mut head = Vec::with_capacity(262);
        Read::take(&mut *source, 262).read_to_end(&mut head)?;
        source.seek(SeekFrom::Start(0))?;
        if [&b"7z\xbc\xaf"[..], b"Rar!", b"\x28\xb5\x2f\xfd"].iter().any(|sign| head.starts_with(sign)) {
            return Err(Closed);
        }
        if Self::text(source, sealed, office)? {
            return Ok(true);
        }
        source.seek(SeekFrom::Start(0))?;
        if head.starts_with(b"%PDF-") {
            let said = pdf_text(self.runtime, source)?;
            return Self::text(&mut Cursor::new(said), false, false);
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
        if head.get(257..).is_some_and(|sign| sign == b"ustar") {
            return self.tar(source, depth);
        }
        if !sealed && zip::is_zip(source) {
            return self.zip(source, OFFICE.contains(&kind.as_str()), depth);
        }
        Ok(false)
    }

    /// A member of a packed file: by its name, unless it is a part of an Office document, then by what `write` takes out of it.
    fn member(&mut self, name: &str, office: bool, depth: u32, write: impl FnOnce(&mut Self, &mut Spool) -> Looked<()>) -> Looked<bool> {
        if !office && telling(name)? {
            return Ok(true);
        }
        let mut copy = Spool::new();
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
            let (said, _) = program.run(look.runtime, source, look.left.saturating_add(1))?;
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

    fn zip(&mut self, source: &mut dyn Source, office: bool, depth: u32) -> Looked<bool> {
        let entries = zip::entries(source)?;
        if entries.iter().any(|entry| entry.encrypted()) {
            return Err(Closed);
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
