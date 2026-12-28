//! The door of the storage harness (plan2): one JSON object per line in, one answer line
//! out, logs on stderr; the rules live in `velody_queue::store`. `store-drive <folder>`
//! opens the storage (lock: exit 5, newer schema: exit 3), answers the open, then serves
//! `admit`, `apply`, `get`, `list`, `counters`, `startup`, `flood` and `race`. With `--run`
//! it is also the service: the scheduler runs beside the door.

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Barrier, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::runtime::Builder;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::oneshot;
use velody_queue::config::{ConfigError, Settings, UnitPrefix};
use velody_queue::db::{self, Database, Storage};
use velody_queue::sched::{self, Runner, SHUTDOWN_BOUND};
use velody_queue::store::{self, Event, Submission, table::Report};
use velody_queue::sys;

fn refuse(code: &str) -> Value {
    json!({"ok": false, "code": code})
}

/// Every fault of the store becomes a refusal code; nothing is half written.
fn wrap(r: Result<impl Serialize, store::Error>) -> Value {
    r.map_or_else(
        |e| refuse(e.code()),
        |v| {
            let mut answer = json!(v);
            if let Some(fields) = answer.as_object_mut() {
                fields.insert("ok".into(), json!(true));
            }
            answer
        },
    )
}

fn print_line(v: &Value) {
    let mut out = std::io::stdout().lock();
    if let Err(error) = writeln!(out, "{v}").and_then(|()| out.flush()) {
        velody_queue::sys::report(format_args!("stdout: {error}"));
    }
}

fn lines() -> impl Iterator<Item = String> {
    let lines = std::io::stdin().lock().lines().map_while(Result::ok);
    lines.filter(|line| !line.trim().is_empty())
}

/// The events the gateway raises for him (section 3).
const GATEWAY: [&str; 11] = [
    "enqueue",
    "merge",
    "replace",
    "user_retry",
    "cancel",
    "approve",
    "decline",
    "resolve_applied",
    "resolve_not_applied",
    "resolve_dismiss",
    "told",
];

struct Service {
    runner: Arc<Runner>,
    door: oneshot::Sender<()>,
    shutdown: JoinHandle<()>,
}

