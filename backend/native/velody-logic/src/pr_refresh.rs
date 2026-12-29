//! The text rules of bringing `main` into a pull request, from `backend/pr_refresh.py`: the version number, the change log and the ledger
//! of failures. What else collides is left to the implementer.

use crate::py::{
    json,
    raised::{Raised, Result, re},
    re::{Flags, Re},
    text,
};
use serde::de::{Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::collections::HashSet;

pub const LOG: &str = "CHANGELOG.md";

/// More collides than this can settle.
pub fn unfit(words: impl Into<String>) -> Raised {
    Raised::Ours("Unfit", words.into())
}

fn hunks() -> Result<&'static Re> {
    Ok(re!(r"(?ms)^<<<<<<< [^\n]*\n(.*?)^(?:\|\|\|\|\|\|\| [^\n]*\n.*?^)?=======\n(.*?)^>>>>>>> [^\n]*\n"))
}

/// Whether git has marked a conflict in `text`.
pub fn collides(text: &str) -> Result<bool> {
    Ok(hunks()?.search(text)?.is_some())
}

/// `text` with every line `key = x.y.z` replaced by `line`.
pub fn set_version(text: &str, key: &str, line: &str) -> Result<String> {
    let version = Re::new(&format!(r#"(?m)^{key}[ \t]*=[ \t]*(?:"[\d.]+"|[\d.]+)$"#), Flags::EMPTY)?;
    Ok(version.sub_with(text, |_, _| Ok(line.to_owned()))?)
}

/// Whether `gradle.properties` carries exactly this version and code.
pub fn properties_carry(properties: &str, version: &str, code: i64) -> Result<bool> {
    let names = found(re!(r"(?m)^VELODY_VERSION_NAME=(.*)$"), properties)?;
    let codes = found(re!(r"(?m)^VELODY_VERSION_CODE=(.*)$"), properties)?;
    Ok(names == [version] && codes == [code.to_string().as_str()])
}

/// Whether `backend/protocol.py` names exactly this version.
pub fn server_carries(protocol: &str, version: &str) -> Result<bool> {
    let lines: Vec<&str> = re!(r"(?m)^SERVER_VERSION[ \t]*=.*$").finditer(protocol)?.iter().filter_map(|m| m.group(0)).collect();
    Ok(lines == [format!("SERVER_VERSION = \"{version}\"").as_str()])
}

/// The newest version that a change log names.
pub fn first_version(log: &str) -> Result<Option<&str>> {
    Ok(re!(r"(?m)^## \[(\d[^\]\n]*)\]").search(log)?.and_then(|first| first.group(1)))
}

/// `text` with main's side of every conflict, provided that nothing but version lines stands in them.
pub fn main_side(text: &str, keys: &[String]) -> Result<String> {
    let hunk = hunks()?;
    let version = Re::new(&format!(r#"(?:{})[ \t]*=[ \t]*(?:"[\d.]+"|[\d.]+)"#, keys.join("|")), Flags::EMPTY)?;
    let (mut resolved, mut done) = (String::with_capacity(text.len()), 0);
    for found in hunk.finditer(text)? {
        let (start, end) = found.byte_span(0).unwrap_or((done, done));
        let (ours, main) = (found.group(1).unwrap_or_default(), found.group(2).unwrap_or_default());
        for line in text::splitlines(&format!("{ours}{main}")) {
            if !text::strip(&line).is_empty() && version.fullmatch(&line)?.is_none() {
                return Err(unfit(format!("more than the version collides: {}", text::slice_chars(text::strip(&line), None, Some(80)))));
            }
        }
        resolved.push_str(text.get(done..start).unwrap_or_default());
        resolved.push_str(main);
        done = end;
    }
    resolved.push_str(text.get(done..).unwrap_or_default());
    if re!(r"(?m)^(?:<{7}|>{7}|={7})").search(&resolved)?.is_some() {
        return Err(unfit("unresolved conflict in a version file"));
    }
    Ok(resolved)
}

/// Heading to body, of each version of a change log, in the order in which the headings first stand.
pub fn sections(log: &str) -> Result<Vec<(String, String)>> {
    let mut found: Vec<(String, String)> = Vec::new();
    for part in re!(r"(?m)^(?=## \[)").split(log)?.into_iter().skip(1).flatten() {
        let Some((heading, body)) = part.split_once('\n') else { continue };
        let heading = heading.split(" - ").next().unwrap_or_default();
        match found.iter_mut().find(|(one, _)| one == heading) {
            Some(one) => body.clone_into(&mut one.1),
            None => found.push((heading.to_owned(), body.to_owned())),
        }
    }
    Ok(found)
}

/// main's log with what the branch wrote since `base` under `version` on top.
pub fn change_log(base: &str, ours: &str, main: &str, version: &str, day: &str) -> Result<String> {
    let before = sections(base)?;
    let said = text::splitlines(main);
    // "### Changed" to the entries under it
    let mut new: Vec<(String, Vec<String>)> = Vec::new();
    for (heading, body) in sections(ours)? {
        let old = text::splitlines(before.iter().find(|(one, _)| *one == heading).map_or("", |(_, body)| body));
        let mut kind = "### Changed".to_owned();
        for line in text::splitlines(&body) {
            if line.starts_with("### ") {
                text::strip(&line).clone_into(&mut kind);
            } else if !text::strip(&line).is_empty() && !old.contains(&line) && !said.contains(&line) {
                match new.iter_mut().find(|(one, _)| *one == kind) {
                    Some(one) => one.1.push(line),
                    None => new.push((kind.clone(), vec![line])),
                }
            }
        }
    }
    if new.is_empty() {
        return Ok(main.to_owned());
    }
    let entries: String = new.iter().map(|(kind, lines)| format!("{kind}\n\n{}\n\n", lines.join("\n"))).collect();
    let at = re!(r"(?m)^## \[\d").search(main)?.and_then(|first| first.byte_span(0)).map_or(main.len(), |(at, _)| at);
    let (head, tail) = main.split_at_checked(at).unwrap_or((main, ""));
    Ok(format!("{head}## [{version}] - {day}\n\n{entries}{tail}"))
}

/// A file of the ledger with the entries the branch has added under `version` instead of `was`. `merged`: what git made of it, `None`
/// when it collides.
pub fn ledger(base: &str, ours: &str, main: &str, merged: Option<&str>, was: &str, version: &str) -> Result<String> {
    let entry = re!(r"(?m)^(?=\[\[incident\]\]$)");
    let entries = |of: &str| -> Result<Vec<String>> {
        Ok(entry.split(of)?.into_iter().flatten().map(|part| text::strip(&part).to_owned()).collect())
    };
    let (old, now) = (entries(base)?, entries(ours)?);
    let added: Vec<&String> = now.iter().filter(|part| !part.is_empty() && !old.contains(part) && !main.contains(part.as_str())).collect();
    let (before, after) = (format!("fixed = \"{was}\""), format!("fixed = \"{version}\""));
    let renumbered =
        |part: &str| part.split('\n').map(|line| if line == before { after.as_str() } else { line }).collect::<Vec<_>>().join("\n");
    let new: Vec<String> = added.iter().map(|part| renumbered(part)).collect();
    let Some(merged) = merged else {
        if old.iter().any(|part| !part.is_empty() && !now.contains(part)) {
            return Err(unfit("older entries of the ledger collide"));
        }
        let parts = std::iter::once(text::strip_of(main, "\n")).chain(new.iter().map(String::as_str)).filter(|part| !part.is_empty());
        return Ok(parts.collect::<Vec<_>>().join("\n\n") + "\n");
    };
    Ok(added.iter().zip(&new).fold(merged.to_owned(), |merged, (before, after)| merged.replace(before.as_str(), after)))
}

fn found<'a>(pattern: &Re, text: &'a str) -> Result<Vec<&'a str>> {
    Ok(pattern.finditer(text)?.iter().filter_map(|m| m.group(1)).collect())
}

pub fn version(properties: &str) -> Result<&str> {
    let names = found(re!(r"(?m)^VELODY_VERSION_NAME=(.*)$"), properties)?;
    match names.as_slice() {
        [name] if re!(r"\d+\.\d+\.\d+").fullmatch(name)?.is_some() => Ok(name),
        _ => Err(unfit("expected one version in gradle.properties")),
    }
}

/// The version of main, the one after it, and the version code after main's.
pub fn next(main_properties: &str) -> Result<(String, String, i64)> {
    let current = version(main_properties)?;
    let (prefix, patch) = current.rsplit_once('.').ok_or(Raised::Python("ValueError"))?;
    let codes = found(re!(r"(?m)^VELODY_VERSION_CODE=(.*)$"), main_properties)?;
    let code = match codes.as_slice() {
        [code] if text::isdecimal(code) => *code,
        _ => return Err(unfit("expected one version code on main")),
    };
    let more = |said: &str| {
        let found = crate::py::num::int_of(said).ok().and_then(|n| i64::try_from(n).ok()?.checked_add(1));
        found.ok_or(Raised::Python("OverflowError"))
    };
    Ok((current.to_owned(), format!("{prefix}.{}", more(patch)?), more(code)?))
}

/// `guards/updates.py` `bind`: the Korean translations of the change log's entries, checked, and the log built of them. A
/// fault is Python's `ValueError`, in its words.
pub fn bind(changelog: &str, translations: &str) -> Result<(Map<String, Value>, String)> {
    let notes = unique_object(translations)?;
    let (mut selected, mut used, mut rows) = (false, HashSet::new(), Vec::new());
    for line in text::splitlines(changelog) {
        selected |= line.starts_with("## [");
        if !(selected && !text::strip(&line).is_empty() && !line.starts_with("## [") && !line.starts_with("### ")) {
            rows.push(line);
            continue;
        }
        let trimmed = text::lstrip(&line);
        let key = text::strip(trimmed.strip_prefix("- ").unwrap_or(trimmed));
        let short = || text::slice_chars(key, None, Some(80));
        if key.is_empty() || !used.insert(key.to_owned()) {
            return Err(value_error(format!("empty or duplicate update in CHANGELOG.md: {}", short())));
        }
        let korean = notes.get(key).and_then(Value::as_str).filter(|said| {
            said.chars().any(|c| ('가'..='힣').contains(&c))
                && text::strip(said) == *said
                && text::splitlines(said).len() == 1
                && !said.contains('\0')
        });
        let Some(korean) = korean else { return Err(value_error(format!("missing or invalid Korean update: {}", short()))) };
        let prefix = line.find(key).and_then(|at| line.get(..at)).unwrap_or_default();
        rows.push(format!("{prefix}{korean}"));
    }
    if let Some(extra) = notes.keys().filter(|key| !used.contains(*key)).min() {
        return Err(value_error(format!("unused Korean update: {}", text::slice_chars(extra, None, Some(80)))));
    }
    let translated = rows.join("\n") + "\n";
    Ok((notes, translated))
}

/// `guards/updates.py` `section`: the log has exactly one nonempty release of `version`.
pub fn section(log: &str, version: &str) -> Result<()> {
    let version_pattern = regex_escape(version);
    let parts = Re::new(&format!(r"(?ms)^## \[{version_pattern}\][^\n]*(?:\n|\Z)(.*?)(?=^## \[|\Z)"), Flags::EMPTY)?;
    let found = parts.finditer(log)?;
    let entry = re!(r"(?m)^\s*- \S");
    match found.as_slice() {
        [one] if entry.search(one.group(1).unwrap_or_default())?.is_some() => Ok(()),
        _ => Err(value_error(format!("expected exactly one nonempty release for {version}"))),
    }
}

fn regex_escape(said: &str) -> String {
    said.chars().flat_map(|c| (!c.is_alphanumeric()).then_some('\\').into_iter().chain([c])).collect()
}

fn value_error(words: String) -> Raised {
    Raised::Ours("ValueError", words)
}

/// `json.loads(translations, object_pairs_hook=_unique)` that must be an object.
fn unique_object(said: &str) -> Result<Map<String, Value>> {
    if let Some(wrong) = json::loads_error(said) {
        return Err(value_error(wrong));
    }
    match serde_json::from_str::<Unique>(said) {
        Ok(Unique(Value::Object(notes))) => Ok(notes),
        Ok(_) => Err(value_error("expected an object in updates.ko.json".to_owned())),
        Err(wrong) if wrong.to_string().contains(DUPLICATE) => Err(value_error(DUPLICATE.to_owned())),
        Err(wrong) => Err(value_error(wrong.to_string())),
    }
}

const DUPLICATE: &str = "duplicate translation key in updates.ko.json";

/// A JSON value none of whose objects names a key twice.
struct Unique(Value);

impl<'de> serde::Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Unique;
            fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                out.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> std::result::Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_bool<E>(self, is: bool) -> std::result::Result<Unique, E> {
                Ok(Unique(Value::Bool(is)))
            }
            fn visit_i64<E>(self, n: i64) -> std::result::Result<Unique, E> {
                Ok(Unique(n.into()))
            }
            fn visit_u64<E>(self, n: u64) -> std::result::Result<Unique, E> {
                Ok(Unique(n.into()))
            }
            fn visit_f64<E>(self, n: f64) -> std::result::Result<Unique, E> {
                Ok(Unique(n.into()))
            }
            fn visit_str<E>(self, said: &str) -> std::result::Result<Unique, E> {
                Ok(Unique(said.into()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Unique, A::Error> {
                let mut items = Vec::new();
                while let Some(Unique(item)) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Unique(Value::Array(items)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Unique, A::Error> {
                let mut fields = Map::new();
                while let Some((key, Unique(value))) = map.next_entry::<String, Unique>()? {
                    if fields.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom(DUPLICATE));
                    }
                }
                Ok(Unique(Value::Object(fields)))
            }
        }
        deserializer.deserialize_any(Read)
    }
}
