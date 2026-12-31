#![allow(unsafe_code, reason = "fork, exec and descriptors by hand; nothing else in this crate may")]

use std::collections::BTreeMap;
use std::ffi::{CString, OsStr, OsString, c_char};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{self, Pid, Signal, WaitId, WaitIdOptions};
use tokio::io::{Interest, unix::AsyncFd};
use tokio::net::unix::pipe::{Receiver, Sender};
use tokio::process::{Child, Command};

use super::spec::{Actor, CommandSpec, Exit, OutError, validate_argv, validate_os};

pub(crate) struct Launch<'a> {
    pub command: &'a CommandSpec,
    pub stdin: Stdio,
    pub stdout: Stdio,
    pub stderr: Stdio,
    pub session: bool,
    pub pdeathsig: bool,
    pub survives_drop: bool,
    pub pass: Vec<OwnedFd>,
}

impl<'a> Launch<'a> {
    pub(crate) fn new(command: &'a CommandSpec) -> Self {
        Self {
            command,
            stdin: Stdio::null(),
            stdout: Stdio::null(),
            stderr: Stdio::null(),
            session: false,
            pdeathsig: false,
            survives_drop: false,
            pass: Vec::new(),
        }
    }
}

struct Strings {
    _strings: Vec<CString>,
    pointers: Vec<*const c_char>,
}

// SAFETY: the pointers reference immutable allocations owned by this value;
// moving the value or sharing it read-only does not move the allocations.
unsafe impl Send for Strings {}
// SAFETY: the immutable pointer array and pointed-to C strings are only read by execve.
unsafe impl Sync for Strings {}

impl Strings {
    fn new(strings: Vec<CString>) -> Self {
        let pointers = strings.iter().map(|s| s.as_ptr()).chain([std::ptr::null()]).collect();
        Self { _strings: strings, pointers }
    }
}

fn cstr(value: &OsStr) -> Result<CString, OutError> {
    CString::new(value.as_bytes()).map_err(|_nul| OutError::InvalidArg)
}

struct Exec {
    paths: Vec<CString>,
    argv: Strings,
    env: Strings,
}

/// The program that [`Exec::exec`] would come to; `None` where it would fail, which only the real attempt can put into words.
fn found(command: &CommandSpec, env: &BTreeMap<OsString, OsString>) -> Option<PathBuf> {
    let name = command.argv.first()?;
    let runs = |at: &PathBuf| at.is_file() && rustix::fs::access(at, rustix::fs::Access::EXEC_OK).is_ok();
    if name.as_bytes().contains(&b'/') {
        // relative to where the program is to run, not to here
        return Some(PathBuf::from(name)).filter(|at| at.is_absolute() && runs(at));
    }
    search_path(env.get(OsStr::new("PATH")).map(OsString::as_os_str)).map(|p| p.join(name)).find(|at| at.is_absolute() && runs(at))
}

/// Nothing has to happen between the start and the program: the standard launcher then does without a fork, which takes a tenth of a
/// second in a process that holds models.
fn plain(launch: &Launch<'_>, env: BTreeMap<OsString, OsString>) -> Result<Option<Command>, OutError> {
    if launch.session || launch.pdeathsig || launch.command.nice.is_some() || !launch.pass.is_empty() {
        return Ok(None);
    }
    let Some(at) = found(launch.command, &env) else { return Ok(None) };
    cloexec().map_err(OutError::Spawn)?; // here instead of in the child: what is open is nobody else's either way
    let mut command = Command::new(at);
    command.args(launch.command.argv.iter().skip(1)).env_clear().envs(env);
    if let Some(name) = launch.command.argv.first() {
        command.arg0(name);
    }
    Ok(Some(command))
}

pub(crate) fn search_path(path: Option<&OsStr>) -> impl Iterator<Item = PathBuf> {
    std::env::split_paths(path.unwrap_or(OsStr::new("/bin:/usr/bin")))
}

impl Exec {
    fn prepare(spec: &CommandSpec, env: &BTreeMap<OsString, OsString>) -> Result<Self, OutError> {
        validate_argv(&spec.argv)?;
        if let Some(cwd) = &spec.cwd {
            validate_os(cwd.as_os_str())?;
        }
        let name = spec.argv.first().ok_or(OutError::InvalidArg)?;
        if name.is_empty() {
            return Err(OutError::NotFound);
        }
        let paths = if name.as_bytes().contains(&b'/') {
            vec![cstr(name)?]
        } else {
            search_path(env.get(OsStr::new("PATH")).map(OsString::as_os_str))
                .map(|p| cstr(p.join(name).as_os_str()))
                .collect::<Result<_, _>>()?
        };
        let argv = spec.argv.iter().map(|arg| cstr(arg)).collect::<Result<_, _>>()?;
        Ok(Self { paths, argv: Strings::new(argv), env: Strings::new(env_strings(env)?) })
    }

