//! Keep git's NUL-delimited names as OS strings. The staged blob, working file and target can all differ.
use super::services::QUEUE_UNIT;
use super::{Call, Controller, Error, Result, refuse};
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

pub(super) const RUST: &str = "backend/native";
pub(super) const QUEUE_RUST: &str = "backend/queue";
pub(super) const LOADER: &str = "backend/velody_native.py";
pub(super) const ID_SCRIPT: &str = "tools/native/source-id.sh";
const ID_INPUTS: [&str; 6] = [
    LOADER,
    ID_SCRIPT,
    "tools/native/run.sh",
    "tools/native/source-id/Cargo.toml",
    "tools/native/source-id/Cargo.lock",
    "tools/native/source-id/src/main.rs",
];
const WORKSPACE: [&str; 3] = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"];
pub(super) type Files = BTreeSet<PathBuf>;

pub(super) fn is_workspace(file: &Path, dir: &str) -> bool {
    file.strip_prefix(dir).is_ok_and(|s| WORKSPACE.iter().any(|name| s == Path::new(name)))
}

fn normalized(dir: &Path, relative: &str) -> Result<PathBuf> {
    let mut path = dir.to_owned();
    for part in Path::new(relative).components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::CurDir => {}
            Component::ParentDir if path.pop() => {}
            Component::RootDir | Component::Prefix(_) | Component::ParentDir => return refuse("crate path leaves the checkout"),
        }
    }
    Ok(path)
}

pub(super) fn path_crates(root: &Path, name: &str) -> Result<Files> {
    let mut seen = Files::new();
    let mut pending = vec![normalized(Path::new(""), name)?];
    while let Some(dir) = pending.pop() {
        if !seen.insert(dir.clone()) {
            continue;
        }
        let manifest = root.join(&dir).join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let data = toml::from_str::<toml::Table>(&fs::read_to_string(manifest)?)?;
        let targets =
            data.get("target").and_then(toml::Value::as_table).into_iter().flat_map(|t| t.values().filter_map(toml::Value::as_table));
        for table in std::iter::once(&data).chain(targets) {
            for key in ["dependencies", "build-dependencies"] {
                if let Some(deps) = table.get(key).and_then(toml::Value::as_table) {
                    for dep in deps.values() {
                        if let Some(path) = dep.get("path").and_then(toml::Value::as_str) {
                            pending.push(normalized(&dir, path)?);
                        }
                    }
                }
            }
        }
    }
    Ok(seen)
}

pub(super) fn rust_members(text: &str) -> Result<(Files, Vec<String>)> {
    #[derive(serde::Deserialize)]
    struct Manifest {
        workspace: Workspace,
    }
    #[derive(serde::Deserialize)]
    struct Workspace {
        members: Vec<String>,
        #[serde(default)]
        metadata: Metadata,
    }
    #[derive(Default, serde::Deserialize)]
    struct Metadata {
        #[serde(default)]
        velody: Release,
    }
    #[derive(Default, serde::Deserialize)]
    struct Release {
        workers: Vec<String>,
    }
    let mut members = Files::new();
    let workspace = toml::from_str::<Manifest>(text)?.workspace;
    for name in workspace.members {
        let dir = normalized(Path::new(RUST), &name)?;
        if !dir.iter().any(|part| part == "target") {
            members.insert(dir);
        }
    }
    Ok((members, workspace.metadata.velody.workers))
}

pub(super) fn names(files: &Files) -> String {
    files.iter().map(|file| file.to_str().map_or_else(|| format!("{file:?}"), String::from)).collect::<Vec<_>>().join(", ")
}

fn parents(path: &Path) -> impl Iterator<Item = &Path> {
    path.ancestors().skip(1).filter(|dir| !dir.as_os_str().is_empty())
}

#[derive(Default)]
pub(super) struct Work {
    pub(super) differs: Files,
    pub(super) same: Files,
}

