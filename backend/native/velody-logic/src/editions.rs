//! Evidence and package rules for a performance edition, without its ledger.

use crate::py::{num, text};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const FPS: i64 = 30;
const TYPES: &[&str] = &["broadcast", "credits", "individual", "recording", "statement", "wide"];
pub(crate) const PICTURES: &[&str] = &["broadcast", "individual", "wide"];
const WORDS: &[&str] = &["credits", "statement"];
const ROLES: &[&str] = &["adlib", "camera", "centre", "chorus", "dance", "harmony", "rap", "vocal"];
const CERTAINTY: &[&str] = &["confirmed", "uncertain"];
const COVERED: [&str; 4] = ["voice", "dance", "centre", "camera"];
pub(crate) fn voice(role: &str) -> bool {
    matches!(role, "vocal" | "rap" | "chorus" | "harmony" | "adlib")
}

#[derive(Debug)]
pub enum Error {
    Value,
    Key,
    Type,
    /// Python's `binascii.Error`, with its words.
    Base64(String),
}
impl Error {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Value => "ValueError",
            Self::Key => "KeyError",
            Self::Type => "TypeError",
            Self::Base64(_) => "Error",
        }
    }
}
type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Window {
    pub from: i64,
    pub till: i64,
}
#[derive(Debug, Deserialize)]
pub(crate) struct Recording {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) artist: String,
    // Both have to be there, though they may be null.
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) frames: Option<i64>,
    #[serde(deserialize_with = "Option::deserialize")]
    duration_ms: Option<i64>,
}
#[derive(Debug, Deserialize)]
#[serde(try_from = "SaidSource")]
pub struct Source {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) status: String,
    pub(crate) origin: String,
    pub(crate) location: String,
    pub(crate) performance: Option<String>,
    pub(crate) offset: Option<f64>,
    pub(crate) span: Option<Window>,
}
#[derive(Deserialize)]
struct SaidSource {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    status: String,
    origin: String,
    #[serde(rename = "where")]
    location: String,
    performance: Option<String>,
    offset: Option<f64>,
    from: Option<i64>,
    till: Option<i64>,
}
impl TryFrom<SaidSource> for Source {
    type Error = &'static str;
    fn try_from(s: SaidSource) -> Result<Self, Self::Error> {
        let span = match (s.from, s.till) {
            (Some(from), Some(till)) => Some(Window { from, till }),
            (None, None) => None,
            _ => return Err("a source is there from a frame till a frame, or its span is not known"),
        };
        Ok(Self {
            id: s.id,
            kind: s.kind,
            status: s.status,
            origin: s.origin,
            location: s.location,
            performance: s.performance,
            offset: s.offset,
            span,
        })
    }
}
#[derive(Debug, Deserialize)]
pub struct Evidence {
    pub(crate) edition: String,
    pub(crate) sources: Vec<Source>,
}
#[derive(Debug, Deserialize)]
pub(crate) struct Sighting {
    pub(crate) source: String,
    certainty: String,
}
#[derive(Debug, Deserialize)]
pub(crate) struct Member {
    pub(crate) id: String,
    pub(crate) stage_name: String,
    pub(crate) local_name: String,
    pub(crate) aliases: Vec<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) shoe: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) accent: Option<String>,
    pub(crate) seen: Vec<Sighting>,
}
#[derive(Debug, Deserialize)]
pub(crate) struct Roster {
    sources: Vec<String>,
    pub(crate) members: Vec<Member>,
}
#[derive(Debug, Deserialize)]
struct Rival {
    members: Vec<String>,
    sources: Vec<String>,
}
#[derive(Debug, Deserialize)]
struct Span {
    #[serde(flatten)]
    time: Window,
    sources: Vec<String>,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub struct Role {
    #[serde(flatten)]
    pub(crate) time: Window,
    pub(crate) role: String,
    pub(crate) members: Vec<String>,
}
#[derive(Debug, Deserialize)]
pub(crate) struct Claim {
    #[serde(flatten)]
    pub(crate) role: Role,
    sources: Vec<String>,
    certainty: String,
    basis: Option<String>,
    #[serde(default)]
    rivals: Vec<Rival>,
}
#[derive(Debug, Deserialize)]
struct Fact {
    text: String,
    role: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct Manifest {
    #[serde(flatten)]
    pub(crate) evidence: Evidence,
    pub(crate) recording: Recording,
    pub(crate) roster: Roster,
    pub(crate) roles: Vec<Claim>,
    instrumental: Vec<Span>,
    coverage: BTreeMap<String, Vec<Span>>,
    facts: Vec<Fact>,
}

pub fn fields<'a>(value: &'a Value, need: &[&str], may: &[&str]) -> Result<&'a Map<String, Value>> {
    let map = value.as_object().ok_or(Error::Value)?;
    if need.iter().any(|k| !map.contains_key(*k)) || map.keys().any(|k| !need.contains(&k.as_str()) && !may.contains(&k.as_str())) {
        return Err(Error::Value);
    }
    Ok(map)
}
pub fn nonempty(value: &Value) -> Result<&str> {
    value.as_str().filter(|s| !text::strip(s).is_empty()).ok_or(Error::Value)
}
pub fn rows(value: &Value) -> Result<&[Value]> {
    value.as_array().map(Vec::as_slice).ok_or(Error::Value)
}
pub fn one_of<'a>(value: &'a Value, known: &[&str]) -> Result<&'a str> {
    value.as_str().filter(|s| known.contains(s)).ok_or(Error::Value)
}
pub fn listed(value: &Value, known: &[&str]) -> Result<()> {
    let mut used = BTreeSet::new();
    for item in rows(value)? {
        if !used.insert(one_of(item, known)?) {
            return Err(Error::Value);
        }
    }
    Ok(())
}
fn get<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&Value::Null)
}
pub fn window(value: &Value, frames: Option<i64>) -> Result<Window> {
    let from = value.get("from").ok_or(Error::Key)?.as_i64().ok_or(Error::Value)?;
    let till = value.get("till").ok_or(Error::Key)?.as_i64().ok_or(Error::Value)?;
    if from < 0 || from >= till || frames.is_some_and(|n| till > n) {
        return Err(Error::Value);
    }
    Ok(Window { from, till })
}
fn colour(s: &str) -> bool {
    s.strip_prefix('#').is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
}
pub fn check(m: &Value) -> Result<Manifest> {
    fields(m, &["version", "recording", "edition", "roster", "sources", "roles", "instrumental", "coverage", "facts"], &[])?;
    if get(m, "version").as_i64() != Some(1) {
        return Err(Error::Value);
    }
    nonempty(get(m, "edition"))?;
    let song = get(m, "recording");
    fields(song, &["id", "title", "artist", "duration_ms", "frames"], &[])?;
    for k in ["id", "title", "artist"] {
        nonempty(get(song, k))?;
    }
    let (duration, frames) = (get(song, "duration_ms"), get(song, "frames"));
    let n = frames.as_i64();
    if !(duration.is_null() && frames.is_null())
        && !duration.as_i64().zip(n).is_some_and(|(d, n)| {
            n >= 3 && i128::from(n).saturating_mul(1000).abs_diff(i128::from(d).saturating_mul(i128::from(FPS))) <= 1000
        })
    {
        return Err(Error::Value);
    }
    let (mut ids, mut places) = (Vec::new(), BTreeSet::new());
    for s in rows(get(m, "sources"))? {
        fields(s, &["id", "type", "status", "where", "origin"], &["offset", "performance", "from", "till", "note"])?;
        let id = nonempty(get(s, "id"))?;
        let place = nonempty(get(s, "where"))?;
        nonempty(get(s, "origin"))?;
        if ids.contains(&id) || !places.insert(place) {
            return Err(Error::Value);
        }
        ids.push(id);
        one_of(get(s, "type"), TYPES)?;
        one_of(get(s, "status"), &["discovered", "analysed", "rejected"])?;
        let offset = get(s, "offset");
        if !offset.is_null() && !offset.is_number() {
            return Err(Error::Value);
        }
        if !get(s, "performance").is_null() {
            nonempty(get(s, "performance"))?;
        }
        if !get(s, "from").is_null() || !get(s, "till").is_null() {
            if s.get("from").is_none() || s.get("till").is_none() {
                return Err(Error::Value);
            }
            window(s, n)?;
        }
    }
    let roster = get(m, "roster");
    fields(roster, &["version", "sources", "members"], &[])?;
    if get(roster, "version").as_u64().is_none_or(|v| v < 1) {
        return Err(Error::Value);
    }
    listed(get(roster, "sources"), &ids)?;
    let mut members = Vec::new();
    for p in rows(get(roster, "members"))? {
        fields(p, &["id", "stage_name", "local_name", "aliases", "shoe", "accent", "seen"], &[])?;
        let id = nonempty(get(p, "id"))?;
        if members.contains(&id) {
            return Err(Error::Value);
        }
        members.push(id);
        nonempty(get(p, "stage_name"))?;
        if !get(p, "local_name").is_string() {
            return Err(Error::Value);
        }
        for alias in rows(get(p, "aliases"))? {
            nonempty(alias)?;
        }
        for k in ["shoe", "accent"] {
            let v = get(p, k);
            if !v.is_null() && !v.as_str().is_some_and(colour) {
                return Err(Error::Value);
            }
        }
        for s in rows(get(p, "seen"))? {
            fields(s, &["source", "by", "certainty"], &[])?;
            one_of(get(s, "source"), &ids)?;
            nonempty(get(s, "by"))?;
            one_of(get(s, "certainty"), CERTAINTY)?;
        }
    }
    for r in rows(get(m, "roles"))? {
        fields(r, &["role", "members", "from", "till", "sources", "certainty"], &["basis", "rivals"])?;
        let role = one_of(get(r, "role"), ROLES)?;
        window(r, n)?;
        listed(get(r, "members"), &members)?;
        listed(get(r, "sources"), &ids)?;
        one_of(get(r, "certainty"), CERTAINTY)?;
        if voice(role) {
            one_of(get(r, "basis"), &["credits", "heard", "lips"])?;
        } else if r.get("basis").is_some() {
            return Err(Error::Value);
        }
        if let Some(rivals) = r.get("rivals") {
            for other in rows(rivals)? {
                fields(other, &["members", "sources"], &[])?;
                listed(get(other, "members"), &members)?;
                listed(get(other, "sources"), &ids)?;
            }
        }
    }
    let coverage = get(m, "coverage");
    fields(coverage, &COVERED, &[])?;
    for spans in std::iter::once(get(m, "instrumental")).chain(COVERED.iter().map(|k| get(coverage, k))) {
        for w in rows(spans)? {
            fields(w, &["from", "till", "sources"], &[])?;
            window(w, n)?;
            listed(get(w, "sources"), &ids)?;
        }
    }
    for f in rows(get(m, "facts"))? {
        fields(f, &["text", "sources"], &["role", "members"])?;
        nonempty(get(f, "text"))?;
        listed(get(f, "sources"), &ids)?;
        if let Some(v) = f.get("members") {
            listed(v, &members)?;
        }
        if let Some(v) = f.get("role") {
            one_of(v, ROLES)?;
        }
    }
    serde_json::from_value(m.clone()).map_err(|_error| Error::Value)
}

