//! No command, HTTP request, signal or system clock reaches the machine. Files and SQLite rows belong to each test's private home.
#![cfg(test)]
#![forbid(unsafe_code)]

#[path = "../src/roll.rs"]
mod roll;

use nix::sys::signal::Signal;
use roll::{Call, Error, Options, Output, Paths, QueueHealth, Receipt, Runner};
use rustix::fs::{FlockOperation, flock};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use velody_logic::sys;
use velody_store::db;

const OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const LATER: &str = "cccccccccccccccccccccccccccccccccccccccc";
const STAGE: &str = "velody-stage";
const GATEWAY: &str = "velody-gateway";
const QUEUE: &str = "velody-queue";
const BRIDGE: &str = "velody-bridge";
const STT: &str = "velody-stt";
const BOTH: [&str; 2] = [STAGE, GATEWAY];
const ACTIONS: &str = "backend/actions.py";
const PAGE: &str = "backend/stage/web/stage.js";
const QUEUE_UNIT: &str = "deploy/systemd/velody-queue.service";
const MODULE: &str = "velody_native.abi3.so";
const FORWARD: [&str; 4] = ["--to", "v1.2.3", "--wait", "0.05"];
const BACK: [&str; 3] = ["--back", "--wait", "0.05"];

fn put(at: &Path, value: &str) {
    sys::replace_file(at, 0o600, value.as_bytes()).unwrap();
}

fn read(at: &Path) -> Value {
    serde_json::from_slice(&fs::read(at).unwrap()).unwrap()
}

fn unit(root: &Path, name: &str, program: &str) {
    put(
        &root.join(format!("deploy/systemd/{name}.service")),
        &format!("[Service]\nExecStart=/bin/program %h/yhzion/velody-android/{program}\n"),
    );
}

fn reply(text: impl Into<Vec<u8>>) -> Output {
    Output { stdout: text.into(), ..Output::default() }
}

fn failed(reason: &str) -> Output {
    Output { code: 1, stderr: reason.as_bytes().to_vec(), ..Output::default() }
}

fn database(path: &Path, version: i64, state: &str) {
    db::make_parent(path).unwrap();
    let db = db::connect(path).unwrap();
    db.pragma_update(None, "user_version", version).unwrap();
    db.execute_batch("CREATE TABLE IF NOT EXISTS jobs (id TEXT, state TEXT); DELETE FROM jobs;").unwrap();
    if !state.is_empty() {
        db.execute("INSERT INTO jobs VALUES ('id', ?)", [state]).unwrap();
    }
}

fn source(commit: &str, queue: bool) -> String {
    match (commit, queue) {
        (OLD, false) => "a",
        (OLD, true) => "d",
        (_, false) => "b",
        (_, true) => "e",
    }
    .repeat(64)
}

fn options(args: &[&str]) -> Options {
    Options::parse(args.iter().copied().map(String::from)).unwrap().expect(roll::USAGE)
}

struct World {
    home: tempfile::TempDir,
    live: PathBuf,
    state: PathBuf,
    queue: PathBuf,
    installed: PathBuf,
    head: String,
    requested: &'static str,
    record: Vec<(u64, String)>,
    started: BTreeMap<String, u64>,
    schemas: BTreeMap<String, i64>,
    native: bool,
    native_ids: bool,
    changes: String,
    now: Duration,
    busy_until: u64,
    cast_until: u64,
    pending: Option<Signal>,
    unhealthy: Option<&'static str>,
    queue_health: QueueHealth,
    notices: Vec<String>,
    events: Vec<String>,
    moves: Vec<(String, u64)>,
    builds: Vec<String>,
    removed: usize,
    staged: Vec<String>,
    restores: Vec<String>,
}

impl World {
    fn new(changes: &str) -> Self {
        let home = tempfile::Builder::new().prefix("roll #? ").tempdir().unwrap();
        let live = home.path().join("yhzion/velody-android");
        let state = home.path().join(".local/state/velody");
        let queue = home.path().join(".local/share/velody/queue");
        let installed = home.path().join(".config/systemd/user/velody-queue.service");
        unit(&live, STAGE, "backend/stage/director.py");
        unit(&live, GATEWAY, "backend/voice_gateway.py");
        Self {
            home,
            live,
            state,
            queue,
            installed,
            head: OLD.to_owned(),
            requested: NEW,
            record: vec![(100, OLD.into())],
            started: BOTH.map(|s| (s.into(), 200)).into(),
            schemas: BTreeMap::new(),
            native: false,
            native_ids: false,
            changes: changes.into(),
            now: Duration::ZERO,
            busy_until: 0,
            cast_until: 0,
            pending: None,
            unhealthy: None,
            queue_health: QueueHealth::Ok,
            notices: vec![],
            events: vec![],
            moves: vec![],
            builds: vec![],
            removed: 0,
            staged: vec![],
            restores: vec![],
        }
    }

    fn queued(&mut self, before: i64, after: i64) {
        self.schemas = [(OLD.to_owned(), before), (NEW.to_owned(), after)].into();
        unit(&self.live, QUEUE, "tools/native/run.sh velody-queue");
        put(&self.installed, "installed");
        self.started.insert(QUEUE.into(), 200);
        database(&self.queue.join("queue.db"), before, "succeeded");
    }

    fn pulled(&mut self, commit: &str) {
        self.head = commit.into();
        self.record.insert(0, (300, commit.into()));
    }

    fn undoable(&mut self) {
        self.pulled(NEW);
        for start in self.started.values_mut() {
            *start = 400;
        }
        put(&self.state.join("back.json"), &json!({"from": OLD, "to": NEW}).to_string());
    }

    fn at(&self, commit: &str) -> PathBuf {
        self.live.join("backend/.native").join(source(commit, false).chars().take(16).collect::<String>())
    }

    fn execute(&mut self, args: &[&str]) -> Receipt {
        self.inject(args, |_, _, _| None)
    }

    fn inject(&mut self, args: &[&str], mut effect: impl FnMut(&mut Self, &[&str], bool) -> Option<Output>) -> Receipt {
        let paths = Paths::new(self.home.path());
        let mut fake = Fake { world: self, effect: &mut effect };
        roll::report(&paths, &mut fake, &options(args)).expect("uncontended fixture")
    }

    fn move_to(&mut self, to: &str) {
        self.moves.push((to.to_owned(), self.now.as_secs()));
        self.head = to.into();
        self.record.insert(0, (1000_u64.saturating_add(self.now.as_secs()), to.into()));
        if self.schemas.contains_key(to) {
            unit(&self.live, QUEUE, "tools/native/run.sh velody-queue");
        } else if self.live.join(QUEUE_UNIT).exists() {
            fs::remove_file(self.live.join(QUEUE_UNIT)).unwrap();
        }
    }

    fn fixture_tree(&self, root: &Path, commit: &str) {
        assert_ne!(root, self.live);
        put(&root.join("fixture"), commit);
        if self.native {
            let manifest = if self.native_ids && commit == NEW {
                "[workspace]\nmembers = ['velody-bridge', 'velody-work']\n[workspace.metadata.velody]\nworkers = ['velody-work']"
            } else {
                "[workspace]\nmembers = ['velody-bridge']"
            };
            put(&root.join("backend/native/Cargo.toml"), manifest);
            if self.native_ids {
                put(&root.join("tools/native/source-id.sh"), "native");
            } else {
                put(&root.join("backend/velody_native.py"), "staged loader");
            }
            unit(root, BRIDGE, "tools/native/run.sh velody-bridge");
            if self.schemas.contains_key(commit) {
                unit(root, QUEUE, "tools/native/run.sh velody-queue");
            }
        }
    }

