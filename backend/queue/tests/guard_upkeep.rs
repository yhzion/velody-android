use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use velody_queue::{backup, db, sys};

mod support;
use support::TestDir;

#[tokio::test]
async fn store_drive_never_publishes_a_copy_of_an_invalid_store() {
    let room = TestDir::new("vqt-copy");
    let home = room.join("home");
    fs::create_dir(&home).unwrap();
    let conn = db::connect_default(home.join("queue.db")).unwrap();
    // SQLite can copy this file, but a v2 store with none of its job tables is corrupt.
    conn.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO meta VALUES ('order_no', '0'), ('gap_seq', '0');
         PRAGMA user_version = 2;",
    )
    .unwrap();
    drop(conn);

    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_store-drive"));
    command
        .arg(&home)
        .arg("--run")
        .env_clear()
        .env("VELODY_QUEUE_HOME", &home)
        .env("VELODY_QUEUE_UNIT_PREFIX", "vqt-copy")
        .env("XDG_RUNTIME_DIR", room.as_ref())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(4), sys::tokio_output(&mut command))
        .await
        .unwrap()
        .unwrap();
    assert!(output.status.success());
    let opened: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(opened["opened"], "degraded");
    let entries = fs::read_dir(home.join("backups")).unwrap().count();
    assert_eq!(
        entries, 0,
        "store-drive does not publish a copy of a corrupt store"
    );
}

#[test]
fn a_runtime_backup_link_does_not_send_copies_outside_home() {
    let room = TestDir::new("vqt-copy-link");
    let home = room.join("home");
    let outside = room.join("outside");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&outside).unwrap();
    let storage = db::prepare_storage(&home).unwrap();
    let database = db::open_database(&storage.db_path, &storage.backups_dir).unwrap();
    drop(database);
    fs::remove_dir(&storage.backups_dir).unwrap();
    symlink(&outside, &storage.backups_dir).unwrap();

    let refused = backup::check(&storage.db_path, &storage.backups_dir, || true, |_| {}).is_err();
    assert_eq!(
        (refused, fs::read_dir(&outside).unwrap().count()),
        (true, 0),
        "a backup directory link is refused without writing to its target"
    );
}

/// A stand-in program on the driver's PATH, for its owner alone.
fn stand_in(file: &Path, script: &str) {
    sys::write_file(file, script).unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o700)).unwrap();
}

/// The driver and every stand-in it starts are one process group: they end together,
/// also when the test fails on purpose.
struct DriverGroup(u32);

impl Drop for DriverGroup {
    fn drop(&mut self) {
        let mut kill = std::process::Command::new("/usr/bin/kill");
        kill.args(["-s", "KILL", "--", &format!("-{}", self.0)])
            .stderr(Stdio::null());
        drop(sys::status(&mut kill));
    }
}

/// `/proc/<pid>/stat` says the launcher is a zombie or is gone.
fn launcher_gone(stat: &Path) -> bool {
    match fs::read_to_string(stat) {
        // The command in parentheses may hold spaces; the state is the next field.
        Ok(text) => text
            .rsplit_once(") ")
            .expect("stat fields")
            .1
            .starts_with('Z'),
        Err(error) if error.kind() == ErrorKind::NotFound => true,
        Err(error) => panic!("read {}: {error}", stat.display()),
    }
}

#[tokio::test]
async fn sigterm_ends_store_drive_and_its_launcher_client() {
    let launch_wait = Duration::from_secs(5);
    let end_bound = Duration::from_secs(3);
    let tick = Duration::from_millis(15);
    let room = TestDir::new("vqt-term");
    let home = room.join("home");
    let workers = room.join("workers");
    let config = room.join("test.json");
    let pid_file = room.join("launcher.pid");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&workers).unwrap();
    sys::write_file(workers.join("podcast.py"), "").unwrap();
    sys::write_file(
        &config,
        json!({"worker_dir": workers, "times": {"settle_every": 0.08, "launch_limit": 60}})
            .to_string(),
    )
    .unwrap();
    stand_in(&room.join("systemctl"), "#!/bin/sh\nprintf '[]\\n'\n");
    // The launcher writes its own pid, then never ends: the launch stays under way.
    stand_in(
        &room.join("systemd-run"),
        r#"#!/bin/sh
printf '%s\n' "$$" > "$LAUNCHER_PID_FILE" || exit 1
exec /usr/bin/sleep infinity
"#,
    );

    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_store-drive"));
    command
        .arg(&home)
        .arg("--run")
        .env_clear()
        .env("PATH", room.as_ref())
        .env("LAUNCHER_PID_FILE", &pid_file)
        .env("VELODY_QUEUE_HOME", &home)
        .env("VELODY_QUEUE_UNIT_PREFIX", "vqt-term")
        .env("VELODY_QUEUE_TEST_CONFIG", &config)
        .env("XDG_RUNTIME_DIR", room.as_ref())
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = sys::tokio_spawn(&mut command).unwrap();
    let group = DriverGroup(child.id().unwrap());
    // Held here, not by the child: `wait` closes a child's own stdin, and the door must
    // stay open so that only the signal ends the driver.
    let mut stdin = child.stdin.take().unwrap();
    let order = json!({"kind": "podcast", "gpu": 0, "match_key": "term"});
    let admit = json!({"cmd": "admit", "key": "term", "order": order});
    let line = format!("{admit}\n");
    let pid = tokio::time::timeout(launch_wait, async {
        stdin.write_all(line.as_bytes()).await.unwrap();
        while child.try_wait().unwrap().is_none() {
            if let Ok(text) = fs::read_to_string(&pid_file)
                && let Some(pid) = text.strip_suffix('\n')
            {
                return Some(pid.parse::<u32>().unwrap());
            }
            tokio::time::sleep(tick).await;
        }
        None
    })
    .await
    .expect("the launcher is called within the bound")
    .expect("the driver stays up while its launch is under way");
    let stat = PathBuf::from(format!("/proc/{pid}/stat"));
    assert!(!launcher_gone(&stat));

    let mut term = std::process::Command::new("/usr/bin/kill");
    term.args(["-s", "TERM", "--", &group.0.to_string()]);
    assert!(sys::status(&mut term).unwrap().success());
    let status = tokio::time::timeout(end_bound, child.wait())
        .await
        .expect("the driver leaves within the bound")
        .unwrap();
    assert_eq!(
        status.code(),
        Some(0),
        "store-drive exits zero on SIGTERM with stdin open"
    );

    let gone = tokio::time::timeout(end_bound, async {
        while !launcher_gone(&stat) {
            tokio::time::sleep(tick).await;
        }
    })
    .await;
    assert_eq!(
        gone.ok(),
        Some(()),
        "SIGTERM ends the outstanding launcher client"
    );
}