pub fn lacking(m: &Evidence, kind: &str, cited: &[String], window: Option<Window>) -> Result<String> {
    const REC: &[&str] = &["recording"];
    const BROAD: &[&str] = &["broadcast", "wide"];
    let (count, types, groups): (usize, &[&str], &[&[&str]]) = match kind {
        "roster" => (1, WORDS, &[]),
        "identity" => (2, PICTURES, &[]),
        "voice" | "heard" => (2, TYPES, &[REC]),
        "lips" => (2, TYPES, &[PICTURES, &["credits", "recording", "statement"]]),
        "credits" => (2, TYPES, &[WORDS]),
        "instrumental" => (1, REC, &[]),
        "dance" | "centre" => (2, PICTURES, &[BROAD]),
        "camera" => (1, &["broadcast"], &[]),
        _ => return Err(Error::Key),
    };
    let (mut origins, mut kinds, mut refused) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
    for s in m.sources.iter().filter(|s| cited.contains(&s.id)) {
        let picture = PICTURES.contains(&s.kind.as_str());
        let why = if s.status != "analysed" {
            s.status.clone()
        } else if !types.contains(&s.kind.as_str()) {
            format!("{} does not tell it", s.kind)
        } else if picture && s.performance.as_deref() != Some(&m.edition) {
            "not known to be this performance".into()
        } else if picture && s.offset.is_none() {
            "not laid over the recording".into()
        } else if window.is_some_and(|w| (picture || s.span.is_some()) && !s.span.is_some_and(|s| s.from <= w.from && w.till <= s.till)) {
            "does not show all of it".into()
        } else {
            origins.insert(&s.origin);
            kinds.insert(s.kind.as_str());
            continue;
        };
        refused.push(format!("{}: {why}", s.id));
    }
    let mut missing = Vec::new();
    if origins.len() < count {
        missing.push(format!("{} of {count} independent sources", origins.len()));
    }
    for group in groups {
        if !group.iter().any(|kind| kinds.contains(kind)) {
            missing.push(format!("no {}", group.join(" or ")));
        }
    }
    if !missing.is_empty() {
        missing.extend(refused);
    }
    Ok(missing.join("; "))
}

