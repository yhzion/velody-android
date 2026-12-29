use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::{env, fs};

use anyhow::{Context, Result, ensure};
use regex::bytes::Regex;
use sha2::{Digest, Sha256, digest::Output};
use toml::{Table, Value};

// All inputs here are absolute. Like normpath, collapse '..' without resolving links.
fn normalized(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            result.pop();
        } else {
            result.push(part);
        }
    }
    result
}

fn relpath<'a>(path: &'a Path, folder: &Path) -> Cow<'a, OsStr> {
    if let Ok(name) = path.strip_prefix(folder)
        && !name.components().any(|c| c == Component::ParentDir)
    {
        return Cow::Borrowed(name.as_os_str());
    }
    let path = normalized(path);
    let mut name = PathBuf::new();
    for base in folder.ancestors() {
        if let Ok(rest) = path.strip_prefix(base) {
            name.push(rest);
            break;
        }
        name.push("..");
    }
    Cow::Owned(name.into_os_string())
}

fn manifest(path: &Path) -> Result<Table> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("parse {}", path.display()))
}

fn values<'a>(table: &'a Table, key: &str) -> Result<impl Iterator<Item = &'a Value>> {
    let entries = table
        .get(key)
        .map(|v| v.as_table().with_context(|| format!("expected table {key}")))
        .transpose()?;
    Ok(entries.into_iter().flat_map(Table::values))
}

fn dependencies(at: &Path, data: &Table, pending: &mut Vec<PathBuf>) -> Result<()> {
    let targets = values(data, "target")?.map(|t| t.as_table().context("expected target table"));
    for table in std::iter::once(Ok(data)).chain(targets) {
        let table = table?;
        for kind in ["dependencies", "build-dependencies"] {
            for value in values(table, kind)? {
                if let Some(path) = value.get("path") {
                    let name = path.as_str().context("expected a dependency path string")?;
                    pending.push(normalized(&at.join(name)));
                }
            }
        }
    }
    Ok(())
}

// The checkout itself may be under a symlink or a directory named target.
fn below_checkout<'a>(path: &'a Path, folder: &'a Path) -> impl Iterator<Item = &'a Path> {
    path.ancestors()
        .take_while(|parent| !folder.starts_with(parent))
}

fn crates(folder: &Path, workspace: &Path) -> Result<HashSet<PathBuf>> {
    let data = manifest(workspace)?;
    if !data.contains_key("package") {
        let members = data
            .get("workspace")
            .and_then(|w| w.get("members"))
            .and_then(Value::as_array)
            .context("expected workspace.members array")?;
        return members
            .iter()
            .map(|member| {
                let name = member.as_str().context("expected a workspace member path")?;
                Ok(folder.join(name).components().collect())
            })
            .collect();
    }

    let mut seen = HashSet::from([folder.to_owned()]);
    let mut pending = Vec::new();
    dependencies(folder, &data, &mut pending)?;
    while let Some(at) = pending.pop() {
        if seen.contains(&at) {
            continue;
        }
        let path = at.join("Cargo.toml");
        if !below_checkout(&path, folder).any(Path::is_symlink) && path.is_file() {
            dependencies(&at, &manifest(&path)?, &mut pending)?;
        }
        seen.insert(at);
    }
    Ok(seen)
}

fn rust_sources(src: PathBuf, files: &mut HashSet<PathBuf>) -> Result<()> {
    if src.is_symlink() || !src.is_dir() {
        return Ok(());
    }
    let mut pending = vec![src];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).with_context(|| format!("list {}", dir.display()))? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() && entry.file_name() != "target" {
                pending.push(entry.path());
            } else if kind.is_file() && entry.file_name().as_bytes().ends_with(b".rs") {
                files.insert(entry.path());
            }
        }
    }
    Ok(())
}

fn regular_file(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| meta.is_file())
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).with_context(|| format!("read {}", path.display()))
}

fn source_id(folder: &Path) -> Result<Output<Sha256>> {
    let mut files = HashSet::new();
    let workspace = folder.join("Cargo.toml");
    if regular_file(&workspace) {
        for at in crates(folder, &workspace)? {
            if below_checkout(&at, folder)
                .any(|p| p.is_symlink() || p.file_name() == Some(OsStr::new("target")))
            {
                continue;
            }
            let path = at.join("Cargo.toml");
            if regular_file(&path) {
                files.insert(path);
            }
            rust_sources(at.join("src"), &mut files)?;
        }
        files.insert(workspace);
    }
    for name in ["Cargo.lock", "rust-toolchain.toml"] {
        let path = folder.join(name);
        if regular_file(&path) {
            files.insert(path);
        }
    }

    // Scan only the original Rust sources. An embedded .rs file adds bytes, not another scan.
    let embeds = Regex::new(r#"(?-u)\binclude_(?:str|bytes)!\(\s*"([^"]+)""#)?;
    let mut extra = Vec::new();
    for source in files
        .iter()
        .filter(|p| p.extension() == Some(OsStr::new("rs")))
    {
        let dir = source.parent().context("missing source directory")?;
        for capture in embeds.captures_iter(&read(source)?) {
            let (_, [name]) = capture.extract();
            let path = normalized(&dir.join(OsStr::from_bytes(name)));
            if regular_file(&path) {
                extra.push(path);
            }
        }
    }
    files.extend(extra);

    // Path ordering compares components. The loader sorts the entire relative byte string.
    let mut sorted: Vec<_> = files.iter().map(|p| (relpath(p, folder), p)).collect();
    sorted.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut digest = Sha256::new();
    for (key, path) in sorted {
        // Preserve the spelling of workspace members containing '..' in the hash itself.
        let name = path
            .strip_prefix(folder)
            .map(Path::as_os_str)
            .unwrap_or(&key);
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(read(path)?);
        digest.update([0]);
    }
    Ok(digest.finalize())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let arg = args
        .next()
        .filter(|s| !s.is_empty() && args.next().is_none())
        .context("usage: velody-source-id FOLDER")?;
    let folder = normalized(&std::path::absolute(arg)?);
    ensure!(folder.is_dir(), "not a folder: {}", folder.display());
    let id = source_id(&folder)?;
    let mut stdout = io::stdout().lock();
    for byte in &id {
        write!(stdout, "{byte:02x}")?;
    }
    writeln!(stdout)?;
    Ok(())
}
