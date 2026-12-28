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
    let text = clip(value, limit)?;
    Ok(if has_secret(&text)? { String::new() } else { text })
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
    Ok(if at > 0 { strftime_system("%m-%d %H:%M", at as f64)? } else { "--".to_owned() })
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
    let open = if value::truthy(&row.open_json) { value::str(&row.open_json) } else { "[]".to_owned() };
    if let Ok(Value::Array(items)) = serde_json::from_str(&open) {
        let open = items.iter().filter_map(|item| item.get("text")).filter(|said| value::truthy(said)).map(one_line);
        let open = open.collect::<Result<Vec<_>>>()?;
        if !open.is_empty() {
            lines.push(format!("열린 질문: {}", first(&open.join("; "), 400)));
        }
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
