use crate::{
    blocking,
    config::Config,
    gate,
    http::{self, Answer, Body, Call, Head},
    locate,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, GzBuilder};
use http_body_util::BodyExt;
use hyper::body::{Bytes, Frame, SizeHint};
use hyper::header::{
    ACCEPT_ENCODING, ACCEPT_RANGES, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    ETAG, IF_NONE_MATCH, RANGE, REFERRER_POLICY, SET_COOKIE, VARY,
};
use hyper::http::StatusCode;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;
use std::task::{Context, Poll};
use tokio::sync::{Semaphore, mpsc};
use velody_logic::access::trusted_ip;

pub(crate) const SHUT_IN: &str = "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data: blob:; media-src data: blob:; font-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'self'";
const CHUNK: usize = 64 * 1024;
const INLINE: usize = 256 * 1024;
static STREAMS: Semaphore = Semaphore::const_new(32);

pub(crate) struct Cache {
    compressed: Mutex<Recent<Bytes>>,
    policies: Mutex<Recent<String>>,
    types: HashMap<String, String>,
}

impl Cache {
    pub(crate) fn load() -> Self {
        let mut types = HashMap::new();
        if let Ok(table) = fs::read_to_string("/etc/mime.types") {
            for line in table.lines() {
                let mut words = line.split_whitespace().take_while(|s| !s.starts_with('#'));
                if let Some(kind) = words.next() {
                    for ext in words {
                        types.insert(ext.to_owned(), kind.to_owned());
                    }
                }
            }
        }
        Self { types, compressed: Mutex::new(Recent::new(64)), policies: Mutex::new(Recent::new(4)) }
    }

    fn kind(&self, path: &Path) -> &str {
        let suffix = |p: &Path| p.extension().and_then(OsStr::to_str).unwrap_or_default().to_ascii_lowercase();
        let ext = match suffix(path).as_str() {
            "gz" | "bz2" | "xz" | "z" => suffix(Path::new(path.file_stem().unwrap_or_default())),
            "tgz" | "tbz2" | "txz" | "taz" => "tar".to_owned(),
            _ => suffix(path),
        };
        match ext.as_str() {
            "js" | "mjs" => "text/javascript",
            "woff2" => "font/woff2",
            "glb" => "model/gltf-binary",
            "webp" => "image/webp",
            "m3u8" => "application/vnd.apple.mpegurl",
            "ts" => "video/mp2t",
            "css" => "text/css",
            "html" | "htm" => "text/html",
            "svg" => "image/svg+xml",
            "json" => "application/json",
            "wasm" => "application/wasm",
            "m4a" => "audio/mp4",
            "txt" => "text/plain",
            ext => self.types.get(ext).map_or("application/octet-stream", String::as_str),
        }
    }
}

type Stamp = (PathBuf, i128);
struct Recent<T> {
    items: VecDeque<(Stamp, T)>,
    slots: usize,
}

impl<T: Clone> Recent<T> {
    fn new(slots: usize) -> Self {
        Self { items: VecDeque::new(), slots }
    }

    fn get(&mut self, stamp: &Stamp) -> Option<T> {
        let at = self.items.iter().position(|(key, _)| key == stamp)?;
        let (key, value) = self.items.remove(at)?;
        let result = value.clone();
        self.items.push_front((key, value));
        Some(result)
    }

    fn put(&mut self, stamp: Stamp, value: T) {
        self.items.retain(|(key, _)| key != &stamp);
        if self.items.len() >= self.slots {
            self.items.pop_back();
        }
        self.items.push_front((stamp, value));
    }
}

pub(crate) struct Source {
    pub stat: fs::Metadata,
    pub body: Payload,
}