pub fn gaps(windows: impl IntoIterator<Item = Window>, n: i64) -> Vec<Window> {
    let mut windows: Vec<_> = windows.into_iter().collect();
    windows.sort_by_key(|w| w.from);
    let (mut out, mut end) = (Vec::new(), 0);
    for w in windows {
        if w.from > end {
            out.push(Window { from: end, till: w.from });
        }
        end = end.max(w.till);
    }
    if end < n {
        out.push(Window { from: end, till: n });
    }
    out
}
pub fn inside(w: Window) -> (i64, i64) {
    if w.till.saturating_sub(w.from) > 4 { (w.from.saturating_add(2), w.till.saturating_sub(2)) } else { (w.from, w.till) }
}
pub fn alike(a: &str, b: &str) -> Result<bool> {
    let component = |s: &str, i: usize, j: usize| {
        let part: String = s.chars().skip(i).take(j.saturating_sub(i)).collect();
        i32::from_str_radix(text::strip(&part), 16).map_err(|_error| Error::Value)
    };
    let mut distance = 0_i32;
    for (i, j) in [(1, 3), (3, 5), (5, 7)] {
        let d = component(a, i, j)?.saturating_sub(component(b, i, j)?);
        distance = distance.saturating_add(d.saturating_pow(2));
    }
    Ok(distance < 4096)
}