    fn exec(&self) -> io::Result<()> {
        let mut saved = Errno::NOENT;
        for path in &self.paths {
            // SAFETY: all three arrays are NUL-terminated and owned by Exec for
            // the call. execve is async-signal-safe and returns only on failure.
            unsafe { libc::execve(path.as_ptr(), self.argv.pointers.as_ptr(), self.env.pointers.as_ptr()) };
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::EACCES | libc::EISDIR) => saved = Errno::ACCESS,
                Some(libc::ENOENT | libc::ENOTDIR) => (),
                _ => return Err(error),
            }
        }
        Err(saved.into())
    }
}

fn env_strings(env: &BTreeMap<OsString, OsString>) -> Result<Vec<CString>, OutError> {
    env.iter()
        .map(|(key, value)| {
            let mut row = key.clone();
            row.push("=");
            row.push(value);
            cstr(&row)
        })
        .collect()
}

pub(crate) fn spawn(launch: Launch<'_>, actor: Actor) -> Result<Process, OutError> {
    let env = launch.command.env.build()?;
    let exec = Exec::prepare(launch.command, &env)?;
    let ready = plain(&launch, env)?;
    let by_hand = ready.is_none();
    // The explicit execve below avoids the implicit shell fallback of execvp on ENOEXEC.
    // The standard launcher still supplies stdio, cwd, signal reset, and its exec-error pipe.
    let mut command = ready.unwrap_or_else(|| Command::new(OsStr::new("")));
    if let Some(cwd) = &launch.command.cwd {
        command.current_dir(cwd);
    }
    command.stdin(launch.stdin).stdout(launch.stdout).stderr(launch.stderr).kill_on_drop(!launch.survives_drop);
    let parent = process::getpid();
    let managed = !launch.survives_drop;
    let owned_group = launch.session && managed;
    let nice = launch.command.nice;
    if by_hand {
        // SAFETY: after fork the closure uses async-signal-safe syscalls only. All
        // argument storage and passed descriptors were prepared before fork.
        unsafe {
            command.pre_exec(move || {
                if launch.pdeathsig {
                    process::set_parent_process_death_signal(Some(Signal::KILL))?;
                    if process::getppid() != Some(parent) {
                        return Err(Errno::SRCH.into());
                    }
                }
                if launch.session {
                    process::setsid()?;
                }
                if let Some(delta) = nice {
                    let current = process::getpriority_process(None)?;
                    process::setpriority_process(None, current.saturating_add(delta).clamp(-20, 19))?;
                }
                cloexec()?;
                for fd in &launch.pass {
                    rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::empty())?;
                }
                exec.exec()
            });
        }
    }
    #[expect(clippy::disallowed_methods, reason = "the one start of a program; `Process` holds the child and ends it")]
    let child = command.spawn().map_err(classify)?;
    let pid = child.id().and_then(|id| i32::try_from(id).ok()).and_then(Pid::from_raw);
    // Older kernels or FD pressure can prevent pidfd setup; waitid is
    // equivalent, without giving up the unreaped leader's ID.
    let exit_fd = pid.and_then(|pid| match process::pidfd_open(pid, process::PidfdFlags::empty()) {
        // SAFETY: OwnedFd keeps this pidfd open and stable through registration.
        Ok(fd) => match unsafe { AsyncFd::register_with_interest(fd, Interest::READABLE) } {
            Ok(fd) => Some(fd),
            Err(error) => {
                actor.log(OutError::Spawn(error.into()));
                None
            }
        },
        Err(Errno::NOSYS | Errno::INVAL) => None,
        Err(error) => {
            actor.log(OutError::Spawn(error.into()));
            None
        }
    });
    Ok(Process { child, managed, owned_group, actor, pid, exit_fd })
}

