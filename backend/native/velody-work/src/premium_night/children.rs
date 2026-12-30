//! The worker and group watcher are separate processes. Dropping `run_group` kills the owned session and Tokio reaps the child.

use super::{Failure, Kind, LONG, Runner};
use crate::dance::point::native_watcher;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;
use velody_logic::sys;
use velody_out::run::{self, CollectSpec, CommandSpec, EnvSpec, GroupSpec, OutError, OutputData, StderrSpec, StdinSpec};

/// Same inputs as `dance::point::Places`. The solo watcher's `ask` is private and does not expose `group`.
pub struct Watcher {
    pub home: PathBuf,
    pub scripts: PathBuf,
    pub native: Option<PathBuf>,
    pub card: String,
}

impl Watcher {
    fn installed() -> std::io::Result<Self> {
        let scripts = sys::backend()?.join("stage");
        let home = std::env::var_os("VELODY_DANCE").map_or_else(|| sys::home_dir().join(".local/share/velody/dance"), PathBuf::from);
        let card = sys::env_var("VELODY_DANCE_GPU").unwrap_or_else(|_unset| "0".into());
        Ok(Self { home, scripts, native: native_watcher(), card })
    }

    async fn command(&self) -> Result<CommandSpec, Failure> {
        let python = self.home.join("venv/bin/python");
        let script = self.native.clone().unwrap_or_else(|| self.scripts.join("dance_watch.py"));
        if !python.is_file() || !script.is_file() {
            return Err(Failure::Machine(format!("the watcher is not installed ({})", python.display())));
        }
        // Do not let startup install missing model files in a local-only pass.
        for model in ["people.onnx", "body.onnx", "hand.onnx"] {
            if !self.home.join("models").join(model).is_file() {
                return Err(Failure::Machine(format!("the watcher is not installed ({model})")));
            }
        }
        let argv = [
            "nvidia-smi".to_owned(),
            format!("--id={}", self.card),
            "--query-gpu=memory.free".into(),
            "--format=csv,noheader,nounits".into(),
        ];
        let spec = CommandSpec { argv: argv.map(Into::into).into(), program_label: Some("dance card"), ..CommandSpec::default() };
        let free = child(spec, Vec::new(), Duration::from_secs(20), 256).await.map_err(|why| match why {
            Failure::Recording(_) => Failure::Machine("the graphics card did not answer".to_owned()),
            machine @ Failure::Machine(_) => machine,
        })?;
        let free = std::str::from_utf8(&free).unwrap_or_default().trim();
        if !free.parse::<u64>().is_ok_and(|mb| mb >= 9000) {
            let free = if free.is_empty() { "no answer" } else { free };
            return Err(Failure::Machine(format!("no room on the graphics card ({free} MB free)")));
        }
        let argv = if self.native.is_some() {
            vec![script.into_os_string(), "watch".into()]
        } else {
            vec![python.into_os_string(), script.into_os_string()]
        };
        let set: [(OsString, OsString); 3] = [
            ("CUDA_VISIBLE_DEVICES".into(), self.card.clone().into()),
            ("VELODY_DANCE".into(), self.home.clone().into()),
            ("OMP_NUM_THREADS".into(), "4".into()),
        ];
        Ok(CommandSpec {
            argv,
            program_label: Some("the dance watcher"),
            nice: Some(19),
            env: EnvSpec::Overlay { set: set.into(), unset: Vec::new() },
            ..CommandSpec::default()
        })
    }
}

pub struct Children {
    pub program: PathBuf,
    pub watcher: Watcher,
}

impl Children {
    pub fn installed() -> std::io::Result<Self> {
        Ok(Self { program: std::env::current_exe()?, watcher: Watcher::installed()? })
    }
}

async fn child(command: CommandSpec, input: Vec<u8>, limit: Duration, max: usize) -> Result<Vec<u8>, Failure> {
    let spec = GroupSpec {
        collect: CollectSpec {
            command,
            stdin: StdinSpec::Bytes(input),
            stderr: StderrSpec::Null,
            timeout: Some(limit),
            max_bytes: Some(max),
            ..CollectSpec::default()
        },
        pdeathsig: true,
        ..GroupSpec::default()
    };
    let done = run::run_group(&spec).await.map_err(|why| {
        if matches!(why.kind(), OutError::Timeout { .. }) {
            Failure::Recording("it took too long".into())
        } else {
            Failure::Machine(format!("could not start the worker: {}", why.name()))
        }
    })?;
    if done.truncated {
        return Err(Failure::Recording("its answer is too long".into()));
    }
    if let Some(OutputData::Bytes(bytes)) = done.stdout
        && done.exit.ok()
    {
        return Ok(bytes);
    }
    Err(Failure::Recording("it ended without an answer".into()))
}

impl Runner for Children {
    async fn run(&mut self, kind: Kind, mut input: Vec<u8>, limit: Duration) -> Result<Vec<u8>, Failure> {
        let command = if kind == Kind::Measure {
            input.push(b'\n');
            self.watcher.command().await?
        } else {
            CommandSpec {
                argv: vec![self.program.clone().into_os_string(), "premium-night".into(), kind.name().into()],
                nice: Some(19),
                program_label: Some("premium-night"),
                ..CommandSpec::default()
            }
        };
        child(command, input, limit, LONG).await
    }
}