#[derive(Debug, Serialize)]
pub struct Blocker {
    pub stage: &'static str,
    pub rule: &'static str,
    pub what: String,
    #[serde(flatten)]
    pub time: Option<Window>,
}
pub fn blockers(m: &Manifest) -> Result<Vec<Blocker>> {
    let mut out = Vec::new();
    let mut block = |rule, what, time| out.push(Blocker { stage: "evidence", rule, what, time });
    let why = |kind, sources: &[String], time| lacking(&m.evidence, kind, sources, time);
    let cast = &m.roster.members;
    if cast.len() < 2 {
        block("roster", format!("{} members", cast.len()), None);
    }
    let lack = why("roster", &m.roster.sources, None)?;
    if !lack.is_empty() {
        block("roster_source", lack, None);
    }
    let mut named = BTreeMap::new();
    for (i, p) in cast.iter().enumerate() {
        for name in [&p.stage_name, &p.local_name]
            .into_iter()
            .chain(&p.aliases)
            .map(|s| text::casefold(text::strip(s)))
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>()
        {
            let old = named.entry(name.clone()).or_insert(&p.id);
            if *old != &p.id {
                block("ambiguous_name", format!("{name}: {old} or {}", p.id), None);
            }
        }
        let known: Vec<_> = p.seen.iter().filter(|s| s.certainty == "confirmed").map(|s| s.source.clone()).collect();
        let lack = why("identity", &known, None)?;
        if !lack.is_empty() {
            block("weak_identity", format!("{}: {lack}", p.id), None);
        }
        let unsure: Vec<_> = p.seen.iter().filter(|s| s.certainty != "confirmed").map(|s| s.source.as_str()).collect();
        if !unsure.is_empty() {
            block("uncertain_identity", format!("{}: {}", p.id, unsure.join(", ")), None);
        }
        if !m.roles.iter().any(|r| r.role.role == "dance" && r.role.members.contains(&p.id)) {
            block("no_dance", p.id.clone(), None);
        }
        if let Some((shoe, accent)) = p.shoe.as_deref().zip(p.accent.as_deref()) {
            for q in cast.iter().take(i) {
                if let Some((qs, qa)) = q.shoe.as_deref().zip(q.accent.as_deref())
                    && alike(shoe, qs)?
                    && alike(accent, qa)?
                {
                    block("palette", format!("{} and {} look alike", q.id, p.id), None);
                }
            }
        } else {
            block("palette", format!("{}: no colours", p.id), None);
        }
    }
    let mut ordered: Vec<(&str, Vec<&Claim>)> = Vec::new();
    let mut roles: Vec<_> = m.roles.iter().collect();
    roles.sort_by_key(|r| r.role.time.from);
    for r in roles {
        let Role { role, members, time } = &r.role;
        let what = format!("{role} {}", members.join(", ")).trim_end().to_owned();
        if members.is_empty() {
            block(if voice(role) { "missing_speaker" } else { "missing_member" }, role.clone(), Some(*time));
        }
        if r.certainty != "confirmed" {
            block("uncertain_role", what.clone(), Some(*time));
        }
        for other in &r.rivals {
            let others = if other.members.is_empty() { "nobody".into() } else { other.members.join(", ") };
            block("conflicting_role", format!("{what}, or {others} ({})", other.sources.join(", ")), Some(*time));
        }
        let lack = why(if voice(role) { r.basis.as_deref().ok_or(Error::Key)? } else { role }, &r.sources, Some(*time))?;
        if !lack.is_empty() {
            block("role_source", format!("{what}: {lack}"), Some(*time));
        }
        if matches!(role.as_str(), "centre" | "camera") {
            let (lo, hi) = inside(*time);
            for who in members {
                let there = m
                    .roles
                    .iter()
                    .filter(|d| d.role.role == "dance" && d.role.members.contains(who) && d.role.time.from < hi)
                    .map(|d| d.role.time);
                for gap in gaps(std::iter::once(Window { from: 0, till: lo }).chain(there), hi) {
                    block("impossible_role", format!("{role} {who}: not on stage"), Some(gap));
                }
            }
        }
        if let Some((_, spans)) = ordered.iter_mut().find(|(kind, _)| kind == role) {
            spans.push(r);
        } else {
            ordered.push((role, vec![r]));
        }
    }
    for (role, spans) in ordered {
        if role == "dance" {
            continue;
        }
        for (i, a) in spans.iter().enumerate() {
            for b in spans.iter().skip(i.saturating_add(1)) {
                if b.role.time.from >= a.role.time.till {
                    break;
                }
                let different =
                    a.role.members.len() != b.role.members.len() || a.role.members.iter().any(|name| !b.role.members.contains(name));
                if different && (!voice(role) || !a.sources.iter().any(|id| b.sources.contains(id))) {
                    block(
                        "conflicting_role",
                        format!("{role}: {} or {}", a.role.members.join(", "), b.role.members.join(", ")),
                        Some(Window { from: b.role.time.from, till: a.role.time.till.min(b.role.time.till) }),
                    );
                }
            }
        }
    }
    let sung = || m.roles.iter().filter(|r| voice(&r.role.role));
    for w in &m.instrumental {
        let lack = why("instrumental", &w.sources, Some(w.time))?;
        if !lack.is_empty() {
            block("instrumental_source", lack, Some(w.time));
        }
        for r in sung() {
            let from = r.role.time.from.max(w.time.from);
            let till = r.role.time.till.min(w.time.till);
            if from < till {
                block("sung_instrumental", format!("{} {}", r.role.role, r.role.members.join(", ")), Some(Window { from, till }));
            }
        }
    }
    for f in &m.facts {
        if f.role.is_some() {
            block("unplaced_role", f.text.clone(), None);
        }
    }
    let Some(n) = m.recording.frames else {
        block("duration", "the recording was not measured".into(), None);
        return Ok(out);
    };
    for gap in gaps(sung().map(|r| r.role.time).chain(m.instrumental.iter().map(|w| w.time)), n) {
        block("no_speaker", "neither a voice nor an instrumental".into(), Some(gap));
    }
    for kind in COVERED {
        let coverage = m.coverage.get(kind).ok_or(Error::Key)?;
        for w in coverage {
            let lack = why(kind, &w.sources, Some(w.time))?;
            if !lack.is_empty() {
                block("coverage_source", format!("{kind}: {lack}"), Some(w.time));
            }
        }
        for gap in gaps(coverage.iter().map(|w| w.time), n) {
            block("not_examined", kind.into(), Some(gap));
        }
    }
    for kind in ["dance", "camera"] {
        for gap in gaps(m.roles.iter().filter(|r| r.role.role == kind).map(|r| r.role.time), n) {
            block("no_span", kind.into(), Some(gap));
        }
    }
    Ok(out)
}

pub fn roles(mut rows: Vec<Role>) -> Vec<Role> {
    rows.sort();
    rows
}

