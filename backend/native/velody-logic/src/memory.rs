//! The rules of `backend/memory.py`: what is kept of what is said, and what is told of it. The SQL and the files of the store
//! are not here: they hand in the rows and keep what comes out. The secrets are found by seven patterns with Python's Unicode
//! word and space classes.

use crate::py::date::{Date, DateError, DateTime};
use crate::py::re::{Flags, Re, ReError};
use crate::py::{num, text};
use regex::RegexSet;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value, json};
use std::collections::HashMap;

const BEFORE: &str = r"(?:^|[^\p{L}\p{N}_])";
/// Python's `\s` for `str`: the regex crate's `\s` and U+001C..U+001F.
const SPACE: &str = r"[\s\x1c-\x1f]";
// Sweeping Python re.IGNORECASE over every code point for each ASCII letter yields only four extras:
// i: İ (U+0130), ı (U+0131); k: K (U+212A); s: ſ (U+017F). The crate already folds K and ſ.
const I: &str = "iİı";

pub struct Patterns(RegexSet);

impl Patterns {
    /// Keep `BEFORE` outside `(?i)`: folding `\p{L}` would make U+0345 (a combining mark
    /// that folds with Greek iota) count as a word character, unlike Python's `\b`.
    pub fn load() -> Result<Self, String> {
        RegexSet::new([
            r"sk-[A-Za-z0-9_-]{4,}".to_owned(),
            r"ghp_[A-Za-z0-9]{4,}".to_owned(),
            format!(r"{BEFORE}(?i:xox[a-z0-9{I}-]{{2,}})"),
            format!(r"{BEFORE}AKIA[0-9A-Z]{{8,}}"),
            format!(r"{BEFORE}[0-9a-fA-F]{{40,}}(?:$|[^\p{{L}}\p{{N}}_])"),
            format!(r"비밀{SPACE}*번호"),
            // `word\b\s*[:=]`: the delimiters and spaces are not word characters.
            format!(r"{BEFORE}(?i:password|passwd|ap[{I}][_-]?key|secret[_-]?key|access[_-]?token){SPACE}*[:=]"),
        ])
        .map(Self)
        .map_err(|wrong| wrong.to_string())
    }

    pub fn is_secret(&self, text: &str) -> bool {
        self.0.is_match(text)
    }
}

/// Who a kept turn is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    System,
}

impl Role {
    #[must_use]
    pub fn of(name: &str) -> Option<Self> {
        [Self::User, Self::Assistant, Self::System].into_iter().find(|role| role.as_str() == name)
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::System => "system",
        }
    }
}

/// How far a suggestion has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionStatus {
    New,
    Offered,
    Accepted,
    Dismissed,
}

impl SuggestionStatus {
    #[must_use]
    pub fn of(name: &str) -> Option<Self> {
        [Self::New, Self::Offered, Self::Accepted, Self::Dismissed].into_iter().find(|status| status.as_str() == name)
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Offered => "offered",
            Self::Accepted => "accepted",
            Self::Dismissed => "dismissed",
        }
    }
}

pub const FACT_KINDS: [&str; 6] = ["identity", "preference", "habit", "relationship", "project", "schedule"];
const FACT_LABELS: [&str; 6] = ["보스 정보", "선호", "습관", "관계", "프로젝트", "일정"];
/// An answer so long after his words belongs to something else, in seconds.
const ANSWERED_S: f64 = 180.0;
/// Of the newest turns or tasks of a period so many are looked at.
pub const ARCHIVE_ROWS: i64 = 2000;
/// They name the archive itself, and nothing in it.
const ARCHIVE_WORDS: [&str; 10] = ["대화", "얘기", "이야기", "내용", "저장", "보관", "보관함", "팟캐스트", "맡긴", "일들"];
/// Of each kind so many stand on the page of the archive.
pub const PAGE_ROWS: usize = 60;
const WEEKDAYS: &str = "월화수목금토일";
const TERM_CLEAN: &str = " \t\r\n,.;:!?~…'\"“”‘’()[]{}";

