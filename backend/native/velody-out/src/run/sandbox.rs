use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;

use super::collect::{Options, collect_with};
use super::spec::{Actor, CollectSpec, Collected, EnvSpec, OutError, validate_argv, validate_os};
use super::sys;

pub struct SandboxSpec {
    pub bwrap: OsString,
    pub args_fd: Option<Vec<OsString>>,
    pub seccomp: Option<Vec<u8>>,
    pub bwrap_args: Vec<OsString>,
    /// The wrapped program's argv, environment selection, and stdio settings.
    /// Only PATH from the selected environment is passed to bwrap.
    pub inner: CollectSpec,
}

pub async fn run_sandbox(spec: &SandboxSpec) -> Result<Collected, OutError> {
    let actor = Actor { shape: "run.sandbox", program: "bwrap" };
    run(spec, actor).await.map_err(|e| actor.error(e))
}

async fn run(spec: &SandboxSpec, actor: Actor) -> Result<Collected, OutError> {
    validate_argv(&spec.inner.command.argv)?;
    let command = &spec.inner.command;
    let mut env = command.env.build()?;
    let path = OsString::from("PATH");
    let env = EnvSpec::ClearWith(BTreeMap::from_iter(env.remove(&path).map(|value| (path, value))));
    let mut argv = vec![spec.bwrap.clone()];
    let mut opts = Options::default();
    let mut payload = |slot: &mut Option<_>, flag: &str, bytes: Vec<u8>| -> Result<(), OutError> {
        let (read, write) = sys::pipe()?;
        let read = sys::above_stdio(read)?;
        argv.extend([OsString::from(flag), sys::fd_number(&read)]);
        opts.pass.push(read);
        *slot = Some((sys::sender(write)?, bytes));
        Ok(())
    };
    let [args_pipe, seccomp_pipe] = &mut opts.send;
    if let Some(args) = &spec.args_fd {
        let mut bytes = Vec::new();
        for arg in args {
            validate_os(arg)?;
            bytes.extend_from_slice(arg.as_os_str().as_bytes());
            bytes.push(0);
        }
        if bytes.is_empty() {
            bytes.push(0);
        }
        payload(args_pipe, "--args", bytes)?;
    }
    if let Some(filter) = &spec.seccomp {
        payload(seccomp_pipe, "--seccomp", filter.clone())?;
    }
    argv.extend(spec.bwrap_args.iter().cloned());
    argv.extend(command.argv.iter().cloned());
    let command =
        super::spec::CommandSpec { argv, env, cwd: command.cwd.clone(), nice: command.nice, program_label: command.program_label };
    collect_with(&spec.inner, &command, opts, actor).await
}
