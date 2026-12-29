//! Every function that `ported.toml` names under `outside` is entered by a kept case (`cases/SLICE.jsonl`), so that the replay of
//! `tools/native/world/check.py` guards it. `reaches` of a case was taken from the Python when the case was recorded.
//! `tools/native/world/not_yet.json` names the parts and functions whose cases are not in the repository yet; it only shrinks.
use serde::Deserialize;
use std::collections::BTreeSet;
use std::{fs, io, path::Path};

/// The most a slice's cases weigh, and the longest the calls of its recording may take together: CI replays every slice, 48 worlds
/// side by side, and has to stay under three minutes. `record.py` fills less.
const BYTES: u64 = 400_000;
const WAITS_S: f64 = 200.0;

#[derive(Deserialize)]
struct Part {
    #[serde(default)]
    outside: Vec<String>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    reaches: Vec<String>,
    #[serde(default)]
    calls: Vec<serde_json::Value>,
    want: serde_json::Value,
}

/// The functions under `outside` that no case enters and that `not_yet` does not name. A name in `not_yet` that `ported.toml` does
/// not know, or whose functions a case already enters, is a fault too.
fn missing(ported: &str, not_yet: &[String], cases: &[Case]) -> io::Result<BTreeSet<String>> {
    let parts: std::collections::BTreeMap<String, Part> = toml::from_str(ported).map_err(io::Error::other)?;
    let mut missing: BTreeSet<String> =
        parts.into_iter().flat_map(|(part, entry)| entry.outside.into_iter().map(move |name| format!("{part}.{name}"))).collect();
    if missing.is_empty() {
        return Err(io::Error::other("ported.toml names nothing under outside"));
    }
    let mut deferred = BTreeSet::new();
    for name in not_yet {
        let of = |function: &&String| function.as_str() == name || function.split_once('.').is_some_and(|(part, _)| part == name);
        let named: Vec<String> = missing.iter().filter(of).cloned().collect();
        if named.is_empty() {
            return Err(io::Error::other(format!("not_yet.json names {name}, which ported.toml does not have under outside")));
        }
        deferred.extend(named);
    }
    for case in cases {
        if case.want.get("results").is_none() {
            return Err(io::Error::other(format!("{}: a case without what was done", case.name)));
        }
        for function in &case.reaches {
            missing.remove(function);
        }
    }
    if let Some(function) = deferred.iter().find(|function| !missing.contains(*function)) {
        return Err(io::Error::other(format!("{function} has a kept case: take it out of not_yet.json")));
    }
    missing.retain(|function| !deferred.contains(function));
    Ok(missing)
}

#[test]
fn guard_every_function_that_reaches_outside_has_a_kept_case() -> io::Result<()> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut cases = Vec::new();
    for file in fs::read_dir(folder.join("cases"))? {
        let file = file?.path();
        let weighs = fs::metadata(&file)?.len();
        assert!(weighs < BYTES, "{}: {weighs} bytes, more than a slice may keep", file.display());
        let mut waits = 0.0;
        // What several cases share stands on a line of its own.
        for line in fs::read_to_string(&file)?.lines().filter(|line| !line.starts_with("{\"shared\":")) {
            let case: Case = serde_json::from_str(line).map_err(|why| io::Error::other(format!("{}: {why}", file.display())))?;
            // A "jump" moves the clock: the time it seems to have taken is none.
            let jumps = case.calls.iter().map(|call| call.get("call").and_then(serde_json::Value::as_str) == Some("jump"));
            waits += case
                .want
                .get("took")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
                .zip(jumps.chain(std::iter::repeat(false)))
                .filter_map(|(took, jump)| if jump { None } else { took.as_f64() })
                .sum::<f64>();
            cases.push(case);
        }
        assert!(waits <= WAITS_S, "{}: its calls take {waits:.0} s, more than a slice may", file.display());
    }
    let not_yet: Vec<String> =
        serde_json::from_str(&fs::read_to_string(folder.join("../../../tools/native/world/not_yet.json"))?).map_err(io::Error::other)?;
    let missing = missing(&fs::read_to_string(folder.join("../ported.toml"))?, &not_yet, &cases)?;
    assert!(missing.is_empty(), "outside, but no kept case enters them (`tools/native/world/check.py --record`): {missing:?}");
    Ok(())
}

#[test]
fn a_function_no_case_enters_is_named_and_an_empty_inventory_does_not_pass() -> io::Result<()> {
    let case =
        Case { name: "one".into(), reaches: vec!["weather.look".into()], calls: Vec::new(), want: serde_json::json!({"results": []}) };
    let ported = "[weather]\noutside = ['look', 'air']";
    let left = missing(ported, &[], std::slice::from_ref(&case))?;
    assert_eq!(left, BTreeSet::from(["weather.air".to_owned()]));
    assert!(missing(ported, &["weather.air".to_owned()], std::slice::from_ref(&case))?.is_empty());
    assert!(missing(ported, &["weather".to_owned()], std::slice::from_ref(&case)).is_err(), "a case enters weather.look");
    assert!(missing(ported, &["tides".to_owned()], std::slice::from_ref(&case)).is_err(), "no such part");
    assert!(missing("[weather]\nfunctions = ['by_hour']", &[], &[case]).is_err());
    Ok(())
}