    fn fixture_build(&mut self, root: &Path) {
        let commit = fs::read_to_string(root.join("fixture")).unwrap();
        self.builds.push(commit.clone());
        let id = source(&commit, false);
        let home = root.join("backend/.native");
        let dir = home.join(id.chars().take(16).collect::<String>());
        if !self.native_ids {
            put(&dir.join(MODULE), &id);
        }
        sys::replace_file(&dir.join(BRIDGE), 0o755, b"data").unwrap();
        if self.native_ids && commit == NEW {
            sys::replace_file(&dir.join("velody-work"), 0o755, b"worker").unwrap();
        }
        if self.schemas.contains_key(&commit) {
            let dir = home.join(source(&commit, true).chars().take(16).collect::<String>());
            sys::replace_file(&dir.join(QUEUE), 0o755, b"queue fixture").unwrap();
        }
    }

    fn git(&mut self, args: &[&str], interruptible: bool) -> Output {
        match args {
            ["fetch", "origin", "main", "--tags"] => self.events.push("fetch".into()),
            ["rev-parse", "HEAD" | "main"] => return reply(self.head.as_str()),
            ["rev-parse", "--verify", ..] => return reply(self.requested),
            ["rev-parse", "--path-format=absolute", "--git-path", "info/exclude"] => {
                return reply(self.home.path().join("exclude").to_str().unwrap());
            }
            ["branch", "--show-current"] => return reply("main"),
            ["rev-list", "-n1", "HEAD", "^origin/main", _] | ["tag", ..] => {}
            ["rev-list", "-n1", range] => {
                let (left, right) = range.split_once("..").unwrap();
                let resolve = |name: &str| match name {
                    "origin/main" => LATER.to_owned(),
                    "HEAD" => self.head.clone(),
                    _ => name.to_owned(),
                };
                if resolve(right) > resolve(left) {
                    return reply(resolve(right));
                }
            }
            ["ls-tree", _, "--", file] if file.starts_with("tools/") => {}
            ["ls-tree", _, "--", file] => {
                if let Ok(text) = fs::read(self.live.join(file)) {
                    return reply(format!("100644 blob {}\t{file}", roll_blob(&text)));
                }
            }
            ["hash-object", "--no-filters", "--", path] => return reply(roll_blob(&fs::read(path).unwrap())),
            ["reflog", ..] => return reply(self.record.iter().map(|(at, commit)| format!("{commit} HEAD@{{{at}}}\n")).collect::<String>()),
            ["cat-file", "-t", object] => {
                let (commit, path) = object.split_once(':').unwrap();
                match path {
                    "backend/native" if self.native => return reply("tree"),
                    "backend/queue" if self.schemas.contains_key(commit) => return reply("tree"),
                    QUEUE_UNIT if self.schemas.contains_key(commit) => return reply("blob"),
                    _ => return failed("not found"),
                }
            }
            ["show", object] => {
                let (commit, path) = object.split_once(':').unwrap();
                if path == "backend/queue/src/db.rs" {
                    return reply(format!("pub const SCHEMA_VERSION: i64 = {};", self.schemas[commit]));
                }
                return failed("no workspace");
            }
            ["worktree", "add", "--detach", at, commit] => self.fixture_tree(Path::new(at), commit),
            ["worktree", "remove", "--force", at] => {
                assert!(Path::new(at).join("fixture").is_file());
                self.removed = self.removed.saturating_add(1);
            }
            ["diff", "--name-only", "--no-renames", "-z", args @ ..] => {
                if let [from, to] = args
                    && *from != "--cached"
                    && *to != "--"
                {
                    let from = if *from == "HEAD" { &self.head } else { *from };
                    if from != *to {
                        return reply(format!("{}\0", self.changes));
                    }
                }
            }
            ["--literal-pathspecs", "ls-files", "--others", "-z", "--", ..] | ["ls-files", "--others", "-z", "--", ..] => {}
            ["--literal-pathspecs", "ls-tree", "-z", _, "--", file] => return reply(format!("100644 blob same\t{file}\0")),
            ["hash-object", "--", file] => return reply(fs::read(self.live.join(file)).unwrap()),
            ["update-index", "--add", "--remove", "--", files @ ..] => self.staged.extend(files.iter().map(|f| f.to_string())),
            ["merge", "--ff-only", "--no-overwrite-ignore", to] | ["reset", "--keep" | "-q", to] => {
                assert!(!interruptible, "move and rollback are protected");
                self.move_to(to);
            }
            ["-c", _, "-c", _, "stash", "create"] => return reply("snapshot"),
            ["-c", _, "-c", _, "stash", "store", "-m", _, "snapshot"] => self.events.push("stash".into()),
            ["--literal-pathspecs", "checkout", "-q", _, "--", file] => self.events.push(format!("checkout {file}")),
            _ => panic!("unexpected simulated git request {args:?}"),
        }
        Output::default()
    }

    fn service(&mut self, args: &[&str]) -> Output {
        match args {
            ["is-active", service] => return reply(if self.started.contains_key(*service) { "active" } else { "inactive" }),
            ["is-enabled", QUEUE] => return failed("disabled"),
            ["show", service, "-p", "ExecMainStartTimestamp", ..] => {
                return reply(format!("@{}", self.started.get(*service).copied().unwrap_or_default()));
            }
            ["show", _, "-p", "NRestarts", "--value"] => return reply("0"),
            ["daemon-reload"] | ["enable" | "disable", QUEUE] => {}
            ["stop", QUEUE] => {
                self.started.remove(QUEUE);
            }
            ["restart" | "start", service] => {
                self.started.insert(service.to_string(), 1000_u64.saturating_add(self.now.as_secs()));
            }
            _ => panic!("unexpected simulated systemd request {args:?}"),
        }
        Output::default()
    }
}

type Effect<'a> = dyn FnMut(&mut World, &[&str], bool) -> Option<Output> + 'a;

struct Fake<'a> {
    world: &'a mut World,
    effect: &'a mut Effect<'a>,
}

impl Runner for Fake<'_> {
    fn run(&mut self, call: Call<'_>, interruptible: bool) -> Result<Output, Error> {
        let args = call.argv.iter().map(|arg| arg.to_str().expect("fixture argv")).collect::<Vec<_>>();
        let w = &mut self.world;
        if let ["systemctl", "--user", verb @ ("restart" | "start" | "stop" | "enable" | "disable"), name] = args.as_slice() {
            w.events.push(format!("{verb} {name}"));
        }
        if let Some(output) = (self.effect)(w, &args, interruptible) {
            return Ok(output);
        }
        Ok(match args.as_slice() {
            ["git", args @ ..] => w.git(args, interruptible),
            ["systemctl", "--user", args @ ..] => w.service(args),
            ["./tools/native/build.sh"] => {
                assert!(call.build && call.timeout == Duration::from_secs(1200));
                w.fixture_build(call.cwd);
                Output::default()
            }
            ["./tools/native/source-id.sh", "--build"] if w.native_ids => {
                assert!(call.build);
                sys::replace_file(&call.cwd.join("backend/.native/cccccccccccccccc/velody-source-id"), 0o755, b"id")?;
                Output::default()
            }
            ["./tools/native/source-id.sh", "--tool-id"] if w.native_ids => reply("c".repeat(64)),
            ["./tools/native/source-id.sh", args @ ..] if w.native_ids => {
                assert!(args.is_empty() || args == ["--queue"]);
                reply(source(&fs::read_to_string(call.cwd.join("fixture"))?, !args.is_empty()))
            }
            ["python3", ..] if w.native_ids => panic!("a native-only release tried to run Python"),
            ["python3", "backend/velody_native.py", args @ ..] => {
                reply(source(&fs::read_to_string(call.cwd.join("fixture")).unwrap(), !args.is_empty()))
            }
            ["python3", "-c", _, _, module] => {
                assert_eq!(call.stdin.as_deref(), Some(b"staged loader".as_slice()));
                return Ok(reply(fs::read(module)?));
            }
            ["python3", "-c", _] => {
                assert!(call.cwd.join("fixture").is_file());
                Output::default()
            }
            [program, "restore", backup] => {
                assert!(!interruptible && Path::new(program).starts_with(w.live.join("backend/.native")));
                w.restores.push(backup.to_string());
                fs::copy(w.queue.join(backup), w.queue.join("queue.db"))?;
                Output { stderr: b"not for the log aside-1-2-3".to_vec(), ..Output::default() }
            }
            _ => panic!("not a fixture operation: {args:?}"),
        })
    }

    fn fetch(&mut self, url: &str) -> Option<Vec<u8>> {
        let w = &self.world;
        let t = w.now.as_secs();
        if url.ends_with("/casting") {
            return Some(json!({"casting": t < w.cast_until}).to_string().into_bytes());
        }
        if url.contains(":8122/") {
            return (w.unhealthy != Some(STAGE)).then(|| b"stage".to_vec());
        }
        let ok = !(url.contains(":8121/") && w.unhealthy == Some(GATEWAY));
        Some(json!({"busy": t < w.busy_until, "ok": ok}).to_string().into_bytes())
    }

    fn queue_health(&mut self) -> QueueHealth {
        self.world.queue_health
    }

    fn now(&self) -> Duration {
        self.world.now
    }

    fn wall(&self) -> f64 {
        1_700_000_000.0 + self.world.now.as_secs_f64()
    }

    fn sleep(&mut self, duration: Duration, _: bool) -> Result<(), Error> {
        self.world.now = self.world.now.saturating_add(duration);
        assert!(self.world.now < Duration::from_secs(1000), "the wait budget must not renew");
        Ok(())
    }

    fn check_signal(&mut self) -> Result<(), Error> {
        self.world.pending.take().map_or(Ok(()), |s| Err(Error::Interrupted(s)))
    }

    fn notice(&mut self, message: &str) {
        self.world.notices.push(message.into());
    }
}