pub fn json(value: &Value, allow_nan: bool) -> Result<String> {
    fn append(value: &Value, allow_nan: bool, out: &mut String) -> Result<()> {
        match value {
            Value::Array(a) => {
                out.push('[');
                for (i, item) in a.iter().enumerate() {
                    if i != 0 {
                        out.push(',');
                    }
                    append(item, allow_nan, out)?;
                }
                out.push(']');
            }
            Value::Object(map) => {
                if map.contains_key("\0mixed dictionary keys") {
                    return Err(Error::Type);
                }
                if map.len() == 1
                    && let Some(tag) = map.get("$float").and_then(Value::as_str)
                {
                    let special = match tag {
                        "nan" => Some("NaN"),
                        "inf" => Some("Infinity"),
                        "-inf" => Some("-Infinity"),
                        _ => None,
                    };
                    if let Some(special) = special {
                        if !allow_nan {
                            return Err(Error::Value);
                        }
                        out.push_str(special);
                        return Ok(());
                    }
                }
                out.push('{');
                let mut sorted: Vec<_> = map.iter().collect();
                sorted.sort_by_key(|(k, _)| *k);
                for (i, (k, item)) in sorted.into_iter().enumerate() {
                    if i != 0 {
                        out.push(',');
                    }
                    out.push_str(&serde_json::to_string(k).map_err(|_error| Error::Type)?);
                    out.push(':');
                    append(item, allow_nan, out)?;
                }
                out.push('}');
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => out.push_str(&num::json_dumps(value, false, true, true)),
        }
        Ok(())
    }
    let mut out = String::new();
    append(value, allow_nan, &mut out)?;
    Ok(out)
}
pub fn strict(value: &Value) -> Result<String> {
    json(value, false).map_err(|error| match error {
        Error::Type => Error::Value,
        Error::Value | Error::Key | Error::Base64(_) => error,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Revision {
    pub revision: i64,
    pub digest: String,
}
pub fn next_revision(previous: Option<&Revision>, digest: String) -> Revision {
    let revision = match previous {
        Some(prev) if prev.digest == digest => prev.revision,
        Some(prev) => prev.revision.saturating_add(1),
        None => 1,
    };
    Revision { revision, digest }
}
impl Manifest {
    /// The recording and the edition under which the ledger keeps it.
    pub fn key(&self) -> (&str, &str) {
        (&self.recording.id, &self.evidence.edition)
    }
    pub fn duration_ms(&self) -> Option<i64> {
        self.recording.duration_ms
    }
}

pub fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}
pub fn digest(value: &Value) -> Result<String> {
    Ok(sha(strict(value)?.as_bytes()))
}
/// Why a review does not hold, in the words of the ledger.
#[derive(Debug)]
pub enum StaleReview {
    Missing,
    Verdict(String),
    Manifest,
    Rules,
    LaterVerdict(String),
}

impl std::fmt::Display for StaleReview {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => out.write_str("there is no such review of this edition"),
            Self::Verdict(verdict) => write!(out, "this review says {verdict}"),
            Self::Manifest => out.write_str("the manifest has changed since"),
            Self::Rules => out.write_str("the renderer or the rules have changed since"),
            Self::LaterVerdict(verdict) => write!(out, "a later review of this package says {verdict}"),
        }
    }
}

/// A review as the ledger keeps it: what it said, and of what.
pub struct Review {
    pub verdict: String,
    pub revision: i64,
    pub manifest: String,
    pub renderer: String,
    pub ruleset: String,
    pub package: String,
}

/// The digest of the package of a review that passed and still holds. The code that draws is read only when it has come to that, and
/// `later` tells what the last review of the same package said after it that was no pass.
pub fn standing<'a, E: From<StaleReview>>(
    current: Option<&Revision>,
    review: Option<&'a Review>,
    renderer: impl FnOnce() -> Result<String, E>,
    ruleset: &str,
    later: impl FnOnce(&Review) -> Result<Option<String>, E>,
) -> Result<&'a str, E> {
    let (current, review) = current.zip(review).ok_or(StaleReview::Missing)?;
    if review.verdict != "pass" {
        return Err(StaleReview::Verdict(review.verdict.clone()).into());
    }
    if review.revision != current.revision || review.manifest != current.digest {
        return Err(StaleReview::Manifest.into());
    }
    if review.renderer != renderer()? || review.ruleset != ruleset {
        return Err(StaleReview::Rules.into());
    }
    if let Some(worse) = later(review)? {
        return Err(StaleReview::LaterVerdict(worse).into());
    }
    Ok(&review.package)
}

/// Platforms tell whole seconds: a track of another length than this is another recording.
pub fn of_length(track_ms: f64, edition_ms: i64) -> bool {
    (track_ms - edition_ms as f64).abs() < 1000.0
}

/// `base64.b64decode(text, validate=True)` of Python 3.14, faults and their words included.
fn bytes(text: &str) -> Result<Vec<u8>> {
    use base64::{Engine, engine::DecodePaddingMode, engine::general_purpose as general};
    let refused = |why: &str| Err(Error::Base64(why.to_owned()));
    let one_left = |n: usize| {
        Err(Error::Base64(format!("Invalid base64-encoded string: number of data characters ({n}) cannot be 1 more than a multiple of 4")))
    };
    let known = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/');
    if !text.is_ascii() {
        return Err(Error::Value);
    }
    if text.starts_with('=') {
        return refused("Leading padding not allowed");
    }
    let (data, rest) = text.split_at(text.bytes().take_while(|c| known(*c)).count());
    let mut rest = rest.bytes().peekable();
    let left = data.len().checked_rem(4).unwrap_or_default();
    let pads = std::iter::from_fn(|| rest.next_if_eq(&b'=')).take(4_usize.saturating_sub(left.max(2))).count();
    match (pads, left) {
        (0, _) if rest.peek().is_some() => return refused("Only base64 data is allowed"),
        (_, 1) => return one_left(data.len()),
        (0, 0) => {}
        (_, 0) => return refused("Excess padding not allowed"),
        _ => match (left.saturating_add(pads) == 4, rest.next()) {
            (true, None) => {}
            (false, None) => return refused("Incorrect padding"),
            (true, Some(b'=')) => return refused("Excess padding not allowed"),
            (whole, Some(c)) if known(c) => {
                return refused(if whole { "Excess data after padding" } else { "Discontinuous padding not allowed" });
            }
            (_, Some(_)) => return refused("Only base64 data is allowed"),
        },
    }
    let config =
        general::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true).with_decode_padding_mode(DecodePaddingMode::RequireNone);
    general::GeneralPurpose::new(&base64::alphabet::STANDARD, config).decode(data).map_err(|error| Error::Base64(error.to_string()))
}

