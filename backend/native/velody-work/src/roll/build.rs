//! Publish each detached tree's ID tool and products without replacing installed builds. Recheck before moving.
use super::checkout::{Files, ID_SCRIPT, LOADER, QUEUE_RUST, RUST, path_crates, rust_members};
use super::services::{QUEUE, QUEUE_UNIT, units};
use super::{Call, Controller, Error, Result, hex, refuse, tail};
use rustix::fs::{Access, CWD, RenameFlags, access, renameat_with};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const NATIVE: &str = "backend/.native";
const MODULE: &str = "velody_native.abi3.so";
const TOOL: &str = "velody-source-id";
const ID_COMMAND: &str = "./tools/native/source-id.sh";
const LOOK: &str = "import sys; sys.path[:0] = ['backend/stage', 'backend']; import voice_gateway, actions, director";

pub(super) struct Build {
    pub(super) members: Files,
    tool: Option<Artifact>,
    native: Artifact,
    pub(super) queue: Option<Artifact>,
}

pub(super) struct Artifact {
    id: String,
    pub(super) at: PathBuf,
    files: BTreeMap<OsString, bool>,
    loader: Option<Vec<u8>>,
}

#[derive(Clone, Copy)]
enum Source {
    Tool,
    Workspace,
    Queue,
}

impl Controller<'_> {
    fn source_id(&mut self, root: &Path, source: Source, native_ids: bool) -> Result<String> {
        // Only releases predating the native launcher use their own Python ID protocol. Never retry a failed native lookup.
        let call = match (source, native_ids) {
            (Source::Tool, _) => Call::new(root, &[ID_COMMAND, "--tool-id"]),
            (Source::Workspace, true) => Call::new(root, &[ID_COMMAND]),
            (Source::Queue, true) => Call::new(root, &[ID_COMMAND, "--queue"]),
            (Source::Workspace, false) => Call::new(root, &["python3", LOADER]),
            (Source::Queue, false) => Call::new(root, &["python3", LOADER, "--queue"]),
        };
        let id = self.checked(call)?.text()?;
        if !hex(&id, &[64]) {
            return refuse("the Rust loader did not give a source ID");
        }
        Ok(id)
    }

    // Probe with the staged loader's bytes even after its worktree is gone. Never execute the live loader.
    fn probe(&mut self, loader: &[u8], module: &Path) -> Result<String> {
        let script = "import sys; __file__ = sys.argv.pop(1); exec(compile(sys.stdin.buffer.read(), __file__, 'exec'))";
        let mut call = Call::new(&self.paths.live, &["python3", "-c", script]).arg(self.paths.live.join(LOADER)).arg(module);
        call.stdin = Some(loader.to_vec());
        self.checked(call)?.text()
    }

    pub(super) fn native_tree(&mut self, target: &str) -> Result<bool> {
        Ok(self.git_query(&["cat-file", "-t", &format!("{target}:{RUST}")])? == "tree")
    }

    pub(super) fn look_at(&mut self, target: &str, dry: bool, reuse: bool) -> Result<Option<Build>> {
        let folder = tempfile::Builder::new().prefix("velody-roll-").tempdir()?;
        let root = folder.path().join("new");
        let add = Call::new(&self.paths.live, &["git", "worktree", "add", "--detach"]).arg(&root).arg(target);
        let staged = self.checked(add).and_then(|_| self.preflight(&root, dry, reuse));
        // Cleanup must not be skipped by a signal arriving at the end of the build.
        let remove = Call::new(&self.paths.live, &["git", "worktree", "remove", "--force"]).arg(&root);
        let removed = self.runner.run(remove, false);
        let build = staged?;
        removed?;
        self.check()?;
        Ok(build)
    }

    fn preflight(&mut self, root: &Path, dry: bool, reuse: bool) -> Result<Option<Build>> {
        if !root.join(RUST).is_dir() {
            self.checked(Call::new(root, &["python3", "-c", LOOK]))?;
            return Ok(None);
        }
        let script = root.join(ID_SCRIPT);
        let native_ids = script.try_exists()?;
        if script.is_symlink() || root.join(LOADER).is_symlink() {
            return refuse("the source ID script is linked");
        }
        if native_ids {
            self.build_command(root, &[ID_COMMAND, "--build"])?;
        }
        let mut build = Build::read(self, root, native_ids)?;
        if reuse {
            let mut ready = true;
            for (_, artifact) in build.artifacts() {
                ready = artifact.prove(self, &artifact.at)?;
                if !ready {
                    break;
                }
            }
            if ready {
                return Ok(Some(build));
            }
        }
        self.build_command(root, &["./tools/native/build.sh"])?;
        if build.native.loader.is_some() {
            self.checked(Call::new(root, &["python3", "-c", LOOK]))?;
        }
        for (source, artifact) in build.artifacts() {
            if self.source_id(root, source, native_ids)? != artifact.id {
                return refuse("Rust sources changed during the build");
            }
            artifact.require(self, &artifact.staged(root)?)?;
        }
        if dry {
            return Ok(None);
        }
        if let Some(tool) = &mut build.tool {
            tool.publish(self, root)?;
        }
        build.native.publish(self, root)?;
        if let Some(queue) = &mut build.queue {
            queue.publish(self, root)?;
        }
        Ok(Some(build))
    }

    fn build_command(&mut self, root: &Path, args: &[&str]) -> Result<()> {
        let mut call = Call::new(root, args);
        call.timeout = Duration::from_secs(1200);
        call.build = true;
        let output = self.raw(call)?;
        if output.code != 0 {
            let why = String::from_utf8_lossy(&output.stdout).split_whitespace().collect::<Vec<_>>().join(" ");
            let why = if why.is_empty() { format!("exit {}", output.code) } else { tail(&why).to_owned() };
            return refuse(format!("the Rust build failed: {why}"));
        }
        Ok(())
    }

    fn exclude_builds(&mut self) -> Result<()> {
        let argv = ["git", "rev-parse", "--path-format=absolute", "--git-path", "info/exclude"];
        let output = self.checked(Call::new(&self.paths.live, &argv))?;
        let path = Path::new(OsStr::from_bytes(output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout)));
        let Some(parent) = path.parent().filter(|_| path.is_absolute()) else { return refuse("invalid git exclude path") };
        let before = if path.is_file() { fs::read(path)? } else { Vec::new() };
        let rule = b"/backend/.native/";
        if !before.split(|&b| b == b'\n').any(|line| line.strip_suffix(b"\r").unwrap_or(line) == rule) {
            fs::create_dir_all(parent)?;
            let mut out = File::options().create(true).append(true).open(path)?;
            if !before.is_empty() && !before.ends_with(b"\n") {
                out.write_all(b"\n")?;
            }
            out.write_all(rule)?;
            out.write_all(b"\n")?;
            out.sync_all()?;
            File::open(parent)?.sync_all()?;
        }
        Ok(())
    }
}

