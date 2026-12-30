//! Catalog URLs are owned by the immutable snapshot, never by the materials cache or painter.

use crate::http::{self, Answer, Head};
use crate::simready::{self, CONVERSION_REVISION, Catalog, Member, Model};
use crate::tiles::{self, Access, Share};
use hyper::body::Bytes;
use hyper::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, HeaderValue};
use hyper::http::StatusCode;
use std::ffi::OsStr;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::{Semaphore, oneshot};
use tokio::time::{Instant, timeout_at};
use velody_logic::{mac, sys};

#[cfg(test)]
mod guard_media;
#[cfg(test)]
mod simready_props;

const READS: usize = 4;
const MATERIALS: &[u8] = b"/media/materials/";
const CREDITS: &[u8] = b"/simready/credit/";
const PROPS: &[u8] = b"/simready/props/";

pub(super) struct Library<'a> {
    catalog: Option<&'a Catalog>,
    table: &'a Path,
    slots: &'static Semaphore,
}

pub(super) fn stage() -> Library<'static> {
    static TABLE: LazyLock<PathBuf> = LazyLock::new(tiles::mountinfo);
    static SLOTS: Semaphore = Semaphore::const_new(READS);
    Library { catalog: simready::catalog(), table: &TABLE, slots: &SLOTS }
}

