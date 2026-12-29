//! The journal is asked as `growth.journal` asks it: a made-up `journalctl` says what it was given. This test runs itself as a child
//! that finds it on its `PATH`.

use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::{env, fs};

const CHILD: &str = "VELODY_TEST_JOURNAL";

#[test]
#[expect(clippy::disallowed_methods, reason = "a test that writes a made-up program and waits for its own")]
fn the_journal_of_a_service_is_read_line_by_line() -> Result<(), Box<dyn std::error::Error>> {
    if env::var_os(CHILD).is_some() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let lines = runtime.block_on(velody_out::journal::lines("velody-stage", "yesterday"))?;
        assert_eq!(lines, ["--user -u velody-stage.service --since yesterday -o cat --no-pager", "one", "tw\u{fffd}"]);
        return Ok(());
    }
    let folder = env::temp_dir().join(format!("velody-journal-{}", std::process::id()));
    fs::create_dir(&folder)?;
    let program = folder.join("journalctl");
    fs::write(&program, "#!/bin/sh\necho \"$*\"\nprintf 'one\\r\\ntw\\377\\n'\n")?;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700))?;
    let child = Command::new(env::current_exe()?)
        .args(["--exact", "the_journal_of_a_service_is_read_line_by_line"])
        .env(CHILD, "1")
        .env("PATH", format!("{}:/usr/bin:/bin", folder.display()))
        .output();
    fs::remove_dir_all(&folder)?;
    let child = child?;
    assert!(child.status.success(), "{}", String::from_utf8_lossy(&child.stdout));
    Ok(())
}