/// The service of `--run`: the scheduler beside the door, and `SIGTERM` as in the service:
/// an open transaction ends, none begins after it, no unit is stopped (9.6). A thread of its
/// own holds the runtime and ends it within a bound on either way out, as the service does,
/// so no launcher client outlives the process.
fn serve(
    settings: Settings,
    storage: &Storage,
    db: &Arc<Mutex<Database>>,
) -> std::io::Result<Service> {
    let runtime = Builder::new_multi_thread().enable_all().build()?;
    let stopping = Arc::new(AtomicBool::new(false));
    let runner = Runner::new(settings, storage, Arc::clone(db), stopping)?;
    let guard = runtime.enter();
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    drop(guard);
    let (door, closed) = oneshot::channel();
    let closing = Arc::clone(&runner);
    // The main thread may sit in a read of stdin for ever: a thread of its own holds the
    // runtime and ends it on a signal or once the door is closed.
    let shutdown = sys::thread("runtime", move || {
        let (signalled, deadline) = runtime.block_on(async {
            sched::serve(Arc::clone(&closing));
            let signalled = tokio::select! {
                _ = terminate.recv() => true,
                _ = interrupt.recv() => true,
                _ = closed => false,
            };
            let now = Instant::now();
            let deadline = now.checked_add(SHUTDOWN_BOUND).unwrap_or(now);
            closing.begin_stop();
            (signalled, deadline)
        });
        closing.close_by(deadline);
        // Drop launcher clients, not the units they may have started.
        let left = deadline.saturating_duration_since(Instant::now());
        runtime.shutdown_timeout(left.min(Duration::from_millis(500)));
        if signalled {
            sys::exit(0);
        }
    })?;
    Ok(Service {
        runner,
        door,
        shutdown,
    })
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(folder) = args.next() else {
        velody_queue::sys::report(format_args!("usage: store-drive <folder> [--run]"));
        velody_queue::sys::exit(2);
    };
    let run = args.any(|a| a == "--run");
    let refused = |e: ConfigError| -> ! {
        velody_queue::sys::report(format_args!("configuration rejected: {e}"));
        velody_queue::sys::exit(e.exit_code());
    };
    let prefix = UnitPrefix::from_env().unwrap_or_else(|e| refused(e));
    let settings = run.then(|| {
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .init();
        Settings::load(Path::new(&folder)).unwrap_or_else(|e| refused(e))
    });
    let storage = db::prepare_storage(Path::new(&folder)).unwrap_or_else(|e| {
        velody_queue::sys::report(format_args!("storage in {folder}: {e}"));
        velody_queue::sys::exit(e.exit_code());
    });
    let db_path = storage.db_path.display();
    let mut database =
        db::open_database(&storage.db_path, &storage.backups_dir).unwrap_or_else(|e| {
            velody_queue::sys::report(format_args!("database {db_path}: {e}"));
            velody_queue::sys::exit(e.exit_code());
        });
    let startup = match &mut database {
        Database::Ready(conn) => {
            let startup = store::startup(conn).unwrap_or_else(|e| {
                velody_queue::sys::report(format_args!("startup of {db_path}: {e}"));
                velody_queue::sys::exit(2);
            });
            json!({"opened": "ready", "startup": startup})
        }
        Database::Degraded { reason, cause } => {
            json!({"opened": "degraded", "reason": reason.as_str(), "cause": cause})
        }
    };
    let db = Arc::new(Mutex::new(database));
    let service = settings.map(|settings| {
        serve(settings, &storage, &db).unwrap_or_else(|e| {
            velody_queue::sys::report(format_args!("the scheduler cannot start: {e}"));
            velody_queue::sys::exit(2);
        })
    });
    print_line(&startup);
    velody_queue::sys::report(format_args!("serving {db_path}"));
    let runner = service.as_ref().map(|service| service.runner.as_ref());
    for line in lines() {
        print_line(&command(&db, &prefix, runner, &line));
    }
    // The door is closed: the process ends as on a signal, with no transaction cut.
    if let Some(service) = service {
        drop(service.door);
        drop(service.shutdown.join());
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The command on the connection; a degraded database refuses it.
fn ready(db: &Mutex<Database>, work: impl FnOnce(&mut Connection) -> Value) -> Value {
    lock(db).ready().map_or_else(|| refuse("degraded"), work)
}

/// `runner`: the door of the running service (`--run`), where the scheduler's and
/// recovery's events are the service's own.
fn command(
    db: &Mutex<Database>,
    prefix: &UnitPrefix,
    runner: Option<&Runner>,
    line: &str,
) -> Value {
    let Ok(mut v) = serde_json::from_str::<Value>(line) else {
        return refuse("bad_json");
    };
    let args = v.get_mut("args").map(Value::take).unwrap_or_default();
    let text = |name: &str| v.get(name).and_then(Value::as_str).unwrap_or_default();
    match text("cmd") {
        "flood" if runner.is_none() => return flood(db, prefix, &v),
        "race" if runner.is_none() => return race(db, &v),
        _ => {}
    }
    let work = |conn: &mut Connection| match text("cmd") {
        "admit" => {
            let key = v
                .get("key")
                .and_then(Value::as_str)
                .ok_or(store::Error::Refused("bad_args"))?;
            admit(conn, key, v.get("order")).map(|a| json!(a))
        }
        "apply" if runner.is_some() && !GATEWAY.contains(&text("event")) => {
            Err(store::Error::Refused("bad_command"))
        }
        "apply" => {
            let (id, version) = (
                text("id"),
                v.get("v").and_then(Value::as_i64).unwrap_or_default(),
            );
            let event = Event::read(text("event"), args).map_err(|code| match code {
                "bad_args" => store::refuse_args(conn, id, version),
                _ => store::Error::Refused(code),
            })?;
            let effect = match &event {
                Event::Approve { effect, .. }
                | Event::Decline { effect }
                | Event::ResolveApplied { effect }
                | Event::ResolveNotApplied { effect }
                | Event::ResolveDismiss { effect } => Some(*effect),
                Event::Enqueue { .. }
                | Event::Merge { .. }
                | Event::Replace { .. }
                | Event::UserRetry { .. }
                | Event::Cancel { .. }
                | Event::Told { .. }
                | Event::Start { .. }
                | Event::RetryDue { .. }
                | Event::LaunchOk { .. }
                | Event::LaunchUnconfirmed { .. }
                | Event::ApprovalDeadline { .. }
                | Event::AgeDeadline { .. }
                | Event::UncertainDeadline { .. }
                | Event::StopOverdue { .. }
                | Event::StopSent { .. }
                | Event::NeverRan(_)
                | Event::ExitOk(_)
                | Event::ExitProposal(_)
                | Event::ExitRetryable(_)
                | Event::ExitFatal(_)
                | Event::AttemptLost(_)
                | Event::EffectUnknown(_)
                | Event::StopConfirmed(_) => None,
            };
            store::apply(conn, prefix, id, version, event).map(|a| {
                let mut answer = json!(a);
                // The storage door names the effect from the request, as HTTP does.
                if let Some(effect) = effect
                    && let Some(fields) = answer.as_object_mut()
                {
                    fields.insert("effect".into(), json!(effect));
                }
                answer
            })
        }
        "get" => store::get(conn, text("id")),
        "list" => store::list(conn),
        "counters" => store::counters(conn).map(|c| json!(c)),
        "startup" => store::startup(conn),
        _ => Err(store::Error::Refused("bad_command")),
    };
    let answer = match runner {
        Some(runner) => wrap(runner.with(work)),
        None => ready(db, |conn| wrap(work(conn))),
    };
    // A job may wait now, or a cancellation is committed: the loop looks again.
    if let Some(runner) = runner
        && matches!(text("cmd"), "admit" | "apply")
        && answer.get("ok") == Some(&json!(true))
    {
        runner.wake();
    }
    answer
}

fn admit(
    conn: &mut Connection,
    key: &str,
    order: Option<&Value>,
) -> Result<store::Admitted, store::Error> {
    let body = order.map_or_else(|| Submission::read(&json!({})), Submission::read);
    store::admit(conn, key, body)
}

/// Several writers through the one connection, as the service does; one line per job
/// after its last commit. `n = 0`: without end, until the process is killed.
fn flood(db: &Mutex<Database>, prefix: &UnitPrefix, spec: &Value) -> Value {
    let total = spec.get("n").and_then(Value::as_u64).unwrap_or(0);
    let threads = spec
        .get("threads")
        .and_then(Value::as_u64)
        .unwrap_or(4)
        .max(1);
    let script = spec
        .get("script")
        .and_then(Value::as_str)
        .unwrap_or("admit");
    let barrier = Barrier::new(usize::try_from(threads).unwrap_or(usize::MAX));
    std::thread::scope(|s| {
        for k in 0..threads {
            let barrier = &barrier;
            s.spawn(move || {
                barrier.wait();
                let mut i = 0;
                let per_thread = total.checked_div(threads).unwrap_or(0);
                while total == 0 || i < per_thread {
                    i = i.saturating_add(1);
                    let key = format!("f-{k}-{i}");
                    let line = ready(db, |conn| flood_job(conn, prefix, &key, script));
                    let failed = line.get("ok") == Some(&json!(false));
                    print_line(&line);
                    if failed {
                        return;
                    }
                }
            });
        }
    });
    json!({"ok": true, "done": true})
}

fn flood_job(conn: &mut Connection, prefix: &UnitPrefix, key: &str, script: &str) -> Value {
    let failed = |code: &str| json!({"ok": false, "flood": true, "code": code});
    let order = json!({
        "kind": "podcast",
        "request": {"since": "2026-12-21", "until": "2026-12-27", "about": "gardening", "label": key},
        "title": key.get(key.len().saturating_sub(16)..).unwrap_or(key), "device": "demo-phone", "gpu": 0,
        "match_key": key, "replaces": [],
    });
    let Ok(job) = store::admit(conn, key, Submission::read(&order)) else {
        return failed("admission refused");
    };
    let id = job.id;
    let done = |state: Value| json!({"ok": true, "flood": true, "id": id, "state": state});
    let answer = match script {
        "admit" => {
            return done(store::get(conn, &id).map_or(Value::Null, |g| {
                g.get("job")
                    .and_then(|j| j.get("state"))
                    .cloned()
                    .unwrap_or(Value::Null)
            }));
        }
        // Two transactions per job; the queue never fills.
        "admit_cancel" => store::apply(conn, prefix, &id, 1, Event::Cancel {}),
        // admit_start_exit_ok: a busy resource is the scheduler's to retry.
        _ => loop {
            let resource = "gpu0".into();
            match store::apply(conn, prefix, &id, 1, Event::Start { resource }) {
                Ok(s) => {
                    let report = json!({"attempt": s.attempt, "result":
                        {"id": "velody-pod-00000000000000000000000000000000"}});
                    let Ok(report) = serde_json::from_value::<Report>(report) else {
                        return failed("bad_args");
                    };
                    break store::apply(conn, prefix, &id, s.version, Event::ExitOk(report));
                }
                Err(e) if matches!(e.code(), "busy_resource" | "held") => {
                    velody_queue::sys::sleep(std::time::Duration::from_millis(1));
                }
                Err(_) => return failed("start refused"),
            }
        },
    };
    answer.map_or_else(|e| failed(e.code()), |a| done(json!(a.state)))
}

/// Two admissions of one key at the same time, through the one writer.
fn race(db: &Mutex<Database>, spec: &Value) -> Value {
    let key = spec["key"].as_str().unwrap_or_default();
    let order = spec.get("order");
    let barrier = Barrier::new(2);
    let answers = std::thread::scope(|s| {
        let racers = [order, spec.get("order2").or(order)].map(|body| {
            let barrier = &barrier;
            s.spawn(move || {
                barrier.wait();
                ready(db, |conn| wrap(admit(conn, key, body)))
            })
        });
        racers.map(|r| r.join().unwrap_or_else(|_| refuse("error")))
    });
    json!({"ok": true, "answers": answers})
}
