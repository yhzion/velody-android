use crate::config::Config;
use regex::Regex;
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

pub(crate) const FRESH: &str = "no-cache";
pub(crate) const LASTING: &str = "public, max-age=31536000, immutable";
static TILE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\Atile-[\p{L}\p{N}_-]+\.webp\z").ok());

pub(crate) struct Found {
    pub path: PathBuf,
    pub keep: &'static str,
    pub tile: bool,
    pub may_be_made: bool,
    /// Made for every scene that shows it: it outlives a viewer who leaves.
    pub shared: bool,
}

impl Found {
    pub(crate) fn file(path: PathBuf, keep: &'static str) -> Self {
        Self { path, keep, tile: false, may_be_made: false, shared: false }
    }
}

pub(crate) fn nas_tile(config: &Config, path: &[u8]) -> Option<Found> {
    let name = std::str::from_utf8(path.strip_prefix(b"/media/tiles/")?).ok()?;
    let mount = config.nas.as_ref()?;
    if !TILE.as_ref()?.is_match(name) {
        return None;
    }
    Some(Found { path: mount.directory.join(name), keep: LASTING, tile: true, may_be_made: true, shared: true })
}

pub(crate) fn locate(config: &Config, path: &[u8]) -> io::Result<Option<Found>> {
    let web = crate::config::nonempty_path("VELODY_STAGE_WEB").unwrap_or_else(|| config.web.clone());
    let fonts = config.data.join("fonts");
    let path: &[u8] = if path == b"/" { b"/index.html" } else { path };
    for (prefix, root, keep) in [
        (b"/songs/".as_slice(), &config.songs, FRESH),
        (b"/media/".as_slice(), &config.data, LASTING),
        (b"/fonts/".as_slice(), &fonts, FRESH),
        (b"/".as_slice(), &web, FRESH),
    ] {
        let Some(rest) = path.strip_prefix(prefix) else {
            continue;
        };
        let root = resolve(root)?;
        let file = resolve(&root.join(OsStr::from_bytes(rest)))?;
        if !under(&file, &root) {
            return Ok(None);
        }
        let tiles = resolve(&config.data.join("tiles"))?;
        let in_local_tiles = config.nas.is_none() && file.parent() == Some(tiles.as_path());
        if under(&file, &tiles) && (!in_local_tiles || !is_local_tile(&file)) {
            return Ok(None);
        }
        let keep = if path.starts_with(b"/fonts/files/") { LASTING } else { keep };
        let may_be_made = in_local_tiles || under(&file, &resolve(&config.data.join("materials"))?);
        return Ok(Some(Found { path: file, keep, tile: false, may_be_made, shared: in_local_tiles }));
    }
    Ok(None)
}

fn is_local_tile(file: &Path) -> bool {
    file.file_name().is_some_and(|name| name.as_bytes().starts_with(b"tile-")) && file.extension() == Some(OsStr::new("webp"))
}

pub(crate) fn under(file: &Path, root: &Path) -> bool {
    file != root && file.starts_with(root)
}

/// Like Path.resolve(strict=False), including dangling links and missing parents. A rooted
/// remainder is resolved as such, then rejected unless its result is strictly inside the root.
pub(crate) fn resolve(path: &Path) -> io::Result<PathBuf> {
    if let Ok(path) = fs::canonicalize(path) {
        return Ok(path);
    }
    let mut full = if path.is_absolute() { PathBuf::from("/") } else { std::env::current_dir()? };
    let mut pending = parts(path);
    let mut links = 0_u8;
    while let Some(part) = pending.pop_front() {
        match part.as_bytes() {
            b"/" => full = PathBuf::from("/"),
            b".." => {
                full.pop();
            }
            _ => {
                full.push(part);
                match fs::read_link(&full) {
                    Ok(target) => {
                        links = links.saturating_add(1);
                        if links > 40 {
                            return Err(io::Error::other("too many symbolic links"));
                        }
                        full.pop();
                        let mut target = parts(&target);
                        target.append(&mut pending);
                        pending = target;
                    }
                    Err(error)
                        if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::InvalidInput) => {
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(full)
}

fn parts(path: &Path) -> VecDeque<OsString> {
    path.components().filter(|part| *part != Component::CurDir).map(|part| part.as_os_str().to_owned()).collect()
}