impl Build {
    fn read(ctl: &mut Controller<'_>, root: &Path, native_ids: bool) -> Result<Self> {
        let tool = if native_ids {
            let mut tool = Artifact::new(ctl, root, Source::Tool, native_ids)?;
            tool.files.insert(TOOL.into(), true);
            Some(tool)
        } else {
            None
        };
        let mut native = Artifact::new(ctl, root, Source::Workspace, native_ids)?;
        let manifest = fs::read_to_string(root.join(RUST).join("Cargo.toml"))?;
        let (mut members, workers) = rust_members(&manifest)?;
        for worker in workers {
            if !worker.starts_with("velody-")
                || !worker.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                || !members.contains(&Path::new(RUST).join(&worker))
            {
                return refuse("invalid native worker");
            }
            native.files.insert(worker.into(), true);
        }
        if !native_ids || root.join(LOADER).try_exists()? {
            native.loader = Some(fs::read(root.join(LOADER))?);
            native.files.insert(MODULE.into(), false);
        }
        for start in units(root)?.into_values() {
            if let Some(member) = start.member
                && member != QUEUE
            {
                if !member.starts_with(|c: char| c.is_ascii_alphanumeric())
                    || !member.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                {
                    return refuse("invalid native service member");
                }
                native.files.insert(member.into(), true);
            }
        }
        let queue = if root.join(QUEUE_UNIT).is_file() {
            let mut queue = Artifact::new(ctl, root, Source::Queue, native_ids)?;
            members.extend(path_crates(root, QUEUE_RUST)?);
            queue.files.insert(QUEUE.into(), true);
            Some(queue)
        } else {
            None
        };
        Ok(Self { members, tool, native, queue })
    }

    fn artifacts(&self) -> impl Iterator<Item = (Source, &Artifact)> {
        std::iter::once((Source::Workspace, &self.native))
            .chain(self.queue.iter().map(|queue| (Source::Queue, queue)))
            .chain(self.tool.iter().map(|tool| (Source::Tool, tool)))
    }