#[rustfmt::skip]
const HANGUL_STOPWORDS: [&str; 126] = [
    "그래서", "그리고", "하지만", "그러니까", "그런데", "근데", "그래", "그냥",
    "진짜", "정말", "너무", "아주", "매우", "조금", "좀더", "오늘", "지금", "아까",
    "나중", "먼저", "다시", "이제", "해줘", "할게", "해서", "해요", "합니다", "있어",
    "없어", "뭐야", "뭐지", "어떤", "이런", "그런", "저런", "모든", "하나", "둘째",
    "대해", "위해", "통해", "때문", "정도", "이번", "다음", "지난", "제발", "아니",
    "맞아", "좋아", "같아", "싶어", "할래", "해야", "되는", "거야", "거지", "건데",
    "이랑", "저랑", "그랑", "에서", "으로", "처럼", "보다", "마다", "부터", "까지",
    "한테", "에게", "이나", "거나", "제가", "저는", "나는", "내가", "우리", "너는",
    "네가", "이거", "그거", "저거", "이게", "그게", "저게", "여기", "거기", "저기",
    "하는", "하고", "하면", "해라", "이다", "있다", "없다", "같은", "다른", "가장",
    "지금은", "오늘은", "그때", "이걸", "그걸", "저걸", "이번에", "혹시", "일단",
    "약간", "거의", "계속", "항상", "자주", "가끔", "이미", "아직", "벌써", "같이",
    "함께", "혼자", "서로", "다른거", "무슨", "누구", "어디", "언제", "어떻게",
];

#[rustfmt::skip]
const ASCII_STOPWORDS: [&str; 72] = [
    "the", "and", "for", "you", "are", "but", "not", "was", "were", "this", "that",
    "with", "have", "has", "had", "from", "they", "them", "then", "than", "there",
    "here", "what", "when", "where", "which", "who", "how", "why", "can", "will",
    "just", "like", "also", "into", "your", "our", "its", "about", "been", "would",
    "could", "should", "yeah", "okay", "yes", "all", "any", "some", "one", "two",
    "out", "off", "now", "let", "get", "got", "use", "using", "make", "made", "did",
    "does", "doing", "very", "too", "more", "most", "much", "many", "such", "only",
];

pub const DISTILL_PROMPT: &str = r#"너는 사용자의 음성 비서 '벨로디'의 장기 기억 정리 담당이다.
대화에서 오래 기억할 만한 사실(facts), 사용자의 말투(style), 도움이 될 제안(suggestions)을 뽑아라.
반드시 설명이나 코드 펜스 없이 아래 형식의 JSON 객체 하나만 한국어로 출력하라.
{"facts":[{"key":"영문_소문자_키","value":"값","kind":"identity|preference|habit|relationship|project|schedule","confidence":0.0,"evidence":"근거가 된 원문"}],
 "style":{"speech":"말투","length":"답변 길이 선호","tone":"분위기"},
 "suggestions":[{"text":"사용자에게 제안할 말","reason":"제안 이유"}]}
규칙:
- 이미 있는 사실(current_facts)과 겹치면 더 정확한 값으로 갱신하라.
- 비밀번호, 토큰, API 키 같은 민감 정보는 fact, style, suggestion 어디에도 저장하지 마라.
- 확실하지 않으면 facts에 넣지 마라. 없으면 빈 배열/빈 객체로 두라."#;

fn hangul(c: char) -> bool {
    matches!(c, '가'..='힣')
}

/// The words of a sentence worth remembering: the Korean ones first, then the Latin ones.
pub fn extract_terms(said: &str) -> Vec<&str> {
    let korean = said.split(|c| !hangul(c)).filter(|term| term.chars().nth(1).is_some() && !HANGUL_STOPWORDS.contains(term));
    // a run of letters, digits and `_` is a word from its first letter on
    let latin = said
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .map(|run| run.trim_start_matches(|c: char| !c.is_ascii_alphabetic()))
        .filter(|term| term.len() >= 3 && !ASCII_STOPWORDS.iter().any(|one| one.eq_ignore_ascii_case(term)));
    korean.chain(latin).collect()
}

/// "X가 아니라 Y", "Y라고 했잖아 X 말고", "X 말고 Y".
pub struct Corrections {
    /// Each with whether it says the right word first.
    said: [(Re, bool); 3],
    ending: Re,
}

