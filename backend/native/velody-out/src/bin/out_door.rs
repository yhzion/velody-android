//! Acceptance door only; the library API does not serialize process arguments.
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use velody_out::run::*;

type Answer = Result<Value, OutError>;

#[derive(Deserialize)]
struct Call {
    call: String,
    args: Value,
}

#[derive(Default, Deserialize)]
struct Command {
    #[serde(default)]
    argv: Vec<String>,
    #[serde(default)]
    env: Env,
    cwd: Option<PathBuf>,
    nice: Option<i32>,
}

impl From<Command> for CommandSpec {
    fn from(command: Command) -> Self {
        Self { argv: os_args(command.argv), env: command.env.into(), cwd: command.cwd, nice: command.nice, program_label: None }
    }
}

#[derive(Default, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Env {
    #[default]
    Inherit,
    Overlay {
        #[serde(default)]
        set: BTreeMap<String, String>,
        #[serde(default)]
        unset: Vec<String>,
    },
    Clear {
        #[serde(default)]
        set: BTreeMap<String, String>,
    },
}

impl From<Env> for EnvSpec {
    fn from(env: Env) -> Self {
        match env {
            Env::Inherit => Self::Inherit,
            Env::Overlay { set, unset } => Self::Overlay { set: os_env(set), unset: os_args(unset) },
            Env::Clear { set } => Self::ClearWith(os_env(set)),
        }
    }
}

fn os_args(values: Vec<String>) -> Vec<OsString> {
    values.into_iter().map(Into::into).collect()
}
fn os_env(values: BTreeMap<String, String>) -> BTreeMap<OsString, OsString> {
    values.into_iter().map(|(k, v)| (k.into(), v.into())).collect()
}
fn ms(ms: Option<u64>, default: u64) -> Duration {
    Duration::from_millis(ms.unwrap_or(default))
}
fn bytes(text: &str) -> Result<Vec<u8>, OutError> {
    STANDARD.decode(text).map_err(|_no_base64| OutError::InvalidArg)
}
fn parse<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, OutError> {
    serde_json::from_value(args).map_err(|_wrong_shape| OutError::InvalidArg)
}

#[derive(Default, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Input {
    #[default]
    Null,
    BytesB64 {
        #[serde(default)]
        data: String,
    },
    File {
        path: PathBuf,
    },
}

