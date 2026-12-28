//! What the observer of the Rex sessions keeps of them, from `backend/rex_observer.py`: short, on one line and without secrets.

use crate::py::{
    date::{DateTime, strftime_system},
    num::{self, NumError},
    raised::Raised,
    re::{Flags, Re, ReError},
    text, value,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::sync::LazyLock;

type Result<T, E = ReError> = std::result::Result<T, E>;

macro_rules! re {
    ($regex:expr) => {{
        static RE: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new($regex, Flags::EMPTY));
        RE.as_ref().map_err(Clone::clone)?
    }};
}

static SECRET_RE: LazyLock<Result<Re, ReError>> = LazyLock::new(|| {
    Re::new(
        r"(?i:(?<![A-Za-z0-9])sk-[A-Za-z0-9_-]{2,}|ghp_[A-Za-z0-9]{2,}|(?<![A-Za-z0-9])xox[a-z0-9_-]{1,}|password\s*=)|(?<![A-Za-z0-9])AKIA[0-9A-Z]{2,}",
        Flags::EMPTY,
    )
});

pub fn one_line(text: &Value) -> Result<String> {
    squeeze(&if value::truthy(text) { value::str(text) } else { String::new() })
}

fn squeeze(said: &str) -> Result<String> {
    Ok(text::strip(&re!(r"\s+").sub(" ", said)?).to_owned())
}

pub fn clip(text: &Value, limit: i64) -> Result<String> {
    let value = one_line(text)?;
    Ok(if i64::try_from(text::len_chars(&value)).is_ok_and(|n| n <= limit) { value } else { text::slice_chars(&value, None, Some(limit)) })
}

pub fn has_secret(text: &str) -> Result<bool> {
    Ok(SECRET_RE.as_ref().map_err(Clone::clone)?.search(text)?.is_some())
}

pub fn safe_text(value: &Value, limit: i64) -> Result<String> {
    without_secret(clip(value, limit)?)
}

/// `safe_text` of a `str`.
fn safe(said: &str, limit: i64) -> Result<String> {
    without_secret(first(&squeeze(said)?, limit))
}

fn without_secret(said: String) -> Result<String> {
    Ok(if has_secret(&said)? { String::new() } else { said })
}

pub fn drop_secret_lines(text: &str) -> Result<String> {
    let mut kept = Vec::new();
    for line in text::splitlines(text) {
        if !has_secret(&line)? {
            kept.push(line);
        }
    }
    Ok(kept.join("\n"))
}

pub fn clean_title(title: &str) -> Result<String> {
    if title.is_empty() {
        return Ok(String::new());
    }
    let title = re!(r"[\u2800-\u28ff\ue000-\uf8ff\u2190-\u21ff\u2500-\u25ff\u2b00-\u2bff\ufe0f]").sub(" ", title)?;
    let title = title.replace('π', " ");
    let title = re!(r"[^\w가-힣()\[\]/:.,+\-# ]+").sub(" ", &title)?;
    let title = re!(r"\s+").sub(" ", &title)?;
    let title = text::strip_of(&title, " -:|");
    Ok(text::slice_chars(title, None, Some(160)))
}

pub fn safe_name(value: &Value) -> Result<String> {
    let raw = if value::truthy(value) { value::str(value) } else { String::new() };
    re!(r"[^A-Za-z0-9._-]").sub("_", &raw)
}

/// Times come in seconds and in milliseconds; no second is this late.
const LAST_S: i128 = 1_000_000_000_000;

/// What Rex and the logs write as a time, in seconds: a number, or `2026-12-28T20:00:00Z`. 0 for what is none.
pub fn parse_ts(value: &Value) -> Result<i128, NumError> {
    if !value::truthy(value) {
        return Ok(0);
    }
    if let Some(n) = value::int(value).map(Ok).or_else(|| value.as_f64().map(num::trunc)) {
        return n.map(|n| if n > LAST_S { n.div_euclid(1000) } else { n });
    }
    let said = value::str(value).replace('Z', "+00:00");
    DateTime::fromisoformat(&said).and_then(DateTime::timestamp).map_or(Ok(0), num::trunc)
}