#[test]
fn native_roll_publishes_the_id_tool_and_rejects_invalid_builds_before_moving() {
    for fault in ["ok", "changed", "bad", "missing", "linked"] {
        let mut w = World::new(ACTIONS);
        w.native = true;
        w.native_ids = true;
        w.queued(2, 2);
        let helper = w.live.join("backend/.native/cccccccccccccccc/velody-source-id");
        if fault == "linked" {
            fs::create_dir_all(helper.parent().unwrap()).unwrap();
            symlink(w.home.path(), &helper).unwrap();
        }
        let told = w.inject(&FORWARD, |w, args, _| match args {
            ["./tools/native/source-id.sh"] if fault == "changed" && !w.builds.is_empty() => Some(reply("f".repeat(64))),
            ["./tools/native/source-id.sh"] if fault == "bad" => Some(reply("g".repeat(64))),
            ["./tools/native/source-id.sh", "--queue"] if fault == "missing" => Some(reply("")),
            _ => None,
        });
        if fault == "ok" {
            assert!(told.ok, "{told:?}");
            assert!(helper.is_file());
            assert!(w.at(NEW).join(BRIDGE).is_file());
            assert_eq!(fs::read(w.at(NEW).join("velody-work")).unwrap(), b"worker");
            assert!(!w.at(OLD).join("velody-work").exists());
            assert!(w.live.join("backend/.native/eeeeeeeeeeeeeeee/velody-queue").is_file());
            assert!(w.execute(&BACK).ok);
            assert_eq!(w.builds, [OLD, NEW]);
        } else {
            assert!(!told.ok && w.moves.is_empty() && !w.at(NEW).exists(), "{fault} {told:?}");
            let reason = match fault {
                "changed" => "changed during",
                "linked" => "a build file is missing",
                _ => "did not give a source ID",
            };
            assert!(told.problem.contains(reason), "{fault} {told:?}");
        }
    }
}

#[test]
fn losing_a_worker_with_no_unit_stops_the_move() {
    let mut w = World::new(ACTIONS);
    w.native = true;
    w.native_ids = true;
    let mut removed = false;
    let told = w.inject(&FORWARD, |w, args, _| {
        if !removed && w.now.as_secs() >= 10 && matches!(args, ["git", "branch", ..]) {
            fs::remove_file(w.at(NEW).join("velody-work")).unwrap();
            removed = true;
        }
        None
    });
    assert!(removed && told.problem.contains("a build file is missing"), "{told:?}");
    assert!(w.moves.is_empty());
}

#[test]
fn mutually_exclusive_cli_and_bounded_wait() {
    for args in ["", "--to", "--to v --back", "--back --dry", "--to v --drop-newer", "--back --wait x", "--unknown"] {
        assert!(Options::parse(args.split_whitespace().map(String::from)).is_err(), "{args}");
    }
    let mut w = World::new(ACTIONS);
    w.busy_until = 100;
    let told = w.execute(&["--to=v1.2.3", "--wait=0.01"]);
    assert_eq!((told.code(), told.problem.as_str(), w.now.as_secs()), (1, "it was never quiet long enough", 36));
    assert_eq!((w.head.as_str(), w.events), (OLD, vec!["fetch".to_owned()]));
}

fn roll_blob(text: &[u8]) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    format!("{:040x}", hash.finish())
}

#[test]
fn native_core_restarts_for_helpers_assets_and_the_workers_it_launches() {
    let mut w = World::new("");
    for name in BOTH {
        unit(&w.live, name, &format!("tools/native/run.sh {name}"));
    }
    for (file, affected) in [
        (ACTIONS, BOTH.to_vec()),
        (PAGE, vec![STAGE]),
        ("backend/native/velody-work/src/main.rs", vec![GATEWAY]),
        ("backend/native/velody-eyes/src/main.rs", BOTH.to_vec()),
        ("backend/native/velody-native/src/lib.rs", BOTH.to_vec()),
        ("backend/native/velody-work-extra/src/main.rs", vec![]),
    ] {
        w.changes = file.into();
        let receipt = w.execute(&["--to", NEW, "--dry"]);
        assert!(receipt.ok, "{receipt:?}");
        assert_eq!(receipt.services, affected, "{file}");
    }
}

#[test]
fn a_pending_move_is_finalized_only_after_the_running_version_is_verified() {
    let mut w = World::new(ACTIONS);
    w.pulled(NEW);
    w.started = BOTH.map(|s| (s.into(), 400)).into();
    let pending = w.state.join("back.pending.json");
    let saved = w.state.join("back.json");
    let record = json!({"from": OLD, "to": NEW});
    put(&pending, &record.to_string());
    assert!(w.execute(&["--to", NEW, "--dry"]).ok);
    assert!(!saved.exists() && pending.exists());
    w.unhealthy = Some(STAGE);
    assert!(!w.execute(&FORWARD).ok);
    assert!(!saved.exists() && pending.exists());
    w.unhealthy = None;
    let receipt = w.execute(&FORWARD);
    assert!(receipt.ok && receipt.services.is_empty() && w.moves.is_empty());
    assert_eq!(receipt.from, OLD);
    assert_eq!(read(&saved), record);
    assert!(!pending.exists());
}

#[test]
fn a_foreign_or_damaged_pending_record_cannot_authorize_a_way_back() {
    for row in [json!({"from":LATER,"to":NEW}), json!({"from":OLD,"to":LATER}), json!({"from":"not a commit","to":NEW})] {
        let mut w = World::new(ACTIONS);
        w.pulled(NEW);
        w.started = BOTH.map(|s| (s.into(), 400)).into();
        put(&w.state.join("back.pending.json"), &row.to_string());
        assert!(w.execute(&FORWARD).ok);
        assert!(!w.state.join("back.json").exists());
        assert!(w.moves.is_empty());
    }
}