impl Controller<'_> {
    fn paths(&mut self, args: &[&str], files: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Result<Files> {
        let mut call = Call::new(&self.paths.live, &["git"]).args(args);
        call.argv.extend(files.into_iter().map(|file| file.as_ref().to_owned()));
        let output = self.checked(call)?;
        let mut paths = Files::new();
        for name in output.stdout.split(|&b| b == 0).filter(|name| !name.is_empty()) {
            let path = Path::new(OsStr::from_bytes(name));
            if !path.components().all(|part| matches!(part, Component::Normal(_))) {
                return refuse("invalid path from git");
            }
            paths.insert(path.to_owned());
        }
        Ok(paths)
    }

    pub(super) fn diff(&mut self, args: &[&str]) -> Result<Files> {
        self.paths(&["diff", "--name-only", "--no-renames", "-z"], args)
    }

    fn entry(&mut self, commit: &str, file: &Path) -> Result<Vec<u8>> {
        let call = Call::new(&self.paths.live, &["git", "--literal-pathspecs", "ls-tree", "-z", commit, "--"]).arg(file);
        let mut output = self.checked(call)?.stdout;
        if let Some(tab) = output.iter().position(|&b| b == b'\t') {
            output.truncate(tab);
        }
        Ok(output)
    }

    fn matches(&mut self, file: &Path, new: &str) -> Result<bool> {
        let entry = self.entry(new, file)?;
        let at = self.paths.live.join(file);
        let meta = match fs::symlink_metadata(&at) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(entry.is_empty()),
            Err(e) => return Err(e.into()),
        };
        if meta.is_symlink() {
            if !entry.starts_with(b"120000 ") {
                return Ok(false);
            }
            let mut object = OsString::from(format!("{new}:"));
            object.push(file);
            let blob = self.checked(Call::new(&self.paths.live, &["git", "cat-file", "blob"]).arg(object))?;
            return Ok(fs::read_link(at)?.as_os_str().as_bytes() == blob.stdout);
        }
        if !meta.is_file() {
            return Ok(false);
        }
        let mode = if meta.mode() & 0o100 != 0 { "100755" } else { "100644" };
        let hash = self.checked(Call::new(&self.paths.live, &["git", "hash-object", "--"]).arg(file))?.text()?;
        Ok(entry == format!("{mode} blob {hash}").as_bytes())
    }

    pub(super) fn in_the_way(&mut self, new: &str) -> Result<Work> {
        let written = self.diff(&["HEAD", new])?;
        let mut work = Work::default();
        if written.is_empty() {
            return Ok(work);
        }
        let folders: BTreeSet<_> = written.iter().flat_map(|file| parents(file)).collect();
        let blocking: BTreeSet<_> = folders
            .iter()
            .copied()
            .filter(|dir| {
                let at = self.paths.live.join(dir);
                at.is_symlink() || at.is_file()
            })
            .collect();
        let look = blocking
            .iter()
            .copied()
            .chain(written.iter().map(PathBuf::as_path).filter(|path| !parents(path).any(|p| blocking.contains(p))));
        // No --exclude-standard: an ignored file, a nested repo, or a link in place of a directory is also somebody's work.
        let other = self.paths(&["--literal-pathspecs", "ls-files", "--others", "-z", "--"], look)?;
        let staged = self.diff(&["--cached", "HEAD"])?;
        let mut dirty = self.diff(&["HEAD"])?;
        dirty.extend(staged.iter().cloned());
        dirty.extend(other.into_iter().map(|file| file.components().collect::<PathBuf>()));
        let staged_diff = self.diff(&["--cached", new])?;
        for name in dirty {
            let target = written.contains(&name);
            if target || folders.contains(name.as_path()) || parents(&name).any(|p| written.contains(p)) {
                if target && !(staged.contains(&name) && staged_diff.contains(&name)) && self.matches(&name, new)? {
                    work.same.insert(name);
                } else {
                    work.differs.insert(name);
                }
            }
        }
        Ok(work)
    }

    fn rust_work(&mut self, members: &Files) -> Result<Files> {
        let mut inputs: Files = ID_INPUTS.map(PathBuf::from).into();
        for dir in [RUST, QUEUE_RUST] {
            if dir == RUST || members.contains(Path::new(QUEUE_RUST)) {
                inputs.extend(WORKSPACE.map(|name| Path::new(dir).join(name)));
            }
        }
        let mut look: Vec<_> = inputs.iter().cloned().collect();
        for member in members {
            let manifest = member.join("Cargo.toml");
            inputs.insert(manifest.clone());
            look.extend([manifest, member.join("src/")]);
        }
        look.push(":(glob,exclude)backend/**/target/**".into());
        let mut changed = self.paths(&["diff", "--name-only", "--no-renames", "-z", "HEAD", "--"], &look)?;
        changed.extend(self.paths(&["diff", "--name-only", "--no-renames", "-z", "--cached", "HEAD", "--"], &look)?);
        for file in self.paths(&["ls-files", "--others", "-z", "--"], &look)? {
            if inputs.contains(&file) || !self.paths.live.join(&file).is_symlink() {
                changed.insert(file);
            }
        }
        changed.retain(|file| {
            inputs.contains(file)
                || ((file.as_os_str().as_bytes().ends_with(b".rs") || file.as_os_str().as_bytes().ends_with(b"/"))
                    && members.iter().any(|dir| file.strip_prefix(dir).is_ok_and(|rest| rest.starts_with("src"))))
        });
        Ok(changed)
    }

    pub(super) fn what_holds(&mut self, new: &str, members: &mut Option<Files>) -> Result<String> {
        let branch = self.git(&["branch", "--show-current"])?;
        if branch != "main" {
            return Ok(format!("the live checkout is on {}", if branch.is_empty() { "no branch" } else { &branch }));
        }
        if !self.git(&["rev-list", "-n1", "HEAD", "^origin/main", &format!("^{new}")])?.is_empty() {
            return Ok("the live checkout has commits that are not in origin/main".into());
        }
        if members.is_none() {
            let manifest = self.git_query(&["show", &format!("{new}:{RUST}/Cargo.toml")])?;
            if !manifest.is_empty() {
                *members = Some(rust_members(&manifest)?.0);
            }
        }
        let mut files = self.in_the_way(new)?.differs;
        if let Some(members) = members {
            if self.paths.live.join(QUEUE_UNIT).is_file() {
                members.extend(path_crates(&self.paths.live, QUEUE_RUST)?);
            }
            files.extend(self.rust_work(members)?);
        }
        Ok(if files.is_empty() { String::new() } else { format!("uncommitted work in the live checkout is in the way: {}", names(&files)) })
    }

    pub(super) fn note_matching(&mut self, same: &Files) -> Result<()> {
        if !same.is_empty() {
            let mut call = Call::new(&self.paths.live, &["git", "update-index", "--add", "--remove", "--"]);
            call.argv.extend(same.iter().map(|path| path.as_os_str().to_owned()));
            self.checked(call)?;
        }
        Ok(())
    }

    pub(super) fn bring(&mut self, new: &str) -> Result<()> {
        if self.git(&["rev-list", "-n1", &format!("{new}..HEAD")])?.is_empty() {
            self.git(&["merge", "--ff-only", "--no-overwrite-ignore", new])?;
        } else {
            self.git(&["reset", "--keep", new])?;
        }
        Ok(())
    }

    pub(super) fn go_back(&mut self, back: &str, new: &str) -> Result<()> {
        if self.in_the_way(back)?.differs.is_empty() {
            match self.git(&["reset", "--keep", back]) {
                Ok(_) => return Ok(()),
                Err(Error::Command(_)) => {}
                Err(e) => return Err(e),
            }
        }
        // Keep the index retrievable as well as leaving the working copies (including ignored paths) in place.
        let theirs = self.in_the_way(back)?.differs;
        let me = ["git", "-c", "user.name=roll.py", "-c", "user.email=roll@localhost", "stash"];
        let kept = self.checked(Call::new(&self.paths.live, &me).arg("create"))?.text()?;
        if !kept.is_empty() {
            self.checked(Call::new(&self.paths.live, &me).args(&["store", "-m", "roll.py: work that lay here when it went back", &kept]))?;
        }
        self.git(&["reset", "-q", back])?;
        for file in self.diff(&[back, new])? {
            if theirs.iter().any(|name| file.starts_with(name) || name.starts_with(&file)) {
                continue;
            }
            if !self.entry(back, &file)?.is_empty() {
                self.checked(Call::new(&self.paths.live, &["git", "--literal-pathspecs", "checkout", "-q", back, "--"]).arg(file))?;
            } else if let Err(e) = fs::remove_file(self.paths.live.join(file))
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e.into());
            }
        }
        Ok(())
    }
}
