//! The first thing that runs in a box, and what starts the agent there, from `backend/agent_inside.py`. It starts nothing when
//! it is not in a box.
//!
//! `velody-work agent-inside <model> [<model> ...]`: the prompt comes on stdin, the answer goes to stdout.
//!
//! The agent speaks HTTP to 127.0.0.1:9000; that is carried to the one socket that leads out, the broker of the box.

use rustix::fs::{Access, access};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use velody_logic::sys;
use velody_out::run::{self, CollectSpec, CommandSpec, Decode, OutputData, StderrSpec, StdinSpec};

const BROKER: &str = "/run/broker.sock";
const PORT: u16 = 9000;
const OMP: &str = "/opt/velody/omp";
/// Of omp's own; its web search would only say that there is no way out.
const TOOLS: [&str; 9] = ["bash", "read", "write", "edit", "grep", "glob", "eval", "task", "wait"];
/// Of `agent_tools.mjs`.
const ACTS: [&str; 11] =
    ["place", "move", "delete", "mail", "cal_add", "telegram", "command", "mac_place", "tab_say", "tab_close", "tab_new"];
/// Of a job that reads his mail or calendar.
const PRIVATE_ACTS: [&str; 5] = ["cal_add", "cal_change", "cal_delete", "mail", "mail_move"];

/// Why this is no box; "" when it is one.
fn outside() -> io::Result<&'static str> {
    let status = fs::read_to_string("/proc/self/status")?;
    let about = |key: &str| status.lines().find_map(|line| line.split_once(":\t").filter(|(name, _)| *name == key).map(|(_, said)| said));
    let caps = about("CapEff").and_then(|said| u64::from_str_radix(said.trim(), 16).ok());
    let caps = caps.ok_or_else(|| io::Error::other("no CapEff"))?;
    if about("NoNewPrivs") != Some("1") || caps != 0 || about("Seccomp") != Some("2") {
        return Ok("privileges can be had");
    }
    // the interfaces of this network, as `if_nameindex` lists them
    let devices = fs::read_to_string("/proc/net/dev")?;
    let names: Vec<&str> = devices.lines().skip(2).filter_map(|line| line.split_once(':').map(|(name, _)| name.trim())).collect();
    if names != ["lo"] {
        return Ok("there is a network");
    }
    let listed = |folder: &str| -> io::Result<Vec<OsString>> { fs::read_dir(folder)?.map(|entry| Ok(entry?.file_name())).collect() };
    if listed("/home")? != ["agent"] || Path::new("/root").exists() || Path::new("/etc/shadow").exists() {
        return Ok("somebody's home is here");
    }
    if listed("/run")? != ["broker.sock"] {
        return Ok("other services can be reached");
    }
    if ["/usr", "/opt/velody", "/in", "/opt/velody/agent_tools.mjs"].iter().any(|place| access(*place, Access::WRITE_OK).is_ok()) {
        return Ok("programs can be changed");
    }
    let number = |name: &OsStr| !name.is_empty() && name.as_bytes().iter().all(u8::is_ascii_digit);
    if Path::new("/sys/kernel").exists() || listed("/proc")?.iter().filter(|name| number(name)).count() > 4 {
        return Ok("other programs can be seen");
    }
    Ok("")
}