#[test]
fn a_cut_off_return_restarts_both_without_reapplying_the_newer_release() {
    for marker in ["back.json", "back.pending.json"] {
        let mut w = World::new(ACTIONS);
        w.pulled(NEW);
        w.move_to(OLD);
        w.started.insert(STAGE.into(), 400);
        w.started.insert(GATEWAY.into(), 1100);
        w.requested = OLD;
        put(&w.state.join(marker), &json!({"from": OLD, "to": NEW}).to_string());
        let receipt = w.execute(&FORWARD);
        assert!(receipt.ok, "{receipt:?}");
        assert_eq!((receipt.to.as_str(), w.head.as_str(), receipt.services), (OLD, OLD, BOTH.to_vec()));
        assert_eq!(w.events, ["fetch", "restart velody-stage", "restart velody-gateway"]);
    }
}

#[test]
fn a_healthy_unit_left_behind_is_saved_until_the_replacement_succeeds() {
    let mut w = World::new("README.md");
    w.requested = OLD;
    let unit = w.home.path().join(".config/systemd/user/velody-stage.service");
    put(&unit, "previously running unit");
    let dry = w.execute(&["--to", OLD, "--dry"]);
    assert_eq!(dry.services, [STAGE]);
    assert_eq!(fs::read_to_string(&unit).unwrap(), "previously running unit");
    let mut first = true;
    let failed_roll = w.inject(&FORWARD, |_, args, _| {
        if first && matches!(args, ["systemctl", "--user", "restart", STAGE]) {
            first = false;
            return Some(failed("replacement failed"));
        }
        None
    });
    assert!(!failed_roll.ok && !first);
    assert_eq!(fs::read_to_string(&unit).unwrap(), "previously running unit");
    let receipt = w.execute(&FORWARD);
    assert!(receipt.ok, "{receipt:?}");
    assert_eq!(fs::read(&unit).unwrap(), fs::read(w.live.join("deploy/systemd/velody-stage.service")).unwrap());
}

#[test]
fn a_gateway_changed_during_recovery_is_not_left_running_the_failed_release() {
    let mut w = World::new(PAGE);
    let mut noted = false;
    let receipt = w.inject(&FORWARD, |w, args, _| {
        if matches!(args, ["git", "merge", ..]) {
            assert_eq!(read(&w.state.join("back.pending.json")), json!({"from": OLD, "to": NEW}));
            noted = true;
        }
        if matches!(args, ["systemctl", "--user", "restart", STAGE]) && w.head == NEW {
            return Some(failed("cannot start"));
        }
        if matches!(args, ["systemctl", "--user", "daemon-reload"]) && w.head == OLD {
            w.started.insert(GATEWAY.into(), 1050);
        }
        None
    });
    assert!(noted && !receipt.ok && !w.state.join("back.pending.json").exists());
    assert_eq!(w.events, ["fetch", "restart velody-stage", "restart velody-stage", "restart velody-gateway"]);
}

#[test]
fn selection_follows_members_build_and_target_dependencies_but_not_dev_or_tests() {
    let mut w = World::new("");
    w.queued(2, 2);
    unit(&w.live, STT, "backend/voice_service.py");
    unit(&w.live, BRIDGE, "tools/native/run.sh  velody-bridge 8120");
    w.started.extend([(BRIDGE.into(), 200), (STT.into(), 200)]);
    put(
        &w.live.join("backend/native/velody-bridge/Cargo.toml"),
        "[build-dependencies]\nout = { path = '../out' }\n[dev-dependencies]\nt = { path = '../other' }",
    );
    put(&w.live.join("backend/native/out/Cargo.toml"), "[target.'cfg(unix)'.dependencies]\nlogic = { path = '../logic' }");
    put(&w.live.join("backend/native/velody-native/Cargo.toml"), "[dependencies]\nlogic = { path = '../logic' }");
    put(&w.live.join("backend/queue/Cargo.toml"), "[dependencies]\nwire = { path = '../wire' }");
    for (file, expected) in [
        (ACTIONS, BOTH.to_vec()),
        (PAGE, vec![STAGE]),
        ("backend/voice_service.py", vec![STT]),
        ("backend/tests/test_actions.py", vec![]),
        ("tools/native/run.sh", vec![BRIDGE, QUEUE]),
        ("backend/native/velody-bridge-extra/src/lib.rs", vec![]),
        ("backend/native/logic/src/lib.rs", vec![BRIDGE, STAGE, GATEWAY]),
        ("backend/native/out/src/lib.rs", vec![BRIDGE]),
        ("backend/native/other/src/lib.rs", vec![]),
        ("backend/native/Cargo.lock", vec![BRIDGE, STAGE, GATEWAY]),
        ("backend/queue/tests/example.rs", vec![]),
        ("backend/queue/src/main.rs", vec![QUEUE]),
        ("backend/wire/Cargo.toml", vec![QUEUE]),
        ("backend/wire/src/lib.rs", vec![QUEUE]),
        ("backend/workers/podcast.py", vec![]),
        ("deploy/systemd/velody-bridge.service", vec![BRIDGE]),
    ] {
        w.changes = file.into();
        let told = w.execute(&["--to", NEW, "--dry"]);
        assert!(told.ok, "{file}: {}", told.problem);
        assert_eq!(told.services, expected, "{file}");
    }
    assert!(w.moves.is_empty() && w.events.iter().all(|s| s == "fetch"));
}

#[test]
fn stable_quiet_window_then_stage_first_and_verified_receipt_in_dependency_order() {
    let mut w = World::new("backend/actions.py\0backend/voice_service.py");
    unit(&w.live, STT, "backend/voice_service.py");
    w.started.insert(STT.into(), 200);
    w.busy_until = 10;
    w.cast_until = 60;
    let told = w.execute(&FORWARD);
    assert_eq!(w.moves, [(NEW.to_owned(), 80)]);
    assert_eq!(w.events, ["fetch", "restart velody-stage", "restart velody-stt", "restart velody-gateway"]);
    let expected = json!({"requested": NEW, "from": OLD, "to": NEW, "services": [STT, STAGE, GATEWAY], "ok": true, "problem":"",
        "running": {"velody-stage": NEW, "velody-gateway": NEW, "velody-stt": NEW}, "at": 1_700_000_101.0, "exit":0});
    assert_eq!(serde_json::to_value(told).unwrap(), expected);
    assert_eq!(read(&w.state.join("roll.json")), expected);
    assert_eq!(read(&w.state.join(format!("rolls/{NEW}.json"))), expected);
    assert_eq!(read(&w.state.join("back.json")), json!({"from":OLD,"to":NEW}));
}

#[test]
fn late_request_uses_newest_loaded_release_and_busy_or_dry_cannot_replace_its_receipt() {
    let mut w = World::new(ACTIONS);
    w.pulled(LATER);
    w.started.insert(STAGE.into(), 400);
    let told = w.execute(&FORWARD);
    assert_eq!((told.ok, told.from.as_str(), told.to.as_str(), told.services), (true, LATER, LATER, vec![GATEWAY]));
    let receipt = read(&w.state.join(format!("rolls/{NEW}.json")));
    assert_eq!((&receipt["requested"], &receipt["to"]), (&json!(NEW), &json!(LATER)));
    let lock = fs::File::open(w.state.join("roll.lock")).unwrap();
    lock.try_lock().unwrap();
    let paths = Paths::new(w.home.path());
    assert!(roll::report(&paths, &mut Fake { world: &mut w, effect: &mut |_, _, _| panic!("busy") }, &options(&FORWARD)).is_none());
    drop(lock);
    let dry = w.execute(&["--to", NEW, "--dry"]);
    assert!(dry.ok && dry.running.is_none());
    assert_eq!(read(&w.state.join("roll.json")), receipt);
    assert_eq!(read(&w.state.join(format!("rolls/{NEW}.json"))), receipt);
    assert!(!w.state.join(format!("rolls/{LATER}.json")).exists());
}

