use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::{Value, json};
use velody_queue::store::rules::Now;

const PREFIX: &str = "vqt-regress";
const WAIT: Duration = Duration::from_secs(8);

mod support;
use support::TestDir;

fn until(mut ready: impl FnMut() -> bool) {
    let end = Instant::now().checked_add(WAIT).expect("bounded wait");
    while !ready() {
        assert!(Instant::now() < end, "condition did not become true");
        velody_queue::sys::sleep(Duration::from_millis(15));
    }
}

struct Room(TestDir);

impl Room {
    fn new() -> Self {
        let room = Self(TestDir::new("vqt"));
        fs::create_dir(room.path("home")).unwrap();
        fs::create_dir(room.path("workers")).unwrap();
        room.write("workers/podcast.py", "");
        room.write(
            "test.json",
            &json!({"worker_dir": room.path("workers"), "times": {
                "settle_every": 0.08, "stray_every": 0.08, "stop_escalate": 1, "disk_recheck": 0.1,
            }})
            .to_string(),
        );
        room.executable(
            "systemd-run",
            "#!/bin/sh\necho run >> \"$ROOM/actions\"\nexit 1\n",
        );
        room.executable("systemctl", r#"#!/bin/sh
set -eu
cd "$ROOM"
case " $* " in
    *' list-units '*)
        if [ -f one_scan ] && [ -f "$ONE_UNIT.initial" ]; then touch next_scan; echo '[]'; exit; fi
        if [ -f list_failure ]; then
            rm list_failure
            touch listed_broken
            exit 1
        fi
        if [ -f slow_list ]; then
            touch listing
            for i in $(seq 1 200); do [ -f release ] && break; sleep .02; done
        fi
        if [ -f listing_json ]; then cat listing_json; else echo '[]'; fi ;;
    *' show '*)
        for unit; do
            case "$unit" in
                vqt-regress-*)
                    printf 'Id=%s.service\nLoadState=loaded\nActiveState=active\nControlGroup=\n' "$unit"
                    if [ -f "$unit.scan" ]; then
                        cat "$unit.scan"
                        mv "$unit.scan" "$unit.initial"
                    elif [ -f "$unit.show" ]; then cat "$unit.show"
                    else echo InvocationID=; echo WorkingDirectory=; fi
                    echo ;;
            esac
        done ;;
    *' stop '*) echo "stop ${*##* }" >> actions; [ ! -f reject_stop ] ;;
    *' kill '*) echo "kill ${*##* }" >> actions ;;
    *) exit 1 ;;
esac
"#);
        room
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn write(&self, name: &str, value: &str) {
        velody_queue::sys::write_file(self.path(name), value).unwrap();
    }
    fn executable(&self, name: &str, value: &str) {
        self.write(name, value);
        fs::set_permissions(self.path(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    fn socket(&self) -> PathBuf {
        self.path("velody-queue-test-vqt-regress/disk-full.sock")
    }
    fn db(&self) -> Connection {
        velody_queue::db::connect_default(self.path("home/queue.db")).unwrap()
    }
    fn actions(&self) -> String {
        fs::read_to_string(self.path("actions")).unwrap_or_default()
    }

    fn cmd(&self, run: bool) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_store-drive"));
        // A process group of its own, with every stand-in it starts: they end together.
        c.process_group(0);
        c.arg(self.path("home"))
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.0.display()))
            .env("HOME", self.path("home"))
            .env("ROOM", self.0.as_os_str())
            .env("VELODY_QUEUE_HOME", self.path("home"))
            .env("VELODY_QUEUE_UNIT_PREFIX", PREFIX)
            .env("VELODY_QUEUE_TEST_CONFIG", self.path("test.json"))
            .env("XDG_RUNTIME_DIR", self.0.as_os_str());
        if run {
            c.arg("--run");
        }
        c
    }

    fn driver(&self, run: bool) -> Driver {
        Driver::start(self.cmd(run))
    }

    fn attempt(&self, job: &str) -> (String, PathBuf) {
        let unit = format!("{PREFIX}-{job}-a1");
        let dir = self.path(&format!("home/work/{job}/a1"));
        fs::create_dir_all(&dir).unwrap();
        (unit, dir)
    }
    fn shown(&self, unit: &str, suffix: &str, invocation: &str, dir: &Path) {
        self.write(
            &format!("{unit}.{suffix}"),
            &format!(
                "InvocationID={invocation}\nWorkingDirectory={}\n",
                dir.display()
            ),
        );
    }
    fn listed(&self, units: &[&str]) {
        let list: Vec<_> = units
            .iter()
            .map(|u| json!({"unit": format!("{u}.service")}))
            .collect();
        self.write("listing_json", &json!(list).to_string());
    }
}