impl Corrections {
    pub fn load() -> Result<Self, String> {
        let re = |pattern| Re::new(pattern, Flags::EMPTY).map_err(|wrong| wrong.to_string());
        Ok(Self {
            said: [
                (
                    re(
                        r#"([^\s,.;:!?"'“”‘’]+?)\s*(?:이라고|라고)\s*했(?:잖아요?|었어|어|는데|다)?\s*,?\s*([^\s,.;:!?"'“”‘’]+?)\s*(?:은|는|이|가|을|를)?\s*말고"#,
                    )?,
                    true,
                ),
                (re(r#"([^\s,.;:!?"'“”‘’]+?)\s*(?:이|가)?\s*(?:아니라|아니고|아니라서)\s*,?\s*([^\s,.;:!?"'“”‘’]+)"#)?, false),
                (re(r#"([^\s,.;:!?"'“”‘’]+?)\s*(?:은|는|이|가|을|를)?\s*말고\s*,?\s*([^\s,.;:!?"'“”‘’]+)"#)?, false),
            ],
            ending: re(r"(?:이라고|라고|입니다|이에요|예요|이야|야|다|요)$")?,
        })
    }

    pub fn clean_term(&self, term: &str) -> Result<String, ReError> {
        let bare = self.ending.sub("", text::strip_of(term, TERM_CLEAN))?;
        Ok(text::strip_of(&bare, TERM_CLEAN).to_owned())
    }

    /// The wrong and the right word of a correction he has spoken.
    pub fn detect(&self, said: &str) -> Result<Option<(String, String)>, ReError> {
        let said = text::strip(said);
        for (pattern, right_first) in &self.said {
            let Some(found) = pattern.search(said)? else {
                continue;
            };
            let first = self.clean_term(found.group(1).unwrap_or(""))?;
            let second = self.clean_term(found.group(2).unwrap_or(""))?;
            let (wrong, right) = if *right_first { (second, first) } else { (first, second) };
            if !wrong.is_empty() && !right.is_empty() && wrong != right {
                return Ok(Some((wrong, right)));
            }
        }
        Ok(None)
    }
}

/// The JSON object a model has written, with or without a fence around it.
pub fn parse_json_object(written: &str) -> Option<Map<String, Value>> {
    let mut body = text::strip(written);
    if let Some(fenced) = body.strip_prefix("```") {
        let language = fenced.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        body = text::lstrip(language);
        if let Some(inside) = body.strip_suffix("```") {
            body = text::rstrip(inside);
        }
    }
    serde_json::from_str(body).ok()
}

/// As many of `lines` as fit in `max_chars` characters, the last one cut.
pub fn fit_lines<S: AsRef<str>>(lines: impl IntoIterator<Item = S>, max_chars: i64) -> String {
    let Ok(max_chars) = usize::try_from(max_chars) else {
        return String::new();
    };
    let (mut out, mut used) = (String::new(), 0_usize);
    for line in lines {
        let line = line.as_ref();
        if line.is_empty() {
            continue;
        }
        let separator = usize::from(!out.is_empty());
        let Some(remaining) = max_chars.checked_sub(used.saturating_add(separator)).filter(|left| *left > 0) else {
            break;
        };
        if separator == 1 {
            out.push('\n');
        }
        let length = line.chars().count();
        if length > remaining {
            out.extend(line.chars().take(remaining));
            break;
        }
        out.push_str(line);
        used = used.saturating_add(separator).saturating_add(length);
    }
    out
}

/// A spoken period: from, up to but not including, and what she calls it.
pub type Period = (f64, f64, String);

/// Reads the periods he speaks of.
pub struct Periods(Re);

impl Periods {
    pub fn load() -> Result<Self, String> {
        let date = r"(?:(\d{4})[-년.])?(\d{1,2})[-월.](\d{1,2})일?";
        Re::new(date, Flags::EMPTY).map(Self).map_err(|wrong| wrong.to_string())
    }

    /// The period `when` names, seen from `today`; "" is everything. `Err(Value)` for one that is not known.
    pub fn read(&self, when: &str, today: Date) -> Result<Period, DateError> {
        let midnight = |day: Date| DateTime::midnight(day).timestamp();
        let said = when.replace(' ', "");
        if matches!(said.as_str(), "" | "전체" | "전부") {
            return Ok((0.0, midnight(today.add_days(1)?)?, "전체".to_owned()));
        }
        let monday = today.add_days(today.weekday().saturating_neg())?;
        let first = Date::new(today.year(), today.month(), 1)?;
        let ago = |days: i64| today.add_days(days.saturating_neg()).map(|day| (day, day));
        let mut letters = said.chars();
        let weekday = (said.chars().count() == 3 && said.ends_with("요일")).then(|| letters.next()).flatten();
        let weekday = weekday.and_then(|day| WEEKDAYS.chars().position(|one| one == day));
        let (start, end) = match said.as_str() {
            "오늘" => ago(0)?,
            "어제" => ago(1)?,
            "그제" | "그저께" => ago(2)?,
            "이번주" => (monday, today),
            "지난주" => (monday.add_days(-7)?, monday.add_days(-1)?),
            "이번달" => (first, today),
            "지난달" => {
                let last = first.add_days(-1)?;
                (Date::new(last.year(), last.month(), 1)?, last)
            }
            _ => match weekday {
                Some(day) => {
                    let day = i64::try_from(day).map_err(|_wrong| DateError::Value)?;
                    ago(today.weekday().saturating_sub(day).rem_euclid(7))?
                }
                None => {
                    let found = self.0.fullmatch(&said).map_err(|_wrong| DateError::Value)?.ok_or(DateError::Value)?;
                    let number = |group| found.group(group).map_or(Ok(0), num::int_of).map_err(|_wrong| DateError::Value);
                    let (year, month, day) = (number(1)?, number(2)?, number(3)?);
                    let month = i8::try_from(month).map_err(|_wrong| DateError::Value)?;
                    let day = i8::try_from(day).map_err(|_wrong| DateError::Value)?;
                    let in_year = if year == 0 { i128::from(today.year()) } else { year };
                    let in_year = i16::try_from(in_year).map_err(|_wrong| DateError::Value)?;
                    let mut start = Date::new(in_year, month, day)?;
                    // without a year, the last such day there was
                    if year == 0 && start > today {
                        start = Date::new(in_year.saturating_sub(1), month, day)?;
                    }
                    (start, start)
                }
            },
        };
        Ok((midnight(start)?, midnight(end.add_days(1)?)?, text::strip(when).to_owned()))
    }
}

pub fn day_and_time(at: f64) -> Result<String, DateError> {
    DateTime::from_timestamp(at)?.strftime("%m-%d %H:%M")
}

/// A line of a conversation as it is kept.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Turn {
    pub id: i64,
    /// As the column holds it: the page is given a whole number where it is one.
    pub ts: Number,
    pub role: String,
    pub text: String,
}

/// An exchange: id, time, his words, hers.
pub type Talk = (i64, Number, String, String);

/// Every exchange in `turns` (the newest first), the oldest first.
pub fn talks(turns: &[Turn]) -> Vec<Talk> {
    let seconds = |at: &Number| at.as_f64().unwrap_or(f64::NAN);
    let mut talks: Vec<Talk> = Vec::new();
    for row in turns.iter().rev() {
        if row.role == "user" {
            talks.push((row.id, row.ts.clone(), row.text.clone(), String::new()));
        } else if let Some(talk) = talks.last_mut().filter(|talk| seconds(&row.ts) - seconds(&talk.1) < ANSWERED_S) {
            let hers = format!("{} {}", talk.3, row.text);
            talk.3 = text::lstrip(&hers).to_owned();
        }
    }
    talks
}

/// Until when nothing Velody says is kept, after she is told to hush for `seconds` more.
pub fn hush(hushed: f64, now: f64, seconds: f64) -> f64 {
    let until = now + seconds;
    if until > hushed { until } else { hushed }
}

/// What of `said` is kept as a turn of `role`; `None`: nothing.
pub fn recorded(role: Role, said: &str, hushed: f64, now: f64) -> Option<&str> {
    let said = text::strip(said);
    (!said.is_empty() && !(role == Role::Assistant && now < hushed)).then_some(said)
}

/// The wrong and the right word to be learned; `None` when there is nothing to learn.
pub fn to_learn<'a>(wrong: &'a str, right: &'a str) -> Option<(&'a str, &'a str)> {
    let (wrong, right) = (text::strip(wrong), text::strip(right));
    (!wrong.is_empty() && !right.is_empty() && wrong != right).then_some((wrong, right))
}

/// `said` with the known corrections, the longest wrong word first. A Latin word is replaced where it stands alone, in any case.
pub fn correct(said: &str, pairs: &[(String, String)]) -> Result<String, ReError> {
    let mut pairs: Vec<&(String, String)> = pairs.iter().collect();
    pairs.sort_by_key(|(wrong, _)| std::cmp::Reverse(wrong.chars().count()));
    let mut out = said.to_owned();
    for (wrong, right) in pairs {
        if wrong.is_empty() || right.is_empty() || wrong == right {
            continue;
        }
        if wrong.is_ascii() {
            let alone = format!("(?<![A-Za-z0-9_]){}(?![A-Za-z0-9_])", regex::escape(wrong));
            out = Re::new(&alone, Flags::IGNORECASE)?.sub_with(&out, |_, _| Ok(right.clone()))?;
        } else if wrong.chars().nth(1).is_some() {
            out = out.replace(wrong.as_str(), right);
        }
    }
    Ok(out)
}

/// What `distill` answers: whether it has run, how much it has read and learned, and why not.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub ok: bool,
    pub turns: usize,
    pub facts: usize,
    pub style: usize,
    pub suggestions: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The answer where nothing is read at all: without a model, or where no turn is asked for.
pub fn not_distilled(has_model: bool, max_turns: i64) -> Option<Outcome> {
    if !has_model {
        return Some(Outcome { reason: Some("no_llm"), ..Outcome::default() });
    }
    (max_turns <= 0).then(|| Outcome { ok: true, ..Outcome::default() })
}

/// A fact about him as it is kept.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Fact {
    pub key: String,
    pub value: String,
    pub kind: String,
    pub confidence: f64,
    #[serde(default)]
    pub evidence: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub text: String,
    pub reason: String,
}

/// What the model is asked, with what is known and what he has said (the oldest first): the system words and his.
pub fn distill_messages(facts: &[Fact], turns: &[(String, String)]) -> [Value; 2] {
    let turns: Vec<Value> = turns.iter().map(|(role, said)| json!({"role": role, "text": said})).collect();
    let payload = json!({"current_facts": facts, "turns": turns});
    [
        json!({"role": "system", "content": DISTILL_PROMPT}),
        json!({"role": "user", "content": num::json_dumps(&payload, false, false, false)}),
    ]
}

/// What the model has found, made fit to be kept: facts, style and suggestions.
#[derive(Debug, Default)]
pub struct Distilled {
    pub facts: Vec<Fact>,
    pub style: Vec<(String, String)>,
    pub suggestions: Vec<Suggestion>,
}

/// Python's `float()` of what a model has written for a number.
fn confidence(written: Option<&Value>) -> f64 {
    let number = match written {
        None => Some(0.5),
        Some(Value::Bool(flag)) => Some(f64::from(u8::from(*flag))),
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(words)) => num::float_of(words).ok(),
        Some(_) => None,
    };
    let number = number.unwrap_or(0.5);
    // `max(0.0, min(1.0, x))`, which takes what is no number for 1
    let most = if number < 1.0 { number } else { 1.0 };
    if most > 0.0 { most } else { 0.0 }
}

