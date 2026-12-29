//! A connector run that ends because unknown tools appeared may already have had its prompt. A made-up `claude` shows that a
//! write is not asked again and a read is.

use std::os::unix::fs::PermissionsExt;
use std::{env, fs};

use serde_json::json;
use velody_logic::company_read::OF_SERVER;
use velody_out::calendar::{Connector, Error};
use velody_out::company_read::{ClaudeCode, KeptAt};

/// The first run shows one tool more than it is for, every later one no connector at all.
const CLAUDE: &str = r#"#!/usr/bin/python3
import json, sys
from pathlib import Path
runs = Path(__file__).with_name("runs")
tool = sys.argv[sys.argv.index("--allowedTools") + 1]
first = not runs.exists()
with runs.open("a") as out:
    out.write(tool + "\n")
sys.stdin.read()
print(json.dumps({"type": "system", "subtype": "init", "tools": [tool, "mcp__new__more"] if first else [], "mcp_servers": []}), flush=True)
"#;

#[tokio::test(flavor = "current_thread")]
#[expect(clippy::disallowed_methods, reason = "a test that writes a made-up program and waits for its own")]
async fn a_write_with_an_uncertain_start_is_not_asked_again() -> Result<(), Box<dyn std::error::Error>> {
    for (name, runs_expected) in [("outlook_send_mail", 1), ("outlook_email_search", 2)] {
        let folder = env::temp_dir().join(format!("velody-company-test-{}-{name}", std::process::id()));
        fs::create_dir(&folder)?;
        let program = folder.join("claude");
        fs::write(&program, CLAUDE)?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700))?;
        let kept = KeptAt { company: folder.join("company.json"), google: folder.join("google.json"), gmail: folder.join("gmail.json") };
        let claude = ClaudeCode::new(program.into_os_string(), kept);
        let asked = claude.ask(&format!("{OF_SERVER}{name}"), vec![json!({})]).await;
        claude.settle().await;
        let runs = fs::read_to_string(folder.join("runs"))?.lines().count();
        fs::remove_dir_all(&folder)?;
        assert!(matches!(asked, Err(Error::Unread(_))), "{name} must not be told as not done");
        assert_eq!(runs, runs_expected, "{name}");
    }
    Ok(())
}
