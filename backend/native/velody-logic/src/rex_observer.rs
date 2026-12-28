//! What the observer of the Rex sessions keeps of them, from `backend/rex_observer.py`: short, on one line and without secrets.

use crate::py::{
    date::DateTime,
    num::{self, NumError},
    re::{Flags, Re, ReError},
    text, value,
};
use serde_json::{Map, Value};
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
    let raw = if value::truthy(text) { value::str(text) } else { String::new() };
    Ok(text::strip(&re!(r"\s+").sub(" ", &raw)?).to_owned())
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
