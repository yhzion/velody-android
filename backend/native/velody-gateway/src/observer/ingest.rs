//! G26, tabs observed: the thread that looks at them, and what it asks of others: `rex` and the "quick" model
//! (`rex_observer.py`). What a look reads and writes is `velody_store::rex_observer`.

use std::collections::BTreeMap;
use std::env::VarError;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::runtime::{Builder, Runtime};
use velody_logic::context_monitor::Ask;
use velody_logic::sys;
use velody_out::roles::Roles;
use velody_out::run::{
    CollectSpec, Collected, CommandSpec, Decode, EnvSpec, OutError, OutputData, ResolveSpec, StderrSpec, StdoutSpec, collect, resolve,
};
use velody_serve::Stop;
use velody_store::rex_observer::{Observer, Outside, Places, Unanswered};

use crate::gateway::Core;
use crate::observer::RexObserver;

const REX_TIMEOUT: Duration = Duration::from_secs(12);
/// `log = logging.getLogger("velody.rex")`
const LOG: &str = "velody.rex";

/// The `rex` of this machine and the gateway's models.
struct Desk {
    /// The observer's own: a look waits for one program or model at a time.
    runtime: Runtime,
    roles: Arc<Roles>,
    home: PathBuf,
}

fn no_answer(class: &'static str, words: String) -> Unanswered {
    Unanswered { class, words }
}

/// What a program wrote, as `subprocess.run(text=True)` hands it on: strictly UTF-8, every line end a `\n`.
fn text_of(written: Option<OutputData>) -> Result<String, Unanswered> {
    let Some(OutputData::Bytes(bytes)) = written else { return Ok(String::new()) };
    let text = String::from_utf8(bytes).map_err(|_bad| no_answer("UnicodeDecodeError", "rex wrote no UTF-8".to_owned()))?;
    Ok(if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text })
}

/// One run of `rex`, as `_default_rex` does it.
fn run_rex(runtime: &Runtime, program: &Path, argv: &[&str]) -> Result<String, Unanswered> {
    let spec = CollectSpec {
        command: CommandSpec {
            argv: [program.into()].into_iter().chain(argv.iter().map(Into::into)).collect(),
            env: EnvSpec::Overlay { set: BTreeMap::from([("NO_COLOR".into(), "1".into())]), unset: Vec::new() },
            program_label: Some("rex"),
            ..CommandSpec::default()
        },
        stdout: StdoutSpec::Capture,
        stderr: StderrSpec::Capture,
        decode: Decode::Bytes,
        timeout: Some(REX_TIMEOUT),
        ..CollectSpec::default()
    };
    let Collected { exit, stdout, stderr, .. } = runtime.block_on(collect(&spec)).map_err(|error| not_run(&error, program, argv))?;
    let said = text_of(stdout)?;
    text_of(stderr)?;
    if exit.ok() { Ok(said) } else { Err(no_answer("RuntimeError", format!("rex exited {}", exit.python_rc()))) }
}

/// Why `rex` could not be run at all. Its words name the command and never what it wrote: that is what is on his panes.
fn not_run(error: &OutError, program: &Path, argv: &[&str]) -> Unanswered {
    match error.kind() {
        OutError::NotFound => no_answer("RuntimeError", format!("rex CLI not found: {}", program.display())),
        OutError::Timeout { .. } => {
            let asked = argv.iter().take(3).copied().collect::<Vec<_>>().join(" ");
            no_answer("RuntimeError", format!("rex {asked} timed out after {}s", REX_TIMEOUT.as_secs()))
        }
        OutError::NotExecutable => no_answer("PermissionError", "rex cannot be run".to_owned()),
        OutError::InvalidArg
        | OutError::Cancelled
        | OutError::Decode
        | OutError::HelperEnded
        | OutError::HelperError(_)
        | OutError::Spawn(_)
        | OutError::Context { .. } => no_answer("OSError", "rex cannot be run".to_owned()),
    }
}

impl Desk {
    /// `shutil.which("rex") or os.path.expanduser("~/.local/bin/rex")`
    fn program(&self) -> Result<PathBuf, OutError> {
        let fallback = self.home.join(".local/bin/rex");
        let spec = ResolveSpec { names: vec!["rex".to_owned()], fallback: Some(fallback.clone()), ..ResolveSpec::default() };
        Ok(resolve(&spec)?.unwrap_or(fallback))
    }
}