impl Patterns {
    /// Lines that hold a secret, or are empty, are left out of what a model has found.
    pub fn distilled(&self, data: &Map<String, Value>) -> Distilled {
        let stripped = |item: &Value, name: &str| item.get(name).and_then(Value::as_str).map(|words| text::strip(words).to_owned());
        let items = |name| data.get(name).and_then(Value::as_array).into_iter().flatten().filter(|item| item.is_object());
        let mut out = Distilled::default();
        for item in items("facts") {
            let key = item.get("key").filter(|key| crate::py::value::truthy(key)).map(crate::py::value::str).unwrap_or_default();
            let key = text::strip(&key).to_owned();
            let Some(value) = stripped(item, "value").filter(|value| !value.is_empty()) else {
                continue;
            };
            let evidence = stripped(item, "evidence").unwrap_or_default();
            if key.is_empty() || self.is_secret(&key) || self.is_secret(&value) || self.is_secret(&evidence) {
                continue;
            }
            let kind = item.get("kind").and_then(Value::as_str).filter(|kind| FACT_KINDS.contains(kind)).unwrap_or("preference");
            out.facts.push(Fact { key, value, kind: kind.to_owned(), confidence: confidence(item.get("confidence")), evidence });
        }
        for (key, value) in data.get("style").and_then(Value::as_object).into_iter().flatten() {
            let (key, Some(value)) = (text::strip(key), value.as_str().map(text::strip)) else {
                continue;
            };
            if !key.is_empty() && !value.is_empty() && !self.is_secret(value) {
                out.style.push((key.to_owned(), value.to_owned()));
            }
        }
        for item in items("suggestions") {
            let Some(said) = stripped(item, "text").filter(|said| !said.is_empty()) else {
                continue;
            };
            let reason = stripped(item, "reason").unwrap_or_default();
            if !self.is_secret(&said) && !self.is_secret(&reason) {
                out.suggestions.push(Suggestion { text: said, reason });
            }
        }
        out
    }