pub(super) fn no_store(answer: Answer) -> Answer {
    let mut response = answer?;
    response.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

// Don't consult the index to distinguish members on a refused request.
pub(super) fn denied(path: &[u8], answer: Answer) -> Answer {
    if path.starts_with(b"/simready/") || path.starts_with(b"/media/materials/3d-") { no_store(answer) } else { answer }
}

fn stem(name: &[u8]) -> Option<&str> {
    let hex = name.strip_prefix(b"3d-")?;
    if hex.len() != 12 || !hex.iter().all(|&b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    std::str::from_utf8(name).ok()
}

impl Library<'_> {
    pub(super) async fn answer(&self, path: &[u8], target: &[u8]) -> Option<Answer> {
        // Url::split also accepts authorities, schemes, whitespace and fragments. Only an origin-form path may select a member.
        let exact = || target.split(|b| *b == b'?').next() == Some(path) && !target.contains(&b'#');
        if let Some(names) = path.strip_prefix(PROPS).filter(|_| exact()) {
            return Some(no_store(props(self.catalog, names)));
        }
        if path.starts_with(b"/simready/") {
            let key = path.strip_prefix(CREDITS).and_then(|name| name.strip_suffix(b".txt")).and_then(stem);
            let Some(key) = key.filter(|_key| exact()) else {
                return Some(no_store(http::missing()));
            };
            let model = self.catalog.and_then(|catalog| catalog.by_stem(key));
            return Some(no_store(credit(model)));
        }
        let catalog = self.catalog?;
        if let Some((key, kind)) = path.strip_prefix(MATERIALS).and_then(Kind::parse)
            && let Some(model) = catalog.by_stem(key)
        {
            if !exact() {
                return Some(no_store(http::forbidden()));
            }
            let Some(read) = ReadSlot::take(self.slots) else { return Some(unavailable()) };
            let (suffix, mime, member) = match kind {
                Kind::Glb => ("glb", "model/gltf-binary", &model.glb),
                Kind::Png => ("png", "image/png", &model.png),
            };
            let name = format!("{}.{suffix}", model.asset);
            let member = member.clone();
            let (root, point, source) = (catalog.root.clone(), catalog.mount.clone(), catalog.source.clone());
            let table = self.table.to_owned();
            let load = move || {
                let share = Share { point: &point, source: &source, table: &table };
                share.read(&root, OsStr::new(&name), Access::Read, |file, stat| {
                    if stat.len() != member.bytes as u64 {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    verified(file, &member)
                })
            };
            return Some(read.transfer(mime, load).await);
        }
        // Decoding is only for refusal. Never construct a storage path from the decoded request.
        let decoded: std::borrow::Cow<'_, [u8]> = percent_encoding::percent_decode(path).into();
        if decoded.starts_with(b"/media/") && (decoded.contains(&b'\\') || path.windows(3).any(|part| part.eq_ignore_ascii_case(b"%2f"))) {
            return Some(no_store(http::forbidden()));
        }
        let file = Path::new(OsStr::from_bytes(&decoded));
        self.reserved(file).then(|| no_store(http::forbidden()))
    }

    pub(super) fn reserved(&self, file: &Path) -> bool {
        let Some(catalog) = self.catalog else { return false };
        if file.starts_with(&catalog.root) {
            return true;
        }
        let Some(name) = file.file_name().and_then(OsStr::to_str) else { return false };
        let (base, suffix) = name.split_once('.').unwrap_or((name, ""));
        let member = suffix.split('.').next().unwrap_or_default();
        let pair = member.eq_ignore_ascii_case("glb") || member.eq_ignore_ascii_case("png");
        if !pair && !member.eq_ignore_ascii_case("txt") && !suffix.is_empty() {
            return false;
        }
        if (pair || (suffix.is_empty() && file.starts_with("/media"))) && catalog.by_id(base).is_some() {
            return true;
        }
        if base.len() != 15 {
            return false;
        }
        if base.bytes().any(|b| b.is_ascii_uppercase()) {
            catalog.by_stem(&base.to_ascii_lowercase()).is_some()
        } else {
            catalog.by_stem(base).is_some()
        }
    }
}

enum Kind {
    Glb,
    Png,
}

impl Kind {
    fn parse(name: &[u8]) -> Option<(&str, Self)> {
        if let Some(base) = name.strip_suffix(b".glb") {
            Some((stem(base)?, Self::Glb))
        } else {
            Some((stem(name.strip_suffix(b".png")?)?, Self::Png))
        }
    }
}

/// A song already has names and fallback shapes. Resolve just those names, without visiting the share or the public finder.
fn props(catalog: Option<&Catalog>, names: &[u8]) -> Answer {
    let Ok(names) = std::str::from_utf8(names) else { return http::missing() };
    if names.split(',').count() > 24 {
        return http::missing();
    }
    let mut keys = std::collections::BTreeMap::new();
    for name in names.split(',') {
        if !simready::identifier(name) {
            return http::missing();
        }
        if let Some(model) = catalog.and_then(|library| library.prop(name)) {
            keys.insert(name.to_owned(), format!("{}.glb", model.stem()));
        }
    }
    if catalog.is_none() {
        return Head::new(StatusCode::NO_CONTENT).finish(http::full(Bytes::new()));
    }
    let Ok(bytes) = serde_json::to_vec(&keys) else { return http::internal() };
    let mut head = Head::new(StatusCode::OK);
    head.static_field(CONTENT_TYPE, "application/json");
    head.field(CONTENT_LENGTH, &bytes.len().to_string())?;
    head.finish(http::full(bytes))
}

fn credit(model: Option<&Model>) -> Answer {
    let Some(model) = model else {
        return Head::new(StatusCode::NO_CONTENT).finish(http::full(Bytes::new()));
    };
    let page = model.page();
    let asset = &model.asset;
    let text = format!(
        "{asset}\nNVIDIA Corporation — SimReady Assets\n{page}\nCodePawl GLB conversion and optimization\n\
         https://huggingface.co/datasets/codepawl/simready-glb/blob/{CONVERSION_REVISION}/glb/{asset}.glb\n\
         Poster rendering by Velody\nCC BY 4.0\nhttps://creativecommons.org/licenses/by/4.0/\n"
    );
    http::text_head(StatusCode::OK, text.len())?.finish(http::full(text))
}

fn verified(input: impl Read, member: &Member) -> io::Result<Vec<u8>> {
    let limit = member.bytes.checked_add(1).ok_or(io::ErrorKind::InvalidData)?;
    let mut bytes = Vec::with_capacity(limit);
    input.take(limit as u64).read_to_end(&mut bytes)?;
    if bytes.len() != member.bytes || mac::sha256_hex(&bytes) != member.sha256 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

fn unavailable() -> Answer {
    no_store(http::text(StatusCode::SERVICE_UNAVAILABLE, "media unavailable\n"))
}

struct ReadSlot {
    permit: tokio::sync::SemaphorePermit<'static>,
    deadline: Instant,
}

impl ReadSlot {
    fn take(slots: &'static Semaphore) -> Option<Self> {
        let deadline = Instant::now().checked_add(Duration::from_secs(5))?;
        Some(Self { permit: slots.try_acquire().ok()?, deadline })
    }

    async fn transfer(self, mime: &'static str, read: impl FnOnce() -> io::Result<Vec<u8>> + Send + 'static) -> Answer {
        let Self { permit, deadline } = self;
        let (tell, receive) = oneshot::channel();
        // Dedicated threads, not Stage's blocking pool. Dropping the receiver cannot free a slot, even on disconnect.
        let Ok(_reader) = sys::thread_named("stage-simready", move || {
            let result = read();
            drop(permit);
            drop(tell.send(result));
        }) else {
            return unavailable();
        };
        let Ok(Ok(result)) = timeout_at(deadline, receive).await else { return unavailable() };
        if Instant::now() >= deadline {
            return unavailable();
        }
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return no_store(http::missing()),
            Err(_) => return unavailable(),
        };
        let mut head = Head::new(StatusCode::OK);
        head.static_field(CACHE_CONTROL, "private, max-age=31536000, immutable");
        head.static_field(CONTENT_TYPE, mime);
        head.field(CONTENT_LENGTH, &bytes.len().to_string())?;
        head.finish(http::full(bytes))
    }
}
