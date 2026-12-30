use std::future::pending;
use std::io::ErrorKind;
use std::os::fd::OwnedFd;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::unix::pipe::{Receiver, Sender};
use tokio::time::sleep;

use super::group::stop_group;
use super::spec::{Actor, CollectSpec, Collected, OutError, StderrSpec, StdinSpec, StdoutSpec, StopPolicy};
use super::sys::{self, FileMode, Launch};

#[derive(Default)]
pub(crate) struct Capture {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

pub(crate) async fn drain(pipe: Option<impl AsyncRead + Unpin>, capture: &mut Capture, limit: Option<usize>) -> Result<(), OutError> {
    let Some(mut pipe) = pipe else {
        return Ok(());
    };
    loop {
        // Straight into its place: a decoded song is tens of megabytes. The room doubles, and so do the pieces.
        capture.bytes.reserve(8192);
        if pipe.read_buf(&mut capture.bytes).await.map_err(OutError::Spawn)? == 0 {
            return Ok(());
        }
        if let Some(max) = limit.filter(|&max| capture.bytes.len() > max) {
            capture.truncated = true;
            capture.bytes.truncate(max);
        }
        // Also yield for generic readers that do not participate in Tokio's I/O budget.
        tokio::task::consume_budget().await;
    }
}

pub(crate) async fn write_input(pipe: Option<impl AsyncWrite + Unpin>, data: &[u8]) -> Result<(), OutError> {
    let Some(mut pipe) = pipe else {
        return Ok(());
    };
    match pipe.write_all(data).await {
        // subprocess.communicate treats an early stdin close as normal.
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(OutError::Spawn(e)),
    }
}

pub(crate) async fn deadline(after: Option<Duration>) {
    match after {
        Some(after) => sleep(after).await,
        None => pending().await,
    }
}

pub(crate) async fn bounded<T>(after: Option<Duration>, work: impl Future<Output = Result<T, OutError>>) -> Option<Result<T, OutError>> {
    tokio::select! {
        biased;
        () = deadline(after) => None,
        answer = work => Some(answer),
    }
}

pub(crate) fn input(spec: &StdinSpec) -> Result<(Stdio, &[u8]), OutError> {
    Ok(match spec {
        StdinSpec::Null => (Stdio::null(), &[]),
        StdinSpec::Bytes(bytes) => (Stdio::piped(), bytes),
        StdinSpec::File(path) => (sys::open(path, FileMode::Read)?.into(), &[]),
    })
}

fn output(spec: &CollectSpec, launch: &mut Launch<'_>) -> Result<Option<Receiver>, OutError> {
    if matches!(spec.stderr, StderrSpec::Merge) {
        return match &spec.stdout {
            StdoutSpec::Capture => {
                let (read, write) = sys::pipe()?;
                launch.stderr = sys::duplicate(&write)?.into();
                launch.stdout = write.into();
                Ok(Some(sys::receiver(read)?))
            }
            StdoutSpec::Null => Ok(None),
            StdoutSpec::File(path) => {
                let fd = sys::open(path, FileMode::Write)?;
                launch.stderr = sys::duplicate(&fd)?.into();
                launch.stdout = fd.into();
                Ok(None)
            }
        };
    }
    launch.stdout = match &spec.stdout {
        StdoutSpec::Capture => Stdio::piped(),
        StdoutSpec::Null => Stdio::null(),
        StdoutSpec::File(path) => sys::open(path, FileMode::Write)?.into(),
    };
    launch.stderr = match &spec.stderr {
        StderrSpec::Capture => Stdio::piped(),
        StderrSpec::FileAppend(path) => sys::open(path, FileMode::Append)?.into(),
        StderrSpec::Inherit => Stdio::inherit(),
        StderrSpec::Null | StderrSpec::Merge => Stdio::null(),
    };
    Ok(None)
}

#[derive(Default)]
pub(crate) struct Options {
    pub group: Option<StopPolicy>,
    pub cancel: Option<Duration>,
    pub pdeathsig: bool,
    pub pass: Vec<OwnedFd>,
    pub send: [Option<(Sender, Vec<u8>)>; 2],
}

pub async fn collect(spec: &CollectSpec) -> Result<Collected, OutError> {
    let actor = Actor::new("run.collect", &spec.command);
    collect_with(spec, &spec.command, Options::default(), actor).await.map_err(|e| actor.error(e))
}

pub(crate) async fn collect_with(
    spec: &CollectSpec,
    command: &super::spec::CommandSpec,
    opts: Options,
    actor: Actor,
) -> Result<Collected, OutError> {
    super::spec::validate_argv(&command.argv)?;
    let mut launch = Launch::new(command);
    let (stdin, bytes) = input(&spec.stdin)?;
    launch.stdin = stdin;
    let merge = output(spec, &mut launch)?;
    launch.pass = opts.pass;
    launch.session = opts.group.is_some();
    launch.pdeathsig = opts.pdeathsig;
    let mut p = sys::spawn(launch, actor)?;
    let (stdin, stdout, stderr) = (p.child.stdin.take(), p.child.stdout.take(), p.child.stderr.take());
    let (mut out, mut err) = (Capture::default(), Capture::default());
    let (limit, cancel_at) = (spec.max_bytes, opts.cancel);
    let completed = {
        let read_out = async { if merge.is_some() { drain(merge, &mut out, limit).await } else { drain(stdout, &mut out, limit).await } };
        let [args, filter] = opts.send;
        let send = |fd: Option<(Sender, Vec<u8>)>| async {
            if let Some((pipe, data)) = fd { write_input(Some(pipe), &data).await } else { Ok(()) }
        };
        let io = async {
            tokio::try_join!(write_input(stdin, bytes), read_out, drain(stderr, &mut err, limit), send(args), send(filter))?;
            Ok(())
        };
        tokio::pin!(io);
        // Dropping wait here does not reap a session leader; keep its ID reserved
        // until timeout/cancel has signalled the group or all streams have closed.
        let til = match (cancel_at, spec.timeout) {
            (Some(c), Some(t)) => Some(c.min(t)),
            (c, t) => c.or(t),
        };
        let mut io_done = false;
        let done = bounded(til, async {
            tokio::try_join!(
                async {
                    let result = (&mut io).await;
                    io_done = true;
                    result
                },
                p.exited()
            )?;
            Ok(())
        })
        .await;
        match (done, opts.group) {
            (None, Some(policy)) => {
                let stop = stop_group(&mut p, policy);
                let drain = async {
                    if !io_done && let Err(error) = (&mut io).await {
                        actor.log(error);
                    }
                };
                tokio::pin!(drain);
                tokio::pin!(stop);
                let stopped = tokio::select! {
                    stopped = &mut stop => {
                        let _drained = tokio::time::timeout(Duration::from_millis(50), &mut drain).await;
                        stopped
                    }
                    () = &mut drain => stop.await,
                };
                stopped?;
                None
            }
            (done, _) => done,
        }
    };
    let exit = match completed {
        Some(Ok(())) => p.wait().await?,
        Some(Err(error)) => {
            if let Err(cleanup) = p.kill_and_wait().await {
                actor.log(cleanup);
            }
            return Err(error);
        }
        None => {
            if opts.group.is_none() {
                p.kill_and_wait().await?;
            }
            if cancel_at.is_some_and(|c| spec.timeout.is_none_or(|t| c <= t)) {
                return Err(OutError::Cancelled);
            }
            return Err(OutError::Timeout { stdout: out.bytes, stderr: err.bytes });
        }
    };
    Ok(Collected {
        exit,
        stdout: matches!(spec.stdout, StdoutSpec::Capture).then(|| spec.decode.output(out.bytes)).transpose()?,
        stderr: matches!(spec.stderr, StderrSpec::Capture).then(|| spec.decode.output(err.bytes)).transpose()?,
        truncated: out.truncated || err.truncated,
    })
}
