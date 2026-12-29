//! The evidence for one publication, from `backend/dev_delivery.py`: the record of releases, and what a tag, a release and the receipt of
//! a roll say. Git, GitHub and the files stay in Python.

use crate::py::{
    raised::{Raised, Result, re},
    text, value,
};
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::{Map, Value, json};

/// No action can safely be taken with the evidence available.
pub fn held(words: impl Into<String>) -> Raised {
    Raised::Ours("Held", words.into())
}

/// Whether it is the tag of a version.
pub fn is_tag(tag: &str) -> Result<bool> {
    Ok(re!(r"v[0-9]+\.[0-9]+\.[0-9]+").fullmatch(tag)?.is_some())
}

/// Whether it is the whole name of a commit.
pub fn is_sha(sha: &str) -> Result<bool> {
    Ok(re!(r"[0-9a-f]{40}").fullmatch(sha)?.is_some())
}

/// The record of releases, by tag, in the order of the file.
#[derive(Default)]
pub struct Records(pub Vec<(String, Map<String, Value>)>);

struct Entries(Vec<(String, Value)>);

impl<'de> serde::Deserialize<'de> for Entries {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Entries;
            fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                out.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Entries, A::Error> {
                let mut found: Vec<(String, Value)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    match found.iter_mut().find(|(had, _)| *had == key) {
                        Some(had) => had.1 = value,
                        None => found.push((key, value)),
                    }
                }
                Ok(Entries(found))
            }
        }
        deserializer.deserialize_map(Read)
    }
}

fn said<'a>(item: &'a Map<String, Value>, key: &str) -> &'a str {
    item.get(key).and_then(Value::as_str).unwrap_or_default()
}

impl Records {
    /// `saved`: what the file holds, when there is one. What is no JSON at all is `json.JSONDecodeError` there.
    pub fn read(saved: &str) -> Result<Self> {
        let invalid = || held("invalid publication record");
        let whole: Value = serde_json::from_str(saved).map_err(|_unreadable| Raised::Python("JSONDecodeError"))?;
        if !whole.is_object() {
            return Err(invalid());
        }
        let entries: Entries = serde_json::from_str(saved).map_err(|_unreadable| invalid())?;
        let mut records = Vec::with_capacity(entries.0.len());
        for (tag, item) in entries.0 {
            let Value::Object(item) = item else { return Err(invalid()) };
            let fine = is_tag(&tag)?
                && item.get("task").is_some_and(Value::is_string)
                && item.get("reserved_at").and_then(value::number).is_some()
                && is_sha(&item.get("sha").map_or_else(|| "None".to_owned(), value::str))?
                && item.get("pin").is_some_and(Value::is_boolean)
                && matches!(said(&item, "trial"), "none" | "pending" | "passed" | "failed")
                && matches!(said(&item, "stage"), "reserved" | "published" | "released" | "build-failed");
            if !fine {
                return Err(invalid());
            }
            records.push((tag, item));
        }
        Ok(Self(records))
    }

    fn get(&mut self, tag: &str) -> Option<&mut Map<String, Value>> {
        self.0.iter_mut().find(|(had, _)| had == tag).map(|(_, item)| item)
    }

    /// The release whose turn it is, which another has to wait for; empty when none does.
    pub fn blocked(&self, task_id: &str) -> &str {
        let holds = |item: &Map<String, Value>| {
            // this gateway may have restarted between reserve and published
            !(!task_id.is_empty() && said(item, "task") == task_id)
                && (matches!(said(item, "stage"), "reserved" | "published")
                    || item.get("pin") == Some(&Value::Bool(true)) && said(item, "trial") == "pending")
        };
        self.0.iter().find(|(_, item)| holds(item)).map_or("", |(tag, _)| tag)
    }