/// One way of a connection; when it ends, both are closed.
fn carry(mut source: impl io::Read, mut target: impl io::Write, ends: &(TcpStream, UnixStream)) {
    let mut piece = vec![0_u8; 1 << 16];
    loop {
        match source.read(&mut piece) {
            Ok(0) => break,
            Ok(count) => {
                if target.write_all(piece.get(..count).unwrap_or_default()).is_err() {
                    break;
                }
            }
            Err(why) if why.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    // the other side may be gone already
    drop(ends.0.shutdown(Shutdown::Both));
    drop(ends.1.shutdown(Shutdown::Both));
}

/// The two ways of one connection, each on a thread of its own.
fn connect(inner: TcpStream) -> io::Result<()> {
    let ends = Arc::new((inner, UnixStream::connect(BROKER)?));
    let back = Arc::clone(&ends);
    drop(sys::thread_named("to the broker", move || carry(&ends.0, &ends.1, &ends))?);
    drop(sys::thread_named("from the broker", move || carry(&back.1, &back.0, &back))?);
    Ok(())
}

fn bridge(listening: &TcpListener) {
    for inner in listening.incoming().filter_map(Result::ok) {
        // without a line to the broker the connection is closed, as it is in Python
        drop(connect(inner));
    }
}

/// `bytes.strip()` leaves nothing.
fn silent(said: &[u8]) -> bool {
    said.iter().all(|byte| byte.is_ascii_whitespace() || *byte == 0x0b)
}

fn goes_on() -> io::Result<bool> {
    Ok(fs::read_dir("/session")?.filter_map(Result::ok).any(|entry| entry.file_name().as_bytes().ends_with(b".jsonl")))
}

fn setting(name: &str) -> io::Result<String> {
    sys::env_var(name).map_err(|_unset| io::Error::other(format!("{name} is not set")))
}

async fn work(models: &[OsString]) -> io::Result<u8> {
    fs::create_dir_all("/home/agent/.omp/agent")?;
    for name in ["models.yml", "config.yml"] {
        fs::copy(Path::new("/opt/velody").join(name), Path::new("/home/agent/.omp/agent").join(name))?;
    }
    let mut prompt = Vec::new();
    io::stdin().lock().read_to_end(&mut prompt)?;
    let mut resumes = goes_on()?;
    let reach = setting("VELODY_REACH")?;
    let reach: Vec<&str> = reach.split(',').collect();
    let acts: &[&str] = if reach.iter().any(|name| ["mail_search", "calendar_events"].contains(name)) { &PRIVATE_ACTS } else { &ACTS };
    let named = reach.iter().copied().filter(|name| *name != "propose");
    let proposed: &[&str] = if reach.contains(&"propose") { acts } else { &[] };
    let tools = TOOLS.iter().copied().chain(named).chain(proposed.iter().copied()).collect::<Vec<_>>().join(",");
    let thinking = setting("VELODY_THINKING")?;
    let mut code = 1;
    // the next one goes on where one has given up without an answer
    for model in models {
        let mut model_named = OsString::from("velody/");
        model_named.push(model);
        let mut argv: Vec<OsString> = [OMP, "-p", "--model"].map(OsString::from).into();
        argv.push(model_named);
        argv.extend(
            [
                "--thinking",
                &thinking,
                "--auto-approve",
                "--tools",
                &tools,
                "--no-title",
                "--no-lsp",
                "--offline",
                "--wait-async",
                "--no-extensions",
                "--no-skills",
                "--no-rules",
                "--no-context-files",
                "--trusted-extension",
                "/opt/velody/agent_tools.mjs",
                "--append-system-prompt",
                "/opt/velody/system.md",
                "--session-dir",
                "/session",
            ]
            .map(OsString::from),
        );
        if resumes {
            argv.push("--continue".into());
        }
        // the box itself is ended from outside after `LONGEST_S` (`agent_jobs`)
        let done = run::collect(&CollectSpec {
            command: CommandSpec { argv, ..CommandSpec::default() },
            stdin: StdinSpec::Bytes(prompt.clone()),
            stderr: StderrSpec::Inherit,
            decode: Decode::Bytes,
            ..CollectSpec::default()
        })
        .await
        .map_err(|why| io::Error::other(why.to_string()))?;
        let out = match done.stdout {
            Some(OutputData::Bytes(out) | OutputData::OsBytes(out)) => out,
            Some(OutputData::Text(out)) => out.into_bytes(),
            None => Vec::new(),
        };
        if done.exit.ok() && !silent(&out) {
            let mut stdout = io::stdout().lock();
            stdout.write_all(&out)?;
            stdout.flush()?;
            return Ok(0);
        }
        // as `sys.exit` hands on a signal's number below zero
        let rc = done.exit.python_rc();
        code = u8::try_from(if rc == 0 { 1 } else { rc.rem_euclid(256) }).unwrap_or(1);
        resumes = goes_on()?;
    }
    Ok(code)
}

fn run(models: &[OsString]) -> io::Result<u8> {
    let why = outside()?;
    if !why.is_empty() {
        sys::report(format_args!("no box: {why}"));
        return Ok(97);
    }
    let listening = TcpListener::bind(("127.0.0.1", PORT))?;
    drop(sys::thread_named("bridge", move || bridge(&listening))?);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    runtime.block_on(work(models))
}

pub(crate) fn main(models: &[OsString]) -> ExitCode {
    match run(models) {
        Ok(code) => ExitCode::from(code),
        Err(why) => {
            sys::report(format_args!("agent-inside: {why}"));
            ExitCode::FAILURE
        }
    }
}