/// The same, with the fraction of a late time cut off after it was divided.
pub fn parse_ms_ts(value: &Value) -> Result<i128, NumError> {
    match value.as_f64() {
        Some(ms) if value.is_f64() && ms > LAST_S as f64 => num::trunc(ms.div_euclid(1000.0)),
        _ => parse_ts(value),
    }
}

/// What a message of a session says, without its tools and pictures.
pub fn message_text(message: &Map<String, Value>) -> String {
    match message.get("content") {
        Some(Value::String(said)) => text::strip(said).to_owned(),
        Some(Value::Array(blocks)) => {
            let texts = blocks.iter().filter(|block| block.get("type").and_then(Value::as_str) == Some("text"));
            let texts: Vec<&str> = texts.filter_map(|block| block.get("text")?.as_str()).collect();
            text::strip(&texts.join("\n")).to_owned()
        }
        _ => String::new(),
    }
}

/// Words of a question that do not tell what it is about.
const STOP_WORDS: [&str; 32] = [
    "현재",
    "지금",
    "세션",
    "세션의",
    "탭",
    "탭의",
    "블록",
    "블록의",
    "최신",
    "내용",
    "상황",
    "알려줘",
    "알려",
    "보여줘",
    "보여",
    "무슨",
    "어떻게",
    "어디까지",
    "진행",
    "하고",
    "있어",
    "있니",
    "뭐야",
    "뭐지",
    "그거",
    "그",
    "관련",
    "대한",
    "뭐가",
    "있지",
    "알고싶어",
    "말해줘",
];

pub fn query_tokens(text: &str) -> Result<Vec<String>> {
    let mut tokens: Vec<String> = Vec::new();
    for matched in re!(r"[A-Za-z0-9가-힣_]+").finditer(&text::lower(text))? {
        let Some(token) = matched.group(0) else { continue };
        if text::len_chars(token) >= 2 && !STOP_WORDS.contains(&token) && !tokens.iter().any(|seen| seen == token) {
            tokens.push(token.to_owned());
        }
    }
    Ok(tokens)
}

pub fn combine_state<'a>(flow_status: &'a str, sheet_state: &'a str, program_state: &'a str) -> &'a str {
    if matches!(flow_status, "waiting_user" | "waiting_external") {
        return flow_status;
    }
    if flow_status == "working" && matches!(program_state, "done" | "ended") {
        return "done";
    }
    if matches!(flow_status, "working" | "blocked" | "done") {
        return flow_status;
    }
    if matches!(sheet_state, "waiting_user" | "waiting_external" | "blocked" | "failed") {
        return sheet_state;
    }
    if matches!(program_state, "working" | "blocked" | "failed") {
        return program_state;
    }
    if sheet_state == "working" {
        return "working";
    }
    if matches!(program_state, "done" | "ended") || matches!(sheet_state, "done" | "ended") {
        return "done";
    }
    if !program_state.is_empty() {
        return program_state;
    }
    if !sheet_state.is_empty() {
        return sheet_state;
    }
    "idle"
}

/// Documents of a tab are no longer than this.
const MAX_DOC_CHARS: usize = 3000;

fn first(said: &str, most: i64) -> String {
    text::slice_chars(said, None, Some(most))
}

pub fn summarize_tool_call(name: &str, args: &Value) -> String {
    let said = ["path", "file_path", "file", "target", "command", "query", "text"]
        .iter()
        .find_map(|key| Some((*key, text::strip(args.get(*key)?.as_str()?))).filter(|(_, said)| !said.is_empty()));
    match said {
        Some(("command", said)) => format!("{name}: {}", text::splitlines(said).into_iter().next().unwrap_or_default()),
        Some((_, said)) => format!("{name}: {said}"),
        None if name.is_empty() => "도구 실행".to_owned(),
        None => name.to_owned(),
    }
}