impl Outside for Desk {
    fn rex(&mut self, argv: &[&str]) -> Result<String, Unanswered> {
        let program = self.program().map_err(|_unfit| no_answer("OSError", "rex cannot be looked for".to_owned()))?;
        run_rex(&self.runtime, &program, argv)
    }

    fn now(&mut self) -> f64 {
        sys::wall_secs()
    }

    fn ask(&mut self, ask: &Ask) -> Option<Value> {
        let messages: Vec<Value> = ask.messages.iter().map(|one| json!({"role": one.role, "content": one.content})).collect();
        match self.runtime.block_on(self.roles.call("quick", &messages, ask.max_tokens.into(), false)) {
            Ok(answer) => Some(json!({"content": answer.text})),
            Err(why) => {
                sys::report(format_args!("context compact failed: {}", why.message));
                None
            }
        }
    }

    fn note(&mut self, line: fmt::Arguments<'_>) {
        tracing::info!(target: LOG, "{line}");
    }
}

/// Looks, waits, looks again, until the observer is dropped. A look that fails is told and the next one goes on.
fn run(mut observer: Observer, mut desk: Desk, every: Duration, stopped: &Receiver<()>) {
    loop {
        if let Err(why) = observer.observe_once(&mut desk) {
            sys::report(format_args!("rex observer error: {why}"));
        }
        if stopped.recv_timeout(every) != Err(RecvTimeoutError::Timeout) {
            break;
        }
    }
}

/// `os.environ.get("XDG_RUNTIME_DIR", "/tmp")`
fn runtime_dir() -> Result<PathBuf, VarError> {
    match sys::env_var("XDG_RUNTIME_DIR") {
        Ok(dir) => Ok(dir.into()),
        Err(VarError::NotPresent) => Ok("/tmp".into()),
        Err(wrong) => Err(wrong),
    }
}

impl RexObserver {
    /// Begins to observe, every `every_s` seconds, in a thread of its own.
    ///
    /// # Errors
    /// When its store cannot be opened or its thread cannot be started.
    pub fn start(core: &Rc<Core>, every_s: f64) -> Result<Rc<Self>, Stop> {
        let home = core.config.home.clone();
        let db = core.config.share.join("context/context.db");
        let observer = Observer::new(Places {
            db: db.clone(),
            flow: home.join(".local/state/flow-pane"),
            briefing: home.join(".local/state/velody/briefings"),
            runtime: runtime_dir()?.join("flow-pane"),
            home: home.clone(),
        })?;
        let every = Duration::try_from_secs_f64(every_s)?;
        let desk = Desk { runtime: Builder::new_current_thread().enable_io().enable_time().build()?, roles: Arc::clone(&core.roles), home };
        let (stop, stopped) = sync_channel(0);
        let thread = sys::thread_named("velody-rex-observer", move || run(observer, desk, every, &stopped))?;
        Ok(Rc::new(Self { db: Arc::new(db), _stop: stop, _thread: thread }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_rex_writes_is_read_without_its_returns_and_a_failure_keeps_it_to_itself() -> Result<(), Box<dyn std::error::Error>> {
        let runtime = Builder::new_current_thread().enable_io().enable_time().build()?;
        // a shell stands in for `rex`
        let shell = |script| run_rex(&runtime, Path::new("/bin/sh"), &["-c", script]);
        let said = shell("printf 'a\\r\\nb\\rc %s' \"$NO_COLOR\"").map_err(|none| none.words)?;
        assert_eq!(said, "a\nb\nc 1");
        let failed = shell("echo his-words >&2; exit 3").err().ok_or("it failed")?;
        assert_eq!((failed.class, failed.words.as_str()), ("RuntimeError", "rex exited 3"));
        let gone = run_rex(&runtime, Path::new("/no/such/rex"), &["ls"]).err().ok_or("there is none")?;
        assert_eq!((gone.class, gone.words.as_str()), ("RuntimeError", "rex CLI not found: /no/such/rex"));
        Ok(())
    }
}