    /// The reservation of `tag`; whether it is new, and the record has to be written.
    pub fn reserve(
        &mut self,
        tag: &str,
        sha: &str,
        task_id: &str,
        pin: bool,
        trial: bool,
        now: Value,
    ) -> Result<(Map<String, Value>, bool)> {
        if !is_tag(tag)? || !is_sha(sha)? {
            return Err(held("expected a version tag and the full merge SHA"));
        }
        if let Some(old) = self.get(tag) {
            if said(old, "sha") != sha {
                return Err(held(format!("{tag} belongs to a different merge")));
            }
            if pin && old.get("pin") != Some(&Value::Bool(true)) || trial && said(old, "trial") == "none" {
                return Err(held(format!("{tag} was reserved without that trial")));
            }
            return Ok((old.clone(), false));
        }
        let pending = self.blocked("");
        if !pending.is_empty() {
            return Err(held(format!("waiting for {pending}")));
        }
        let trial = if pin || trial { "pending" } else { "none" };
        let item = json!({"task": task_id, "sha": sha, "stage": "reserved", "reserved_at": now, "pin": pin, "trial": trial});
        let Value::Object(item) = item else { return Err(Raised::Python("TypeError")) };
        self.0.push((tag.to_owned(), item.clone()));
        Ok((item, true))
    }

    /// Records how far the release of `tag` has come, or what its trial said.
    pub fn mark(&mut self, tag: &str, sha: &str, stage: &str, evidence: &str, now: Value) -> Result<Map<String, Value>> {
        let item =
            self.get(tag).filter(|item| !item.is_empty() && said(item, "sha") == sha).ok_or_else(|| held("no matching reservation"))?;
        let at = said(item, "stage").to_owned();
        if matches!(stage, "passed" | "failed") {
            let evidence = text::strip(evidence);
            if !matches!(at.as_str(), "released" | "build-failed")
                || said(item, "trial") != "pending"
                || evidence.is_empty()
                || stage == "passed" && at != "released"
            {
                return Err(held("expected a pending trial of this app and its result evidence"));
            }
            item.extend([("trial".to_owned(), json!(stage)), ("trial_evidence".to_owned(), json!(evidence)), ("trial_at".to_owned(), now)]);
        } else {
            if stage == at {
                return Ok(item.clone());
            }
            let previous: &[&str] = match stage {
                "published" => &["reserved"],
                "released" => &["published", "build-failed"],
                "build-failed" => &["published"],
                _ => return Err(Raised::Python("KeyError")),
            };
            if !previous.contains(&at.as_str()) {
                return Err(held(format!("{tag} already {at}")));
            }
            item.extend([("stage".to_owned(), json!(stage)), (format!("{stage}_at"), now)]);
        }
        Ok(item.clone())
    }
}

/// The version that `gradle.properties` carries for the app; `None` when it names not exactly one that makes a tag.
pub fn app_version(properties: &str) -> Result<Option<&str>> {
    let names: Vec<&str> = re!(r"(?m)^VELODY_VERSION_NAME=(\S+)$").finditer(properties)?.iter().filter_map(|m| m.group(1)).collect();
    Ok(match names.as_slice() {
        [name] if is_tag(&format!("v{name}"))? => Some(*name),
        _ => None,
    })
}

/// What `git ls-remote` said of a tag: its commit, an annotated tag peeled; empty when the remote has none. A missing ref is not a
/// failed lookup.
pub fn remote(tag: &str, expected: &str, code: i64, out: &str, err: &str) -> Result<String> {
    if code != 0 {
        let why = [err, out].into_iter().find(|said| !said.is_empty()).map_or_else(|| format!("git ls-remote: exit {code}"), str::to_owned);
        return Err(Raised::Ours("PublicationPending", text::slice_chars(text::strip(&why), None, Some(240))));
    }
    let rows = out.trim_end_matches('\n');
    if rows.is_empty() {
        return Ok(String::new());
    }
    let tagged = format!("refs/tags/{tag}");
    let peeled = format!("{tagged}^{{}}");
    let (mut plain, mut commit) = (None, None);
    for line in text::splitlines(rows) {
        let (sha, name) = line.split_once('\t').unwrap_or((&line, ""));
        let place = if name == tagged { &mut plain } else { &mut commit };
        if !is_sha(sha)? || name != tagged && name != peeled || place.is_some() {
            return Err(held(format!("invalid remote tag {tag}")));
        }
        *place = Some(sha.to_owned());
    }
    let plain = plain.ok_or_else(|| held(format!("missing remote ref {tag}")))?;
    let commit = commit.unwrap_or(plain);
    if !expected.is_empty() && commit != expected {
        return Err(held(format!("원격 태그 {tag}가 다른 커밋을 가리켜요.")));
    }
    Ok(commit)
}