#[derive(Debug, Serialize)]
pub struct Actor {
    on: Vec<bool>,
    root: Vec<[f64; 2]>,
    bones: Vec<Vec<[f64; 3]>>,
}
#[derive(Debug, Serialize)]
pub struct Unpacked {
    cast: BTreeMap<String, Actor>,
    rail: Vec<[f64; 4]>,
    shot: Vec<i64>,
    aim: Vec<[f64; 3]>,
}
fn number_rows<const N: usize>(value: &Value, n: usize) -> Result<Vec<[f64; N]>> {
    let rows = rows(value)?;
    if rows.len() != n || !rows.iter().any(|r| r.as_array().is_some_and(|r| r.iter().any(Value::is_number))) {
        return Err(Error::Value);
    }
    rows.iter()
        .map(|row| {
            let row = self::rows(row)?;
            let mut out = [0.0; N];
            if row.len() != N {
                return Err(Error::Value);
            }
            for (v, slot) in row.iter().zip(&mut out) {
                *slot = crate::py::value::number(v).ok_or(Error::Value)?;
            }
            Ok(out)
        })
        .collect()
}
fn raw_bytes(value: &Value, frames: usize, width: usize) -> Result<Vec<u8>> {
    let raw = bytes(value.as_str().ok_or(Error::Value)?)?;
    if frames.checked_mul(width) != Some(raw.len()) {
        return Err(Error::Value);
    }
    Ok(raw)
}
pub fn unpacked(package: &Value, m: &Manifest) -> Result<Unpacked> {
    fields(package, &["version", "recording", "edition", "frames", "fps", "members", "camera", "roles"], &[])?;
    let n = get(package, "frames").as_i64().ok_or(Error::Value)?;
    if crate::py::value::number(get(package, "version")) != Some(1.0)
        || crate::py::value::number(get(package, "fps")) != Some(30.0)
        || get(package, "recording").as_str() != Some(&m.recording.id)
        || get(package, "edition").as_str() != Some(&m.evidence.edition)
        || Some(n) != m.recording.frames
    {
        return Err(Error::Value);
    }
    let frames = usize::try_from(n).map_err(|_error| Error::Value)?;
    let mut cast = BTreeMap::new();
    for p in rows(get(package, "members"))? {
        fields(p, &["id", "shoe", "accent", "on", "root", "table"], &["fingers", "bends"])?;
        let who = get(p, "id").as_str().ok_or(Error::Value)?;
        let wanted = m.roster.members.iter().find(|person| person.id == who && !cast.contains_key(who)).ok_or(Error::Value)?;
        for (k, expected) in [("shoe", &wanted.shoe), ("accent", &wanted.accent)] {
            let actual = get(p, k);
            if !match expected {
                Some(s) => actual.as_str() == Some(s),
                None => actual.is_null(),
            } {
                return Err(Error::Value);
            }
        }
        let windows = rows(get(p, "on"))?;
        if !windows.iter().any(|w| w.as_array().is_some_and(|w| w.iter().any(Value::is_number))) {
            return Err(Error::Value);
        }
        let mut spans = Vec::new();
        let mut end = 0;
        for w in windows {
            let [lo, hi] = rows(w)? else {
                return Err(Error::Value);
            };
            let integer = |v: &Value| v.as_i64().or_else(|| v.as_bool().map(i64::from)).ok_or(Error::Value);
            let (lo, hi) = (integer(lo)?, integer(hi)?);
            if end > lo || lo >= hi || hi > n {
                return Err(Error::Value);
            }
            spans.push(Window { from: lo, till: hi });
            end = hi;
        }
        let table = raw_bytes(get(p, "table"), frames, 58)?;
        let mut on = Vec::with_capacity(frames);
        let mut bones = Vec::with_capacity(frames);
        for (index, row) in (0..n).zip(table.as_chunks::<58>().0) {
            let present = spans.iter().any(|w| w.from <= index && index < w.till);
            on.push(present);
            let mut directions = Vec::with_capacity(18);
            for vector in row.get(4..).ok_or(Error::Value)?.as_chunks::<3>().0 {
                let direction = vector.map(|v| f64::from(i8::from_ne_bytes([v])) * (1.0 / 127.0));
                if present && !(0.81..=1.21).contains(&direction.iter().map(|v| v * v).sum::<f64>()) {
                    return Err(Error::Value);
                }
                directions.push(direction);
            }
            bones.push(directions);
        }
        if let Some(f) = p.get("fingers")
            && raw_bytes(f, frames, 12)?.into_iter().any(|v| v > 9)
        {
            return Err(Error::Value);
        }
        if let Some(b) = p.get("bends") {
            raw_bytes(b, frames, 30)?;
        }
        cast.insert(who.to_owned(), Actor { on, bones, root: number_rows(get(p, "root"), frames)? });
    }
    if cast.len() != m.roster.members.len() {
        return Err(Error::Value);
    }
    let camera = get(package, "camera");
    fields(camera, &["rail", "shot", "aim"], &[])?;
    let rail = number_rows::<4>(get(camera, "rail"), frames)?;
    if rail.iter().any(|[_, _, _, d]| *d <= 0.0) {
        return Err(Error::Value);
    }
    let expected = serde_json::to_value(roles(m.roles.iter().map(|r| r.role.clone()).collect())).map_err(|_error| Error::Value)?;
    if *get(package, "roles") != expected {
        return Err(Error::Value);
    }
    let shot = rows(get(camera, "shot"))?;
    if shot.len() != frames || !shot.iter().any(Value::is_number) {
        return Err(Error::Value);
    }
    let shot = shot.iter().map(|v| v.as_i64().or_else(|| v.as_bool().map(i64::from)).ok_or(Error::Value)).collect::<Result<_>>()?;
    Ok(Unpacked { cast, rail, shot, aim: number_rows(get(camera, "aim"), frames)? })
}

/// The digest of the code that draws, from the digest of every file of it.
pub fn renderer(marks: impl IntoIterator<Item = (String, String)>) -> Result<String> {
    digest(&Value::Object(marks.into_iter().map(|(name, mark)| (name, Value::String(mark))).collect()))
}

pub fn measurement_digest(dtype: &str, shape: &[usize], bytes: &[u8]) -> (String, Vec<usize>, String) {
    (dtype.to_owned(), shape.to_vec(), sha(bytes))
}

/// How far what was drawn may be from the package: standing heights, degrees, and shares of the range.
const NEAR_ROOT: f64 = 0.02;
const NEAR_BONES: f64 = 3.0;
const NEAR_RAIL: f64 = 0.5;
const NEAR_RANGE: f64 = 0.01;
const NEAR_AIM: f64 = 0.02;

/// Something wrong with what was measured, at a frame and of a dancer.
pub struct Finding<'a> {
    pub state: &'static str,
    pub axis: &'static str,
    pub rule: &'a str,
    pub frame: i64,
    pub member: &'a str,
}

/// `holder[key]`
fn of<'a>(holder: &'a Value, key: &str) -> Result<&'a Value> {
    holder.as_object().ok_or(Error::Type)?.get(key).ok_or(Error::Key)
}