struct Driver {
    child: Child,
    send: Option<ChildStdin>,
    replies: Receiver<Value>,
    /// Said, or dropped, once the driver's stdout is closed: nothing of it writes any more.
    closed: Receiver<()>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Driver {
    fn start(mut cmd: Command) -> Self {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = velody_queue::sys::spawn(&mut cmd).unwrap();
        let (tx, replies) = mpsc::sync_channel(256);
        let (said, closed) = mpsc::sync_channel(1);
        let out = BufReader::new(child.stdout.take().unwrap());
        let reader = velody_queue::sys::thread("driver-out", move || {
            for line in out.lines() {
                let value = serde_json::from_str(&line.unwrap()).unwrap();
                if tx.send(value).is_err() {
                    break;
                }
            }
            match said.send(()) {
                Ok(()) | Err(_) => {}
            }
        })
        .unwrap();
        let send = child.stdin.take();
        Self {
            child,
            send,
            replies,
            closed,
            reader: Some(reader),
        }
    }
    fn finish(mut self) {
        drop(self.send.take());
        assert!(self.child.wait().unwrap().success());
    }
    fn read(&self) -> Value {
        self.replies.recv_timeout(WAIT).expect("driver reply")
    }
    fn ask(&mut self, v: Value) -> Value {
        writeln!(self.send.as_mut().unwrap(), "{v}").unwrap();
        self.read()
    }
    fn admit(&mut self, name: &str) -> String {
        self.ask(json!({"cmd":"admit", "key":name, "order":{"kind":"podcast", "gpu":0, "match_key":name}}))["id"].as_str().unwrap().into()
    }
    fn apply(&mut self, job: &str, event: &str, args: Value, version: i64) {
        let r = self.ask(json!({"cmd":"apply","id":job,"v":version,"event":event,"args":args}));
        assert_eq!(r["ok"], true, "{r}");
    }
    fn counters(&mut self) -> Value {
        self.ask(json!({"cmd":"counters"}))
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        drop(self.send.take());
        // The driver and every stand-in it started are one process group: they end
        // together, before the room's folder goes, so that none writes into it.
        let group = format!("-{}", self.child.id());
        let mut kill = Command::new("/usr/bin/kill");
        kill.args(["-s", "KILL", "--", &group]);
        drop(velody_queue::sys::status(&mut kill));
        drop(self.child.wait());
        // The reply thread ends when the driver's stdout is closed.
        let closed = self.closed.recv_timeout(WAIT);
        assert!(
            matches!(closed, Ok(()) | Err(RecvTimeoutError::Disconnected)),
            "the driver's pipes are closed"
        );
        if let Some(reader) = self.reader.take() {
            drop(reader.join());
        }
    }
}

fn age(room: &Room, deadline: &str) {
    room.db()
        .execute("UPDATE jobs SET age_deadline = ?1", [deadline])
        .unwrap();
}

#[test]
fn deadline_can_pass_while_systemd_answers() {
    let room = Room::new();
    let mut door = room.driver(false);
    door.read();
    let job = door.admit("age");
    drop(door);
    age(&room, &Now::take().after(2));
    room.write("slow_list", "");
    let mut svc = room.driver(true);
    svc.read();
    until(|| room.path("listing").exists());
    velody_queue::sys::sleep(Duration::from_secs(2));
    room.write("release", "");
    until(|| svc.ask(json!({"cmd":"get", "id":job}))["job"]["state"] == "expired");
    assert!(!room.actions().contains("run"));
}

#[test]
fn replacement_between_scan_and_send_gets_neither_stop_nor_kill() {
    for (change_dir, overdue) in [(true, false), (false, false), (true, true), (false, true)] {
        let room = Room::new();
        let (unit, dir) = room.attempt(&format!("q-{}", "ab".repeat(16)));
        room.listed(&[&unit]);
        room.shown(&unit, "show", "first", &dir);
        if overdue {
            let svc = room.driver(true);
            svc.read();
            until(|| room.actions().starts_with("stop "));
            // An accepted stop is kept in memory in this process. Arm the replacement
            // after its stop, before the next escalation, without allowing a new pass.
            room.write("slow_list", "");
            until(|| room.path("listing").exists());
            room.db()
                .execute(
                    "UPDATE stray_limits SET due_at = '2000-01-01T00:00:00Z'",
                    [],
                )
                .unwrap();
            fs::remove_file(room.path("actions")).unwrap();
            room.shown(&unit, "scan", "first", &dir);
            if change_dir {
                room.shown(&unit, "show", "first", &room.path("other"));
            } else {
                room.shown(&unit, "show", "second", &dir);
            }
            velody_queue::sys::sleep(Duration::from_millis(1100));
            room.write("release", "");
            until(|| room.path(&format!("{unit}.initial")).exists());
            velody_queue::sys::sleep(Duration::from_millis(300));
            assert!(!room.actions().contains("kill "), "{}", room.actions());
            if change_dir {
                assert!(room.actions().is_empty());
            }
            continue;
        }
        room.shown(&unit, "scan", "first", &dir);
        if change_dir {
            room.shown(&unit, "show", "first", &room.path("other"));
        } else {
            room.shown(&unit, "show", "second", &dir);
        }
        room.write("one_scan", "");
        let mut cmd = room.cmd(true);
        cmd.env("ONE_UNIT", &unit);
        let svc = Driver::start(cmd);
        svc.read();
        until(|| room.path(&format!("{unit}.initial")).exists());
        until(|| room.path("next_scan").exists());
        assert!(room.actions().is_empty(), "{}", room.actions());
    }
}

#[test]
fn failed_stops_do_not_authorize_kill() {
    let room = Room::new();
    room.write("reject_stop", "");
    let (unit, dir) = room.attempt(&format!("q-{}", "cd".repeat(16)));
    room.shown(&unit, "show", "stray", &dir);
    room.listed(&[&unit]);
    let svc = room.driver(true);
    svc.read();
    until(|| room.actions().lines().count() >= 2);
    room.db()
        .execute(
            "UPDATE stray_limits SET due_at = '2000-01-01T00:00:00Z'",
            [],
        )
        .unwrap();
    velody_queue::sys::sleep(Duration::from_millis(1300));
    assert!(!room.actions().contains("kill "));
    fs::remove_file(room.path("reject_stop")).unwrap();
    until(|| room.actions().contains("kill "));
}

#[test]
fn a_new_invocation_does_not_inherit_the_previous_stop() {
    let room = Room::new();
    room.write(
        "test.json",
        &json!({"worker_dir": room.path("workers"), "times": {
            "settle_every": 0.08, "stop_escalate": 30,
        }})
        .to_string(),
    );
    let (unit, dir) = room.attempt(&format!("q-{}", "de".repeat(16)));
    room.shown(&unit, "show", "first", &dir);
    room.listed(&[&unit]);
    let svc = room.driver(true);
    svc.read();
    until(|| room.actions().lines().count() == 1);
    room.shown(&unit, "show", "second", &dir);
    until(|| room.actions().lines().count() == 2);
    assert!(room.actions().lines().all(|line| line.starts_with("stop ")));
}

#[test]
fn an_idle_listing_failure_does_not_postpone_the_next_scan() {
    let room = Room::new();
    room.write(
        "test.json",
        &json!({"worker_dir": room.path("workers"), "times": {
            "settle_every": 0.08, "stray_every": 30.0,
        }})
        .to_string(),
    );
    room.write("list_failure", "");
    let (unit, dir) = room.attempt(&format!("q-{}", "ef".repeat(16)));
    room.shown(&unit, "show", "stray", &dir);
    room.listed(&[&unit]);
    let svc = room.driver(true);
    svc.read();
    until(|| room.path("listed_broken").exists());
    until(|| room.actions().starts_with("stop "));
}

#[test]
fn store_drive_run_never_copies_a_degraded_database() {
    let room = Room::new();
    let con = velody_queue::db::connect_default(room.path("home/queue.db")).unwrap();
    con.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO meta VALUES ('order_no', '0');
         INSERT INTO meta VALUES ('gap_seq', '0');
         PRAGMA user_version = 2;",
    )
    .unwrap();
    drop(con);
    let svc = room.driver(true);
    let opened = svc.read();
    assert_eq!(opened["opened"], "degraded");
    velody_queue::sys::sleep(Duration::from_millis(300));
    let names: Vec<_> = fs::read_dir(room.path("home/backups"))
        .map(|it| it.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(
        names.is_empty(),
        "a degraded database was copied: {names:?}"
    );
}

fn fault_library(room: &Room) -> PathBuf {
    room.write(
        "fault.c",
        r#"
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

static int armed(void) {
    const char *file = getenv("FULL_SWITCH");
    return file && access(file, F_OK) == 0;
}

static int fail_open(const char *name, int flags) {
    if (!(flags & O_CREAT) || !armed()) return 0;
    const char *leaf = strrchr(name, '/');
    leaf = leaf ? leaf + 1 : name;
    const char *target = getenv("FULL_TARGET");
    if (!target || strcmp(target, "socket") == 0) return 0;
    if (strcmp(leaf, target) && strcmp(leaf, "probe-open")) return 0;
    errno = ENOSPC;
    return 1;
}

#define WRAP(fn) \
int fn(const char *name, int flags, ...) { \
    int (*real)(const char *, int, ...) = dlsym(RTLD_NEXT, #fn); \
    if (fail_open(name, flags)) return -1; \
    if (!(flags & O_CREAT)) return real(name, flags); \
    va_list ap; va_start(ap, flags); \
    int mode = va_arg(ap, int); va_end(ap); \
    return real(name, flags, mode); \
}
WRAP(open)
WRAP(open64)

#define WRITE(fn, offset) \
ssize_t fn(int fd, const void *buf, size_t count, offset where) { \
    ssize_t (*real)(int, const void *, size_t, offset) = dlsym(RTLD_NEXT, #fn); \
    if (armed() && strcmp(getenv("FULL_TARGET"), "write") == 0) { \
        char link[64], path[4096]; \
        snprintf(link, sizeof link, "/proc/self/fd/%d", fd); \
        ssize_t n = readlink(link, path, sizeof path - 1); \
        if (n >= 0) { \
            path[n] = '\0'; \
            const char *leaf = strrchr(path, '/'); \
            if (leaf && strcmp(leaf, "/queue.db-wal") == 0) { errno = ENOSPC; return -1; } \
        } \
    } \
    return real(fd, buf, count, where); \
}
WRITE(pwrite, off_t)
WRITE(pwrite64, off64_t)

int bind(int fd, const struct sockaddr *addr, socklen_t len) {
    int (*real)(int, const struct sockaddr *, socklen_t) = dlsym(RTLD_NEXT, "bind");
    if (addr->sa_family == AF_UNIX && armed() && strcmp(getenv("FULL_TARGET"), "socket") == 0) {
        errno = ENOSPC;
        return -1;
    }
    return real(fd, addr, len);
}
"#,
    );
    let library = room.path("fault.so");
    let mut cc = Command::new("cc");
    cc.args(["-shared", "-fPIC"])
        .arg(room.path("fault.c"))
        .arg("-o")
        .arg(&library);
    assert!(velody_queue::sys::status(&mut cc).unwrap().success());
    library
}

#[test]
fn wal_and_shm_creation_full_at_start_recover_in_the_running_door() {
    let room = Room::new();
    let library = fault_library(&room);
    for target in ["queue.db-wal", "queue.db-shm"] {
        let door = room.driver(false);
        door.read();
        door.finish();
        room.write("full", "");
        let mut cmd = room.cmd(true);
        cmd.env("LD_PRELOAD", &library)
            .env("FULL_SWITCH", room.path("full"))
            .env("FULL_TARGET", target);
        let mut svc = Driver::start(cmd);
        assert_eq!(svc.read()["reason"], "disk_full", "{target}");
        assert_eq!(svc.counters()["code"], "degraded");
        fs::remove_file(room.path("full")).unwrap();
        until(|| svc.counters()["ok"] == true);
    }
}

#[test]
fn a_failed_write_freezes_the_running_door_until_recovery() {
    let room = Room::new();
    let mut cmd = room.cmd(true);
    cmd.env("LD_PRELOAD", fault_library(&room))
        .env("FULL_SWITCH", room.path("full"))
        .env("FULL_TARGET", "write");
    let mut svc = Driver::start(cmd);
    assert_eq!(svc.read()["opened"], "ready");
    room.write("full", "");
    let reply = svc.ask(json!({"cmd":"admit", "key":"full", "order":{
        "kind":"podcast", "gpu":0, "match_key":"disk-full"
    }}));
    assert_eq!(reply["code"], "disk_full");
    assert_eq!(svc.counters()["code"], "degraded");
    fs::remove_file(room.path("full")).unwrap();
    until(|| svc.counters()["ok"] == true);
    assert_eq!(svc.counters()["unfinished"], 0);
}

#[test]
fn runtime_socket_full_at_start_and_unlinked_during_degrade_is_rebound() {
    let room = Room::new();
    let library = fault_library(&room);
    room.write("full", "");
    let mut cmd = room.cmd(true);
    cmd.env("LD_PRELOAD", library)
        .env("FULL_SWITCH", room.path("full"))
        .env("FULL_TARGET", "socket");
    let mut svc = Driver::start(cmd);
    svc.read();
    // The startup reply can arrive before the scheduler thread tries to bind.
    let end = Instant::now() + Duration::from_secs(2);
    let mut counters = svc.counters();
    while counters["code"] != "degraded" && Instant::now() < end {
        velody_queue::sys::sleep(Duration::from_millis(15));
        counters = svc.counters();
    }
    assert_eq!(
        counters["code"], "degraded",
        "runtime socket bind ENOSPC must degrade the queue"
    );
    fs::remove_file(room.path("full")).unwrap();
    until(|| svc.counters()["ok"] == true);
    let sender = std::os::unix::net::UnixDatagram::unbound().unwrap();
    // Keep the next recovery from completing before the old socket is unlinked.
    room.write("full", "");
    sender.send_to(b"disk_full", room.socket()).unwrap();
    until(|| svc.counters()["code"] == "degraded");
    fs::remove_file(room.socket()).unwrap();
    fs::remove_file(room.path("full")).unwrap();
    until(|| svc.counters()["ok"] == true);
    sender.send_to(b"disk_full", room.socket()).unwrap();
    until(|| svc.counters()["code"] == "degraded");
}

#[test]
fn database_without_read_permission_or_with_a_directory_in_its_place_exits_two() {
    for directory in [false, true] {
        let room = Room::new();
        let path = room.path("home/queue.db");
        if directory {
            fs::create_dir(path).unwrap();
        } else {
            velody_queue::sys::write_file(&path, "made up").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        }
        let mut cmd = room.cmd(true);
        cmd.stdin(Stdio::null());
        let output = velody_queue::sys::output(&mut cmd).unwrap();
        assert_eq!(output.status.code(), Some(2));
    }
}

#[test]
fn a_fenced_late_unit_blocks_through_its_grace_period() {
    let room = Room::new();
    let mut door = room.driver(false);
    door.read();
    let job = door.admit("fenced");
    door.apply(&job, "start", json!({"resource":"gpu0"}), 1);
    door.apply(&job, "never_ran", json!({"attempt":1}), 2);
    drop(door);
    let (unit, dir) = room.attempt(&job);
    velody_queue::sys::write_file(dir.join("claim"), "revoked\n").unwrap();
    room.shown(&unit, "show", "fenced-invocation", &dir);
    room.listed(&[&unit]);
    let svc = room.driver(true);
    svc.read();
    until(|| {
        room.db()
            .query_row("SELECT count(*) FROM stray_limits", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
            == 1
    });
    velody_queue::sys::sleep(Duration::from_millis(250));
    assert!(room.actions().is_empty(), "{}", room.actions());
    until(|| room.actions().starts_with("stop "));
    assert!(
        !room.actions().contains("run"),
        "the stray still holds its GPU"
    );
}