    /// The result of a piece of work without its lines that hold a secret; `None`: its order holds one and it is not kept.
    pub fn kept_result(&self, order: &str, result: &str) -> Option<String> {
        if self.is_secret(order) {
            return None;
        }
        Some(text::splitlines(result).into_iter().filter(|line| !self.is_secret(line)).collect::<Vec<_>>().join("\n"))
    }

    fn may_be_told(&self, talk: &Talk) -> bool {
        !self.is_secret(&talk.2) && !self.is_secret(&talk.3)
    }
}

/// What Velody knows about him. `facts` the surest first, `vocab` the most used first, `topics`: his last requests, the
/// newest first, empty where the caller carries those itself.
pub fn card_context(facts: &[Fact], style: &[(String, String)], vocab: &[String], topics: &[String], max_chars: i64) -> String {
    let mut lines = Vec::new();
    let (mut name, mut call, mut others) = (None, None, Vec::new());
    for fact in facts.iter().filter(|fact| fact.kind == "identity") {
        if name.is_none() && matches!(fact.key.as_str(), "name" | "이름" | "본명") {
            name = Some(fact.value.as_str());
        } else if call.is_none() && matches!(fact.key.as_str(), "call" | "호칭" | "별명" | "nickname") {
            call = Some(fact.value.as_str());
        } else {
            others.push(fact.value.as_str());
        }
    }
    let name = name.filter(|name| !name.is_empty()).map(str::to_owned);
    let call = call.filter(|call| !call.is_empty()).map(|call| format!("호칭: {call}"));
    let parts: Vec<String> = name.into_iter().chain(call).chain(others.into_iter().map(str::to_owned)).collect();
    if !parts.is_empty() {
        lines.push(format!("보스: {}", parts.join(", ")));
    }
    if !style.is_empty() {
        let first = ["speech", "length", "tone"];
        let known = first.iter().filter_map(|key| style.iter().find(|(one, _)| one == key));
        let values = known.chain(style.iter().filter(|(key, _)| !first.contains(&key.as_str())));
        lines.push(format!("말투: {}", values.map(|(_, value)| value.as_str()).collect::<Vec<_>>().join(", ")));
    }
    for (kind, label) in [("preference", "선호"), ("project", "프로젝트")] {
        let of_kind: Vec<String> =
            facts.iter().filter(|fact| fact.kind == kind).map(|fact| format!("{}={}", fact.key, fact.value)).collect();
        if !of_kind.is_empty() {
            lines.push(format!("{label}: {}", of_kind.join(", ")));
        }
    }
    if !vocab.is_empty() {
        lines.push(format!("자주 쓰는 용어: {}", vocab.join(", ")));
    }
    if !topics.is_empty() {
        let short = |said: &String| {
            let mut said = text::split(said).join(" ");
            if let Some((end, _)) = said.char_indices().nth(40) {
                said.truncate(end);
                said.push('…');
            }
            said
        };
        lines.push(format!("최근 대화 주제: {}", topics.iter().rev().map(short).collect::<Vec<_>>().join(" / ")));
    }
    fit_lines(lines, max_chars)
}