#[test]
fn a_duplicate_still_requires_the_gateway_and_clean_equivalent_inputs() {
    let mut w = World::new(ACTIONS);
    w.requested = OLD;
    w.started.remove(GATEWAY);
    assert_eq!(w.execute(&FORWARD).problem, "velody-gateway is not running");
    w.started.insert(GATEWAY.into(), 200);
    w.unhealthy = Some(GATEWAY);
    assert_eq!(w.execute(&FORWARD).problem, "velody-gateway is not healthy");
    w.unhealthy = None;
    let dirty = w.inject(&FORWARD, |_, args, _| match args {
        ["git", "diff", .., OLD, "--"] => Some(reply("backend/actions.py\0")),
        _ => None,
    });
    assert!(dirty.problem.contains("velody-stage is not proven"));
    assert!(w.moves.is_empty());
}

#[test]
fn unresolved_load_restarts_only_that_service_and_unchanged_units_may_run_older_inputs() {
    for start in [0, 99, 270, 300] {
        let mut w = World::new("README.md");
        w.pulled(NEW);
        w.started.insert(STAGE.into(), start);
        let told = w.execute(&FORWARD);
        assert_eq!((told.ok, told.services), (true, vec![STAGE]), "{start}");
        assert_eq!(told.running, Some([(STAGE, NEW.into()), (GATEWAY, OLD.into())].into()));
    }
}

#[test]
fn branch_unpublished_commit_unproven_tag_and_divergence_refuse_before_move() {
    for reason in ["is on fix/mine", "not in origin/main", "newer release", "requested and running releases have diverged"] {
        let mut w = World::new(ACTIONS);
        if reason == "newer release" {
            w.pulled(LATER);
        }
        let told = w.inject(&FORWARD, |_, args, _| match args {
            ["git", "branch", ..] if reason.contains("fix/") => Some(reply("fix/mine")),
            ["git", "rev-list", "-n1", "HEAD", ..] if reason.starts_with("not") => Some(reply("mine")),
            ["git", "tag", ..] => Some(reply("v3.4.5")),
            ["git", "rev-list", "-n1", range] if reason.contains("diverged") && !range.starts_with("origin/") => Some(reply("other")),
            _ => None,
        });
        assert!(!told.ok && told.problem.contains(reason), "{reason}: {told:?}");
        assert!(w.moves.is_empty());
        assert_eq!(read(&w.state.join(format!("rolls/{NEW}.json")))["exit"], 1);
    }
}

#[test]
fn work_in_index_ignored_file_or_directory_and_mode_difference_are_not_overwritten() {
    for case in ["staged", "ignored", "nested", "mode", "matching"] {
        let mut w = World::new("page.js");
        if case == "mode" {
            sys::replace_file(&w.live.join("page.js"), 0o755, b"same").unwrap();
        } else if case != "nested" {
            put(&w.live.join("page.js"), if case == "ignored" { "mine" } else { "same" });
        } else {
            put(&w.live.join("page.js/inner"), "mine");
        }
        let told = w.inject(&FORWARD, |_, args, _| match args {
            ["git", "diff", .., "--cached", _] if case == "staged" => Some(reply("page.js\0")),
            ["git", "--literal-pathspecs", "ls-files", "--others", "-z", "--", "page.js"] if case != "staged" => {
                Some(reply(if case == "nested" { "page.js/inner\0" } else { "page.js\0" }))
            }
            _ => None,
        });
        if case == "matching" {
            assert_eq!((told.ok, w.head.as_str(), w.staged, w.now), (true, NEW, vec!["page.js".to_owned()], Duration::ZERO));
        } else {
            assert!(told.problem.contains("in the way: page.js"), "{case}: {told:?}");
            assert!(w.staged.is_empty() && w.moves.is_empty());
            assert_eq!(w.notices.len(), 1);
        }
    }
}

#[test]
fn link_blocking_a_folder_and_local_gateway_work_prevent_even_staging_matching_files() {
    let mut w = World::new("sub/deeper/file");
    symlink(w.home.path(), w.live.join("sub")).unwrap();
    let blocked = w.inject(&FORWARD, |_, args, _| match args {
        ["git", "--literal-pathspecs", "ls-files", .., "--", "sub"] => Some(reply("sub\0")),
        _ => None,
    });
    assert!(blocked.problem.ends_with("in the way: sub"));
    let mut w = World::new(PAGE);
    put(&w.live.join(PAGE), "same");
    let dirty = w.inject(&FORWARD, |_, args, _| match args {
        ["git", "diff", .., "-z", "HEAD"] => Some(reply(PAGE)),
        ["git", "diff", .., "HEAD", "--"] => Some(reply("backend/stage/web/stage.js\0deploy/systemd/velody-gateway.service\0")),
        _ => None,
    });
    assert_eq!(dirty.problem, "uncommitted work for velody-gateway is in the way: deploy/systemd/velody-gateway.service");
    assert!(w.staged.is_empty() && w.moves.is_empty());
}

#[test]
fn races_restart_the_quiet_window_but_not_the_deadline() {
    let mut w = World::new(PAGE);
    let mut collisions = 0;
    let mut held = false;
    let told = w.inject(&["--to", NEW, "--wait", "0.02"], |_, args, _| match args {
        ["git", "merge", ..] => {
            collisions += 1;
            held = true;
            Some(failed("work appeared"))
        }
        ["git", "branch", ..] if held => {
            held = false;
            Some(reply("fix/mine"))
        }
        _ => None,
    });
    assert_eq!((told.ok, collisions, w.now.as_secs()), (false, 3, 72));
    assert!(w.moves.is_empty());
}

#[test]
fn a_failed_restart_rolls_back_to_what_ran_not_what_was_pulled() {
    let mut w = World::new(ACTIONS);
    w.pulled(NEW);
    w.requested = LATER;
    let told = w.inject(&FORWARD, |w, args, _| {
        if matches!(args, ["systemctl", "--user", "restart", GATEWAY]) && w.head == LATER {
            w.unhealthy = Some(GATEWAY);
        }
        None
    });
    assert_eq!((told.ok, told.problem.as_str(), w.head.as_str()), (false, "velody-gateway does not come back", OLD));
    assert_eq!(w.events, ["fetch", "restart velody-stage", "restart velody-gateway", "restart velody-stage", "restart velody-gateway"]);
    assert!(!w.state.join("back.json").exists());
    assert_eq!(
        read(&w.state.join("growth.json"))["waiting"][0]["text"],
        "서버에 새 버전이 제대로 적용됐는지 확인하지 못했어요. 원인을 찾아서 고쳐 볼까요?"
    );
}

#[test]
fn unchanged_health_is_required_before_move_and_rechecked_after_the_last_restart() {
    let mut w = World::new(PAGE);
    w.unhealthy = Some(GATEWAY);
    let told = w.execute(&FORWARD);
    assert_eq!(told.problem, "velody-gateway is not healthy");
    assert!(w.moves.is_empty());
    w.unhealthy = None;
    let told = w.inject(&FORWARD, |w, args, _| {
        if matches!(args, ["systemctl", "--user", "restart", STAGE]) {
            w.unhealthy = Some(GATEWAY);
        }
        None
    });
    assert_eq!((told.problem.as_str(), w.head.as_str()), ("velody-gateway is not healthy", OLD));
    assert_eq!(w.events, ["fetch", "fetch", "restart velody-stage", "restart velody-stage"]);
}

#[test]
fn successful_restart_without_new_code_or_with_another_crash_is_not_success() {
    for crash in [false, true] {
        let mut w = World::new(PAGE);
        let mut checks = 0;
        let told = w.inject(&FORWARD, |w, args, _| match args {
            ["systemctl", "--user", "show", STAGE, "-p", "NRestarts", _] if crash => {
                checks += 1;
                Some(reply(checks.to_string()))
            }
            ["systemctl", "--user", "restart", STAGE] if !crash && w.head == NEW => Some(Output::default()),
            _ => None,
        });
        assert_eq!(w.head, OLD);
        assert!(told.problem.contains(if crash { "falls over again" } else { "is not proven" }));
    }
}

