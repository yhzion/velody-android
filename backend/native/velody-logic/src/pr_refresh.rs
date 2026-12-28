//! The text rules of bringing `main` into a pull request, from `backend/pr_refresh.py`: the version number, the change log and the ledger
//! of failures. What else collides is left to the implementer.

use crate::py::{
    raised::{Raised, Result, re},
    re::{Flags, Re},
    text,
};

pub const LOG: &str = "CHANGELOG.md";

/// More collides than this can settle.
pub fn unfit(words: impl Into<String>) -> Raised {
    Raised::Ours("Unfit", words.into())
}

/// `text` with main's side of every conflict, provided that nothing but version lines stands in them.
pub fn main_side(text: &str, keys: &[String]) -> Result<String> {
    let hunk = re!(r"(?ms)^<<<<<<< [^\n]*\n(.*?)^(?:\|\|\|\|\|\|\| [^\n]*\n.*?^)?=======\n(.*?)^>>>>>>> [^\n]*\n");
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