pub(crate) fn response(config: &Config, call: &Call, found: locate::Found, episode: bool, mounted: Option<Source>) -> Answer {
    let path = found.path;
    let mut source = match mounted {
        Some(source) => source,
        None => match open(&path, episode)? {
            Some(source) => source,
            None => return http::missing(),
        },
    };
    let nanos = i128::from(source.stat.mtime()).saturating_mul(1_000_000_000).saturating_add(i128::from(source.stat.mtime_nsec()));
    let size = source.stat.len();
    let clock = if nanos < 0 { format!("-{:x}", nanos.unsigned_abs()) } else { format!("{nanos:x}") };
    let tag = format!("\"{clock}-{size:x}\"");
    let paper = locate::under(&path, &locate::resolve(&config.data.join("papers"))?);
    if paper && gate::token_of(&config.token, call)?.is_none() {
        return http::forbidden();
    }
    let suffix = path.extension().and_then(OsStr::to_str).unwrap_or_default();
    let mut head = Head::new(StatusCode::OK);
    head.field(CONTENT_TYPE, config.files.kind(&path))?;
    head.static_field(CACHE_CONTROL, if paper { "no-store" } else { found.keep });
    head.field(ETAG, &tag)?;
    head.static_field(ACCEPT_RANGES, "bytes");
    let stamp = (path.clone(), nanos);
    if paper {
        head.static_field(CONTENT_SECURITY_POLICY, SHUT_IN);
        head.static_field(REFERRER_POLICY, "no-referrer");
    } else if episode {
        head.static_field(REFERRER_POLICY, "no-referrer");
    } else if suffix == "html" {
        head.field(CONTENT_SECURITY_POLICY, &policy(&config.files, &stamp, &mut source.body)?)?;
    }
    if gate::Url::split(&call.target).path == b"/" {
        let kept = if let Some(token) = gate::token_of(&config.token, call)? {
            Some(format!("velody={token}"))
        } else if trusted_ip(call.peer, &config.trusted) {
            Some(format!("velody-named={}", gate::named_pass(&config.token)?))
        } else {
            None
        };
        if let Some(kept) = kept {
            head.field(SET_COOKIE, &format!("{kept}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000"))?;
        }
    }
    if one(call, IF_NONE_MATCH)? == Some(tag.as_str()) && suffix != "m3u8" {
        head.status(StatusCode::NOT_MODIFIED);
        return head.finish(http::full(Bytes::new()));
    }
    if matches!(suffix, "js" | "mjs" | "css" | "html" | "json" | "svg") && accepts_gzip(call)? {
        source.body = squeezed(&config.files, stamp, source.body)?;
        gzip_headers(&mut head);
    }
    if suffix == "m3u8"
        && let Some(token) = gate::token_of(&config.token, call)?
    {
        source.body = playlist(source.body, &token)?;
    }
    let len = source.body.len();
    let (start, count) = if let Some((start, end)) = one(call, RANGE)?.and_then(|range| span(len, range)) {
        head.status(StatusCode::PARTIAL_CONTENT);
        head.field(CONTENT_RANGE, &format!("bytes {start}-{end}/{len}"))?;
        (start, end.saturating_sub(start).saturating_add(1))
    } else {
        (0, len)
    };
    head.field(CONTENT_LENGTH, &count.to_string())?;
    head.finish(source.body.send(start, count)?)
}

fn one(call: &Call, name: hyper::header::HeaderName) -> io::Result<Option<&str>> {
    call.one(name).map_err(|_twice| io::Error::other("duplicate header"))
}

pub(crate) fn accepts_gzip(call: &Call) -> io::Result<bool> {
    Ok(one(call, ACCEPT_ENCODING)?.is_some_and(|value| value.contains("gzip")))
}

pub(crate) fn gzip_headers(head: &mut Head) {
    head.static_field(CONTENT_ENCODING, "gzip");
    head.static_field(VARY, "Accept-Encoding");
}

fn open(path: &Path, episode: bool) -> io::Result<Option<Source>> {
    use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat, openat2};
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = if episode {
        openat(CWD, path, flags | OFlags::NOFOLLOW, Mode::empty())
    } else if path.is_absolute() {
        openat2(CWD, path, flags, Mode::empty(), ResolveFlags::NO_SYMLINKS)
    } else {
        openat(CWD, path, flags, Mode::empty())
    };
    let file = match fd {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::NOENT | rustix::io::Errno::NOTDIR) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let stat = file.metadata()?;
    // Canonicalizing a path cannot distinguish a hard link to a private index or credential.
    if !stat.is_file() || (!episode && stat.nlink() > 1) {
        return Ok(None);
    }
    let body = Payload::Disk(file, stat.len());
    Ok(Some(Source { stat, body }))
}

fn span(size: u64, value: &str) -> Option<(u64, u64)> {
    let (a, b) = value.strip_prefix("bytes=")?.split_once('-')?;
    let parse = |n: &str| (n.len() <= 15 && n.bytes().all(|b| b.is_ascii_digit())).then(|| n.parse::<u64>().ok()).flatten();
    let a = parse(a)?;
    let last = size.checked_sub(1)?;
    let b = if b.is_empty() { last } else { parse(b)?.min(last) };
    (a <= b).then_some((a, b))
}