/// `_numbers`: what `numpy.asarray` makes of these lists, if it is numbers of this shape; with `whole`, whole ones.
fn numbers(value: &Value, shape: &[usize], whole: bool) -> Result<Vec<f64>> {
    fn flat(value: &Value, shape: &[usize], out: &mut Vec<f64>, kinds: &mut (bool, bool)) -> Result<()> {
        match shape.split_first() {
            Some((&len, rest)) => {
                let items = value.as_array().filter(|items| items.len() == len).ok_or(Error::Value)?;
                items.iter().try_for_each(|item| flat(item, rest, out, kinds))
            }
            None => {
                if let Value::Number(n) = value {
                    kinds.0 = true;
                    kinds.1 |= n.is_f64();
                }
                out.push(crate::py::value::number(value).ok_or(Error::Value)?);
                Ok(())
            }
        }
    }
    let (mut out, mut kinds) = (Vec::new(), (false, false));
    flat(value, shape, &mut out, &mut kinds)?;
    // Truth values alone are no numbers; beside numbers they count.
    let (number, float) = kinds;
    if !number || whole && float {
        return Err(Error::Value);
    }
    Ok(out)
}

/// `numpy.array_equal`: of one shape and equal element by element; what has no shape equals nothing.
fn array_equal(a: &Value, b: &Value) -> bool {
    fn shape(value: &Value) -> Option<Vec<usize>> {
        let Value::Array(items) = value else { return Some(Vec::new()) };
        let mut inner = items.iter().map(shape);
        let first = inner.next().unwrap_or_else(|| Some(Vec::new()))?;
        inner.all(|other| other.as_ref() == Some(&first)).then(|| std::iter::once(items.len()).chain(first).collect())
    }
    fn equal(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b)),
            _ => match (crate::py::value::number(a), crate::py::value::number(b)) {
                (Some(a), Some(b)) => a == b,
                _ => a == b,
            },
        }
    }
    shape(a).is_some_and(|a_shape| shape(b) == Some(a_shape)) && equal(a, b)
}

/// The sources that `id in cited` finds, whatever kind of thing `cited` is.
fn cited(cited: &Value, m: &Evidence) -> Result<Vec<String>> {
    Ok(match cited {
        Value::Array(items) => items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect(),
        Value::Object(map) => map.keys().cloned().collect(),
        Value::String(said) => m.sources.iter().filter(|s| said.contains(&s.id)).map(|s| s.id.clone()).collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) if m.sources.is_empty() => Vec::new(),
        Value::Null | Value::Bool(_) | Value::Number(_) => return Err(Error::Type),
    })
}

/// Whether `sorted(said)` is the sorted cast; an error where Python cannot sort it.
fn same_cast(said: &Value, cast: &[&str]) -> Result<bool> {
    let mut names: Vec<String> = match said {
        Value::Array(items) if items.iter().all(Value::is_string) => {
            items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect()
        }
        Value::Array(items)
            if items.len() < 2
                || items.iter().all(|item| crate::py::value::number(item).is_some())
                || items.iter().all(Value::is_array) =>
        {
            return Ok(false);
        }
        Value::Object(map) => map.keys().cloned().collect(),
        Value::String(text) => text.chars().map(String::from).collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => return Err(Error::Type),
    };
    names.sort_unstable();
    let mut cast = cast.to_vec();
    cast.sort_unstable();
    Ok(names == cast)
}

fn first(wrong: impl IntoIterator<Item = bool>) -> Option<i64> {
    wrong.into_iter().zip(0..).find_map(|(wrong, at)| wrong.then_some(at))
}

/// What is not known to be near is wrong: nothing is greater than NaN.
fn near(off: f64, limit: f64) -> bool {
    off <= limit
}

fn apart(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum::<f64>().sqrt()
}

fn angle(a: &[f64], b: &[f64]) -> f64 {
    let norm = |v: &[f64]| v.iter().map(|v| v * v).sum::<f64>().sqrt();
    let dot: f64 = a.iter().zip(b).map(|(a, b)| a * b).sum();
    (dot / (norm(a) * norm(b)).max(1e-9)).clamp(-1.0, 1.0).acos().to_degrees()
}

