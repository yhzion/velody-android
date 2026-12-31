//! The only entry point that supplies a real home, process runner, clock and network.
#![forbid(unsafe_code)]

#[path = "../roll.rs"]
mod roll;

use nix::sys::signal::{SigSet, Signal};
use nix::sys::signalfd::{SfdFlags, SignalFd};
use roll::{Call, Error, Options, Output, Paths, QueueHealth, Receipt, Runner};
use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use tokio::runtime::{Builder, Runtime};
use velody_logic::sys;
use velody_out::run::{self, CollectSpec, CommandSpec, EnvSpec, GroupSpec, OutputData, StderrSpec, StdinSpec};
use velody_out::{net, queue};

struct Host {
    signals: SignalFd,
    runtime: Runtime,
    origin: Instant,
}

impl Host {
    fn new() -> io::Result<Self> {
        // Block before creating any runtime threads. No handler is changed. Children inherit the mask, including git and restore
        // during the move. The CLI owns it until process exit, so a second signal cannot cut off recovery or receipt publication.
        let status = std::fs::read_to_string("/proc/self/status")?;
        let ignored = status
            .lines()
            .find_map(|line| line.strip_prefix("SigIgn:"))
            .and_then(|word| u64::from_str_radix(word.trim(), 16).ok())
            .ok_or_else(|| io::Error::other("cannot read inherited signals"))?;
        let mut set = SigSet::empty();
        for (signal, bit) in [(Signal::SIGHUP, 0), (Signal::SIGINT, 1), (Signal::SIGTERM, 14)] {
            if ignored & (1_u64 << bit) == 0 {
                set.add(signal);
            }
        }
        set.thread_block()?;
        let signals = SignalFd::with_flags(&set, SfdFlags::SFD_NONBLOCK | SfdFlags::SFD_CLOEXEC)?;
        let runtime = Builder::new_current_thread().enable_all().build()?;
        Ok(Self { signals, runtime, origin: Instant::now() })
    }

    fn pending(fd: &SignalFd) -> io::Result<Signal> {
        let info = fd.read_signal()?.ok_or(io::ErrorKind::WouldBlock)?;
        let signum = i32::try_from(info.ssi_signo).map_err(io::Error::other)?;
        Signal::try_from(signum).map_err(io::Error::other)
    }

    async fn interruption<T>(&self) -> Result<T, Error> {
        let mut tick = tokio::time::interval(Duration::from_millis(50));
        loop {
            tick.tick().await;
            self.signal_pending()?;
        }
    }

    fn signal_pending(&self) -> Result<(), Error> {
        match Self::pending(&self.signals) {
            Ok(signal) => Err(Error::Interrupted(signal)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    fn wait<T>(&self, interruptible: bool, task: impl Future<Output = T>) -> Result<T, Error> {
        self.runtime.block_on(async {
            tokio::select! {
                biased;
                signal = self.interruption(), if interruptible => signal,
                answer = task => Ok(answer),
            }
        })
    }
}

fn bytes(output: Option<OutputData>) -> Vec<u8> {
    match output {
        Some(OutputData::Bytes(bytes) | OutputData::OsBytes(bytes)) => bytes,
        Some(OutputData::Text(text)) => text.into_bytes(),
        None => Vec::new(),
    }
}

impl Runner for Host {
    fn run(&mut self, call: Call<'_>, interruptible: bool) -> Result<Output, Error> {
        let mut command = CommandSpec { argv: call.argv, cwd: Some(call.cwd.into()), ..CommandSpec::default() };
        if call.build {
            let mut path = std::env::var_os("PATH").unwrap_or_default();
            if !path.is_empty() {
                path.push(":");
            }
            path.push(sys::home_dir().join(".cargo/bin"));
            command.env = EnvSpec::Overlay { set: [(OsString::from("PATH"), path)].into(), unset: vec![] };
            command.nice = Some(10);
        }
        let spec = CollectSpec {
            command,
            stdin: call.stdin.map_or(StdinSpec::Null, StdinSpec::Bytes),
            stderr: if call.build { StderrSpec::Merge } else { StderrSpec::Capture },
            timeout: Some(call.timeout),
            ..CollectSpec::default()
        };
        let result = if call.build {
            // Dropping run_group on interruption, like its timeout, kills the owned process group, not just the build script.
            self.wait(interruptible, run::run_group(&GroupSpec { collect: spec, ..GroupSpec::default() }))?
        } else {
            self.wait(interruptible, run::collect(&spec))?
        };
        let output = result.map_err(|error| {
            if call.build && matches!(error.kind(), run::OutError::Timeout { .. }) {
                Error::Refused(format!("the Rust build took more than {} seconds", call.timeout.as_secs()))
            } else {
                Error::Io(io::Error::other(error))
            }
        })?;
        Ok(Output { code: output.exit.python_rc(), stdout: bytes(output.stdout), stderr: bytes(output.stderr) })
    }

    fn fetch(&mut self, url: &str) -> Option<Vec<u8>> {
        let request = net::HttpReq { url: url.into(), timeout_s: 5.0, use_proxy: false, error_body: false, ..net::HttpReq::default() };
        self.runtime.block_on(net::http_bytes(request)).ok()
    }

    fn queue_health(&mut self) -> QueueHealth {
        let (Ok(port), Ok(token)) = (queue::port(), queue::token_file()) else { return QueueHealth::Down };
        match self.runtime.block_on(queue::health(port, &token, Duration::from_secs(2))) {
            Ok(reply) if reply.status == 200 && reply.body.get("status").is_some_and(|s| s == "ok") => QueueHealth::Ok,
            Ok(reply) if reply.status == 503 && reply.body.get("error").is_some_and(|s| s == "degraded") => QueueHealth::Degraded,
            Ok(_) | Err(_) => QueueHealth::Down,
        }
    }

    fn now(&self) -> Duration {
        self.origin.elapsed()
    }

    fn wall(&self) -> f64 {
        sys::wall_secs()
    }

    fn sleep(&mut self, delay: Duration, interruptible: bool) -> Result<(), Error> {
        self.wait(interruptible, async { tokio::time::sleep(delay).await })
    }

    fn check_signal(&mut self) -> Result<(), Error> {
        self.signal_pending()
    }

    fn notice(&mut self, message: &str) {
        sys::report(format_args!("{message}"));
    }
}

fn main() -> ExitCode {
    let args = std::env::args_os().skip(1).map(|arg| arg.into_string().map_err(|_arg| "expected a UTF-8 argument".to_owned()));
    let options = match args.collect::<Result<Vec<_>, _>>().and_then(Options::parse) {
        Ok(Some(options)) => options,
        Ok(None) => return ExitCode::from(u8::from(writeln!(io::stdout(), "{}", roll::USAGE).is_err())),
        Err(why) => {
            sys::report(format_args!("{}\nvelody-roll: error: {why}", roll::USAGE));
            return ExitCode::from(2);
        }
    };
    let mut host = match Host::new() {
        Ok(host) => host,
        Err(error) => return print_result(Receipt::failure(&options, error)),
    };
    match roll::report(&Paths::new(&sys::home_dir()), &mut host, &options) {
        None => {
            sys::report(format_args!("another one is under way"));
            ExitCode::from(2)
        }
        Some(told) => print_result(told),
    }
}

fn print_result(told: Receipt) -> ExitCode {
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, &told).is_err() || writeln!(out).is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::from(told.code())
}