pub(crate) enum Payload {
    Memory(Bytes),
    Disk(File, u64),
}

impl Payload {
    pub(crate) fn len(&self) -> u64 {
        match self {
            Self::Memory(bytes) => bytes.len() as u64,
            Self::Disk(_, size) => *size,
        }
    }

    pub(crate) fn copy(from: &mut impl Read) -> io::Result<Self> {
        let mut out = Spool::default();
        io::copy(from, &mut out)?;
        out.finish()
    }

    pub(crate) fn send(self, start: u64, count: u64) -> io::Result<Body> {
        let end = start.checked_add(count).filter(|end| *end <= self.len()).ok_or_else(|| io::Error::other("invalid response span"))?;
        if count == 0 {
            return Ok(http::full(Bytes::new()));
        }
        match self {
            Self::Memory(bytes) => Ok(http::full(
                bytes.slice(usize::try_from(start).map_err(io::Error::other)?..usize::try_from(end).map_err(io::Error::other)?),
            )),
            Self::Disk(mut file, _) => {
                file.seek(SeekFrom::Start(start))?;
                let (send, recv) = mpsc::channel(1);
                blocking(&STREAMS, move || stream(file.take(count), send)).map_err(io::Error::other)?;
                Ok(Stream { recv, remaining: count }.boxed())
            }
        }
    }
}

#[derive(Default)]
struct Spool {
    small: Vec<u8>,
    file: Option<File>,
}

impl Spool {
    fn finish(self) -> io::Result<Payload> {
        match self.file {
            Some(mut file) => {
                let len = file.stream_position()?;
                file.rewind()?;
                Ok(Payload::Disk(file, len))
            }
            None => Ok(Payload::Memory(self.small.into())),
        }
    }
}

impl Write for Spool {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if let Some(file) = &mut self.file {
            return file.write(data);
        }
        if self.small.len().saturating_add(data.len()) <= INLINE {
            return self.small.write(data);
        }
        let mut file = tempfile::tempfile()?;
        file.write_all(&self.small)?;
        self.small = Vec::new();
        let wrote = file.write(data)?;
        self.file = Some(file);
        Ok(wrote)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn gzip(from: &mut impl Read, level: u32) -> io::Result<Payload> {
    let mut out = GzBuilder::new().operating_system(255).write(Spool::default(), Compression::new(level));
    io::copy(from, &mut out)?;
    out.finish()?.finish()
}

fn squeezed(cache: &Cache, stamp: Stamp, from: Payload) -> io::Result<Payload> {
    if let Some(bytes) = cache.compressed.lock().ok().and_then(|mut saved| saved.get(&stamp)) {
        return Ok(Payload::Memory(bytes));
    }
    let output = match from {
        Payload::Disk(mut file, _) => gzip(&mut file, 6)?,
        Payload::Memory(bytes) => gzip(&mut bytes.as_ref(), 6)?,
    };
    if let Payload::Memory(bytes) = &output
        && let Ok(mut saved) = cache.compressed.lock()
    {
        saved.put(stamp, bytes.clone());
    }
    Ok(output)
}

fn stream(mut file: io::Take<File>, send: mpsc::Sender<io::Result<Frame<Bytes>>>) {
    while file.limit() != 0 && !send.is_closed() {
        let mut bytes = vec![0; usize::try_from(file.limit()).map_or(CHUNK, |left| left.min(CHUNK))];
        let result = file.read(&mut bytes).and_then(|n| {
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            bytes.truncate(n);
            Ok(Frame::data(bytes.into()))
        });
        let failed = result.is_err();
        if send.blocking_send(result).is_err() || failed {
            break;
        }
    }
}

struct Stream {
    recv: mpsc::Receiver<io::Result<Frame<Bytes>>>,
    remaining: u64,
}

impl hyper::body::Body for Stream {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        let next = self.recv.poll_recv(cx);
        if let Poll::Ready(Some(Ok(frame))) = &next
            && let Some(bytes) = frame.data_ref()
        {
            self.remaining = self.remaining.saturating_sub(bytes.len() as u64);
        }
        next
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.remaining)
    }
}