/// All that an agent is told about him: facts the surest first, then style, corrections (wrong, right, how often) and the
/// suggestions still open.
pub fn agent_context(
    facts: &[Fact],
    style: &[(String, String)],
    corrections: &[(String, String, i64)],
    suggestions: &[Suggestion],
    max_chars: i64,
) -> String {
    let mut lines = Vec::new();
    for (kind, label) in FACT_KINDS.iter().zip(FACT_LABELS) {
        let of_kind: Vec<&Fact> = facts.iter().filter(|fact| fact.kind == *kind).collect();
        if of_kind.is_empty() {
            continue;
        }
        lines.push(format!("[{label}]"));
        for fact in of_kind {
            let evidence = if fact.evidence.is_empty() { String::new() } else { format!(", 근거: {}", fact.evidence) };
            lines.push(format!("- {}: {} (확신도 {}{evidence})", fact.key, fact.value, num::fixed(fact.confidence, 2)));
        }
    }
    if !style.is_empty() {
        lines.push("[말투]".to_owned());
        lines.extend(style.iter().map(|(key, value)| format!("- {key}: {value}")));
    }
    if !corrections.is_empty() {
        lines.push("[교정]".to_owned());
        lines.extend(corrections.iter().map(|(wrong, right, count)| format!("- {wrong} → {right} ({count}회)")));
    }
    if !suggestions.is_empty() {
        lines.push("[제안]".to_owned());
        lines.extend(suggestions.iter().map(|one| {
            let why = if one.reason.is_empty() { String::new() } else { format!(" (이유: {})", one.reason) };
            format!("- {}{why}", one.text)
        }));
    }
    fit_lines(lines, max_chars)
}

