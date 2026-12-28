use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::ChildStdin;
use tokio::task::JoinSet;

use super::collect::bounded;
use super::helper::JsonHelper;
use super::spec::{Actor, CommandSpec, Exit, OutError, validate_argv, validate_key, validate_os};
use super::sys::{self, Launch, Process};

pub enum DetachedSpec {
    Unit {
        unit: OsString,
        workdir: Option<PathBuf>,
        properties: Vec<OsString>,
        env_allow: Vec<OsString>,
        env_extra: BTreeMap<OsString, OsString>,
        argv: Vec<OsString>,
        timeout: Duration,
    },
    Broom {
        command: CommandSpec,
    },
    Daemon {
        command: CommandSpec,
        ready_file: Option<PathBuf>,
        ready_timeout: Duration,
    },
}

pub enum DetachedOut {
    Unit { pid: u32, exit: Exit },
    Broom(DetachedChild),
    Daemon(DetachedChild),
}

/// Owns a detached child. Dropping a broom closes its stdin without killing it;
/// dropping a daemon kills its process group.
pub struct DetachedChild {
    process: Process,
    broom: bool,
}

impl DetachedChild {
    pub fn pid(&self) -> Option<u32> {
        self.process.pid()
    }

    /// `poll() is not None`: it has ended; its group stays to be ended.
    pub fn has_exited(&self) -> bool {
        self.process.has_exited()
    }

    pub fn stdin(&mut self) -> Option<&mut ChildStdin> {
        self.process.child.stdin.as_mut()
    }

    pub async fn close(mut self) -> Result<Exit, OutError> {
        let result = if self.broom {
            match bounded(Some(Duration::from_secs(10)), self.process.wait()).await {
                Some(exit) => exit,
                // A broom must survive if its cleanup takes longer than this wait.
                None => Err(OutError::timeout()),
            }
        } else {
            self.process.kill_and_wait().await
        };
        result.map_err(|e| self.process.actor.error(e))
    }
}

/// Owns long-lived programs for orderly shutdown. Brooms receive EOF and units
/// outlive this owner; daemons and helpers are stopped in parallel.
#[derive(Default)]
pub struct Shutdown {
    children: Vec<DetachedChild>,
    helpers: Vec<JsonHelper>,
}

impl Shutdown {
    pub fn retain(&mut self, child: DetachedChild) {
        self.children.push(child);
    }

    pub fn retain_helper(&mut self, helper: JsonHelper) {
        self.helpers.push(helper);
    }

    pub async fn close(self, bound: Duration) -> Result<(), OutError> {
        let actor = Actor { shape: "run.shutdown", program: "owned programs" };
        let mut jobs = JoinSet::new();
        for child in self.children {
            if !child.broom {
                jobs.spawn(async { child.close().await.map(|_| ()) });
            }
        }
        for mut helper in self.helpers {
            jobs.spawn(async move { helper.close().await });
        }
        let mut first = None;
        let finished = bounded(Some(bound), async {
            while let Some(result) = jobs.join_next().await {
                let result = result.map_err(|e| actor.error(OutError::Spawn(io::Error::other(e)))).and_then(|r| r);
                if let Err(error) = result {
                    if first.is_none() {
                        first = Some(error);
                    } else {
                        actor.log(error);
                    }
                }
            }
            Ok(())
        })
        .await;
        if finished.is_none() {
            if let Some(error) = first {
                actor.log(error);
            }
            return Err(actor.error(OutError::timeout()));
        }
        first.map_or(Ok(()), Err)
    }
}

pub async fn spawn_detached(spec: &DetachedSpec) -> Result<DetachedOut, OutError> {
    let actor = match spec {
        DetachedSpec::Unit { .. } => Actor { shape: "run.detached.unit", program: "systemd-run" },
        DetachedSpec::Broom { command } => Actor::new("run.detached.broom", command),
        DetachedSpec::Daemon { command, .. } => Actor::new("run.detached.daemon", command),
    };
    launch(spec, actor).await.map_err(|e| actor.error(e))
}

async fn launch(spec: &DetachedSpec, actor: Actor) -> Result<DetachedOut, OutError> {
    match spec {
        DetachedSpec::Unit { unit, workdir, properties, env_allow, env_extra, argv, timeout } => {
            validate_argv(argv)?;
            let mut args: Vec<OsString> = ["systemd-run", "--user", "--collect", "--quiet", "--unit"].map(OsString::from).into();
            args.push(unit.clone());
            if let Some(dir) = workdir {
                args.extend([OsString::from("--working-directory"), dir.clone().into_os_string()]);
            }
            for prop in properties {
                args.extend([OsString::from("-p"), prop.clone()]);
            }
            let mut given = BTreeMap::new();
            for key in env_allow {
                validate_key(key)?;
                if let Some(value) = std::env::var_os(key) {
                    given.insert(key.clone(), value);
                }
            }
            for (key, value) in env_extra {
                validate_key(key)?;
                given.insert(key.clone(), value.clone());
            }
            for (key, value) in given {
                let mut arg = OsString::from("--setenv=");
                arg.push(key);
                arg.push("=");
                arg.push(value);
                args.push(arg);
            }
            args.extend(argv.iter().cloned());
            let command = CommandSpec { argv: args, ..CommandSpec::default() };
            let mut p = sys::spawn(Launch::new(&command), actor)?;
            let pid = p.pid().ok_or_else(|| OutError::Spawn(io::Error::other("no child pid")))?;
            match bounded(Some(*timeout), p.wait()).await {
                Some(exit) => Ok(DetachedOut::Unit { pid, exit: exit? }),
                None => {
                    p.kill_and_wait().await?;
                    Err(OutError::timeout())
                }
            }
        }
        DetachedSpec::Broom { command } => {
            let mut launch = Launch::new(command);
            launch.session = true;
            launch.stdin = Stdio::piped();
            launch.survives_drop = true;
            let process = sys::spawn(launch, actor)?;
            Ok(DetachedOut::Broom(DetachedChild { process, broom: true }))
        }
        DetachedSpec::Daemon { command, ready_file, ready_timeout } => {
            if let Some(path) = ready_file {
                validate_os(path.as_os_str())?;
            }
            let mut launch = Launch::new(command);
            launch.session = true;
            launch.pdeathsig = true;
            let mut process = sys::spawn(launch, actor)?;
            if let Some(path) = ready_file {
                match bounded(Some(*ready_timeout), wait_ready(path)).await {
                    Some(Ok(())) => (),
                    Some(Err(error)) => {
                        if let Err(cleanup) = process.kill_and_wait().await {
                            actor.log(cleanup);
                        }
                        return Err(error);
                    }
                    None => {
                        process.kill_and_wait().await?;
                        return Err(OutError::timeout());
                    }
                }
            }
            Ok(DetachedOut::Daemon(DetachedChild { process, broom: false }))
        }
    }
}

async fn wait_ready(path: &Path) -> Result<(), OutError> {
    loop {
        if sys::ready_file(path).await? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