#[test]
fn rollback_keeps_edits_and_the_index_and_restarts_a_unit_that_reloaded_early() {
    let mut w = World::new("backend/actions.py\0backend/stage/web/stage.js");
    put(&w.live.join(ACTIONS), "mine");
    let told = w.inject(&FORWARD, |w, args, _| match args {
        ["systemctl", "--user", "restart", STAGE] if w.head == NEW => {
            w.started.insert(GATEWAY.into(), 1010);
            Some(failed("stage failed"))
        }
        ["git", "diff", .., "-z", "HEAD"] if w.head == NEW => Some(reply(ACTIONS)),
        _ => None,
    });
    assert!(!told.ok && told.problem.ends_with("stage failed"));
    assert_eq!(w.head, OLD);
    assert_eq!(fs::read_to_string(w.live.join(ACTIONS)).unwrap(), "mine");
    assert_eq!(
        w.events,
        ["fetch", "restart velody-stage", "stash", "checkout backend/stage/web/stage.js", "restart velody-stage", "restart velody-gateway"]
    );
}

#[test]
fn signal_deferred_through_move_and_ignored_during_recovery_but_another_checkout_is_never_reset() {
    let mut w = World::new(ACTIONS);
    let told = w.inject(&FORWARD, |w, args, interruptible| {
        if matches!(args, ["git", "merge" | "reset", ..]) {
            assert!(!interruptible);
            w.pending = Some(Signal::SIGTERM);
        }
        None
    });
    assert_eq!((told.problem.as_str(), w.head.as_str(), w.moves.len()), ("interrupted by SIGTERM", OLD, 2));
    let mut w = World::new(ACTIONS);
    let told = w.inject(&FORWARD, |w, args, _| {
        if matches!(args, ["systemctl", "--user", "restart", STAGE]) {
            w.head = LATER.to_owned();
            w.pending = Some(Signal::SIGINT);
        }
        None
    });
    assert!(told.problem.contains("interrupted by SIGINT; the live checkout is left where somebody moved it"));
    assert_eq!((w.head.as_str(), w.moves.len()), (LATER, 1));
}

#[test]
fn a_roll_that_somebody_stopped_proposes_no_repair() {
    for signal in [Signal::SIGHUP, Signal::SIGINT, Signal::SIGTERM] {
        let mut w = World::new(ACTIONS);
        let told = w.inject(&FORWARD, |w, args, _| {
            if matches!(args, ["git", "fetch", ..]) {
                w.pending = Some(signal);
            }
            None
        });
        assert_eq!((told.code(), told.problem.as_str()), (1, format!("interrupted by {signal}").as_str()));
        assert!(!w.state.join("growth.json").exists(), "a stopped roll is proposed for repair");
    }
}

#[test]
fn a_roll_that_lands_withdraws_only_what_it_has_made_untrue() {
    let asked = "서버에 새 버전이 제대로 적용됐는지 확인하지 못했어요. 원인을 찾아서 고쳐 볼까요?";
    let mut w = World::new(ACTIONS);
    let waits = |key: &str, text: &str, about: Option<&str>| {
        let mut one = json!({"key": key, "text": text, "order": "o"});
        if let Some(commit) = about {
            one["about"] = commit.into();
        }
        one
    };
    // From before proposals named their commit: nothing tells whether theirs has landed, unless the same failure names it later.
    let waiting = [
        waits("other", "?", None),
        waits("before", asked, None),
        waits("typo", asked, Some("typo")),
        waits("now", asked, None),
        waits("now", asked, Some(NEW)),
        waits("later", asked, Some(LATER)),
    ];
    let known = json!({"other": 1.0, "before": 1.0, "typo": 1.0, "now": 1.0, "later": 1.0, "decided": 1.0});
    let path = w.state.join("growth.json");
    put(&path, &json!({"known": known, "waiting": waiting, "asked_at": 0.0}).to_string());
    assert!(w.execute(&["--to", "v1.2.3", "--dry"]).ok);
    assert_eq!(read(&path)["waiting"], json!(waiting), "nothing was applied");
    let told = w.inject(&FORWARD, |_, args, _| {
        matches!(args, ["git", "rev-list", "-n1", range] if range.ends_with("..typo")).then(|| failed("unknown revision"))
    });
    assert!(told.ok, "{told:?}");
    let stays = [&waiting[0], &waiting[1], &waiting[2], &waiting[5]];
    assert_eq!(read(&path)["waiting"], json!(stays), "only what is shown to have landed is taken back");
    assert_eq!(read(&path)["known"], json!({"other": 1.0, "before": 1.0, "typo": 1.0, "later": 1.0, "decided": 1.0}));
}

#[test]
fn a_repair_order_names_the_receipt_of_its_own_roll() {
    let mut w = World::new(ACTIONS);
    let told = w.inject(&FORWARD, |_, args, _| matches!(args, ["git", "fetch", ..]).then(|| failed("the remote does not answer")));
    assert!(!told.ok && !told.requested.is_empty(), "{told:?}");
    let order = read(&w.state.join("growth.json"))["waiting"][0]["order"].as_str().unwrap().to_owned();
    let own = w.state.join("rolls").join(format!("{}.json", told.requested));
    assert!(order.contains(&format!("{}에 있어", own.display())), "the order sends him to another roll's receipt: {order}");
    assert_eq!(read(&own)["ok"], json!(false));
}

#[test]
fn a_roll_does_not_wait_for_ever_for_the_proposals() {
    let mut w = World::new(ACTIONS);
    fs::create_dir_all(&w.state).unwrap();
    let held = fs::File::create(w.state.join("growth.lock")).unwrap();
    flock(&held, FlockOperation::LockExclusive).unwrap();
    let (done, ended) = mpsc::sync_channel::<()>(1);
    let let_go = thread::scope(|scope| {
        let holder = scope.spawn(move || {
            let let_go = ended.recv_timeout(Duration::from_secs(20)).is_err();
            drop(held);
            let_go
        });
        assert!(w.execute(&FORWARD).ok);
        done.send(()).unwrap();
        holder.join().unwrap()
    });
    assert!(!let_go, "the roll waited for as long as another one held the lock");
    assert!(!w.state.join("growth.json").exists());
}

#[test]
fn back_refuses_missing_stale_and_consumed_records_and_never_fetches() {
    let mut w = World::new(ACTIONS);
    assert!(w.execute(&BACK).problem.starts_with("no recorded roll"));
    put(&w.state.join("back.json"), &json!({"from": OLD, "to": NEW}).to_string());
    assert!(w.execute(&BACK).problem.starts_with("main is not"));
    put(&w.state.join("back.json"), &json!({"from": OLD, "to": OLD}).to_string());
    assert!(w.execute(&BACK).problem.starts_with("no valid version"));
    assert!(w.events.is_empty() && w.moves.is_empty());
}

#[test]
fn interrupted_back_still_restarts_both_and_consumes_the_record_without_moving_forward() {
    let mut w = World::new(ACTIONS);
    w.undoable();
    w.started.remove(GATEWAY);
    let told = w.inject(&BACK, |w, args, interruptible| {
        if interruptible && matches!(args, ["systemctl", "--user", "restart", GATEWAY]) {
            w.pending = Some(Signal::SIGHUP);
        }
        None
    });
    assert_eq!((told.problem.as_str(), told.requested.as_str(), w.head.as_str()), ("interrupted by SIGHUP", "", OLD));
    assert_eq!(w.events, ["restart velody-stage", "restart velody-gateway", "restart velody-stage", "restart velody-gateway"]);
    assert!(!w.state.join("back.json").exists() && !w.state.join("rolls").exists());
    assert_eq!(read(&w.state.join("roll.json"))["exit"], 1);
}