/// The last lines of the conversation that fit, from (role, words), the newest first.
pub fn recent_transcript<'a>(rows: impl IntoIterator<Item = (&'a str, &'a str)>, max_chars: i64) -> String {
    let Ok(mut budget) = usize::try_from(max_chars) else {
        return String::new();
    };
    if budget == 0 {
        return String::new();
    }
    let mut chosen: Vec<String> = Vec::new();
    for (role, said) in rows {
        let label = match role {
            "user" => "보스",
            "assistant" => "벨로디",
            "system" => "시스템",
            other => other,
        };
        let line = format!("{label}: {said}");
        let cost = line.chars().count().saturating_add(usize::from(!chosen.is_empty()));
        if let Some(left) = budget.checked_sub(cost) {
            budget = left;
            chosen.push(line);
            continue;
        }
        if chosen.is_empty() {
            // of a single line that is too long, its end
            let skip = line.chars().count().saturating_sub(budget);
            chosen.push(line.chars().skip(skip).collect());
        }
        break;
    }
    chosen.reverse();
    chosen.join("\n")
}

/// A piece of work he has handed over, as the store has it.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Task {
    pub job: String,
    /// When it was handed over, or on the page: when it last changed.
    pub at: f64,
    pub order: String,
    pub state: String,
    pub result: String,
}

fn holds_any(words: &[String], texts: [&str; 2]) -> bool {
    words.is_empty() || words.iter().any(|word| texts.iter().any(|one| text::lower(one).contains(word.as_str())))
}

/// What of the talks and tasks of a period (each the newest first) holds one of the words of `about`, the oldest first, as
/// Velody is told it. What others said around him is none of it.
pub fn archive(patterns: &Patterns, turns: &[Turn], tasks: &[Task], about: &str) -> Result<Value, DateError> {
    let terms = extract_terms(about);
    let terms = if terms.is_empty() { text::split(about) } else { terms };
    let words: Vec<String> = terms.into_iter().filter(|word| !ARCHIVE_WORDS.contains(word)).map(text::lower).collect();
    let mut said = Vec::new();
    for talk in talks(turns) {
        if holds_any(&words, [&talk.2, &talk.3]) && patterns.may_be_told(&talk) {
            said.push(json!({"at": day_and_time(talk.1.as_f64().unwrap_or(f64::NAN))?, "boss": talk.2, "velody": talk.3}));
        }
    }
    let mut done = Vec::new();
    for task in tasks.iter().rev().filter(|task| holds_any(&words, [&task.order, &task.result])) {
        let state = match task.state.as_str() {
            "working" => "하는 중",
            "done" => "끝났다",
            "failed" => "끝내지 못했다",
            "stopped" => "보스가 멈췄다",
            other => other,
        };
        done.push(json!({"at": day_and_time(task.at)?, "order": task.order, "state": state, "result": task.result}));
    }
    Ok(json!({"talks": said, "tasks": done}))
}

/// His archive for the page, the latest first; with `words`, what holds all of them. `files`: the names of the documents of
/// each job.
pub fn kept(patterns: &Patterns, turns: &[Turn], tasks: &[Task], files: &HashMap<String, Vec<String>>, words: &str, limit: usize) -> Value {
    let wanted: Vec<String> = text::split(&text::lower(words)).into_iter().map(str::to_owned).collect();
    let holds = |texts: &mut dyn Iterator<Item = &str>| {
        let all = text::lower(&texts.collect::<Vec<_>>().join(" "));
        wanted.iter().all(|word| all.contains(word.as_str()))
    };
    let names = |job: &str| files.get(job).map(Vec::as_slice).unwrap_or_default();
    let shown = tasks.iter().filter(|task| {
        holds(&mut [task.order.as_str(), task.result.as_str()].into_iter().chain(names(&task.job).iter().map(String::as_str)))
    });
    let shown = shown.take(limit).map(|task| {
        json!({"id": task.job, "at": task.at, "order": task.order, "state": task.state, "result": task.result, "files": names(&task.job)})
    });
    let all = talks(turns);
    let said = all
        .iter()
        .rev()
        .filter(|talk| holds(&mut [talk.2.as_str(), talk.3.as_str()].into_iter()) && patterns.may_be_told(talk))
        .take(limit);
    let said = said.map(|(id, at, boss, velody)| json!({"id": id, "at": at, "boss": boss, "velody": velody}));
    json!({"tasks": shown.collect::<Vec<_>>(), "talks": said.collect::<Vec<_>>()})
}

#[cfg(test)]
mod tests {
    use super::{Fact, Patterns, Suggestion, Task, Turn, agent_context, archive, card_context, correct, kept, recent_transcript};
    use std::collections::HashMap;