    pub(super) fn require(&self, ctl: &mut Controller<'_>) -> Result<()> {
        for (_, artifact) in self.artifacts() {
            artifact.require(ctl, &artifact.at)?;
        }
        Ok(())
    }
}

impl Artifact {
    fn new(ctl: &mut Controller<'_>, root: &Path, source: Source, native_ids: bool) -> Result<Self> {
        let id = ctl.source_id(root, source, native_ids)?;
        let at = ctl.paths.live.join(NATIVE).join(id.chars().take(16).collect::<String>());
        Ok(Self { id, at, files: BTreeMap::new(), loader: None })
    }

    fn staged(&self, root: &Path) -> Result<PathBuf> {
        if root.join("backend").is_symlink() || root.join(NATIVE).is_symlink() {
            return refuse("a build folder is linked");
        }
        let name = self.at.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(root.join(NATIVE).join(name))
    }

    fn prove(&self, ctl: &mut Controller<'_>, folder: &Path) -> Result<bool> {
        self.inspect(ctl, folder).map_err(|error| {
            if matches!(error, Error::Interrupted(_)) {
                error
            } else {
                let why = error.to_string().split_whitespace().collect::<Vec<_>>().join(" ");
                Error::Refused(format!("the Rust build at {} is broken: {why}", folder.display()))
            }
        })
    }

    fn inspect(&self, ctl: &mut Controller<'_>, folder: &Path) -> Result<bool> {
        if ctl.paths.live.join("backend").is_symlink() || ctl.paths.live.join(NATIVE).is_symlink() || folder.is_symlink() {
            return refuse("a build folder is linked");
        }
        if !folder.try_exists()? {
            return Ok(false);
        }
        if !folder.is_dir() {
            return refuse("not a build folder");
        }
        for (name, &executable) in &self.files {
            let at = folder.join(name);
            if !fs::symlink_metadata(&at).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
                || (executable && access(&at, Access::EXEC_OK).is_err())
            {
                return refuse("a build file is missing, empty, linked or not executable");
            }
        }
        if let Some(loader) = &self.loader
            && ctl.probe(loader, &folder.join(MODULE))? != self.id
        {
            return refuse("the module has a different source ID");
        }
        Ok(true)
    }

    pub(super) fn require(&self, ctl: &mut Controller<'_>, folder: &Path) -> Result<()> {
        if !self.prove(ctl, folder)? {
            return refuse(format!("the Rust build at {} is missing; the checkout was not moved", folder.display()));
        }
        Ok(())
    }

    fn sync(&self, folder: &Path) -> io::Result<()> {
        for name in self.files.keys() {
            File::open(folder.join(name))?.sync_all()?;
        }
        File::open(folder)?.sync_all()
    }

    fn publish(&mut self, ctl: &mut Controller<'_>, root: &Path) -> Result<()> {
        let home = ctl.paths.live.join(NATIVE);
        let built = self.staged(root)?;
        let mut sources = Vec::new();
        for entry in fs::read_dir(built)? {
            let entry = entry?;
            if !entry.file_name().as_bytes().starts_with(b".") {
                if !entry.metadata()?.is_file() {
                    return refuse("a staged build file is linked or not a regular file");
                }
                *self.files.entry(entry.file_name()).or_default() |= access(entry.path(), Access::EXEC_OK).is_ok();
                sources.push(entry);
            }
        }
        if self.prove(ctl, &self.at)? {
            self.sync(&self.at)?;
        } else {
            fs::create_dir_all(&home)?;
            let coming = tempfile::Builder::new().prefix(".coming-").tempdir_in(&home)?;
            for src in sources {
                fs::copy(src.path(), coming.path().join(src.file_name()))?;
            }
            self.require(ctl, coming.path())?;
            self.sync(coming.path())?;
            match renameat_with(CWD, coming.path(), CWD, &self.at, RenameFlags::NOREPLACE) {
                Ok(()) => drop(coming.keep()),
                Err(rustix::io::Errno::EXIST) => self.require(ctl, &self.at)?,
                Err(e) => return Err(io::Error::from(e).into()),
            }
        }
        File::open(home)?.sync_all()?;
        File::open(ctl.paths.live.join("backend"))?.sync_all()?;
        ctl.exclude_builds()
    }
}
