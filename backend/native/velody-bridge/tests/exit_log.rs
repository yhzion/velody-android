//! A start that fails ends at once; its reason must be in the journal all the same.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};
use std::time::Duration;

/// Starts the bridge with an error pipe that is full until it is read, a moment later: what a program
/// that does not wait for its logger says is then lost every time.
#[expect(clippy::disallowed_methods, clippy::expect_used, reason = "a test waits for the program it starts, and ends when there is none")]
fn ended(before: &str, args: &[&OsStr]) -> (Option<i32>, String) {
    // 64 KiB fill a pipe.
    let script = format!(r#"head -c 65536 /dev/zero >&2; {before} exec "$0" "$@""#);
    let mut shell = Command::new("/bin/sh");
    shell.arg("-c").arg(script).arg(env!("CARGO_BIN_EXE_velody-bridge")).args(args);
    let child = shell.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().expect("start the bridge");
    // Within the 200 ms the bridge gives its logger.
    std::thread::sleep(Duration::from_millis(100));
    let done = child.wait_with_output().expect("wait for the bridge");
    let said = String::from_utf8_lossy(&done.stderr).trim_start_matches('\0').to_owned();
    (done.status.code(), said)
}

#[test]
fn a_start_that_fails_says_why() {
    // The port is held here, so no start can bind it.
    let held = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = held.local_addr().expect("address").port().to_string();
    let (code, said) = ended("", &["127.0.0.1".as_ref(), port.as_ref()]);
    assert!(code == Some(1) && said.contains("in use"), "ended with {code:?}: {said:?}");
}

#[test]
fn a_panic_keeps_its_code_and_says_why() {
    // An argument that is no text is a panic of the standard library's `args`.
    let (code, said) = ended("", &[OsStr::from_bytes(b"\xff")]);
    assert!(code == Some(101) && said.contains("panicked"), "ended with {code:?}: {said:?}");
}

#[test]
fn a_start_without_a_runtime_says_why() {
    // With five descriptors the logger has its two and the runtime gets none.
    let (code, said) = ended("exec 3>&- 4>&-; ulimit -n 5;", &["127.0.0.1".as_ref(), "0".as_ref()]);
    assert!(code == Some(1) && said.contains("no runtime"), "ended with {code:?}: {said:?}");
}