#[test]
fn dry_preflight_builds_only_the_target_and_writes_neither_builds_nor_receipts() {
    let mut w = World::new(ACTIONS);
    w.native = true;
    let told = w.execute(&["--to", NEW, "--dry"]);
    assert!(told.ok && told.running.is_none());
    assert_eq!((w.events, w.builds, w.removed), (vec!["fetch".to_owned()], vec![NEW.to_owned()], 1));
    assert!(!w.live.join("backend/.native").exists() && !w.state.join("roll.json").exists() && !w.home.path().join("exclude").exists());
}

#[test]
fn failed_build_bad_id_and_broken_existing_build_are_never_published_over() {
    for fault in ["cargo is missing install Rust", "did not give a source ID", "module has a different source ID", "build folder is linked"]
    {
        let mut w = World::new(ACTIONS);
        w.native = true;
        if fault.starts_with("module") {
            put(&w.at(OLD).join(MODULE), "wrong");
            sys::replace_file(&w.at(OLD).join(BRIDGE), 0o755, b"bridge").unwrap();
        } else if fault.contains("linked") {
            fs::create_dir_all(w.live.join("backend/.native")).unwrap();
            symlink(w.home.path(), w.at(OLD)).unwrap();
        }
        let told = w.inject(&FORWARD, |_, args, _| match args {
            ["./tools/native/build.sh"] if fault.contains("cargo") => Some(Output { code: 1, ..reply("cargo is missing\ninstall Rust\n") }),
            ["python3", "backend/velody_native.py"] if fault.contains("did not") => Some(reply("A".repeat(64))),
            _ => None,
        });
        assert!(!told.ok && told.problem.contains(fault), "{fault}: {told:?}");
        assert!(w.moves.is_empty() && !w.at(NEW).exists());
        assert_eq!(w.removed, 1);
        if fault.starts_with("module") {
            assert_eq!(fs::read_to_string(w.at(OLD).join(MODULE)).unwrap(), "wrong");
        }
    }
}

#[test]
fn both_builds_are_proven_again_after_wait_and_only_intact_builds_are_reused() {
    for commit in [OLD, NEW] {
        let mut w = World::new(ACTIONS);
        w.native = true;
        let mut destroyed = false;
        let told = w.inject(&FORWARD, |w, args, _| {
            if !destroyed && w.now.as_secs() >= 10 && matches!(args, ["git", "branch", ..]) {
                fs::remove_file(w.at(commit).join(MODULE)).unwrap();
                destroyed = true;
            }
            None
        });
        assert!(told.problem.contains("a build file is missing"), "{told:?}");
        assert_eq!(w.builds, [OLD, NEW]);
        assert!(w.moves.is_empty());
        assert_eq!(fs::read_to_string(w.home.path().join("exclude")).unwrap(), "/backend/.native/\n");
    }
    let mut w = World::new(ACTIONS);
    w.native = true;
    assert!(w.execute(&FORWARD).ok);
    fs::remove_file(w.at(NEW).join(BRIDGE)).unwrap();
    assert!(w.execute(&BACK).ok);
    assert_eq!((w.head.as_str(), w.builds), (OLD, vec![OLD.to_owned(), NEW.to_owned()]));
}

#[test]
fn ignored_rust_sources_and_staged_loader_hold_even_an_unrelated_release() {
    for file in ["backend/native/velody-bridge/src/local.rs", "backend/native/velody-bridge/src/subrepo/", "backend/velody_native.py"] {
        let mut w = World::new("README.md");
        w.native = true;
        let told = w.inject(&["--to", NEW, "--wait", "0.002"], |_, args, _| match args {
            ["git", "ls-files", "--others", ..] if !file.ends_with(".py") => Some(reply(file)),
            ["git", "diff", "--name-only", "--no-renames", "-z", "--cached", "HEAD", "--", ..] if file.ends_with(".py") => {
                Some(reply(file))
            }
            _ => None,
        });
        assert!(told.problem.ends_with(file) && w.moves.is_empty(), "{file}: {told:?}");
    }
}

#[test]
fn queue_install_is_verified_and_failure_on_removal_reinstates_the_unit() {
    let mut w = World::new(ACTIONS);
    w.schemas.insert(NEW.to_owned(), 2);
    let told = w.execute(&FORWARD);
    assert_eq!(told.running.unwrap()[QUEUE], NEW);
    assert_eq!(w.events, ["fetch", "enable velody-queue", "restart velody-stage", "restart velody-queue", "restart velody-gateway"]);
    assert!(w.installed.is_file());
    w.events.clear();
    w.requested = LATER;
    let told = w.inject(&FORWARD, |w, args, _| match args {
        ["systemctl", "--user", "restart", GATEWAY] if w.head == LATER => Some(failed("gateway failed")),
        _ => None,
    });
    assert_eq!((told.ok, w.head.as_str(), w.installed.is_file()), (false, NEW, true));
    assert_eq!(
        w.events,
        [
            "fetch",
            "stop velody-queue",
            "disable velody-queue",
            "restart velody-stage",
            "restart velody-gateway",
            "restart velody-stage",
            "restart velody-gateway",
            "enable velody-queue",
            "restart velody-queue"
        ]
    );
}

#[test]
fn only_an_untouched_previously_down_queue_can_be_omitted() {
    for touched in [false, true] {
        let mut w = World::new(if touched { "backend/queue/src/lib.rs" } else { ACTIONS });
        w.queued(2, 2);
        w.queue_health = QueueHealth::Down;
        w.started.remove(QUEUE);
        let told = w.inject(&FORWARD, |_, args, _| match args {
            ["systemctl", "--user", "is-enabled", QUEUE] => Some(Output::default()),
            ["systemctl", "--user", "restart", QUEUE] => Some(failed("not available")),
            _ => None,
        });
        if touched {
            assert!(!told.ok && w.head == OLD && told.queue.is_none());
        } else {
            assert_eq!((told.ok, told.queue, told.services), (true, Some("down"), BOTH.to_vec()));
            assert!(!told.running.unwrap().contains_key(QUEUE));
        }
    }
    let mut w = World::new("backend/queue/src/lib.rs");
    w.queued(2, 2);
    w.queue_health = QueueHealth::Degraded;
    let told = w.execute(&FORWARD);
    assert_eq!((told.ok, told.queue, told.services), (true, Some("degraded"), vec![QUEUE]));
}

#[test]
fn back_refuses_a_later_state_of_the_same_job_both_before_and_after_queue_stop() {
    for late in [false, true] {
        let mut w = World::new(ACTIONS);
        w.queued(2, 3);
        w.undoable();
        database(&w.queue.join("backups/pre-migration-01.db"), 2, "succeeded");
        database(&w.queue.join("queue.db"), 3, if late { "succeeded" } else { "cancelled" });
        let told = w.inject(&BACK, |w, args, _| {
            if matches!(args, ["systemctl", "--user", "stop", QUEUE]) {
                database(&w.queue.join("queue.db"), 3, "cancelled");
            }
            None
        });
        assert!(!told.ok && told.problem.contains("would forget 1 job(s); use --back --drop-newer"), "{told:?}");
        assert!(w.moves.is_empty() && w.restores.is_empty() && w.state.join("back.json").exists());
        assert_eq!(w.events, if late { vec!["stop velody-queue", "restart velody-queue"] } else { vec![] });
    }
}

#[test]
fn permitted_back_uses_latest_matching_backup_and_only_reports_the_aside_name() {
    let mut w = World::new(ACTIONS);
    w.native = true;
    w.queued(2, 3);
    w.undoable();
    database(&w.queue.join("backups/pre-migration-01.db"), 2, "succeeded");
    database(&w.queue.join("backups/pre-migration-02.db"), 2, "succeeded");
    database(&w.queue.join("backups/pre-migration-03.db"), 1, "succeeded");
    database(&w.queue.join("queue.db"), 3, "cancelled");
    let told = w.execute(&["--back", "--drop-newer"]);
    assert_eq!((told.ok, told.problem.as_str(), w.head.as_str()), (true, "1 job(s) set aside in aside-1-2-3", OLD));
    assert_eq!(w.restores, ["backups/pre-migration-02.db"]);
    assert_eq!(w.builds, [OLD]);
    assert!(!w.state.join("back.json").exists() && !w.state.join("rolls").exists());
}

