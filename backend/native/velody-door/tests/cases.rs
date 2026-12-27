//! Every ported part answers its kept cases as before, and every function that is named as ported has cases.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, io};

fn files() -> io::Result<Vec<PathBuf>> {
    let mut all: Vec<_> = fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("cases"))?
        .map(|one| one.map(|one| one.path()))
        .collect::<Result<_, _>>()?;
    all.sort();
    Ok(all)
}

#[test]
#[expect(clippy::disallowed_methods, reason = "a test that waits for its own program")]
fn guard_every_kept_case_is_answered_as_before() -> io::Result<()> {
    let done = Command::new(env!("CARGO_BIN_EXE_velody-door")).arg("--check").args(files()?).output()?;
    assert!(
        done.status.success(),
        "{}{}\nIs the change meant? Then `cargo run -p velody-door -- --renew FILE`, and look at the difference.",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    Ok(())
}

#[test]
fn guard_every_ported_function_has_kept_cases() -> io::Result<()> {
    let mut asked = BTreeSet::new();
    for file in files()? {
        for line in fs::read_to_string(file)?.lines() {
            let case: serde_json::Value = serde_json::from_str(line)?;
            asked.insert(case["call"].as_str().unwrap_or_default().to_owned());
        }
    }
    let ported = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../ported.toml"))?;
    let mut part = "";
    let mut through = false;
    let mut left = Vec::new();
    for line in ported.lines() {
        if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            part = name;
            through = false;
        } else if let Some(call) = line.strip_prefix("through = \"").and_then(|rest| rest.split_once('"')) {
            through = asked.contains(&format!("{part}.{}", call.0));
        } else if let Some(list) = line.strip_prefix("functions = ") {
            let names: Vec<String> = serde_json::from_str(list)?;
            // What is only for the module itself is asked through the others.
            left.extend(
                names
                    .into_iter()
                    .filter(|name| !name.starts_with('_') && !name.contains("._"))
                    .map(|name| format!("{part}.{name}"))
                    .filter(|call| !through && !asked.contains(call)),
            );
        }
    }
    assert!(left.is_empty(), "ported, but no case asks them: {left:?}");
    Ok(())
}
