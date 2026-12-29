//! One job of the agent in a box of its own, and the broker that is its only way out, from `backend/agent_box.py`.
//!
//! `velody-work agent-box <folder of the job>`: started by `agent_jobs` as a service of the user's systemd.
//!
//! The box (bubblewrap) starts from nothing: programs of the system, read-only; an empty home; a folder for its work. No file
//! of the boss, no key, no socket, no process and no network of this machine is in it. Whatever runs there can spoil its own
//! work and nothing else.
//!
//! What it needs from outside goes through one socket to the broker here (`broker`), which knows a short list of requests: the
//! language model, and what the job may look at. What it wants to have done outside it can only propose; the gateway asks the
//! boss and does it.
//!
//! A job that reads his mail or calendar has another list: those, the model, and proposals about them (which he presses for),
//! and nothing else. Its work, its conversation and its proposals are never on a disk.
//!
//! Two boxes that run at the same time are not wholly shut off from each other. So a job that reads his mail or calendar runs
//! alone (`agent_jobs`).

mod broker;
mod http;

use broker::Broker;
use serde::Deserialize;
use std::ffi::OsString;
use std::fs::{self, DirBuilder};
use std::io::{self, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};
use velody_logic::model_choice::GLIMMER;
use velody_logic::sys;
use velody_out::run::{CollectSpec, CommandSpec, Decode, SandboxSpec, StderrSpec, StdinSpec, StdoutSpec, run_sandbox};

/// The crate's folder, two below the folder of the Python, whose files the box is given.
const CRATE: &str = env!("CARGO_MANIFEST_DIR");
/// Of `/etc`, what a program may need to run at all.
const ETC: [&str; 9] =
    ["ld.so.cache", "localtime", "fonts", "alternatives", "mime.types", "magic", "ImageMagick-7", "python3", "papersize"];
/// So long the answer of a private job waits, in memory, for a gateway that is away.
const KEEPS: Duration = Duration::from_secs(3600);
/// Of the answer, as much as is kept.
const ANSWER: u64 = 4 << 20;
const IO_URING_SETUP: u32 = 425;
/// Roles of omp that all go to the first model.
const ROLES: [&str; 10] = ["default", "smol", "slow", "plan", "task", "tiny", "judge", "vision", "commit", "advisor"];

/// What a box is made from (`spec.json`, as `agent_jobs` writes it).
#[derive(Deserialize)]
struct Spec {
    order: String,
    private: bool,
    chore: bool,
    means: Vec<String>,
    models: Vec<String>,
    thinking: String,
    omp: String,
    work: String,
    memory: String,
}

/// `Path(written)`: without repeated or closing `/` and without `.` parts.
fn path(written: &str) -> PathBuf {
    Path::new(written).components().collect()
}

/// All the agent in the box knows of this machine.
fn settings(models: &[String]) -> io::Result<[(&'static str, String); 4]> {
    let listed: Vec<String> = models
        .iter()
        .map(|model| {
            let window = if model == GLIMMER { 131_072 } else { 400_000 };
            format!("      - {{id: {model}, name: {model}, reasoning: true, input: [text, image], contextWindow: {window}, maxTokens: 32000, thinking: {{mode: effort, efforts: [low, high, max]}}}}")
        })
        .collect();
    let first = models.first().ok_or_else(|| io::Error::other("no model"))?;
    let roles: Vec<String> = ROLES.iter().map(|role| format!("{role}: velody/{first}")).collect();
    let (user, group) = (rustix::process::getuid().as_raw(), rustix::process::getgid().as_raw());
    Ok([
        (
            "models.yml",
            format!(
                "providers:\n  velody:\n    baseUrl: http://127.0.0.1:9000/v1\n    api: openai-completions\n    apiKey: none\n    models:\n{}\n",
                listed.join("\n")
            ),
        ),
        ("config.yml", format!("autolearn: {{enabled: false}}\nmemory: {{backend: off}}\nmodelRoles: {{{}}}\n", roles.join(", "))),
        ("passwd", format!("agent:x:{user}:{group}::/home/agent:/bin/bash\n")),
        ("group", format!("agent:x:{group}:\n")),
    ])
}

/// What the box is made of.
struct Parts<'a> {
    /// The files made for it,
    given: &'a Path,
    socket: &'a Path,
    /// the folders it may write to,
    work: Option<&'a Path>,
    session: Option<&'a Path>,
    /// and what it may only read.
    shared: &'a Path,
}