/// Whether `gh release view` shows the app of `tag` to everybody, with its assets.
pub fn public(tag: &str, release: &Value) -> Result<bool> {
    let flag = |key: &str| release.get(key) == Some(&Value::Bool(false));
    if release.get("tagName").and_then(Value::as_str) != Some(tag) || !flag("isDraft") || !flag("isPrerelease") {
        return Ok(false);
    }
    let assets = match release.get("assets").filter(|assets| value::truthy(assets)) {
        None => &[][..],
        Some(Value::Array(assets)) => assets,
        Some(Value::Object(_) | Value::String(_)) => &[],
        Some(_) => return Err(Raised::Python("TypeError")),
    };
    let mut names = Vec::new();
    for asset in assets.iter().filter_map(Value::as_object) {
        if asset.get("size").and_then(value::int).is_some_and(|size| size > 0) {
            match asset.get("name") {
                Some(Value::Array(_) | Value::Object(_)) => return Err(Raised::Python("TypeError")),
                name => names.extend(name.and_then(Value::as_str)),
            }
        }
    }
    let apk = format!("velody-{}.apk", text::slice_chars(tag, Some(1), None));
    Ok(names.contains(&apk.as_str()) && names.contains(&"velody-update.json"))
}

/// Whether the receipt of a roll shows that the change is running.
#[derive(Debug, PartialEq, Eq)]
pub enum Rolled {
    No,
    Yes,
    /// Another commit runs: it does when the change stands in it, and it on main.
    Holding(String),
}

/// `roll.py` verifies equivalent inputs for untouched units; every restarted unit must have loaded `to`.
pub fn rolled(receipt: &Map<String, Value>, approved_at: f64, now: f64, merged_sha: &str) -> Result<Rolled> {
    let sha = |value: Option<&Value>| is_sha(&value.map_or_else(|| "None".to_owned(), value::str));
    let actual = receipt.get("to").and_then(Value::as_str);
    let fine = receipt.get("ok") == Some(&Value::Bool(true))
        && receipt.get("exit").is_some_and(|exit| exit.is_i64() && exit.as_i64() == Some(0))
        && receipt.get("problem").and_then(Value::as_str) == Some("")
        && sha(receipt.get("from"))?
        && receipt.get("at").and_then(value::number).is_some_and(|at| approved_at <= at && at <= now);
    let (Some(actual), Some(Value::Array(services)), Some(Value::Object(running))) =
        (actual, receipt.get("services"), receipt.get("running"))
    else {
        return Ok(Rolled::No);
    };
    if !fine || !is_sha(actual)? || !running.contains_key("velody-gateway") {
        return Ok(Rolled::No);
    }
    for commit in running.values() {
        match commit.as_str() {
            Some(commit) if is_sha(commit)? => {}
            _ => return Ok(Rolled::No),
        }
    }
    let loaded = |service: &Value| service.as_str().and_then(|service| running.get(service)?.as_str()) == Some(actual);
    Ok(if !services.iter().all(loaded) {
        Rolled::No
    } else if merged_sha == actual {
        Rolled::Yes
    } else {
        Rolled::Holding(actual.to_owned())
    })
}
