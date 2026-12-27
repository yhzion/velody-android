//! The door of the storage harness (plan2): one JSON object per line in, one answer line
//! out, logs on stderr; the rules live in `velody_queue::store`. `store-drive <folder>`
//! opens the storage (lock: exit 5, newer schema: exit 3), answers the open, then serves
//! `admit`, `apply`, `get`, `list`, `counters`, `startup`, `flood` and `race`. With `--run`
//! it is also the service: the scheduler runs beside the door.

use std::io::{BufRead, Write};
use std::path::Path;
use std::process::exit;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, Mutex, PoisonError};

use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::runtime::{Builder, Runtime};
use tokio::signal::unix::{SignalKind, signal};
use velody_queue::config::{ConfigError, Settings, UnitPrefix};
use velody_queue::db::{self, Database, Storage};
use velody_queue::sched::{self, Runner};
use velody_queue::store::{self, Event, Submission, table::Report};

fn refuse(code: &str) -> Value {
    json!({"ok": false, "code": code})
}

/// Every fault of the store becomes a refusal code; nothing is half written.
fn wrap(r: Result<impl Serialize, store::Error>) -> Value {
    r.map_or_else(|e| refuse(e.code()), |v| json!(v))
}

fn print_line(v: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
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

/// The service of `--run`: the scheduler beside the door, and `SIGTERM` as in the service:
/// an open transaction ends, none begins after it, no unit is stopped (9.6).
fn serve(
    settings: Settings,
    storage: &Storage,
    db: &Arc<Mutex<Database>>,
) -> std::io::Result<(Runtime, Arc<Runner>)> {
    let runtime = Builder::new_multi_thread().enable_all().build()?;
    let stopping = Arc::new(AtomicBool::new(false));
    let runner = Runner::new(settings, storage, Arc::clone(db), Arc::clone(&stopping))?;
    let guard = runtime.enter();
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    drop(guard);
    let db = Arc::clone(db);
    runtime.spawn(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
        stopping.store(true, Ordering::SeqCst);
        let _held = lock(&db);
        exit(0);
    });
    runtime.spawn(sched::run(Arc::clone(&runner)));
    Ok((runtime, runner))
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(folder) = args.next() else {
        eprintln!("usage: store-drive <folder> [--run]");
        exit(2);
    };
    let run = args.any(|a| a == "--run");
    let refused = |e: ConfigError| -> ! {
        eprintln!("configuration rejected: {e}");
        exit(e.exit_code());
    };
    let prefix = UnitPrefix::from_env().unwrap_or_else(|e| refused(e));
    let settings = run.then(|| {
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .init();
        Settings::load(Path::new(&folder)).unwrap_or_else(|e| refused(e))
    });
    let storage = db::prepare_storage(Path::new(&folder)).unwrap_or_else(|e| {
        eprintln!("storage in {folder}: {e}");
        exit(e.exit_code());
    });
    let db_path = storage.db_path.display();
    let mut database =
        db::open_database(&storage.db_path, &storage.backups_dir).unwrap_or_else(|e| {
            eprintln!("database {db_path}: {e}");
            exit(e.exit_code());
        });
    let startup = match &mut database {
        Database::Ready(conn) => store::startup(conn).unwrap_or_else(|e| {
            eprintln!("startup of {db_path}: {e}");
            exit(2);
        }),
        Database::Degraded { reason, cause } => {
            print_line(&json!({"opened": "degraded", "reason": reason.as_str(), "cause": cause}));
            lines().for_each(|_| print_line(&refuse("degraded")));
            return;
        }
    };
    let db = Arc::new(Mutex::new(database));
    let service = settings.map(|settings| {
        serve(settings, &storage, &db).unwrap_or_else(|e| {
            eprintln!("the scheduler cannot start: {e}");
            exit(2);
        })
    });
    print_line(&json!({"opened": "ready", "startup": startup}));
    eprintln!("serving {db_path}");
    let runner = service.as_ref().map(|(_, runner)| &**runner);
    for line in lines() {
        print_line(&command(&db, &prefix, runner, &line));
    }
    // The door is closed: the process ends as on a signal, with no transaction cut.
    if let Some(runner) = runner {
        runner.close();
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
    let text = |name: &str| v[name].as_str().unwrap_or_default();
    let answer = match text("cmd") {
        "flood" if runner.is_none() => flood(db, prefix, &v),
        "race" if runner.is_none() => race(db, &v),
        "admit" => match v["key"].as_str() {
            Some(key) => ready(db, |conn| admit(conn, key, v.get("order"))),
            None => refuse("bad_args"),
        },
        "apply" if runner.is_some() && !GATEWAY.contains(&text("event")) => refuse("bad_command"),
        "apply" => {
            let (id, version) = (text("id"), v["v"].as_i64().unwrap_or_default());
            ready(db, |conn| match Event::read(text("event"), args) {
                Ok(event) => wrap(store::apply(conn, prefix, id, version, event)),
                Err("bad_args") => refuse(store::refuse_args(conn, id, version).code()),
                Err(code) => refuse(code),
            })
        }
        "get" => ready(db, |conn| wrap(store::get(conn, text("id")))),
        "list" => ready(db, |conn| wrap(store::list(conn))),
        "counters" => ready(db, |conn| ok(wrap(store::counters(conn)))),
        "startup" => ready(db, |conn| ok(wrap(store::startup(conn)))),
        _ => refuse("bad_command"),
    };
    // A job may wait now, or a cancellation is committed: the loop looks again.
    if let Some(runner) = runner
        && matches!(text("cmd"), "admit" | "apply")
        && answer["ok"] == true
    {
        runner.wake();
    }
    answer
}

/// An answer that carries no `ok` of its own gets one, unless it is a refusal.
fn ok(mut answer: Value) -> Value {
    if answer.get("ok").is_none() {
        answer["ok"] = json!(true);
    }
    answer
}

fn admit(conn: &mut Connection, key: &str, order: Option<&Value>) -> Value {
    let body = order.map_or_else(|| Submission::read(&json!({})), Submission::read);
    wrap(store::admit(conn, key, body))
}

/// Several writers through the one connection, as the service does; one line per job
/// after its last commit. `n = 0`: without end, until the process is killed.
fn flood(db: &Mutex<Database>, prefix: &UnitPrefix, spec: &Value) -> Value {
    let total = spec["n"].as_u64().unwrap_or(0);
    let threads = spec["threads"].as_u64().unwrap_or(4).max(1);
    let script = spec["script"].as_str().unwrap_or("admit");
    let barrier = Barrier::new(threads as usize);
    std::thread::scope(|s| {
        for k in 0..threads {
            let barrier = &barrier;
            s.spawn(move || {
                barrier.wait();
                let mut i = 0;
                while total == 0 || i < total / threads {
                    i += 1;
                    let key = format!("f-{k}-{i}");
                    let line = ready(db, |conn| flood_job(conn, prefix, &key, script));
                    let failed = line["ok"] == false;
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
        "title": &key[key.len().saturating_sub(16)..], "device": "demo-phone", "gpu": 0,
        "match_key": key, "replaces": [],
    });
    let Ok(job) = store::admit(conn, key, Submission::read(&order)) else {
        return failed("admission refused");
    };
    let id = job.id;
    let done = |state: Value| json!({"ok": true, "flood": true, "id": id, "state": state});
    let answer = match script {
        "admit" => {
            return done(store::get(conn, &id).map_or(Value::Null, |g| g["job"]["state"].clone()));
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
                    std::thread::sleep(std::time::Duration::from_millis(1));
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
                ready(db, |conn| admit(conn, key, body))
            })
        });
        racers.map(|r| r.join().unwrap_or_else(|_| refuse("error")))
    });
    json!({"ok": true, "answers": answers})
}
