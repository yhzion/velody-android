//! The rules of the context monitor, from `backend/context_monitor.py`: which panes are captured, what the model is asked about
//! them and what is made of its answer. What it keeps is `velody-store`.

use crate::py::{
    date::{DateError, strftime_system},
    num::{self, NumError},
    re::{Flags, Re, ReError},
    text, value,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::LazyLock;

pub const ACTIVE_STATES: [&str; 5] = ["working", "waiting_user", "waiting_external", "blocked", "failed"];
pub const CAPTURE_INTERVAL_S: f64 = 30.0;
pub const COMPACT_INTERVAL_S: f64 = 300.0;
pub const MAX_BLOCKS_PER_CYCLE: usize = 20;
pub const MAX_CAPTURE_CHARS: usize = 12000;
pub const MAX_CAPTURES_PER_BLOCK: u32 = 200;
pub const MAX_CAPTURES_IN_PROMPT: u32 = 8;

static ESCAPES: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]", Flags::EMPTY));

/// A session of Rex as the observer lays it out; what it does not know is empty.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Session {
    pub session_id: String,
    pub label: String,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Block {
    pub block_id: String,
    pub state: String,
    pub flow_title: String,
    pub title: String,
    pub label: String,
    pub session_file: String,
    pub sheet_source: String,
}

impl Block {
    /// The state and the title of a pane that is to be captured. One with a session log of its own is read from that log, and an idle
    /// one without a title has nothing to tell.
    pub fn looked_at(&self) -> Option<(&str, &str)> {
        if self.block_id.is_empty() || !self.session_file.is_empty() || matches!(self.sheet_source.as_str(), "briefing" | "session-jsonl") {
            return None;
        }
        let state = if self.state.is_empty() { "idle" } else { &self.state };
        let title = [&self.flow_title, &self.title, &self.label].into_iter().find(|title| !title.is_empty()).map_or("", String::as_str);
        (ACTIVE_STATES.contains(&state) || !title.is_empty()).then_some((state, title))
    }
}

/// The place `at` in a round of `len` panes: with more panes than one cycle takes, the next cycle goes on where this one stopped.
pub fn wrapped(at: usize, len: usize) -> usize {
    at.checked_rem(len).unwrap_or(0)
}

/// What a terminal shows, without its colours and cursor moves.
pub fn unescaped(shown: &str) -> Result<String, ReError> {
    ESCAPES.as_ref().map_err(Clone::clone)?.sub("", shown)
}

/// The same, stripped.
pub fn clean(shown: &str) -> Result<String, ReError> {
    Ok(text::strip(&unescaped(shown)?).to_owned())
}

/// `int(time.time())`.
pub fn seconds(now: f64) -> Result<i64, NumError> {
    i64::try_from(num::round(now.trunc())?).map_err(|_| NumError::Overflow)
}

/// A capture as it is kept.
#[derive(Debug)]
pub struct Captured {
    pub captured_at: f64,
    pub state: String,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct Message {
    pub role: &'static str,
    pub content: String,
}

/// What the model is asked for one pane, and how long it may take.
#[derive(Debug, Serialize)]
pub struct Ask {
    pub messages: [Message; 2],
    pub max_tokens: u32,
    pub timeout_s: f64,
}

/// The question about a pane: the document so far and its captures, which come newest first and are told oldest first.
pub fn question(old: Option<&str>, captures: &[Captured]) -> Result<Ask, DateError> {
    let mut prompt = "다음은 Rex 탭의 최근 터미널 캡처다. 이전 컨텍스트 문서와 최신 캡처를 합쳐 컨텍스트 문서를 갱신하라. 사용자 결정, 진행 중인 작업, 다음 행동, 에러, \
                      변경된 파일, 확인이 필요한 질문을 빠뜨리지 마라. 한국어 600자 이내. 추측하지 말고 캡처에 없는 내용은 쓰지 마라.\n\n"
        .to_owned();
    if let Some(old) = old {
        prompt.push_str("[이전 문서]\n");
        prompt.push_str(&text::slice_chars(old, None, Some(1500)));
        prompt.push_str("\n\n");
    }
    prompt.push_str("[최신 캡처]\n");
    for (nth, capture) in captures.iter().rev().enumerate() {
        if nth != 0 {
            prompt.push_str("\n\n");
        }
        let at = strftime_system("%H:%M:%S", capture.captured_at)?;
        prompt.push_str(&format!("## {at} ({})\n{}", capture.state, text::slice_chars(&capture.text, Some(-3000), None)));
    }
    let system = "너는 Rex 세션의 컨텍스트 관리자다. 사실만 간결하게 정리한다.".to_owned();
    Ok(Ask {
        messages: [Message { role: "system", content: system }, Message { role: "user", content: prompt }],
        max_tokens: 800,
        timeout_s: 60.0,
    })
}

/// The words of the model's answer: where an OpenAI answer has them, and only when there is no such place, under `content` or `text`.
pub fn content(answer: &Value) -> String {
    let choice = answer.get("choices").and_then(Value::as_array).and_then(|all| all.first());
    let said = match choice.and_then(|one| one.get("message")).and_then(|message| message.get("content")) {
        Some(content) => Some(content).filter(|content| value::truthy(content)),
        None => value::some(answer, "content").or_else(|| value::some(answer, "text")),
    };
    said.map(|said| text::strip(&value::str(said)).to_owned()).unwrap_or_default()
}

/// The document of a pane as it is kept, with its head.
pub fn doc_text(content: &str, updated_at: f64, session_label: &str, title: &str) -> Result<String, DateError> {
    let updated = strftime_system("%Y-%m-%d %H:%M:%S %Z", updated_at)?;
    Ok(format!("# {session_label} / {title}\n\nupdated: {updated}\n\n{}\n", text::strip(content)))
}

/// One line about a pane: its name and the first line of its document that is not of its head.
pub fn brief_line(session_label: &str, title: &str, content: &str) -> String {
    let lines = text::splitlines(content);
    let first = lines.iter().find(|line| !text::strip(line).is_empty() && !line.starts_with('#') && !line.starts_with("updated:"));
    let first = first.map_or("", |line| text::strip(line));
    format!("- [{session_label} / {title}] {}", text::slice_chars(first, None, Some(240)))
}
