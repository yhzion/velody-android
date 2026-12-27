//! `velody-queue claim|exit-record` as a unit runs it (design 4.2, 4.6), without a unit.

use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

mod support;
use support::TestDir;

/// The exit status of one helper in the attempt folder `dir`, under the helper faults.
fn helper(dir: &Path, mode: &str, faults: &str) -> Option<i32> {
    let config = dir.join("test.json");
    velody_queue::sys::write_file(&config, format!(r#"{{"helper_faults": {faults}}}"#))
        .expect("config");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_velody-queue"));
    cmd.arg(mode)
        .arg(dir)
        .env("INVOCATION_ID", "inv-made-up")
        .env("VELODY_QUEUE_TEST_CONFIG", &config)
        .env("VELODY_QUEUE_HOME", dir)
        .env("VELODY_QUEUE_UNIT_PREFIX", "vqt-helpers")
        .env("VELODY_QUEUE_RUNTIME_DIR", dir);
    velody_queue::sys::status(&mut cmd)
        .expect("the helper runs")
        .code()
}

#[test]
fn a_full_disk_is_said_by_both_helpers_and_a_record_wakes() {
    let dir = TestDir::new("velody-queue-helpers");
    let socket = UnixDatagram::bind(dir.join("disk-full.sock")).expect("socket");
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    let said = || {
        let mut message = [0; 64];
        let length = socket.recv(&mut message).expect("a datagram");
        String::from_utf8_lossy(&message[..length]).into_owned()
    };

    let full = r#"{"claim": "enospc"}"#;
    assert_eq!(
        helper(&dir, "claim", full),
        Some(1),
        "the command must not run"
    );
    assert_eq!(said(), "disk_full");
    assert!(!dir.join("claim").exists());

    assert_eq!(helper(&dir, "claim", "{}"), Some(0));
    let full = r#"{"exit_record": "enospc"}"#;
    assert_eq!(helper(&dir, "exit-record", full), Some(1));
    assert_eq!(said(), "disk_full");
    assert!(!dir.join("exit.json").exists());

    assert_eq!(helper(&dir, "exit-record", "{}"), Some(0));
    assert_eq!(said(), "exit");
    assert!(dir.join("exit.json").is_file());
}