    // What follows works on rows of the store, which no case can hand to Python: it is judged here, as `test_memory.py` does.
    fn fact(kind: &str, key: &str, value: &str) -> Fact {
        Fact { key: key.to_owned(), value: value.to_owned(), kind: kind.to_owned(), confidence: 0.875, evidence: String::new() }
    }

    fn turn(id: i64, ts: u32, role: &str, said: &str) -> Turn {
        Turn { id, ts: ts.into(), role: role.to_owned(), text: said.to_owned() }
    }

    #[test]
    fn corrections_replace_the_longest_first_and_latin_words_only_where_they_stand_alone() {
        let pairs = [("on", "off"), ("홍영", "송영"), ("홍영주", "송영주"), ("요", "죠")].map(|(a, b)| (a.to_owned(), b.to_owned()));
        assert_eq!(correct("홍영주 on ON Python 요", &pairs).ok().as_deref(), Some("송영주 off off Python 요"));
    }

    #[test]
    fn what_is_known_is_told_in_its_order_and_cut_to_the_room() {
        let facts = [fact("identity", "nickname", "보스님"), fact("identity", "name", "현"), fact("preference", "차", "보리차")];
        let style = [("x", "y"), ("tone", "편안"), ("speech", "반말")].map(|(a, b)| (a.to_owned(), b.to_owned()));
        let topics = ["나중".to_owned(), "가".repeat(41)];
        let card = card_context(&facts, &style, &["Rust".to_owned()], &topics, 900);
        let last = format!("최근 대화 주제: {}… / 나중", "가".repeat(40));
        assert_eq!(card, format!("보스: 현, 호칭: 보스님\n말투: 반말, 편안, y\n선호: 차=보리차\n자주 쓰는 용어: Rust\n{last}"));
        let why = Suggestion { text: "쉬어요".to_owned(), reason: "늦음".to_owned() };
        let told = agent_context(&facts[2..], &[], &[("홍".to_owned(), "송".to_owned(), 2)], &[why], 3000);
        assert_eq!(told, "[선호]\n- 차: 보리차 (확신도 0.88)\n[교정]\n- 홍 → 송 (2회)\n[제안]\n- 쉬어요 (이유: 늦음)");
        assert_eq!(recent_transcript([("assistant", "네"), ("user", "불 켜")], 900), "보스: 불 켜\n벨로디: 네");
        assert_eq!(recent_transcript([("user", "0123456789")], 4), "6789");
    }

    #[test]
    fn the_archive_holds_no_secret_and_only_what_is_asked_about() {
        let patterns = Patterns::load().expect("compile secret patterns");
        let turns = [turn(3, 20, "user", "password: x"), turn(2, 11, "assistant", "Rust 좋아요"), turn(1, 10, "user", "언어 얘기")];
        let task = |job: &str, order: &str| Task {
            job: job.to_owned(),
            at: 0.0,
            order: order.to_owned(),
            state: "done".to_owned(),
            result: String::new(),
        };
        let tasks = [task("b", "Rust 조사"), task("a", "저녁")];
        let found = archive(&patterns, &turns, &tasks, "rust 대화").expect("times are in range");
        assert_eq!((found["talks"].as_array().map(Vec::len), found["tasks"][0]["order"].as_str()), (Some(1), Some("Rust 조사")));
        assert_eq!(found["tasks"][0]["state"], "끝났다");
        let files = HashMap::from([("a".to_owned(), vec!["보고서.md".to_owned()])]);
        let shown = kept(&patterns, &turns, &tasks, &files, "보고", 60);
        assert_eq!((shown["tasks"][0]["id"].as_str(), shown["talks"].as_array().map(Vec::len)), (Some("a"), Some(0)));
    }

    #[test]
    fn secret_patterns_keep_python_case_and_word_boundaries() {
        let patterns = Patterns::load().expect("compile secret patterns");
        let cases = [
            ("api_key:", true),
            ("apİ_key:", true),
            ("apı_key:", true),
            ("xoxı-", true),
            ("\u{0345}xoxo-", true),
            ("ιxoxo-", false),
            ("\u{0345}password:", true),
            ("ιpassword:", false),
        ];
        let mut wrong = Vec::new();
        for (text, expected) in cases {
            let actual = patterns.is_secret(text);
            if actual != expected {
                wrong.push(format!("{text:?}: {actual}, expected {expected}"));
            }
        }
        assert_eq!(wrong, Vec::<String>::new(), "secret patterns must preserve Python Unicode case and word boundaries");
    }
}
