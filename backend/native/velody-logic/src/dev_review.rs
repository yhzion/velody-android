//! The reviewers of a change before the boss is asked, from `backend/dev_review.py`: the environment in which one runs, and what it has
//! found.

use serde::Serialize;
use serde_json::Value;

/// Of one reviewer.
pub const MOST_FAULTS: usize = 3;
/// Of one part of a fault.
const MOST_CHARS: i64 = 1500;
const NOWHERE: &str = "file:///nonexistent/";
/// What a reviewer is not given: whoever holds one of these can publish.
pub const KEYS: [&str; 6] = ["GH_TOKEN", "GITHUB_TOKEN", "GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN", "GIT_ASKPASS", "SSH_ASKPASS"];

/// The environment of a reviewer: nothing in it can publish anything. `empty`: a folder in which `gh` finds no account.
pub fn shut_in(env: impl IntoIterator<Item = (String, String)>, empty: &str) -> std::collections::BTreeMap<String, String> {
    let mut shut: std::collections::BTreeMap<String, String> = env.into_iter().filter(|(key, _)| !KEYS.contains(&key.as_str())).collect();
    let push = format!("url.{NOWHERE}.pushInsteadOf");
    let asked =
        std::iter::once(("credential.helper", "")).chain(["https://", "http://", "ssh://", "git@"].map(|start| (push.as_str(), start)));
    let mut count = 0;
    for (n, (key, value)) in asked.enumerate() {
        shut.insert(format!("GIT_CONFIG_KEY_{n}"), key.to_owned());
        shut.insert(format!("GIT_CONFIG_VALUE_{n}"), value.to_owned());
        count = n.saturating_add(1);
    }
    let set = [("GH_CONFIG_DIR", empty.to_owned()), ("GIT_TERMINAL_PROMPT", "0".to_owned()), ("GIT_CONFIG_COUNT", count.to_string())];
    shut.extend(set.map(|(key, value)| (key.to_owned(), value)));
    shut
}

#[derive(Debug, Serialize)]
pub struct Fault {
    pub fault: String,
    pub shown: String,
    #[serde(rename = "where")]
    pub place: String,
}

/// What a reviewer has found in what it has written; `None` when it has not come to its end or nobody can read it, which is not the same
/// as having found nothing.
pub fn faults(written: &str) -> Option<Vec<Fault>> {
    let told: Value = serde_json::from_str(written).ok()?;
    let told = told.as_array()?;
    let part = |entry: &Value, part: &str| {
        let said = entry.get(part).and_then(Value::as_str).unwrap_or_default();
        crate::py::text::slice_chars(crate::py::text::strip(said), None, Some(MOST_CHARS))
    };
    let faults: Vec<Fault> = told
        .iter()
        .filter(|entry| entry.is_object() && !part(entry, "fault").is_empty())
        .take(MOST_FAULTS)
        .map(|entry| Fault { fault: part(entry, "fault"), shown: part(entry, "shown"), place: part(entry, "where") })
        .collect();
    (!faults.is_empty() || told.is_empty()).then_some(faults)
}

#[cfg(test)]
mod tests {
    use super::shut_in;

    /// The environment of the judge's two sides differs, so it is held here.
    #[test]
    fn a_reviewer_can_publish_nothing() {
        let env = shut_in([("GH_TOKEN", "x"), ("PATH", "/bin")].map(|(k, v)| (k.to_owned(), v.to_owned())), "/none");
        assert!(!env.contains_key("GH_TOKEN") && env.get("PATH").is_some_and(|path| path == "/bin"));
        let get = |key| env.get(key).map(String::as_str);
        assert_eq!(
            (get("GH_CONFIG_DIR"), get("GIT_CONFIG_COUNT"), get("GIT_CONFIG_KEY_0")),
            (Some("/none"), Some("5"), Some("credential.helper"))
        );
        assert_eq!((get("GIT_CONFIG_KEY_4"), get("GIT_CONFIG_VALUE_4")), (Some("url.file:///nonexistent/.pushInsteadOf"), Some("git@")));
    }
}