fn cloexec() -> io::Result<()> {
    // SAFETY: close_range(CLOEXEC) only marks the open fds above stdio of whoever calls it;
    // the standard launcher's error pipe remains open until exec succeeds.
    let result = unsafe { libc::syscall(libc::SYS_close_range, 3_u32, u32::MAX, libc::CLOSE_RANGE_CLOEXEC) };
    if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

fn classify(err: io::Error) -> OutError {
    match err.raw_os_error() {
        Some(libc::ENOENT) => OutError::NotFound,
        Some(libc::EACCES | libc::EISDIR | libc::ENOEXEC) => OutError::NotExecutable,
        _ => OutError::Spawn(err),
    }
}

pub(crate) struct Process {
    pub child: Child,
    pub actor: Actor,
    managed: bool,
    owned_group: bool,
    pid: Option<Pid>,
    exit_fd: Option<AsyncFd<OwnedFd>>,
}

impl Process {
    pub(crate) fn pid(&self) -> Option<u32> {
        self.pid.and_then(|pid| u32::try_from(pid.as_raw_pid()).ok())
    }

    pub(crate) fn term(&mut self) -> Result<(), OutError> {
        self.signal(Signal::TERM)
    }

    fn signal(&mut self, signal: Signal) -> Result<(), OutError> {
        if self.child.id().is_none() {
            return Ok(());
        }
        let pid = self.pid.ok_or_else(|| OutError::Spawn(io::Error::other("no child pid")))?;
        let result = if self.owned_group { process::kill_process_group(pid, signal) } else { process::kill_process(pid, signal) };
        match result {
            Ok(()) | Err(Errno::SRCH) => Ok(()),
            Err(error) => Err(OutError::Spawn(error.into())),
        }
    }

    pub(crate) async fn wait(&mut self) -> Result<Exit, OutError> {
        self.child.wait().await.map(Exit::from).map_err(OutError::Spawn)
    }

    pub(crate) async fn kill_and_wait(&mut self) -> Result<Exit, OutError> {
        self.signal(Signal::KILL)?;
        self.wait().await
    }

    /// Whether it has exited, without releasing its PID, so that its group can still be ended.
    pub(crate) fn has_exited(&self) -> bool {
        let Some(pid) = self.pid.filter(|_| self.child.id().is_some()) else { return true };
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        !matches!(process::waitid(WaitId::Pid(pid), options), Ok(None))
    }

    /// Observe exit without releasing the PID/PGID while termination can still be requested.
    pub(crate) async fn exited(&self) -> Result<(), OutError> {
        let Some(pid) = self.pid.filter(|_| self.child.id().is_some()) else {
            return Ok(());
        };
        if let Some(fd) = &self.exit_fd {
            // Process exit is terminal; leave the readiness bit set.
            drop(fd.readable().await.map_err(OutError::Spawn)?);
            return Ok(());
        }
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        loop {
            match process::waitid(WaitId::Pid(pid), options) {
                Ok(Some(_)) => return Ok(()),
                Ok(None) => tokio::time::sleep(Duration::from_millis(5)).await,
                Err(Errno::INTR) => (),
                Err(error) => return Err(OutError::Spawn(error.into())),
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Keep the leader unreaped until this signal; Tokio then reaps the killed child.
        if self.managed
            && let Err(error) = self.signal(Signal::KILL)
        {
            self.actor.log(error);
        }
    }
}

pub(crate) fn pipe() -> Result<(OwnedFd, OwnedFd), OutError> {
    rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).map_err(|e| OutError::Spawn(e.into()))
}

pub(crate) fn receiver(fd: OwnedFd) -> Result<Receiver, OutError> {
    Receiver::from_owned_fd(fd).map_err(OutError::Spawn)
}

pub(crate) fn sender(fd: OwnedFd) -> Result<Sender, OutError> {
    Sender::from_owned_fd(fd).map_err(OutError::Spawn)
}

pub(crate) fn fd_number(fd: &OwnedFd) -> OsString {
    fd.as_raw_fd().to_string().into()
}

pub(crate) fn duplicate(fd: &OwnedFd) -> Result<OwnedFd, OutError> {
    rustix::io::fcntl_dupfd_cloexec(fd, 3).map_err(|e| OutError::Spawn(e.into()))
}

pub(crate) fn above_stdio(fd: OwnedFd) -> Result<OwnedFd, OutError> {
    if fd.as_raw_fd() < 3 { duplicate(&fd) } else { Ok(fd) }
}

pub(crate) enum FileMode {
    Read,
    Write,
    Append,
}

pub(crate) fn open(path: &Path, mode: FileMode) -> Result<OwnedFd, OutError> {
    use rustix::fs::{Mode, OFlags};
    validate_os(path.as_os_str())?;
    let flags = match mode {
        FileMode::Read => OFlags::RDONLY,
        FileMode::Write => OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC,
        FileMode::Append => OFlags::WRONLY | OFlags::CREATE | OFlags::APPEND,
    };
    let permissions = Mode::RUSR | Mode::WUSR | Mode::RGRP | Mode::WGRP | Mode::ROTH | Mode::WOTH;
    rustix::fs::open(path, flags | OFlags::CLOEXEC, permissions).map_err(|e| classify(e.into()))
}

pub(crate) fn executable(path: &Path) -> bool {
    use rustix::fs::{Access, AtFlags, CWD, FileType};
    rustix::fs::stat(path).is_ok_and(|s| FileType::from_raw_mode(s.st_mode) == FileType::RegularFile)
        && rustix::fs::accessat(CWD, path, Access::EXEC_OK, AtFlags::empty()).is_ok()
}

pub(crate) async fn ready_file(path: &Path) -> Result<bool, OutError> {
    use rustix::fs::{FileType, Mode, OFlags};
    use std::io::Read;

    let path = path.to_owned();
    #[expect(clippy::disallowed_methods, reason = "awaited right here")]
    let read = tokio::task::spawn_blocking(move || {
        let fd = match rustix::fs::open(&path, OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(false),
            Err(e) => return Err(OutError::Spawn(e.into())),
        };
        let stat = rustix::fs::fstat(&fd).map_err(|e| OutError::Spawn(e.into()))?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            return Ok(false);
        }
        let mut file = std::fs::File::from(fd);
        let mut buf = [0; 256];
        loop {
            match file.read(&mut buf) {
                Ok(0) => return Ok(false),
                Ok(n) if buf.iter().take(n).any(|b| *b == b'\n') => return Ok(true),
                Ok(_) => (),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(e) => return Err(OutError::Spawn(e)),
            }
        }
    });
    read.await.map_err(|e| OutError::Spawn(io::Error::other(e)))?
}