/// The box, from nothing up.
fn box_of(spec: &Spec, parts: &Parts, reach: &[&str], home: &Path, program: &Path) -> Vec<OsString> {
    let backend = Path::new(CRATE).ancestors().nth(2).unwrap_or(Path::new(CRATE));
    let mut args: Vec<OsString> = Vec::new();
    let mut add = |words: &[&dyn AsRef<std::ffi::OsStr>]| args.extend(words.iter().map(|word| word.as_ref().to_owned()));
    for word in [
        "--unshare-all",
        "--unshare-user",
        "--disable-userns",
        "--assert-userns-disabled",
        "--new-session",
        "--die-with-parent",
        "--hostname",
        "box",
        "--clearenv",
    ] {
        add(&[&word]);
    }
    let reach = reach.join(",");
    let surroundings = [
        ("HOME", "/home/agent"),
        ("PATH", "/usr/bin:/bin"),
        ("TMPDIR", "/tmp"),
        ("LANG", "C.UTF-8"),
        ("TZ", "Asia/Seoul"),
        ("PYTHONPATH", "/opt/libs"),
        ("MPLBACKEND", "Agg"),
        ("PI_NO_TITLE", "1"),
        ("VELODY_REACH", &reach),
        ("VELODY_THINKING", &spec.thinking),
    ];
    for (key, value) in surroundings {
        add(&[&"--setenv", &key, &value]);
    }
    let (two, one) = ((2_u64 << 30).to_string(), (1_u64 << 30).to_string());
    add(&[
        &"--ro-bind",
        &"/usr",
        &"/usr",
        &"--symlink",
        &"usr/bin",
        &"/bin",
        &"--symlink",
        &"usr/sbin",
        &"/sbin",
        &"--symlink",
        &"usr/lib",
        &"/lib",
    ]);
    add(&[&"--symlink", &"usr/lib64", &"/lib64", &"--proc", &"/proc", &"--ro-bind", &"/dev/null", &"/proc/keys", &"--dev", &"/dev"]);
    add(&[&"--size", &two, &"--tmpfs", &"/tmp", &"--size", &one, &"--tmpfs", &"/home/agent"]);
    add(&[&"--ro-bind-try", &home.join(".omp/natives"), &"/home/agent/.omp/natives"]);
    for name in ETC {
        let place = format!("/etc/{name}");
        add(&[&"--ro-bind-try", &place, &place]);
    }
    add(&[&"--ro-bind", &parts.given.join("passwd"), &"/etc/passwd", &"--ro-bind", &parts.given.join("group"), &"/etc/group"]);
    add(&[&"--ro-bind", &parts.socket, &"/run/broker.sock", &"--ro-bind", &spec.omp, &"/opt/velody/omp"]);
    add(&[&"--ro-bind-try", &home.join(".local/share/velody/agent-libs"), &"/opt/libs"]);
    add(&[
        &"--ro-bind",
        &program,
        &"/opt/velody/velody-work",
        &"--ro-bind",
        &backend.join("agent_tools.mjs"),
        &"/opt/velody/agent_tools.mjs",
    ]);
    for name in ["system.md", "models.yml", "config.yml"] {
        add(&[&"--ro-bind", &parts.given.join(name), &format!("/opt/velody/{name}")]);
    }
    add(&[&"--ro-bind", &parts.shared, &"/in"]);
    for (name, place) in [("/work", parts.work), ("/session", parts.session)] {
        match place {
            Some(place) => add(&[&"--bind", &place, &name]),
            None => add(&[&"--size", &one, &"--tmpfs", &name]),
        }
    }
    add(&[&"--remount-ro", &"/", &"--chdir", &"/work"]);
    args
}