#[test]
fn job_appearing_during_stop_reopens_queue_before_waiting_again() {
    let mut w = World::new(ACTIONS);
    w.queued(2, 3);
    let mut first = true;
    let told = w.inject(&FORWARD, |w, args, _| {
        match args {
            ["systemctl", "--user", "stop", QUEUE] if first => {
                first = false;
                database(&w.queue.join("queue.db"), 2, "awaiting_user");
            }
            ["systemctl", "--user", "start", QUEUE] => database(&w.queue.join("queue.db"), 2, "succeeded"),
            _ => {}
        }
        None
    });
    assert!(told.ok, "{told:?}");
    assert_eq!(w.moves, [(NEW.to_owned(), 42)]);
    assert_eq!(
        w.events,
        [
            "fetch",
            "stop velody-queue",
            "start velody-queue",
            "stop velody-queue",
            "restart velody-stage",
            "restart velody-queue",
            "restart velody-gateway"
        ]
    );
}

#[test]
fn migrated_database_with_runnable_jobs_keeps_new_release_only_if_both_core_services_answer() {
    for gateway_dies in [false, true] {
        let mut w = World::new(ACTIONS);
        w.queued(2, 3);
        let told = w.inject(&FORWARD, |w, args, _| {
            if w.head == NEW && matches!(args, ["systemctl", "--user", "restart", GATEWAY]) {
                database(&w.queue.join("queue.db"), 3, "retry_wait");
                if gateway_dies {
                    w.unhealthy = Some(GATEWAY);
                }
                return Some(failed("gateway failed"));
            }
            None
        });
        assert!(!told.ok && w.restores.is_empty());
        if gateway_dies {
            assert_eq!(w.head, OLD);
            assert!(told.problem.contains("left stopped, its jobs kept"));
            assert!(!w.started.contains_key(QUEUE) && !w.state.join("back.json").exists());
        } else {
            assert_eq!(w.head, NEW);
            assert!(told.problem.contains("so the new version stays"));
            assert!(w.started.contains_key(QUEUE));
            assert_eq!(read(&w.state.join("back.json")), json!({"from":OLD,"to":NEW}));
        }
    }
}

#[test]
fn rollback_restores_only_the_backup_created_by_this_migration() {
    for fresh in [false, true] {
        let mut w = World::new(ACTIONS);
        w.queued(2, 3);
        w.native = true;
        database(&w.queue.join("backups/pre-migration-99.db"), 2, "");
        let told = w.inject(&FORWARD, |w, args, _| {
            if w.head == NEW && matches!(args, ["systemctl", "--user", "restart", GATEWAY]) {
                database(&w.queue.join("queue.db"), 3, "succeeded");
                if fresh {
                    database(&w.queue.join("backups/pre-migration-01.db"), 2, "succeeded");
                }
                return Some(failed("gateway failed"));
            }
            None
        });
        assert!(!told.ok && w.head == OLD, "{told:?}");
        if fresh {
            assert_eq!(w.restores, ["backups/pre-migration-01.db"]);
            assert!(told.problem.ends_with("0 job(s) set aside in aside-1-2-3"));
            assert!(w.started.contains_key(QUEUE));
        } else {
            assert!(told.problem.contains("could not restore or restart the old queue"));
            assert!(w.restores.is_empty() && !w.started.contains_key(QUEUE));
        }
    }
}

#[test]
fn a_dry_failure_reports_the_resolved_request_without_recording_a_deployment() {
    for resolved in [NEW, ""] {
        let mut w = World::new(ACTIONS);
        let told = w.inject(&["--to", "v1.2.3", "--dry"], |_, args, _| match args {
            ["git", "fetch", ..] => Some(failed("unavailable")),
            ["git", "rev-parse", "--verify", "--quiet", "--end-of-options", "v1.2.3^{commit}"] => Some(reply(resolved)),
            _ => None,
        });
        assert_eq!(told.code(), 1);
        assert_eq!(told.requested, resolved);
        assert_eq!(told.to, if resolved.is_empty() { "v1.2.3" } else { NEW });
        assert!(told.problem.ends_with("unavailable"));
        assert!(!w.state.join("roll.json").exists() && !w.state.join("rolls").exists() && !w.state.join("growth.json").exists());
    }
}

#[test]
fn a_new_head_or_a_restart_on_a_newer_checkout_invalidates_the_waiting_plan() {
    for restart in [false, true] {
        let mut w = World::new(ACTIONS);
        if restart {
            w.pulled(LATER);
        }
        let told = w.inject(&FORWARD, |w, _, _| {
            if w.now.as_secs() >= 10 {
                if restart {
                    w.started.insert(GATEWAY.into(), 400);
                } else {
                    w.head = LATER.into();
                }
            }
            None
        });
        assert!(!told.ok && told.problem.ends_with("retry with fresh evidence"), "{told:?}");
        assert_eq!(w.head, LATER);
        assert!(w.moves.is_empty());
        assert_eq!(w.events, ["fetch"]);
    }
}

#[test]
fn an_unacknowledged_move_is_recovered_only_when_it_took_effect() {
    for changed in [false, true] {
        let mut w = World::new(ACTIONS);
        let told = w.inject(&FORWARD, |w, args, _| match args {
            ["git", "merge", ..] => {
                if changed {
                    w.move_to(NEW);
                }
                Some(failed("lost acknowledgement"))
            }
            _ => None,
        });
        assert!(!told.ok && told.problem.ends_with("lost acknowledgement"));
        assert_eq!(w.head, OLD);
        assert_eq!(w.moves.len(), if changed { 2 } else { 0 });
        assert!(!w.state.join("back.json").exists());
    }
}

#[test]
fn an_unacknowledged_queue_stop_is_recovered_before_refusing_to_move() {
    let mut w = World::new(ACTIONS);
    w.queued(2, 3);
    let told = w.inject(&FORWARD, |w, args, _| match args {
        ["systemctl", "--user", "stop", QUEUE] => {
            w.started.remove(QUEUE);
            Some(failed("timed out"))
        }
        _ => None,
    });
    assert!(!told.ok && told.problem.ends_with("timed out"));
    assert_eq!(w.events, ["fetch", "stop velody-queue", "restart velody-queue"]);
    assert!(w.started.contains_key(QUEUE) && w.moves.is_empty());
}

#[test]
fn interruption_while_new_queue_starts_stops_it_before_inspecting_the_database() {
    let mut w = World::new(ACTIONS);
    w.queued(2, 3);
    let told = w.inject(&FORWARD, |w, args, _| {
        match args {
            ["systemctl", "--user", "restart", QUEUE] if w.head == NEW => w.pending = Some(Signal::SIGTERM),
            ["git", "reset", "--keep", OLD] if w.started.contains_key(QUEUE) => {
                // Without a second stop the new queue could still migrate after the rollback decision.
                database(&w.queue.join("queue.db"), 3, "running");
            }
            _ => {}
        }
        None
    });
    assert_eq!((told.ok, told.problem.as_str(), w.head.as_str()), (false, "interrupted by SIGTERM", OLD));
    assert!(w.started.contains_key(QUEUE) && w.restores.is_empty());
    assert_eq!(
        w.events,
        [
            "fetch",
            "stop velody-queue",
            "restart velody-stage",
            "restart velody-queue",
            "stop velody-queue",
            "restart velody-stage",
            "stop velody-queue",
            "restart velody-queue"
        ]
    );
}
