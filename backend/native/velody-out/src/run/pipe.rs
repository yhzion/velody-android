use std::process::Stdio;
use std::time::Duration;

use super::collect::{Capture, bounded, drain, input, write_input};
use super::spec::{Actor, CommandSpec, Decode, Exit, OutError, OutputData, StdinSpec, validate_argv};
use super::sys::{self, Launch};

#[derive(Default)]
pub struct PipeSpec {
    pub first: CommandSpec,
    pub second: CommandSpec,
    pub stdin: StdinSpec,
    pub decode: Decode,
    pub timeout: Option<Duration>,
    pub max_bytes: Option<usize>,
    pub own_session: bool,
}

pub struct PipeOut {
    pub first_exit: Exit,
    pub second_exit: Exit,
    pub pipefail_ok: bool,
    pub stdout: OutputData,
    pub first_stderr: OutputData,
    pub second_stderr: OutputData,
    pub truncated: bool,
}

pub async fn run_pipe(spec: &PipeSpec) -> Result<PipeOut, OutError> {
    let actor = Actor::new("run.pipe", &spec.first);
    run(spec, actor).await.map_err(|e| actor.error(e))
}

async fn run(spec: &PipeSpec, first_actor: Actor) -> Result<PipeOut, OutError> {
    let second_actor = Actor::new("run.pipe", &spec.second);
    validate_argv(&spec.first.argv)?;
    validate_argv(&spec.second.argv).map_err(|e| second_actor.error(e))?;
    let (read, write) = sys::pipe()?;
    let mut first = Launch::new(&spec.first);
    let (stdin, data) = input(&spec.stdin)?;
    first.stdin = stdin;
    first.stdout = write.into();
    first.stderr = Stdio::piped();
    first.session = spec.own_session;
    let mut second = Launch::new(&spec.second);
    second.stdin = read.into();
    second.stdout = Stdio::piped();
    second.stderr = Stdio::piped();
    second.session = spec.own_session;
    let mut first = sys::spawn(first, first_actor)?;
    let mut second = match sys::spawn(second, second_actor) {
        Ok(p) => p,
        Err(error) => {
            if let Err(cleanup) = first.kill_and_wait().await {
                first_actor.log(cleanup);
            }
            return Err(second_actor.error(error));
        }
    };
    let (mut out, mut err1, mut err2) = (Capture::default(), Capture::default(), Capture::default());
    let (stdin, stdout, stderr1, stderr2) =
        (first.child.stdin.take(), second.child.stdout.take(), first.child.stderr.take(), second.child.stderr.take());
    let completed = bounded(spec.timeout, async {
        let limit = spec.max_bytes;
        tokio::try_join!(
            write_input(stdin, data),
            drain(stdout, &mut out, limit),
            drain(stderr1, &mut err1, limit),
            drain(stderr2, &mut err2, limit),
            first.exited(),
            second.exited()
        )?;
        Ok(())
    })
    .await;
    match completed {
        Some(Ok(())) => (),
        failed => {
            let (left, right) = tokio::join!(first.kill_and_wait(), second.kill_and_wait());
            match failed {
                Some(Err(error)) => {
                    if let Err(e) = left {
                        first_actor.log(e);
                    }
                    if let Err(e) = right {
                        second_actor.log(e);
                    }
                    return Err(error);
                }
                _ => {
                    if let Err(error) = left {
                        if let Err(e) = right {
                            second_actor.log(e);
                        }
                        return Err(error);
                    }
                    right.map_err(|e| second_actor.error(e))?;
                    return Err(OutError::Timeout { stdout: out.bytes, stderr: err2.bytes });
                }
            }
        }
    }
    let (first_exit, second_exit) = tokio::try_join!(first.wait(), async { second.wait().await.map_err(|e| second_actor.error(e)) })?;
    Ok(PipeOut {
        first_exit,
        second_exit,
        pipefail_ok: first_exit.ok() && second_exit.ok(),
        stdout: spec.decode.output(out.bytes)?,
        first_stderr: spec.decode.output(err1.bytes)?,
        second_stderr: spec.decode.output(err2.bytes)?,
        truncated: out.truncated || err1.truncated || err2.truncated,
    })
}