/// A filter for the kernel (seccomp): no calls to its keyrings, where boxes of one user could leave each other notes; no
/// sockets of the machines beside this one (vsock is not of the box's network and reaches the host of a virtual machine), and
/// none of `io_uring`, which opens sockets without the call that is looked at.
fn no_keyring() -> Vec<u8> {
    #[cfg(target_arch = "x86_64")]
    let (arch, calls, socket) = (0xC000_003E_u32, [248_u32, 249, 250, IO_URING_SETUP], 41_u32);
    #[cfg(target_arch = "aarch64")]
    let (arch, calls, socket) = (0xC000_00B7_u32, [217_u32, 218, 219, IO_URING_SETUP], 198_u32);
    let (load, equal, above, give) = (0x20_u16, 0x15_u16, 0x35_u16, 0x06_u16);
    // SECCOMP_RET_ERRNO with EPERM, and SECCOMP_RET_ALLOW
    let (refuse, allow) = (0x0005_0001_u32, 0x7FFF_0000_u32);
    let mut lines: Vec<(u16, u8, u8, u32)> =
        vec![(load, 0, 0, 4), (equal, 1, 0, arch), (give, 0, 0, refuse), (load, 0, 0, 0), (above, 0, 1, 0x4000_0000), (give, 0, 0, refuse)];
    for call in calls {
        lines.extend([(equal, 0, 1, call), (give, 0, 0, refuse)]);
    }
    // the first argument of `socket` is the family: AF_VSOCK is 40
    lines.extend([(equal, 0, 3, socket), (load, 0, 0, 16), (equal, 0, 1, 40), (give, 0, 0, refuse), (give, 0, 0, allow)]);
    lines
        .into_iter()
        .flat_map(|(code, jt, jf, k)| {
            let ([a, b], [c, d, e, f]) = (code.to_ne_bytes(), k.to_ne_bytes());
            [a, b, jt, jf, c, d, e, f]
        })
        .collect()
}

/// No longer than `most`.
fn cut(file: &Path, most: u64) -> io::Result<()> {
    if fs::metadata(file)?.len() > most {
        fs::OpenOptions::new().write(true).open(file)?.set_len(most)?;
    }
    Ok(())
}

/// `mkdir(parents=True, exist_ok=True, mode=0o700)`
fn private_folder(place: &Path) -> io::Result<()> {
    if let Some(parent) = place.parent() {
        fs::create_dir_all(parent)?;
    }
    match DirBuilder::new().mode(0o700).create(place) {
        Err(why) if why.kind() != io::ErrorKind::AlreadyExists || !place.is_dir() => Err(why),
        _ => Ok(()),
    }
}

/// `shutil.move`: a rename, or across file systems a copy that keeps the mode and times, and the old one removed.
fn moved(from: &Path, to: &Path) -> io::Result<()> {
    match sys::rename_file(from, to) {
        Err(why) if why.kind() == io::ErrorKind::CrossesDevices => {
            fs::copy(from, to)?;
            let about = fs::metadata(from)?;
            let times = fs::FileTimes::new().set_accessed(about.accessed()?).set_modified(about.modified()?);
            fs::OpenOptions::new().write(true).open(to)?.set_times(times)?;
            fs::remove_file(from)
        }
        done => done,
    }
}