fn policy(cache: &Cache, stamp: &Stamp, from: &mut Payload) -> io::Result<String> {
    if let Some(policy) = cache.policies.lock().ok().and_then(|mut saved| saved.get(stamp)) {
        return Ok(policy);
    }
    let hash = match from {
        Payload::Disk(file, _) => {
            let hash = importmap(&mut BufReader::new(&mut *file))?;
            file.rewind()?;
            hash
        }
        Payload::Memory(bytes) => importmap(&mut bytes.as_ref())?,
    };
    let known = hash.map_or_else(String::new, |hash| format!("'sha256-{hash}' "));
    let result = format!(
        concat!(
            "default-src 'none'; script-src 'self' {}'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; ",
            "media-src 'self'; font-src 'self'; connect-src 'self' data: blob:; worker-src 'self' blob:; frame-src 'self' https://www.youtube.com; ",
            "base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
        ),
        known
    );
    if let Ok(mut saved) = cache.policies.lock() {
        saved.put(stamp.clone(), result.clone());
    }
    Ok(result)
}

fn importmap(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    const OPEN: &[u8] = b"<script type=\"importmap\">";
    const CLOSE: &[u8] = b"</script>";
    let mut seen = 0;
    let mut delimiter = OPEN;
    let mut digest = Sha256::new();
    let mut chunk = Vec::with_capacity(CHUNK);
    let mut after_cr = false;
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(None);
        }
        for &byte in buf {
            // read_text() uses universal newlines before the importmap is hashed.
            let was_cr = std::mem::replace(&mut after_cr, byte == b'\r');
            if was_cr && byte == b'\n' {
                continue;
            }
            let byte = if byte == b'\r' { b'\n' } else { byte };
            if delimiter.get(seen) != Some(&byte) {
                if delimiter == CLOSE {
                    chunk.extend_from_slice(delimiter.get(..seen).unwrap_or_default());
                }
                seen = 0;
            }
            if delimiter.get(seen) == Some(&byte) {
                seen = seen.saturating_add(1);
                if seen == delimiter.len() {
                    if delimiter == CLOSE {
                        digest.update(chunk);
                        return Ok(Some(STANDARD.encode(digest.finalize())));
                    }
                    delimiter = CLOSE;
                    seen = 0;
                }
            } else if delimiter == CLOSE {
                chunk.push(byte);
            }
            if chunk.len() >= CHUNK {
                digest.update(&chunk);
                chunk.clear();
            }
        }
        let len = buf.len();
        reader.consume(len);
    }
}

fn playlist(from: Payload, token: &str) -> io::Result<Payload> {
    let mut out = Spool::default();
    match from {
        Payload::Disk(file, _) => rewrite(&mut BufReader::new(file), &mut out, token)?,
        Payload::Memory(bytes) => rewrite(&mut bytes.as_ref(), &mut out, token)?,
    }
    out.finish()
}

fn rewrite(from: &mut impl BufRead, out: &mut impl Write, token: &str) -> io::Result<()> {
    let query = format!("?token={token}");
    let mut eligible = true;
    let mut nonempty = false;
    loop {
        let bytes = from.fill_buf()?;
        if bytes.is_empty() {
            break;
        }
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            let line = part.strip_suffix(b"\n").unwrap_or(part);
            nonempty |= !line.is_empty();
            eligible &= !line.iter().any(|b| b"# \t\r\x0b\x0c".contains(b));
            out.write_all(line)?;
            if part.ends_with(b"\n") {
                if eligible && nonempty {
                    out.write_all(query.as_bytes())?;
                }
                out.write_all(b"\n")?;
                eligible = true;
                nonempty = false;
            }
        }
        let len = bytes.len();
        from.consume(len);
    }
    if eligible && nonempty {
        out.write_all(query.as_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlists_rewrite_only_complete_non_comment_lines() -> io::Result<()> {
        let mut input = BufReader::with_capacity(2, b"#comment\n\nclip.ts?x=1\nkeep\r\nlast.ts".as_slice());
        let mut bytes = Vec::new();
        rewrite(&mut input, &mut bytes, "fixture")?;
        assert_eq!(bytes, b"#comment\n\nclip.ts?x=1?token=fixture\nkeep\r\nlast.ts?token=fixture");
        Ok(())
    }

    #[test]
    fn importmap_hashes_first_complete_match_and_normalizes_newlines() -> io::Result<()> {
        let mut input =
            BufReader::with_capacity(2, b"<<script type=\"importmap\">\r\n{\r}</script><script type=\"importmap\">x</script>".as_slice());
        let expected = STANDARD.encode(Sha256::digest(b"\n{\n}"));
        assert_eq!(importmap(&mut input)?, Some(expected));
        Ok(())
    }
}