impl Input {
    fn spec(self) -> Result<StdinSpec, OutError> {
        Ok(match self {
            Self::Null => StdinSpec::Null,
            Self::BytesB64 { data } => StdinSpec::Bytes(bytes(&data)?),
            Self::File { path } => StdinSpec::File(path),
        })
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Output {
    #[default]
    Capture,
    Null,
    File(PathBuf),
}

impl From<Output> for StdoutSpec {
    fn from(output: Output) -> Self {
        match output {
            Output::Capture => Self::Capture,
            Output::Null => Self::Null,
            Output::File(path) => Self::File(path),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stderr {
    #[default]
    Capture,
    Null,
    Merge,
    FileAppend(PathBuf),
}

impl From<Stderr> for StderrSpec {
    fn from(stderr: Stderr) -> Self {
        match stderr {
            Stderr::Capture => Self::Capture,
            Stderr::Null => Self::Null,
            Stderr::Merge => Self::Merge,
            Stderr::FileAppend(path) => Self::FileAppend(path),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Codec {
    #[default]
    Bytes,
    Utf8Strict,
    Utf8Lossy,
    OsBytes,
}

impl From<Codec> for Decode {
    fn from(codec: Codec) -> Self {
        match codec {
            Codec::Bytes => Self::Bytes,
            Codec::Utf8Strict => Self::Utf8Strict,
            Codec::Utf8Lossy => Self::Utf8Lossy,
            Codec::OsBytes => Self::OsBytes,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stop {
    #[default]
    Kill,
    TermThenKillMs(u64),
}

impl From<Stop> for StopPolicy {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Kill => Self::Kill,
            Stop::TermThenKillMs(ms) => Self::TermThenKill { grace: Duration::from_millis(ms) },
        }
    }
}

#[derive(Deserialize)]
struct Collect {
    #[serde(flatten)]
    command: Command,
    stdin: Option<Input>,
    #[serde(default)]
    stdout: Output,
    #[serde(default)]
    stderr: Stderr,
    #[serde(default)]
    decode: Codec,
    timeout_ms: Option<u64>,
    max_bytes: Option<usize>,
}

impl Collect {
    fn spec(self) -> Result<CollectSpec, OutError> {
        Ok(CollectSpec {
            command: self.command.into(),
            stdin: self.stdin.unwrap_or_default().spec()?,
            stdout: self.stdout.into(),
            stderr: self.stderr.into(),
            decode: self.decode.into(),
            timeout: self.timeout_ms.map(Duration::from_millis),
            max_bytes: self.max_bytes,
        })
    }
}

fn output(data: OutputData) -> Value {
    match data {
        OutputData::Bytes(b) | OutputData::OsBytes(b) => Value::String(STANDARD.encode(b)),
        OutputData::Text(text) => Value::String(text),
    }
}

fn collected(out: Collected) -> Value {
    json!({"exit":out.exit.code,"signal":out.exit.signal,"python_rc":out.exit.python_rc(),
        "stdout":out.stdout.map(output),"stderr":out.stderr.map(output),"truncated":out.truncated})
}

#[derive(Deserialize)]
struct Group {
    #[serde(flatten)]
    collect: Collect,
    #[serde(default)]
    stop: Stop,
    #[serde(default)]
    pdeathsig: bool,
    cancel_after_ms: Option<u64>,
}

#[derive(Deserialize)]
struct Pipe {
    first: First,
    second: Command,
    #[serde(default)]
    decode: Codec,
    timeout_ms: Option<u64>,
    max_bytes: Option<usize>,
    #[serde(default)]
    own_session: bool,
}

#[derive(Deserialize)]
struct First {
    #[serde(flatten)]
    command: Command,
    stdin: Option<Input>,
}

async fn pipe(args: Pipe) -> Answer {
    let out = run_pipe(&PipeSpec {
        first: args.first.command.into(),
        second: args.second.into(),
        stdin: args.first.stdin.unwrap_or_default().spec()?,
        decode: args.decode.into(),
        timeout: args.timeout_ms.map(Duration::from_millis),
        max_bytes: args.max_bytes,
        own_session: args.own_session,
    })
    .await?;
    Ok(json!({"first_exit":out.first_exit.code,"first_signal":out.first_exit.signal,
        "second_exit":out.second_exit.code,"second_signal":out.second_exit.signal,"pipefail_ok":out.pipefail_ok,
        "stdout":output(out.stdout),"first_stderr":output(out.first_stderr),"second_stderr":output(out.second_stderr),"truncated":out.truncated}))
}

#[derive(Deserialize)]
struct Sandbox {
    #[serde(flatten)]
    collect: Collect,
    bwrap: Option<String>,
    bwrap_args_fd: Option<Vec<String>>,
    seccomp_b64: Option<String>,
    #[serde(default)]
    bwrap_argv: Vec<String>,
    inner_argv: Vec<String>,
}

async fn sandbox(args: Sandbox) -> Answer {
    let mut inner = args.collect.spec()?;
    inner.command.argv = os_args(args.inner_argv);
    run_sandbox(&SandboxSpec {
        bwrap: args.bwrap.map_or_else(|| "bwrap".into(), Into::into),
        args_fd: args.bwrap_args_fd.map(os_args),
        seccomp: args.seccomp_b64.as_deref().map(bytes).transpose()?,
        bwrap_args: os_args(args.bwrap_argv),
        inner,
    })
    .await
    .map(collected)
}

#[derive(Deserialize)]
struct Lookup {
    env_var: Option<String>,
    #[serde(default)]
    names: Vec<String>,
    #[serde(default)]
    extra_dirs: Vec<PathBuf>,
    home_glob: Option<String>,
    fallback: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Stream {
    #[serde(flatten)]
    command: Command,
    #[serde(flatten)]
    mode: WireStream,
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum WireStream {
    FeedStdin {
        #[serde(default)]
        chunks_b64: Vec<String>,
        cancel_after_chunks: Option<usize>,
    },
    ReadUntil {
        #[serde(default)]
        stdin_b64: String,
        timeout_ms: Option<u64>,
        #[serde(default)]
        stop_when: Map<String, Value>,
        stop: Option<Stop>,
    },
}

async fn stream(args: Stream) -> Answer {
    let mode = match args.mode {
        WireStream::FeedStdin { chunks_b64, cancel_after_chunks } => {
            StreamMode::FeedStdin { chunks: chunks_b64.iter().map(|text| bytes(text)).collect::<Result<_, _>>()?, cancel_after_chunks }
        }
        WireStream::ReadUntil { stdin_b64, timeout_ms, stop_when, stop } => StreamMode::ReadUntil {
            stdin: bytes(&stdin_b64)?,
            timeout: ms(timeout_ms, 5000),
            stop_when,
            stop: stop.unwrap_or(Stop::TermThenKillMs(500)).into(),
        },
    };
    let out = run_stream(&StreamSpec { command: args.command.into(), mode }).await?;
    Ok(json!({"lines":out.lines,"stopped_early":out.stopped_early,"exit":out.exit.code,"signal":out.exit.signal}))
}

#[derive(Deserialize)]
struct Detached {
    #[serde(flatten)]
    command: Command,
    #[serde(flatten)]
    mode: WireDetached,
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum WireDetached {
    Unit {
        unit: String,
        workdir: Option<PathBuf>,
        #[serde(default)]
        properties: Vec<String>,
        #[serde(default)]
        env_allow: Vec<String>,
        #[serde(default)]
        env_extra: BTreeMap<String, String>,
        timeout_ms: Option<u64>,
    },
    Broom {
        action: Option<BroomAction>,
    },
    Daemon {
        ready_file: Option<PathBuf>,
        ready_timeout_ms: Option<u64>,
        action: Option<DaemonAction>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum BroomAction {
    CloseAndWait,
    KeepOpenThenExit,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum DaemonAction {
    KillGroup,
    KeepAlive,
}

async fn detached(args: Detached, running: &mut Shutdown) -> Answer {
    let command: CommandSpec = args.command.into();
    let (spec, close) = match args.mode {
        WireDetached::Unit { unit, workdir, properties, env_allow, env_extra, timeout_ms } => (
            DetachedSpec::Unit {
                unit: unit.into(),
                workdir,
                properties: os_args(properties),
                env_allow: os_args(env_allow),
                env_extra: os_env(env_extra),
                argv: command.argv,
                timeout: ms(timeout_ms, 20_000),
            },
            false,
        ),
        WireDetached::Broom { action } => (DetachedSpec::Broom { command }, !matches!(action, Some(BroomAction::KeepOpenThenExit))),
        WireDetached::Daemon { ready_file, ready_timeout_ms, action } => (
            DetachedSpec::Daemon { command, ready_file, ready_timeout: ms(ready_timeout_ms, 5000) },
            matches!(action, Some(DaemonAction::KillGroup)),
        ),
    };
    match spawn_detached(&spec).await? {
        DetachedOut::Unit { pid, exit } => Ok(detached_reply(Some(pid), Some(exit))),
        DetachedOut::Broom(child) | DetachedOut::Daemon(child) => {
            let pid = child.pid();
            let exit = if close {
                Some(child.close().await?)
            } else {
                running.retain(child);
                None
            };
            Ok(detached_reply(pid, exit))
        }
    }
}

fn detached_reply(pid: Option<u32>, exit: Option<Exit>) -> Value {
    json!({"pid":pid,"exit":exit.and_then(|e|e.code),"signal":exit.and_then(|e|e.signal)})
}

#[derive(Deserialize)]
struct Helper {
    #[serde(flatten)]
    command: Command,
    stderr: Option<HelperStderr>,
    framing: Framing,
    on_timeout: Option<TimeoutPolicy>,
    max_line_bytes: Option<usize>,
    #[serde(default)]
    ops: Vec<HelperOp>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum HelperStderr {
    Null,
    Inherit,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Framing {
    ArrayId,
    ObjectUntil,
    KeyMatch,
    EmptyLine,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum TimeoutPolicy {
    Kill,
    Keep,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum HelperOp {
    Warm,
    Close,
    Ask(Ask),
    AskParallel { calls: Vec<Ask> },
}

#[derive(Deserialize)]
struct Ask {
    payload: Value,
    timeout_ms: Option<u64>,
    until_key: Option<String>,
    answer_key: Option<String>,
    item_key: Option<String>,
    done_key: Option<String>,
}

impl From<Ask> for HelperAsk {
    fn from(ask: Ask) -> Self {
        Self {
            payload: ask.payload,
            timeout: ms(ask.timeout_ms, 5000),
            until_key: ask.until_key,
            answer_key: ask.answer_key,
            item_key: ask.item_key,
            done_key: ask.done_key,
        }
    }
}

fn helper_result(result: Answer, pid: Option<u32>) -> Value {
    match result {
        Ok(value) => json!({"ok":true,"value":value,"error":null,"pid":pid}),
        Err(error) => {
            let tag = if let OutError::HelperError(text) = error.kind()
                && !text.is_empty()
            {
                text
            } else {
                error.name()
            };
            json!({"ok":false,"value":null,"error":tag,"pid":pid})
        }
    }
}

async fn helper(args: Helper, running: &mut Shutdown) -> Answer {
    let framing = match args.framing {
        Framing::ArrayId => ReplyFraming::ArrayId,
        Framing::ObjectUntil => ReplyFraming::ObjectUntil,
        Framing::KeyMatch => ReplyFraming::KeyMatch,
        Framing::EmptyLine => ReplyFraming::EmptyLine,
    };
    let mut helper = JsonHelper::new(HelperSpec {
        command: args.command.into(),
        framing,
        inherit_stderr: matches!(args.stderr, Some(HelperStderr::Inherit)),
        on_timeout: if matches!(args.on_timeout, Some(TimeoutPolicy::Keep)) { OnTimeout::Keep } else { OnTimeout::Kill },
        max_line_bytes: args.max_line_bytes.unwrap_or(HelperSpec::DEFAULT_MAX_LINE_BYTES),
    });
    let mut results = Vec::with_capacity(args.ops.len());
    for op in args.ops {
        let reply = match op {
            HelperOp::Warm => helper_result(Ok(Value::Null), helper.warm()?),
            HelperOp::Close => helper_result(helper.close().await.map(|()| Value::Null), None),
            HelperOp::Ask(ask) => {
                let pid = helper.pid();
                let result = helper.ask(&ask.into()).await;
                helper_result(result, helper.pid().or(pid))
            }
            HelperOp::AskParallel { calls } => {
                let calls: Vec<_> = calls.into_iter().map(HelperAsk::from).collect();
                let pid = helper.pid();
                let answers = helper.ask_parallel(&calls).await?;
                let values = answers.into_iter().map(|answer| helper_result(answer, helper.pid().or(pid))).collect();
                helper_result(Ok(Value::Array(values)), helper.pid())
            }
        };
        results.push(reply);
    }
    let alive = helper.alive();
    if alive {
        running.retain_helper(helper);
    }
    Ok(json!({"results":results,"alive_at_end":alive}))
}

async fn dispatch(call: &str, args: Value, running: &mut Shutdown) -> Answer {
    match call {
        "run.collect" => collect(&parse::<Collect>(args)?.spec()?).await.map(collected),
        "run.group" => {
            let args: Group = parse(args)?;
            run_group(&GroupSpec {
                collect: args.collect.spec()?,
                stop: args.stop.into(),
                pdeathsig: args.pdeathsig,
                cancel: args.cancel_after_ms.map(Duration::from_millis),
            })
            .await
            .map(collected)
        }
        "run.pipe" => pipe(parse(args)?).await,
        "run.sandbox" => sandbox(parse(args)?).await,
        "run.stream" => stream(parse(args)?).await,
        "run.detached" => detached(parse(args)?, running).await,
        "run.helper" => helper(parse(args)?, running).await,
        "run.resolve" => {
            let args: Lookup = parse(args)?;
            let path = resolve(&ResolveSpec {
                env_var: args.env_var,
                names: args.names,
                extra_dirs: args.extra_dirs,
                home_glob: args.home_glob,
                fallback: args.fallback,
            })?;
            Ok(json!({"path":path.as_deref().map(std::path::Path::to_string_lossy)}))
        }
        _ => Err(OutError::InvalidArg),
    }
}

fn reply(answer: Answer) -> Value {
    match answer {
        Ok(got) => json!({"got":got}),
        Err(error) => {
            let text = if matches!(error, OutError::Context { .. }) {
                error.to_string()
            } else {
                format!("run.protocol (velody-out-door): {error}")
            };
            if let OutError::Timeout { stdout, stderr } = error.kind() {
                json!({"raises":error.name(),"text":text,"partial":{"stdout_b64":STANDARD.encode(stdout),"stderr_b64":STANDARD.encode(stderr)}})
            } else {
                json!({"raises":error.name(),"text":text})
            }
        }
    }
}

fn serve(runtime: &tokio::runtime::Runtime) -> io::Result<()> {
    let mut running = Shutdown::default();
    let mut out = io::stdout().lock();
    let sent = (|| {
        for line in io::stdin().lock().lines() {
            let answer = match serde_json::from_str::<Call>(&line?) {
                Ok(call) => runtime.block_on(dispatch(&call.call, call.args, &mut running)),
                Err(_) => Err(OutError::InvalidArg),
            };
            serde_json::to_writer(&mut out, &reply(answer))?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
        Ok(())
    })();
    if let Err(error) = runtime.block_on(running.close(Duration::from_secs(2))) {
        report(format_args!("{error}"));
    }
    sent
}

/// A closed stderr must not end the program.
fn report(words: std::fmt::Arguments<'_>) {
    drop(writeln!(io::stderr(), "{words}"));
}

fn main() -> std::process::ExitCode {
    let result = tokio::runtime::Builder::new_current_thread().enable_all().build().and_then(|runtime| serve(&runtime));
    if let Err(error) = result {
        report(format_args!("run.protocol (velody-out-door): {:?}", error.kind()));
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
