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
static PRIVATE: LazyLock<PrivatePaths> = LazyLock::new(|| {
    PrivatePaths::new(crate::config::nonempty_path("CUE_SIMREADY_INDEX"), crate::config::nonempty_path("CUE_SIMREADY_ROOT"))
});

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
    let path = mount.directory.join(name);
    if PRIVATE.contains(&path) {
        return None;
    }
    Some(Found { path, keep: LASTING, tile: true, may_be_made: true, shared: true })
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
        let requested = root.join(OsStr::from_bytes(rest));
        if private(&root, &requested) || !confined(&root, OsStr::from_bytes(rest))? {
            return Ok(None);
        }
        let file = resolve(&requested)?;
        if !under(&file, &root) || private(&root, &file) {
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

// Resolve the caller's portion beneath the served directory before following any link with canonicalize. In particular a
// symlink into a stalled share must not consume a general file worker. Leave missing files eligible for legacy painting.
fn confined(root: &Path, rest: &OsStr) -> io::Result<bool> {
    use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
    use rustix::io::Errno;

    if rest.is_empty() || Path::new(rest).is_absolute() {
        return Ok(false);
    }
    let flags = OFlags::PATH | OFlags::CLOEXEC;
    let dir = match openat2(CWD, root, flags | OFlags::DIRECTORY, Mode::empty(), ResolveFlags::NO_SYMLINKS) {
        Ok(dir) => dir,
        Err(Errno::NOENT | Errno::NOTDIR) => return Ok(true),
        Err(error) => return Err(error.into()),
    };
    let within = ResolveFlags::BENEATH | ResolveFlags::NO_MAGICLINKS | ResolveFlags::NO_XDEV;
    match openat2(&dir, rest, flags, Mode::empty(), within) {
        Ok(_) => Ok(true),
        // The non-strict resolver can otherwise erase a missing component and bypass this boundary at a later `..`.
        Err(Errno::NOENT | Errno::NOTDIR) => Ok(!Path::new(rest).components().any(|part| part == Component::ParentDir)),
        Err(Errno::XDEV | Errno::LOOP) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

struct PrivatePaths {
    index: Option<PathBuf>,
    generation: Option<PathBuf>,
}

impl PrivatePaths {
    fn new(index: Option<PathBuf>, generation: Option<PathBuf>) -> Self {
        // Even invalid settings reserve their paths. Never canonicalize or probe the share to normalize them.
        let lexical = |path: PathBuf| {
            let mut clean = PathBuf::new();
            for part in std::path::absolute(path).ok()?.components() {
                if part == Component::ParentDir {
                    clean.pop();
                } else {
                    clean.push(part);
                }
            }
            Some(clean)
        };
        Self { index: index.and_then(lexical), generation: generation.and_then(lexical) }
    }

    fn contains(&self, file: &Path) -> bool {
        self.index.as_deref() == Some(file) || self.generation.as_ref().is_some_and(|root| file.starts_with(root))
    }
}

// These are never public, including when an invalid index setting has disabled the catalog.
fn private(served: &Path, file: &Path) -> bool {
    let relative = file.strip_prefix(served).unwrap_or(file);
    if PRIVATE.contains(file) || relative.components().any(|part| matches!(part.as_os_str().as_bytes(), b".config" | b".env")) {
        return true;
    }
    let Some(name) = file.file_name() else { return false };
    let name = name.as_bytes();
    matches!(name, b"manifest.json" | b"index.json" | b"models.json" | b"trusted-nets" | b"transfer.jsonl" | b"inventory.jsonl")
        || name.starts_with(b"manifest.json.")
        || matches!(
            name.rsplit(|b| *b == b'.').next(),
            Some(b"db" | b"sqlite" | b"sqlite3" | b"part" | b"partial" | b"tmp" | b"token" | b"key" | b"env" | b"journal")
        )
        || name.ends_with(b"-journal")
        || name.ends_with(b"-wal")
        || name.ends_with(b"-shm")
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

#[test]
fn invalid_settings_still_reserve_the_generation_and_index_across_served_roots() {
    let paths = PrivatePaths::new(Some("/stage/./archive/../records.bin".into()), Some("/stage/archive/.././generation".into()));
    assert!(paths.contains(Path::new("/stage/records.bin")));
    assert!(paths.contains(Path::new("/stage/generation/Cup.glb")));
    assert!(paths.contains(Path::new("/stage/generation/fonts/Cup.png")));
    assert!(!paths.contains(Path::new("/stage/records.bin.webp")));
    assert!(!paths.contains(Path::new("/stage/generation-old/Cup.glb")));
}