pub fn ends_with_question(said: &str) -> Result<bool> {
    let said = text::strip(said);
    let tail = said.char_indices().rev().nth(399).and_then(|(at, _)| said.get(at..)).unwrap_or(said);
    Ok(re!(r#"[?？]\s*["'”’)\]]*\s*$"#).search(tail)?.is_some())
}

/// Whether a line of a context document says something of the tab, and is no heading.
fn of_body(line: &str) -> bool {
    !line.starts_with('#') && !line.starts_with("updated:")
}

pub fn doc_body_first_line(content: &str) -> Result<String> {
    for line in text::splitlines(content) {
        let line = text::strip(&line);
        if !line.is_empty() && of_body(line) {
            return Ok(first(&squeeze(line)?, 240));
        }
    }
    Ok(String::new())
}

/// What one row of a session log tells: (when, kind, words), none with a secret.
pub fn events(row: &Map<String, Value>, default_ts: i128) -> Result<Vec<(i128, &'static str, String)>, Raised> {
    let ts = row.get("timestamp").map_or(Ok(0), parse_ts).map_err(|_unfit| Raised::Python("OverflowError"))?;
    let ts = if ts == 0 { default_ts } else { ts };
    let none = Map::new();
    let part = |key: &str| row.get(key).and_then(Value::as_object).unwrap_or(&none);
    let named = |of: &Map<String, Value>, key: &str| of.get(key).map_or(Ok(String::new()), one_line);
    let joined = |name: &str, said: &str| {
        if name.is_empty() || said.is_empty() { format!("{name}{said}") } else { format!("{name}: {said}") }
    };
    let mut found = Vec::new();
    match row.get("type").and_then(Value::as_str) {
        Some("message") => {
            let message = part("message");
            match message.get("role").and_then(Value::as_str) {
                Some("user") => found.push(("user", first(&squeeze(&message_text(message))?, 300))),
                Some("assistant") => found.push(("assistant", first(&squeeze(&message_text(message))?, 500))),
                Some("toolResult") if message.get("isError").is_some_and(value::truthy) => {
                    let said = first(&squeeze(&message_text(message))?, 300);
                    found.push(("error", first(&joined(&named(message, "toolName")?, &said), 400)));
                }
                _ => {}
            }
        }
        Some("custom") if row.get("customType").and_then(Value::as_str) == Some("tool_execution_start") => {
            let data = part("data");
            let name = named(data, "toolName")?;
            let intent = named(data, "intent")?;
            let detail = if intent.is_empty() { summarize_tool_call(&name, data.get("args").unwrap_or(&Value::Null)) } else { intent };
            found.push(("tool", first(&joined(&name, &detail), 300)));
        }
        _ => {}
    }
    let mut events = Vec::new();
    for (kind, said) in found {
        if !said.is_empty() && !has_secret(&said)? {
            events.push((ts, kind, said));
        }
    }
    Ok(events)
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Open {
    pub text: String,
    pub kind: String,
}

/// What a flow summary says, cut and without secrets.
#[derive(Debug, Deserialize, Serialize)]
pub struct Flow {
    pub title: String,
    pub goal: String,
    pub status: String,
    pub doing: String,
    pub next: String,
    pub open: Vec<Open>,
}

pub fn flow(summary: &Map<String, Value>) -> Result<Flow, Raised> {
    let now = summary.get("now").and_then(Value::as_object);
    let of = |map: Option<&Map<String, Value>>, key: &str, limit| {
        map.and_then(|map| map.get(key)).map_or(Ok(String::new()), |v| safe_text(v, limit))
    };
    let items: Vec<Cow<'_, Value>> = match summary.get("open").filter(|open| value::truthy(open)) {
        None => Vec::new(),
        Some(Value::Array(items)) => items.iter().map(Cow::Borrowed).collect(),
        Some(Value::Object(map)) => map.keys().map(|key| Cow::Owned(key.as_str().into())).collect(),
        Some(Value::String(said)) => said.chars().map(|c| Cow::Owned(c.to_string().into())).collect(),
        Some(_) => return Err(Raised::Python("TypeError")),
    };
    let mut open = Vec::new();
    for item in items {
        let (said, kind) = match &*item {
            Value::Object(item) => (of(Some(item), "text", 300)?, of(Some(item), "kind", 40)?),
            item @ Value::String(_) => (safe_text(item, 300)?, String::new()),
            _ => continue,
        };
        if !said.is_empty() {
            open.push(Open { text: said, kind });
        }
    }
    let summary = Some(summary);
    Ok(Flow {
        title: of(summary, "title", 160)?,
        goal: of(summary, "goal", 300)?,
        status: of(summary, "status", 40)?,
        doing: of(now, "doing", 300)?,
        next: of(now, "next", 200)?,
        open,
    })
}

impl Flow {
    /// The summary as one line of the timeline.
    pub fn event_text(&self) -> String {
        let open: Vec<&str> = self.open.iter().map(|item| item.text.as_str()).filter(|said| !said.is_empty()).collect();
        let parts = [
            ("", self.title.as_str()),
            ("상태: ", &self.status),
            ("목표: ", &self.goal),
            ("지금: ", &self.doing),
            ("다음: ", &self.next),
            ("열린 질문: ", &open.join("; ")),
        ];
        let said: Vec<String> = parts.iter().filter(|(_, said)| !said.is_empty()).map(|(name, said)| format!("{name}{said}")).collect();
        first(&said.join(" | "), 1000)
    }
}

/// The time a flow summary says it was written; when it says none, that of its file, 0 when that cannot be asked either.
pub fn flow_ts(updated: &Value, written: impl FnOnce() -> Option<f64>) -> Result<i128, NumError> {
    match value::number(updated) {
        Some(at) if at > 0.0 => match value::int(updated) {
            Some(whole) => Ok(if whole > LAST_S { whole.div_euclid(1000) } else { whole }),
            None => num::trunc(if at > LAST_S as f64 { at.div_euclid(1000.0) } else { at }),
        },
        _ => written().map_or(Ok(0), num::trunc),
    }
}

/// A tab as the database has it.
#[derive(Deserialize)]
pub struct Row {
    session_label: Value,
    title: Value,
    block_label: Value,
    status: Value,
    goal: Value,
    doing: Value,
    next_step: Value,
    waiting_question: Value,
    open_json: Value,
    kind: Value,
}

#[derive(Deserialize)]
pub struct Event {
    ts: Value,
    kind: Value,
    text: Value,
}

#[derive(Deserialize)]
pub struct Capture {
    captured_at: Value,
    state: Value,
    text: Value,
}

fn stamped(at: &Value) -> Result<String, Raised> {
    let at =
        if value::truthy(at) { value::int(at).or_else(|| num::trunc(at.as_f64()?).ok()).ok_or(Raised::Python("ValueError"))? } else { 0 };
    // a time beyond the calendar is told as none: Python writes one, and the rest of the tab is worth more than an error
    let written = if at > 0 { strftime_system("%m-%d %H:%M", at as f64).ok() } else { None };
    Ok(written.unwrap_or_else(|| "--".to_owned()))
}

/// What is read out of one tab for a question: what it is about, and the newest of what happened that fits. `timeline` and `shells`:
/// the newest first.
pub fn tab_document(row: &Row, timeline: &[Event], shell_doc: &str, shells: &[Capture]) -> Result<String, Raised> {
    let or = |said: &Value, other: &str| -> Result<String, Raised> {
        Ok(Some(one_line(said)?).filter(|said| !said.is_empty()).unwrap_or_else(|| other.to_owned()))
    };
    let title = Some(one_line(&row.title)?).filter(|title| !title.is_empty());
    let title = title.map_or_else(|| or(&row.block_label, "탭"), Ok)?;
    let mut lines = vec![format!("# {} / {}", first(&or(&row.session_label, "세션")?, 60), first(&title, 120))];
    lines.push(format!("상태: {}", or(&row.status, "idle")?));
    let said = [("목표", &row.goal, 250), ("지금", &row.doing, 250), ("다음", &row.next_step, 200), ("질문", &row.waiting_question, 250)];
    for (name, value, most) in said {
        let value = one_line(value)?;
        if !value.is_empty() {
            lines.push(format!("{name}: {}", first(&value, most)));
        }
    }
    let open = open_texts(&row.open_json)?;
    if !open.is_empty() {
        lines.push(format!("열린 질문: {}", first(&open.join("; "), 400)));
    }
    let summary: Vec<String> = text::splitlines(shell_doc)
        .iter()
        .filter(|line| !text::strip(line).is_empty() && of_body(line))
        .map(|line| text::strip(line).to_owned())
        .collect();
    if !summary.is_empty() {
        lines.push(format!("문서: {}", first(&summary.join(" "), 600)));
    }

    let mut events = Vec::new();
    if row.kind == "omp" {
        for event in timeline.iter().rev() {
            let kind = value::str(&event.kind);
            let label = match kind.as_str() {
                "user" => "사용자",
                "assistant" => "응답",
                "tool" => "도구",
                "error" => "오류",
                "flow" => "요약",
                other => other,
            };
            let at = stamped(&event.ts)?;
            events.push(format!("- {at} [{label}] {}", first(&one_line(&event.text)?, 400)));
        }
    } else {
        for capture in shells.iter().take(5).rev() {
            let at = stamped(&capture.captured_at)?;
            events.push(format!("- {at} [{}] {}", value::str(&capture.state), first(&one_line(&capture.text)?, 300)));
        }
    }

    let header = first(&lines.join("\n"), 900);
    if events.is_empty() {
        return Ok(header);
    }
    let prefix = format!("{header}\n\n타임라인:\n");
    let budget = MAX_DOC_CHARS.saturating_sub(text::len_chars(&prefix));
    let (mut kept, mut used) = (Vec::new(), 0_usize);
    for line in events.iter().rev() {
        let cost = text::len_chars(line).saturating_add(1);
        if used.saturating_add(cost) > budget {
            let remaining = budget.saturating_sub(used).saturating_sub(1);
            if remaining > 20 {
                kept.push(first(line, i64::try_from(remaining.saturating_sub(1)).unwrap_or(i64::MAX)) + "…");
            }
            break;
        }
        kept.push(line.clone());
        used = used.saturating_add(cost);
    }
    kept.reverse();
    let doc = if kept.is_empty() { header } else { prefix + &kept.join("\n") };
    Ok(first(&doc, 3000))
}

/// The questions that a tab's stored list of them holds; none when it cannot be read.
fn open_texts(open_json: &Value) -> Result<Vec<String>> {
    let open = if value::truthy(open_json) { value::str(open_json) } else { "[]".to_owned() };
    let Some(Value::Array(items)) = loads(&open) else { return Ok(Vec::new()) };
    items.iter().filter_map(|item| item.get("text")).filter(|said| value::truthy(said)).map(one_line).collect()
}

/// `json.loads` of what another program has written. JavaScript, cutting a text in the middle of an emoji, writes half of it as a
/// lone `\udxxx`; Python keeps that half, which no database takes, and here it reads as U+FFFD.
pub fn loads(text: &str) -> Option<Value> {
    match serde_json::from_str(text) {
        Ok(value) => Some(value),
        Err(_) if text.contains("\\u") => serde_json::from_str(&paired(text)).ok(),
        Err(_) => None,
    }
}

/// The code unit of an escape, from its `u` on.
fn unit(escape: &str) -> Option<u16> {
    u16::from_str_radix(escape.strip_prefix('u')?.get(..4)?, 16).ok()
}

/// `text` with every half of a surrogate pair that stands alone made U+FFFD.
fn paired(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((plain, escape)) = rest.split_once('\\') {
        out.push_str(plain);
        let low = || escape.get(5..).and_then(|next| next.strip_prefix('\\')).and_then(unit);
        let (length, alone) = match unit(escape) {
            Some(0xD800..=0xDBFF) if low().is_some_and(|low| (0xDC00..=0xDFFF).contains(&low)) => (11, false),
            Some(0xD800..=0xDFFF) => (5, true),
            _ => (escape.chars().next().map_or(0, char::len_utf8), false),
        };
        out.push('\\');
        out.push_str(if alone { "ufffd" } else { escape.get(..length).unwrap_or(escape) });
        rest = escape.get(length..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

/// `str(Path(path))`: the name under which the place in a session log is kept.
pub fn pure_path(path: &str) -> String {
    let root = match path.strip_prefix("//") {
        Some(rest) if !rest.starts_with('/') => "//",
        _ if path.starts_with('/') => "/",
        _ => "",
    };
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
    let said = format!("{root}{}", parts.join("/"));
    if said.is_empty() { ".".to_owned() } else { said }
}

/// The name of the file in which the flow pane sums up the session of `session_file`.
pub fn flow_file(session_file: &str) -> String {
    let path = pure_path(session_file);
    let name = path.rsplit('/').next().filter(|name| *name != ".").unwrap_or_default();
    format!("{}.json", name.strip_suffix(".jsonl").unwrap_or(name))
}

/// The process that the `owner` of what Rex says of a pane names, as `int` reads it.
pub fn owner_pid(said: &Map<String, Value>) -> Option<i128> {
    let pid = said.get("owner")?.get("pid").filter(|pid| value::truthy(pid))?;
    match pid {
        Value::String(pid) => num::int_of(pid).ok(),
        other => value::int(other).or_else(|| num::trunc(other.as_f64()?).ok()),
    }
}

fn quoted(said: &str) -> String {
    num::json_dumps(&Value::String(said.to_owned()), false, false, false)
}

impl Flow {
    /// What the summary says, as one hash: the Python's, so that neither tells a summary anew that the other has told.
    pub fn digest(&self) -> String {
        // `json.dumps(payload, sort_keys=True)`, the keys written in their order
        let open: Vec<String> =
            self.open.iter().map(|one| format!("{{\"kind\": {}, \"text\": {}}}", quoted(&one.kind), quoted(&one.text))).collect();
        let said = format!(
            "{{\"doing\": {}, \"goal\": {}, \"next\": {}, \"open\": [{}], \"status\": {}, \"title\": {}}}",
            quoted(&self.doing),
            quoted(&self.goal),
            quoted(&self.next),
            open.join(", "),
            quoted(&self.status),
            quoted(&self.title),
        );
        Sha256::digest(said.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The open questions as they are stored.
    pub fn open_json(&self) -> String {
        let open: Vec<String> =
            self.open.iter().map(|one| format!("{{\"text\": {}, \"kind\": {}}}", quoted(&one.text), quoted(&one.kind))).collect();
        format!("[{}]", open.join(", "))
    }
}

/// What the database has of a tab before it is looked at anew.
#[derive(Debug)]
pub struct Before {
    pub title: String,
    pub doing: String,
    pub goal: String,
    pub next_step: String,
    pub open_json: String,
    pub flow_hash: String,
    pub updated_at: i64,
}

impl Default for Before {
    /// A tab that is not there yet.
    fn default() -> Self {
        Self {
            title: String::new(),
            doing: String::new(),
            goal: String::new(),
            next_step: String::new(),
            open_json: "[]".to_owned(),
            flow_hash: String::new(),
            updated_at: 0,
        }
    }
}

/// What a tab with an agent shows now.
#[derive(Debug)]
pub struct Heard<'a> {
    /// The title of the pane.
    pub title: &'a str,
    pub block_label: &'a str,
    /// The state of the program in the pane.
    pub state: &'a str,
    pub flow: Option<&'a Flow>,
    /// The agent's briefing sheet; an empty one is none.
    pub sheet: Option<&'a Map<String, Value>>,
    /// The newest answer in the timeline, "" when there is none.
    pub last_assistant: &'a str,
}

/// What is written of a tab with an agent.
#[derive(Debug)]
pub struct Told {
    pub title: String,
    pub status: String,
    pub goal: String,
    pub doing: String,
    pub next_step: String,
    pub waiting: String,
    pub open_json: String,
    pub flow_hash: String,
    /// When the sheet was written.
    pub sheet_ts: i128,
}

const DECIDES: &str = "사용자 결정을 기다리고 있습니다";

/// What a tab with an agent is about, from its flow summary, its sheet, its pane and what was known before: in that order.
pub fn told(heard: &Heard<'_>, before: Before) -> Result<Told, Raised> {
    let flow = heard.flow;
    let sheet = heard.sheet;
    let of_sheet = |key: &str, limit| sheet.and_then(|sheet| sheet.get(key)).map_or(Ok(String::new()), |said| safe_text(said, limit));
    let sheet_state = sheet.map(|sheet| value::said(sheet, "state")).unwrap_or_default();
    let flow_status = flow.map_or("", |flow| flow.status.as_str());
    let status = combine_state(flow_status, &sheet_state, heard.state).to_owned();

    let title = [flow.map_or("", |flow| flow.title.as_str()), heard.title, &before.title, heard.block_label];
    let title = safe(title.into_iter().find(|title| !title.is_empty()).unwrap_or("탭"), 160)?;

    let activity = of_sheet("lastActivity", 500)?;
    let doing = if let Some(doing) = flow.map(|flow| flow.doing.as_str()).filter(|doing| !doing.is_empty()) {
        safe(doing, 400)?
    } else if !activity.is_empty() {
        safe(&activity, 400)?
    } else if !heard.last_assistant.is_empty() {
        safe(&first(heard.last_assistant, 300), 400)?
    } else {
        safe(&before.doing, 400)?
    };

    let mut waiting = String::new();
    if let Some(flow) = flow.filter(|_| flow_status == "waiting_user") {
        let asked = flow.open.iter().map(|one| one.text.as_str()).find(|said| !said.is_empty());
        waiting = asked.into_iter().chain([flow.next.as_str(), &flow.doing]).find(|said| !said.is_empty()).unwrap_or(DECIDES).to_owned();
    } else if let Some(sheet) = sheet {
        waiting = of_sheet("pendingQuestion", 300)?;
        if waiting.is_empty() && sheet.get("lastAssistantIsQuestion").is_some_and(value::truthy) {
            waiting = of_sheet("lastAssistant", 300)?;
        }
    }
    if waiting.is_empty() && status != "working" {
        let candidate =
            if heard.last_assistant.is_empty() { Cow::Owned(of_sheet("lastAssistant", 500)?) } else { Cow::Borrowed(heard.last_assistant) };
        if !candidate.is_empty() && ends_with_question(&candidate)? {
            waiting = first(&candidate, 300);
        }
    }

    let sheet_ts = sheet.and_then(|sheet| sheet.get("updatedAt")).map_or(Ok(0), parse_ms_ts);
    let sheet_ts = sheet_ts.map_err(|_unfit| Raised::Python("OverflowError"))?;
    let (goal, next_step, open_json, flow_hash) = match flow {
        Some(flow) => (flow.goal.clone(), flow.next.clone(), flow.open_json(), flow.digest()),
        None => (before.goal, before.next_step, before.open_json, before.flow_hash),
    };
    Ok(Told { title, status, goal, doing, next_step, waiting: safe(&waiting, 400)?, open_json, flow_hash, sheet_ts })
}

fn column(row: &Map<String, Value>, name: &str) -> Result<String> {
    row.get(name).map_or(Ok(String::new()), one_line)
}

fn either(said: String, other: &str) -> String {
    if said.is_empty() { other.to_owned() } else { said }
}

/// One line about a tab of the database.
pub fn tab_line(row: &Map<String, Value>) -> Result<String> {
    let label = either(column(row, "session_label")?, "세션");
    let title = either(column(row, "title")?, &either(column(row, "block_label")?, "탭"));
    let status = either(column(row, "status")?, "idle");
    let mut line = format!("- {} / {} ({status})", first(&label, 60), first(&title, 120));
    for (name, key, most) in [("지금", "doing", 160), ("다음", "next_step", 120), ("질문", "waiting_question", 160)] {
        let said = column(row, key)?;
        if !said.is_empty() {
            line.push_str(&format!(" · {name}: {}", first(&said, most)));
        }
    }
    Ok(line)
}

/// What a waiting tab of the database waits for, in one line.
pub fn asked_of_him(waiting_question: &Value) -> Result<String> {
    Ok(first(&either(one_line(waiting_question)?, DECIDES), 260))
}

/// How well a tab answers a question: every word of it counts 3 when the tab is called so, 2 when it is what the tab is about, 1
/// when it was said or shown there. `tab`: its row; `timeline`, `shells`: theirs.
pub fn score(
    tokens: &[String],
    tab: &Map<String, Value>,
    timeline: &[Map<String, Value>],
    shell_doc: &str,
    shells: &[Map<String, Value>],
) -> Result<u32> {
    let joined = |keys: &[&str]| keys.iter().map(|key| value::said(tab, key)).collect::<Vec<_>>().join(" ");
    let called = text::lower(&joined(&["session_label", "title", "block_label"]));
    let open = open_texts(tab.get("open_json").unwrap_or(&Value::Null))?.join(" ");
    let about = text::lower(&joined(&["goal", "doing", "next_step", "waiting_question"])) + " " + &text::lower(&open);
    let mut heard: Vec<String> = timeline.iter().map(|event| value::said(event, "text")).collect();
    heard.push(shell_doc.to_owned());
    heard.extend(shells.iter().map(|capture| value::said(capture, "text")));
    let heard = text::lower(&heard.join(" "));
    let mut score = 0_u32;
    for token in tokens {
        for (corpus, worth) in [(&called, 3), (&about, 2), (&heard, 1)] {
            if corpus.contains(token.as_str()) {
                score = score.saturating_add(worth);
            }
        }
    }
    Ok(score)
}
