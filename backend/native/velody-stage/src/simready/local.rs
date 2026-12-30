//! Only the local manifest is opened here. The mount and generation are lexical names, not filesystem probes.

use super::{Catalog, Config, Invalid, JsonObject, Manifest, Model};
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
use std::env;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

const MAX_BYTES: u64 = 16 * 1024 * 1024;
const PRIVATE: &str = ".config/velody/simready/manifest.json";

struct Settings {
    index: PathBuf,
    root: PathBuf,
    mount: PathBuf,
    source: String,
}

impl Settings {
    fn environment() -> Result<Option<Self>, Invalid> {
        let index = env::var_os("CUE_SIMREADY_INDEX");
        let root = env::var_os("CUE_SIMREADY_ROOT");
        if index.is_none() && root.is_none() {
            return Ok(None);
        }
        Ok(Some(Self {
            index: index.ok_or(Invalid::Settings)?.into(),
            root: root.ok_or(Invalid::Settings)?.into(),
            mount: env::var_os("CUE_ASSET_MOUNT").ok_or(Invalid::Settings)?.into(),
            source: env::var_os("CUE_ASSET_SOURCE").and_then(|s| s.into_string().ok()).ok_or(Invalid::Settings)?,
        }))
    }

    fn check(&self, home: &Path, config: &Config) -> Result<(), Invalid> {
        let clean = |path: &Path| {
            path.is_absolute()
                && path.parent().is_some()
                && path.components().all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
                && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str()
        };
        if !clean(&self.mount)
            || !clean(&self.root)
            || !self.root.starts_with(&self.mount)
            || self.root == self.mount
            || self.source.trim().is_empty()
            || self.source.trim() != self.source
            || self.source.chars().any(char::is_control)
        {
            return Err(Invalid::Settings);
        }
        let web = crate::config::nonempty_path("VELODY_STAGE_WEB");
        let cache = crate::config::nonempty_path("XDG_CACHE_HOME");
        if !clean(home)
            || self.index.as_os_str() != home.join(PRIVATE).as_os_str()
            || self.index.starts_with(&self.mount)
            || [&config.data, &config.share, &config.songs, &config.tiles, &config.web]
                .into_iter()
                .chain(web.iter())
                .chain(cache.iter())
                .any(|root| overlaps(root, &self.index) || overlaps(root, &self.root))
        {
            return Err(Invalid::PrivateFile);
        }
        Ok(())
    }
}

/// Stage's own web root may contain `..`. Collapse it without resolving symlinks or visiting storage.
fn overlaps(root: &Path, target: &Path) -> bool {
    let Ok(root) = std::path::absolute(root) else { return true };
    let mut path = PathBuf::new();
    for part in root.components() {
        if part == Component::ParentDir {
            path.pop();
        } else {
            path.push(part);
        }
    }
    target.starts_with(&path) || path.starts_with(target)
}

/// The same local home as the Stage configuration. No redirect, mount or hard link into the private tree.
pub(super) fn read_private(home: &Path) -> io::Result<Vec<u8>> {
    let flags = OFlags::CLOEXEC | OFlags::NONBLOCK;
    let home = openat2(CWD, home, OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty(), ResolveFlags::NO_SYMLINKS)?;
    // O_PATH pins the home without opening its contents. Refuse a network home before any manifest traversal.
    let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", home.as_raw_fd()))?;
    let mount = info.lines().find_map(|line| line.strip_prefix("mnt_id:")).map(str::trim).ok_or(io::ErrorKind::InvalidData)?;
    let local = std::fs::read_to_string("/proc/self/mountinfo")?.lines().any(|line| {
        line.split_whitespace().next() == Some(mount)
            && line
                .split_once(" - ")
                .and_then(|(_, fs)| fs.split_whitespace().next())
                .is_some_and(|kind| matches!(kind, "ext2" | "ext3" | "ext4" | "xfs" | "btrfs" | "f2fs" | "tmpfs" | "overlay" | "zfs"))
    });
    if !local {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let resolve = ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV | ResolveFlags::BENEATH;
    let file = File::from(openat2(home, PRIVATE, flags | OFlags::RDONLY, Mode::empty(), resolve)?);
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o077 != 0 || meta.uid() != rustix::process::geteuid().as_raw() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if !(1..=MAX_BYTES).contains(&meta.len()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.take(meta.len().saturating_add(1)).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).ok() != Some(meta.len()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

pub(super) fn load(config: &Config) -> Result<Option<Catalog>, Invalid> {
    let Some(settings) = Settings::environment()? else { return Ok(None) };
    let home = env::home_dir().ok_or(Invalid::Settings)?;
    settings.check(&home, config)?;
    let bytes = read_private(&home).map_err(|_private| Invalid::PrivateFile)?;
    let JsonObject(mut manifest): JsonObject<Manifest> = serde_json::from_slice(&bytes).map_err(|_json| Invalid::Schema)?;
    let generation = settings.root.file_name().and_then(|s| s.to_str()).ok_or(Invalid::Generation)?;
    manifest.validate(generation)?;
    let mut catalog = Catalog::new(settings.root, settings.mount, settings.source);
    for JsonObject(row) in manifest.models {
        catalog.add(Model { asset: row.asset, glb: row.glb, png: row.png }, row.ko, row.en)?;
    }
    Ok(Some(catalog))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use velody_logic::sys;

    #[test]
    fn only_the_private_bounded_regular_file_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let file = home.join(PRIVATE);
        let parent = file.parent().unwrap();
        fs::create_dir_all(parent).unwrap();
        sys::replace_file(&file, 0o600, b"local").unwrap();
        assert_eq!(read_private(home).unwrap(), b"local");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_private(home).is_err());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let target = home.join("other");
        fs::hard_link(&file, &target).unwrap();
        assert!(read_private(home).is_err());
        fs::remove_file(&file).unwrap();
        symlink(&target, &file).unwrap();
        assert!(read_private(home).is_err());
        fs::remove_file(&file).unwrap();
        sys::replace_file(&file, 0o600, b"local").unwrap();
        let f = File::options().write(true).open(&file).unwrap();
        f.set_len(MAX_BYTES.saturating_add(1)).unwrap();
        assert!(read_private(home).is_err());
        f.set_len(5).unwrap();
        let alias = home.join("alias");
        symlink(home, &alias).unwrap();
        assert!(read_private(&alias).is_err());
    }

    #[test]
    fn no_tile_setting_or_existing_mount_is_needed_but_public_roots_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let mut config = Config::at(home).unwrap();
        config.nas = None;
        config.data = home.join("media");
        config.tiles = config.data.join("tiles");
        let mut settings = Settings {
            index: home.join(PRIVATE),
            root: home.join("missing/generation"),
            mount: home.join("missing"),
            source: "//test/share".into(),
        };
        assert_eq!(settings.check(home, &config), Ok(()));
        for root in ["elsewhere", "missing", "missing/../escape", "missing/./generation", "missing/generation/"] {
            settings.root = home.join(root);
            assert_eq!(settings.check(home, &config), Err(Invalid::Settings));
        }
        settings.root = settings.mount.join("generation");
        config.data = settings.root.clone();
        assert_eq!(settings.check(home, &config), Err(Invalid::PrivateFile));
        config.data = settings.root.join("public");
        assert_eq!(settings.check(home, &config), Err(Invalid::PrivateFile));
        config.data = home.join(".config");
        assert_eq!(settings.check(home, &config), Err(Invalid::PrivateFile));
        settings.index = home.join("elsewhere/manifest.json");
        assert_eq!(settings.check(home, &config), Err(Invalid::PrivateFile));
    }
}