fn run(folder: &Path) -> io::Result<()> {
    let spec: Spec = serde_json::from_slice(&fs::read(folder.join("spec.json"))?).map_err(io::Error::other)?;
    let proxy = match sys::env_var("VELODY_MODEL_PORT") {
        Ok(said) => said.trim().parse::<u16>().map_err(io::Error::other)?,
        Err(_) => 10100,
    };
    let memory = path(&spec.memory); // a folder that is never on a disk
    let (given, socket) = (memory.join("given"), memory.join("broker.sock"));
    DirBuilder::new().mode(0o700).create(&given)?;
    let work = path(&spec.work);
    let shared = if spec.private { memory.join("in") } else { work.join("in") };
    let own = (!spec.private).then(|| (work.join("work"), work.join("session")));
    for place in std::iter::once(&shared).chain(own.iter().flat_map(|(a, b)| [a, b])) {
        private_folder(place)?;
    }
    for (name, said) in settings(&spec.models)? {
        fs::File::create(given.join(name))?.write_all(said.as_bytes())?;
    }
    fs::copy(folder.join("system.md"), given.join("system.md"))?;
    let program = std::env::current_exe()?;
    let home = sys::home_dir();
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let done = runtime.block_on(async {
        let listener = tokio::net::UnixListener::bind(&socket)?;
        let broker = Arc::new(Broker::new(&spec, folder, &work, &shared, own.as_ref(), &home, proxy)?);
        let claude = broker.claude();
        let box_args = {
            let parts = Parts {
                given: &given,
                socket: &socket,
                work: own.as_ref().map(|(work, _)| work.as_path()),
                session: own.as_ref().map(|(_, session)| session.as_path()),
                shared: &shared,
            };
            box_of(&spec, &parts, &broker.reach(), &home, &program)
        };
        let serving = sys::task(broker::serve(broker, listener));
        let mut inner: Vec<OsString> = Vec::new();
        inner.extend(["/opt/velody/velody-work", "agent-inside"].map(OsString::from));
        inner.extend(spec.models.iter().map(OsString::from));
        let out = memory.join("out.part");
        let ran = run_sandbox(&SandboxSpec {
            bwrap: "bwrap".into(),
            args_fd: Some(box_args), // not on the command line, which the box can see
            seccomp: Some(no_keyring()),
            bwrap_args: Vec::new(),
            inner: CollectSpec {
                // the box can read the surroundings of bwrap itself, so it is given `PATH` alone
                command: CommandSpec { argv: inner, ..CommandSpec::default() },
                stdin: StdinSpec::File(memory.join("prompt.txt")),
                stdout: StdoutSpec::File(out.clone()),
                stderr: if spec.private { StderrSpec::Null } else { StderrSpec::FileAppend(folder.join("err.txt")) },
                decode: Decode::Bytes,
                // systemd ends the whole unit after `LONGEST_S` (`agent_jobs`)
                timeout: None,
                ..CollectSpec::default()
            },
        })
        .await;
        serving.abort();
        let code = ran.map_err(|why| io::Error::other(why.to_string()))?.exit.python_rc();
        let answer = if spec.private { memory.join("out.txt") } else { folder.join("out.txt") };
        // the box can stretch it as far as a file may be long, and the gateway reads it whole
        cut(&out, ANSWER)?;
        moved(&out, &answer)?;
        let part = folder.join("exit.part");
        fs::File::create(&part)?.write_all(code.to_string().as_bytes())?;
        sys::rename_file(&part, &folder.join("exit"))?;
        let until = Instant::now().checked_add(KEEPS).unwrap_or_else(Instant::now);
        while spec.private && answer.exists() && Instant::now() < until {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        // ends the runs of the connectors and removes their folders
        if tokio::time::timeout(Duration::from_secs(60), claude.settle()).await.is_err() {
            sys::report(format_args!("agent-box: a connector run did not end"));
        }
        Ok::<_, io::Error>(())
    });
    // as Python's threads: what a request still does goes with the program
    runtime.shutdown_background();
    done?;
    if let Err(why) = fs::remove_dir_all(&memory) {
        sys::report(format_args!("agent-box: the memory of the job stays: {}", why.kind()));
    }
    Ok(())
}

pub(crate) fn main(args: &[OsString]) -> ExitCode {
    let Some(folder) = args.first() else {
        sys::report(format_args!("agent-box: the folder of the job is not named"));
        return ExitCode::FAILURE;
    };
    match run(Path::new(folder)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            sys::report(format_args!("agent-box: {why}"));
            ExitCode::FAILURE
        }
    }
}