/// `_bind`: both sides of the comparison belong to this edition, and what was measured is what this package makes them do. An error
/// is what Python catches there: the measurements are not complete. What was told before it stays told.
pub fn bind(
    m: &Manifest,
    reference: &Value,
    rendered: &Value,
    made: &Unpacked,
    package: &str,
    drawn: &str,
    issue: &mut impl FnMut(Finding<'_>),
) -> Result<()> {
    let n = m.recording.frames.ok_or(Error::Value)?;
    let frames = usize::try_from(n).map_err(|_error| Error::Value)?;
    let cast: Vec<&str> = m.roster.members.iter().map(|p| p.id.as_str()).collect();
    let mut tell = |state, axis, rule: &str, frame, member: &str| issue(Finding { state, axis, rule, frame, member });
    for side in [reference, rendered] {
        let (recording, edition) = (of(side, "recording")?, of(side, "edition")?);
        let (length, members) = (of(side, "frames")?, of(side, "members")?);
        let same = same_cast(members, &cast)?;
        if recording.as_str() != Some(&m.recording.id)
            || edition.as_str() != Some(&m.evidence.edition)
            || crate::py::value::number(length) != Some(n as f64)
            || !same
        {
            tell("incomplete", "evidence", "wrong_edition", 0, "");
            return Ok(());
        }
    }
    if of(rendered, "package")?.as_str() != Some(package) {
        tell("incomplete", "evidence", "other_package", 0, "");
    }
    if of(rendered, "renderer")?.as_str() != Some(drawn) {
        tell("incomplete", "evidence", "other_renderer", 0, "");
    }
    if !lacking(&m.evidence, "dance", &cited(of(reference, "sources")?, &m.evidence)?, None)?.is_empty() {
        tell("incomplete", "evidence", "reference_sources", 0, "");
    }
    let actor = |side, who| of(of(side, "actors")?, who);
    let mut itself = true;
    'compared: for who in &cast {
        for key in ["bones", "root"] {
            let (ours, theirs) = (of(actor(reference, who)?, key)?, of(actor(rendered, who)?, key)?);
            if !array_equal(ours, theirs) {
                itself = false;
                break 'compared;
            }
        }
    }
    if itself {
        tell("incomplete", "evidence", "compared_with_itself", 0, "");
    }
    let mut planned = BTreeMap::new();
    for &who in &cast {
        let mine = made.cast.get(who).ok_or(Error::Key)?;
        let shown = actor(rendered, who)?;
        let present = |value| Result::Ok(numbers(value, &[frames], false)?.into_iter().map(|v| v > 0.0).collect::<Vec<_>>());
        planned.insert(who, present(of(actor(reference, who)?, "track")?)?);
        let on = present(of(shown, "track")?)?;
        let both: Vec<_> = on.iter().zip(&mine.on).map(|(a, b)| *a && *b).collect();
        let root = numbers(of(shown, "root")?, &[frames, 2], false)?;
        let away = root.chunks(2).zip(&mine.root).map(|(a, b)| !near(apart(a, b), NEAR_ROOT));
        let bones = numbers(of(shown, "bones")?, &[frames, 18, 3], false)?;
        let turned =
            bones.chunks(54).zip(&mine.bones).map(|(frame, mine)| !frame.chunks(3).zip(mine).all(|(a, b)| angle(a, b) <= NEAR_BONES));
        let cut = first(on.iter().zip(&mine.on).map(|(a, b)| a != b));
        let away = first(away.zip(&both).map(|(away, both)| away && *both));
        let turned = first(turned.zip(&both).map(|(turned, both)| turned && *both));
        for (axis, rule, wrong) in
            [("formation", "package_cast", cut), ("formation", "package_path", away), ("dance", "package_dance", turned)]
        {
            if let Some(frame) = wrong {
                tell("redo", axis, rule, frame, who);
            }
        }
    }
    let camera = of(rendered, "camera")?;
    let rail = numbers(of(camera, "rail")?, &[frames, 4], false)?;
    let swung = first(rail.chunks(4).zip(&made.rail).map(|(shown, mine)| {
        let turned = |(a, b): (&f64, &f64)| near((crate::py::num::float_divmod(a - b + 180.0, 360.0).1 - 180.0).abs(), NEAR_RAIL);
        let ([_, _, _, range], [_, _, _, wanted]) = (<[f64; 4]>::try_from(shown).unwrap_or_default(), *mine);
        !shown.iter().zip(mine).take(3).all(turned) || !near((range / wanted - 1.0).abs(), NEAR_RANGE)
    }));
    let aim = numbers(of(camera, "aim")?, &[frames, 3], false)?;
    let aimed = first(aim.chunks(3).zip(&made.aim).map(|(a, b)| !near(apart(a, b), NEAR_AIM)));
    let shot = numbers(of(camera, "shot")?, &[frames], false)?;
    let cuts = first(shot.iter().zip(&made.shot).map(|(a, &b)| *a != b as f64));
    for (rule, wrong) in [("package_rail", swung), ("package_aim", aimed), ("package_cuts", cuts)] {
        if let Some(frame) = wrong {
            tell("redo", "camera", rule, frame, "");
        }
    }
    for r in &m.roles {
        let Role { role, members, time } = &r.role;
        if voice(role) {
            continue; // a voice needs nobody on stage
        }
        let (lo, hi) = inside(*time);
        let range = usize::try_from(lo).map_err(|_error| Error::Value)?..usize::try_from(hi).map_err(|_error| Error::Value)?;
        for who in members {
            let there = planned.get(who.as_str()).ok_or(Error::Key)?;
            let mine = made.cast.get(who).ok_or(Error::Key)?;
            let gone = there.iter().zip(&mine.on).map(|(a, b)| !(*a && *b));
            if let Some(at) = first(gone.skip(range.start).take(range.len())) {
                tell("redo", "formation", &format!("{role}_offstage"), lo.saturating_add(at), who);
            }
            if role != "camera" {
                continue;
            }
            let focus = of(of(camera, "focus")?, who)?.as_array().ok_or(Error::Value)?;
            let focus: Vec<bool> = focus.iter().map(Value::as_bool).collect::<Option<_>>().ok_or(Error::Value)?;
            if focus.len() != frames {
                return Err(Error::Value);
            }
            if let Some(at) = first(focus.iter().skip(range.start).take(range.len()).map(|seen| !seen)) {
                tell("redo", "camera", "wrong_focus", lo.saturating_add(at), who);
            }
            let sections = match of(reference, "sections")? {
                Value::Array(sections) => sections.as_slice(),
                Value::Object(map) if map.is_empty() => &[],
                Value::String(text) if text.is_empty() => &[],
                Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => return Err(Error::Type),
            };
            for section in sections {
                let at = |key| crate::py::value::number(of(section, key)?).ok_or(Error::Type);
                let from = at("from")?;
                if from >= hi as f64 || lo as f64 >= at("till")? {
                    continue;
                }
                let protect = of(section, "protect")?;
                let protected = match protect {
                    Value::Object(map) => map.contains_key(who),
                    Value::Array(items) => items.iter().any(|item| item.as_str() == Some(who)),
                    Value::String(text) => text.contains(who.as_str()),
                    Value::Null | Value::Bool(_) | Value::Number(_) => return Err(Error::Type),
                };
                if !protected {
                    let frame =
                        crate::py::num::trunc(from.max(lo as f64)).ok().and_then(|at| i64::try_from(at).ok()).ok_or(Error::Value)?;
                    tell("incomplete", "camera", "unprotected_subject", frame, who);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Error, bytes};

    /// What Python 3.14 said to every text of up to six letters out of `A`, `=` and `-`, one line each: the fault, or what came out.
    #[test]
    fn guard_base64_is_refused_as_python_refuses_it() {
        let said = include_str!("editions/base64.tsv");
        assert_eq!(said.lines().count(), 1093);
        for line in said.lines() {
            let (text, want) = line.split_once('\t').unwrap_or_default();
            let got = match bytes(text) {
                Ok(out) => format!("{out:?}"),
                Err(Error::Base64(why)) => why,
                Err(other) => format!("{other:?}"),
            };
            assert_eq!(got, want, "{text:?}");
        }
    }
}
