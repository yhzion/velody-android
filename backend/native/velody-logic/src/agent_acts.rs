//! Validation and consent wording for frozen proposals. This module does not perform proposed acts.
#![allow(clippy::arithmetic_side_effects, reason = "bounded time, size and display arithmetic")]
use crate::{
    phrases::hour_ko,
    py::{date::DateTime, num, text},
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};

#[derive(Debug)]
pub enum Error {
    Refused(String),
    Value,
    Key,
    Io(std::io::Error),
}
fn refuse(s: impl Into<String>) -> Error {
    Error::Refused(s.into())
}
fn regex(p: &str) -> Option<Regex> {
    Regex::new(p).ok()
}
fn matches(p: &Option<Regex>, s: &str) -> bool {
    p.as_ref().is_some_and(|r| r.is_match(s))
}
fn unseen(c: char) -> bool {
    matches!(c, '\u{ad}'|'\u{34f}'|'\u{61c}'|'\u{115f}'|'\u{1160}'|'\u{17b4}'|'\u{17b5}'|'\u{180b}'..='\u{180f}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{2800}'|'\u{3164}'|'\u{fe00}'..='\u{fe0f}'|'\u{feff}'|'\u{ffa0}'|'\u{fff0}'..='\u{fffb}'|'\u{1bca0}'..='\u{1bca3}'|'\u{1d173}'..='\u{1d17a}'|'\u{e0000}'..='\u{e0fff}')
}
pub fn clean<'a>(value: &'a str, what: &str, limit: i64, lines: bool, script: bool) -> Result<&'a str, Error> {
    let s = text::strip(value);
    if s.is_empty() {
        return Err(refuse(format!("{what}: 비어 있다")));
    }
    if usize::try_from(limit).is_ok_and(|n| s.chars().count() > n) || limit < 0 {
        return Err(refuse(format!("{what}: {limit}자까지만 된다. 보스가 다 읽고 정해야 한다")));
    }
    let (mut space, mut newline) = (0_u32, 0_u32);
    for c in s.chars() {
        let printable = text::isprintable(c.encode_utf8(&mut [0; 4]));
        space = if c != '\n' && text::is_space(c) { space.saturating_add(1) } else { 0 };
        newline = if c == '\n' { newline.saturating_add(1) } else { 0 };
        if unseen(c) || !(printable || lines && c == '\n' || script && c == '\t') || space > if script { 40 } else { 3 } || newline >= 4 {
            return Err(refuse(format!("{what}: 보이지 않는 글자나 긴 빈칸이 들어 있다")));
        }
    }
    Ok(s)
}
pub fn words<'a>(value: &'a str, what: &str, limit: i64) -> Result<&'a str, Error> {
    let s = clean(value, what, limit, false, false)?;
    if !s.chars().next().is_some_and(|c| text::isalnum(c.encode_utf8(&mut [0; 4]))) {
        return Err(refuse(format!("{what}: 글자나 숫자로 시작해야 한다")));
    }
    Ok(s)
}
fn line(s: &str, limit: usize) -> String {
    let clean: String = s
        .chars()
        .map(|c| {
            if unseen(c) || !text::isprintable(c.encode_utf8(&mut [0; 4])) {
                ' '
            } else if c == '\'' {
                '’'
            } else {
                c
            }
        })
        .collect();
    let clean = text::split(&clean).join(" ");
    if clean.chars().count() <= limit { clean } else { clean.chars().take(limit.saturating_sub(1)).chain(['…']).collect() }
}
fn folder(s: &str) -> Option<&'static str> {
    Some(match s {
        "Documents" => "문서",
        "Downloads" => "다운로드",
        "Desktop" => "바탕화면",
        "Pictures" => "사진",
        "Music" => "음악",
        "Videos" => "동영상",
        _ => return None,
    })
}
static ORDERS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)^(?:agents?|claude|gemini|qwen|codex|skill|cursor|copilot|conventions|warp|makefile|cmakelists|requirements|constraints|readme\.agents?)\b.*\.(?:md|txt)$",
    )
});
static SECRET: LazyLock<Option<Regex>> = LazyLock::new(|| regex(include_str!("agent_acts/secret.regex").trim_end()));
pub fn paper(name: &str) -> bool {
    let file = name.rsplit('/').find(|p| !p.is_empty() && *p != ".").unwrap_or_default();
    let suffix = file.trim_start_matches('.').rsplit_once('.').map(|(_, s)| text::lower(s));
    suffix.is_some_and(|s| {
        matches!(
            s.as_str(),
            "txt"
                | "md"
                | "csv"
                | "tsv"
                | "xlsx"
                | "docx"
                | "pptx"
                | "pdf"
                | "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "mp3"
                | "m4a"
                | "wav"
                | "mp4"
                | "srt"
                | "ics"
                | "zip"
        )
    }) && !matches(&ORDERS, name)
}

pub struct Paths<'a> {
    pub home: &'a Path,
    pub code: &'a Path,
}
impl Paths<'_> {
    pub fn place(
        &self,
        value: &str,
        resolve: impl Fn(&Path) -> std::io::Result<PathBuf>,
        is_symlink: impl Fn(&Path) -> bool,
    ) -> Result<PathBuf, Error> {
        let s = clean(value, "경로", 600, false, false)?;
        let expanded = ["~", "/home/agent"]
            .into_iter()
            .find_map(|head| s.strip_prefix(head).filter(|r| r.is_empty() || r.starts_with('/')))
            .map(|rest| self.home.join(rest.trim_start_matches('/')));
        let asked: PathBuf = expanded.as_deref().unwrap_or_else(|| Path::new(s)).components().collect();
        let double_root = expanded.is_none() && s.starts_with("//") && !s.starts_with("///");
        let name = asked.file_name().ok_or_else(|| refuse(format!("~/로 시작하는 온전한 경로로 쓴다: {value}")))?;
        if !asked.is_absolute() || asked.components().any(|p| p == Component::ParentDir) {
            return Err(refuse(format!("~/로 시작하는 온전한 경로로 쓴다: {value}")));
        }
        let check = |path: &Path| -> Result<PathBuf, Error> {
            let full = resolve(path).map_err(Error::Io)?;
            let prefix: String = double_root.then_some('/').into_iter().chain(path.to_string_lossy().chars()).take(120).collect();
            let parts = full.strip_prefix(self.home).map_err(|_| refuse(format!("보스의 홈 폴더 밖이라 볼 수 없다: {prefix}")))?;
            if parts.iter().next().is_some_and(|p| matches!(p.to_str(), Some("snap" | "node_modules" | "Library" | "lost+found")))
                || parts.iter().any(|p| {
                    let s = p.to_string_lossy();
                    s.starts_with('.') || matches(&SECRET, &s)
                })
            {
                return Err(refuse(format!("숨은 파일이거나 비밀이라 볼 수 없다: {prefix}")));
            }
            Ok(full)
        };
        let parent = asked.parent().ok_or(Error::Value)?;
        let place = check(parent)?.join(name);
        if place == self.home || place.parent() == Some(self.home) && folder(&name.to_string_lossy()).is_some() {
            return Err(refuse("그 폴더 자체는 다룰 수 없다"));
        }
        if !is_symlink(&place) {
            drop(check(&place)?);
        }
        let name = name.to_string_lossy();
        if name.starts_with('.') || matches(&SECRET, &name) {
            return Err(refuse("숨은 파일이나 비밀은 다룰 수 없다"));
        }
        if place.starts_with(self.code) {
            return Err(refuse(
                "벨로디가 지금 돌고 있는 자기 코드라 여기서 바꿀 수 없다. 만든 것은 ~/Documents/벨로디/에 놓고, 벨로디 앱을 고치는 일로 따로 부탁해 달라고 보스에게 말한다",
            ));
        }
        Ok(place)
    }
    fn named(&self, path: &str) -> Result<String, Error> {
        let mut parts = Path::new(path).strip_prefix(self.home).map_err(|_| Error::Value)?.iter().filter_map(|p| p.to_str()).peekable();
        let first = parts.next().ok_or(Error::Value)?;
        if parts.peek().is_none() {
            return Ok(format!("홈/{first}"));
        }
        Ok(std::iter::once(folder(first).unwrap_or(first)).chain(parts).collect::<Vec<_>>().join("/"))
    }
    pub fn copy_name(&self, file: &File) -> Result<String, Error> {
        file.copy_of
            .as_deref()
            .filter(|s| !s.is_empty())
            .map_or_else(|| Ok(String::new()), |path| Ok(format!(", '{}'의 사본", self.named(path)?)))
    }
    pub fn files(&self, files: &[Attachment]) -> Result<String, Error> {
        if files.is_empty() {
            return Ok(String::new());
        }
        let desc = files
            .iter()
            .map(|a| Ok(format!("{} ({}{})", a.name, size(a.size), self.copy_name(&a.file)?)))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(format!(
            "\n붙이는 파일 {}개: {}{}",
            files.len(),
            desc.join(", "),
            texts(files.iter().map(|a| (a.name.clone(), &a.file)), f64::INFINITY)
        ))
    }
    pub fn read(&self, files: &[String]) -> Result<String, Error> {
        static HOME_WORD: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"~/(\w+)"));
        let mut seen = BTreeSet::new();
        let mut names = Vec::new();
        for s in files {
            let s = if s.starts_with("명령의 결과: ") { "실행한 작업의 결과" } else { s };
            if !seen.insert(s) {
                continue;
            }
            let named = if let Some(path) = s.strip_prefix("~/") {
                self.named(self.home.join(path).to_str().ok_or(Error::Value)?)?
            } else {
                HOME_WORD
                    .as_ref()
                    .map_or_else(
                        || s.into(),
                        |r| {
                            r.replace_all(s, |m: &regex::Captures<'_>| {
                                m.get(1)
                                    .and_then(|v| folder(v.as_str()))
                                    .map_or_else(|| m.get(0).map_or("", |v| v.as_str()).to_owned(), str::to_owned)
                            })
                        },
                    )
                    .into_owned()
            };
            names.push(line(&named, 120));
        }
        if names.is_empty() {
            return Ok(String::new());
        }
        let count = names.len();
        let mut out = format!("\n이 일이 읽은 것: {}", names.into_iter().take(12).collect::<Vec<_>>().join(", "));
        if count > 12 {
            out.push_str(&format!(" 외 {}개", count - 12));
        }
        Ok(out)
    }
}
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Account {
    Company,
    Google,
}
impl Account {
    fn mail(self) -> &'static str {
        match self {
            Self::Company => "회사 메일",
            Self::Google => "지메일",
        }
    }
    fn calendar(self) -> &'static str {
        match self {
            Self::Company => "회사 일정",
            Self::Google => "구글 일정",
        }
    }
}
pub fn account(said: &str, key: &str) -> Result<Account, Error> {
    match text::lower(text::strip(said)).as_str() {
        "company" => Ok(Account::Company),
        "google" => Ok(Account::Google),
        _ => Err(refuse(format!("{key}는 company(회사)나 google(구글, 지메일)이다"))),
    }
}
#[derive(Deserialize, Serialize)]
pub struct Tab {
    block: String,
    session_id: String,
    session: String,
    tab: String,
    title: String,
}
pub fn tab(block: &str, tabs: std::io::Result<Vec<Tab>>) -> Result<Tab, Error> {
    let mut t =
        tabs.map_err(Error::Io)?.into_iter().find(|t| t.block == block).ok_or_else(|| refuse("그런 탭이 없다. rex_tabs로 먼저 찾는다"))?;
    (t.session, t.tab, t.title) = (line(&t.session, 60), line(&t.tab, 60), line(&t.title, 60));
    Ok(t)
}
pub fn size(bytes: f64) -> String {
    let (unit, label) = [(1e9, "GB"), (1e6, "MB"), (1e3, "KB")].into_iter().find(|(unit, _)| bytes >= *unit).unwrap_or((1., "B"));
    format!("{}{label}", num::fixed(bytes / unit, 1))
}
#[derive(Deserialize, Default)]
pub struct File {
    #[serde(rename = "is")]
    copy_of: Option<String>,
    text: Option<String>,
    #[serde(default, deserialize_with = "present")]
    code: bool,
    holds: Option<Vec<Held>>,
    #[serde(default)]
    more: i64,
}
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(d).map(|_| true)
}
#[derive(Deserialize)]
struct Held {
    name: String,
    #[serde(flatten)]
    file: File,
}
#[derive(Deserialize)]
pub struct Attachment {
    name: String,
    size: f64,
    #[serde(flatten)]
    file: File,
}
fn comma(n: usize) -> String {
    num::comma(i64::try_from(n).unwrap_or(i64::MAX))
}
pub fn texts<'a>(files: impl IntoIterator<Item = (String, &'a File)>, mut room: f64) -> String {
    let (mut shown, mut long, mut unseen) = (String::new(), Vec::new(), Vec::new());
    let (mut held, mut loose) = (Vec::new(), Vec::new());
    for (name, f) in files {
        if let Some(items) = &f.holds {
            held.extend(items.iter().map(|h| (format!("{name}/{}", h.name), &h.file)));
        } else {
            loose.push((name, f));
        }
    }
    for (name, f) in held.into_iter().chain(loose) {
        if f.code {
            continue;
        }
        if let Some(s) = &f.text {
            let n = s.chars().count();
            let len = f64::from(u32::try_from(n).unwrap_or(u32::MAX));
            if len > room {
                long.push(format!("{name} ({}자)", comma(n)));
            } else {
                room -= len;
                shown.push_str(&format!("\n{name}에 적힌 것 전부:\n{s}"));
            }
        } else {
            unseen.push(name);
        }
    }
    if !long.is_empty() {
        shown.push_str(&format!("\n길어서 여기에 싣지 않은 파일: {}", long.join(", ")));
    }
    if !unseen.is_empty() {
        shown.push_str(&format!("\n내용을 여기서 볼 수 없는 파일: {}", unseen.join(", ")));
    }
    shown
}
fn inside(items: &[(String, &File)]) -> String {
    let mut out = String::new();
    for (name, file) in items {
        if let Some(holds) = &file.holds {
            let list = holds.iter().map(|h| h.name.as_str()).collect::<Vec<_>>().join(", ");
            out.push_str(&format!("\n{name} 폴더에 든 파일: {}", if list.is_empty() { "없음" } else { &list }));
            if file.more != 0 {
                out.push_str(&format!(" 외 {}개", num::comma(file.more)));
            }
        }
    }
    out
}
pub fn taken(busy: Option<&[String]>) -> String {
    match busy {
        None => "\n그 시간에 다른 일정이 있는지는 확인하지 못했어요.".into(),
        Some([]) => String::new(),
        Some(b) => format!("\n그 시간에 이미 일정이 {}개 있어요: {}", b.len(), b.join(", ")),
    }
}

#[derive(Deserialize)]
pub struct Frozen {
    about: Option<String>,
    #[serde(default)]
    read: Vec<String>,
    #[serde(flatten)]
    kind: Act,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Act {
    Place {
        files: Vec<Placement>,
    },
    Move {
        moves: Vec<Move>,
    },
    Delete {
        paths: Vec<Deletion>,
    },
    Mail {
        from: Account,
        to: Vec<String>,
        cc: Vec<String>,
        bcc: Vec<String>,
        subject: String,
        body: String,
        files: Vec<Attachment>,
    },
    MailMove {
        to: MailFolder,
        mails: Vec<MailItem>,
    },
    CalAdd {
        account: Account,
        title: String,
        place: String,
        start: String,
        end: String,
        whole: bool,
        #[serde(default, deserialize_with = "nullable")]
        busy: Option<Option<Vec<String>>>,
    },
    CalChange {
        account: Account,
        title: String,
        at: String,
        changes: Changes,
        people: i64,
        recurring: bool,
        #[serde(default, deserialize_with = "nullable")]
        busy: Option<Option<Vec<String>>>,
    },
    CalDelete {
        account: Account,
        title: String,
        at: String,
        people: i64,
        recurring: bool,
        mine: bool,
    },
    Telegram {
        body: String,
        files: Vec<Attachment>,
    },
    Web {
        what: String,
        body: String,
        searches: i64,
        pages: i64,
        more: bool,
    },
    Command {
        #[serde(rename = "where")]
        location: String,
    },
    PhoneUse {
        name: String,
        device: String,
    },
    PhoneStep {
        name: String,
        device: String,
        step: PhoneStep,
        touches: Touches,
    },
    MacPlace {
        to: String,
        files: Vec<Attachment>,
    },
    TabNew {
        name: String,
        body: String,
    },
    TabSay {
        tab: Tab,
        body: String,
    },
    TabClose {
        tab: Tab,
    },
}
#[derive(Deserialize)]
struct Placement {
    to: String,
    #[serde(default, deserialize_with = "non_null")]
    over: Option<bool>,
    left: bool,
    #[serde(flatten)]
    file: File,
}
fn nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}
fn non_null<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Over {
        Flag(bool),
        Fields(std::collections::BTreeMap<String, serde::de::IgnoredAny>),
        Null(()),
    }
    Ok(Some(match Over::deserialize(d)? {
        Over::Flag(b) => b,
        Over::Fields(m) => !m.is_empty(),
        Over::Null(()) => false,
    }))
}
#[derive(Deserialize)]
struct Move {
    from: String,
    to: String,
    asks: bool,
    #[serde(flatten)]
    file: File,
}
#[derive(Deserialize)]
struct Deletion {
    path: String,
    folder: bool,
    files: i64,
    size: f64,
    #[serde(flatten)]
    file: File,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum MailFolder {
    Trash,
    Archive,
    Spam,
}
#[derive(Deserialize)]
struct MailItem {
    id: String,
    from: String,
    subject: String,
    at: String,
}
#[derive(Deserialize)]
struct Changes {
    start: Option<String>,
    end: Option<String>,
    whole: Option<bool>,
    title: Option<String>,
    place: Option<String>,
}
#[derive(Deserialize)]
struct PhoneStep {
    #[serde(rename = "do")]
    action: String,
    x: Option<i64>,
    y: Option<i64>,
}
#[derive(Deserialize)]
struct Touches {
    label: String,
    app: String,
    typed: Vec<String>,
    shows: Vec<String>,
}

static DATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"^\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2})?(?:\.\d{1,7})?(?:Z|[+-]\d{2}:?\d{2})?)?\z"));
fn when(s: &str, what: &str) -> Result<DateTime, Error> {
    let s = text::strip(s);
    if !matches(&DATE, s) {
        return Err(refuse(if s.is_empty() {
            format!("{what}: 시각이 적혀 있지 않다")
        } else {
            format!("{what}: 2026-12-25T15:00 꼴의 시각으로 적는다. {}는 시각이 아니다", s.chars().take(40).collect::<String>())
        }));
    }
    let read = DateTime::fromisoformat(s).map_err(|_| refuse(format!("{what}: 시각을 읽을 수 없다")))?;
    // Frozen calendar values use Seoul local time; explicit offsets are converted to it.
    if read.offset().is_some() {
        let offset = crate::py::date::Offset::from_seconds(9 * 3600).map_err(|_| Error::Value)?;
        DateTime::from_timestamp_offset(read.timestamp().map_err(|_| Error::Value)?, offset).map_err(|_| Error::Value)
    } else {
        Ok(read)
    }
}
fn calendar_time(start: &str, end: &str, whole: bool) -> Result<String, Error> {
    let (a, b) = (when(start, "시작")?, when(end, "끝")?);
    let day = |at: DateTime| {
        let d = at.date();
        let week = "월화수목금토일".chars().nth(usize::try_from(d.weekday()).unwrap_or_default()).unwrap_or(' ');
        format!("{}월 {}일({week})", d.month(), d.day())
    };
    let said = |at: DateTime| {
        let h = hour_ko(i64::from(at.hour()));
        if at.minute() == 0 { h } else { format!("{h} {}분", at.minute()) }
    };
    let mut out = day(a);
    if whole {
        let n = b.date().days_since(a.date()) - i64::from((b.hour(), b.minute()) < (a.hour(), a.minute()));
        if n > 1 {
            let finish = b.date().add_days(-1).map_err(|_| Error::Value)?;
            out.push_str(&format!("부터 {:02}월 {:02}일까지", finish.month(), finish.day()));
        }
        out.push_str(" 하루 종일");
    } else {
        out.push_str(&format!(" {}", said(a)));
        if a.date() != b.date() {
            out.push_str(&format!("부터 {} {}까지", day(b), said(b)));
        } else if b.hour() != 0 || b.minute() != 0 {
            out.push_str(&format!("부터 {}까지", said(b)));
        }
    }
    Ok(out)
}

pub type Question = (String, &'static str, String);
fn q(shown: String, label: &'static str, spoken: impl Into<String>) -> Option<Question> {
    Some((shown, label, spoken.into()))
}
impl Paths<'_> {
    pub fn question(&self, a: &Frozen) -> Result<Option<Question>, Error> {
        Ok(self.asks(a)?.map(|(shown, label, spoken)| match a.about.as_deref().filter(|s| !s.is_empty()) {
            Some(about) => (format!("{about}\n{shown}"), label, format!("{about} {spoken}")),
            None => (shown, label, spoken),
        }))
    }
    pub fn asks(&self, a: &Frozen) -> Result<Option<Question>, Error> {
        let read = || self.read(&a.read);
        Ok(match &a.kind {
            Act::Place { files } => {
                if files.iter().any(|f| f.over.is_none()) {
                    return Err(Error::Key);
                }
                let (over, new): (Vec<_>, Vec<_>) = files.iter().partition(|f| f.over == Some(true) || f.left);
                let ours = self.home.join("Documents/벨로디");
                let strange: Vec<_> = new
                    .into_iter()
                    .filter(|f| {
                        let to = Path::new(&f.to);
                        !(to.parent().is_some_and(|p| p.starts_with(&ours)) && to.file_name().and_then(|s| s.to_str()).is_some_and(paper))
                    })
                    .collect();
                if over.is_empty() && strange.is_empty() {
                    return Ok(None);
                }
                let describe = |rows: &[&Placement]| {
                    rows.iter()
                        .map(|f| Ok(self.named(&f.to)? + &self.copy_name(&f.file)?))
                        .collect::<Result<Vec<String>, Error>>()
                        .map(|s| s.join(", "))
                };
                let mut shown = String::new();
                if !over.is_empty() {
                    shown.push_str(&format!(
                        "파일 {}개를 새 내용으로 바꿀까요? 전 것은 따로 남아 있어요: {}",
                        over.len(),
                        describe(&over)?
                    ));
                }
                if !strange.is_empty() {
                    if !shown.is_empty() {
                        shown.push('\n');
                    }
                    shown.push_str(&format!("새 파일 {}개를 여기에 놓을까요? {}", strange.len(), describe(&strange)?));
                }
                let named = over.iter().chain(&strange).map(|f| Ok((self.named(&f.to)?, &f.file))).collect::<Result<Vec<_>, Error>>()?;
                shown.push_str(&texts(named, 8000.));
                let (label, verb) = if over.is_empty() { ("놓기", "놓을까요") } else { ("바꾸기", "바꿀까요") };
                q(shown, label, format!("파일 {}개를 {verb}?", over.len().saturating_add(strange.len())))
            }
            Act::Move { moves } => {
                let asked: Vec<_> = moves.iter().filter(|f| f.asks).collect();
                if asked.is_empty() {
                    return Ok(None);
                }
                let spoken = format!("{}개를 옮기거나 이름을 바꿀까요?", asked.len());
                let mut shown = spoken.clone();
                let mut named = Vec::new();
                for f in &asked {
                    let from = self.named(&f.from)?;
                    shown.push_str(&format!("\n{from} → {}", self.named(&f.to)?));
                    named.push((from, &f.file));
                }
                if asked.len() < moves.len() {
                    shown.push_str(&format!("\n그 밖에 {}개는 이름 그대로 옮겨요.", moves.len().saturating_sub(asked.len())));
                }
                shown.push_str(&inside(&named));
                shown.push_str(&texts(named, 8000.));
                q(shown, "옮기기", spoken)
            }
            Act::Delete { paths } => {
                let mut named = Vec::new();
                let mut display = Vec::new();
                let mut n = 0_i64;
                let mut total = 0.;
                for p in paths {
                    let name = self.named(&p.path)?;
                    display.push(if p.folder {
                        format!("{name} 폴더 전체 (파일 {}개, {})", num::comma(p.files), size(p.size))
                    } else {
                        format!("{name} ({})", size(p.size))
                    });
                    n = n.saturating_add(p.files);
                    total += p.size;
                    named.push((name, &p.file));
                }
                let n = num::comma(n);
                q(
                    format!("파일 {n}개, {}를 휴지통에 버릴까요? {}{}", size(total), display.join(", "), inside(&named)),
                    "휴지통에 버리기",
                    format!("파일 {n}개를 휴지통에 버릴까요?"),
                )
            }
            Act::Mail { from, to, cc, bcc, subject, body, files } => {
                let mut people = to.join(", ");
                if !cc.is_empty() {
                    people.push_str(&format!(", 참조 {}", cc.join(", ")));
                }
                if !bcc.is_empty() {
                    people.push_str(&format!(", 숨은 참조 {}", bcc.join(", ")));
                }
                let sender = from.mail();
                let n = to.len().saturating_add(cc.len()).saturating_add(bcc.len());
                q(
                    format!(
                        "{people}에게 메일을 보낼까요?\n보내는 계정: {sender}\n제목: {subject}{}{}\n내용: {body}",
                        self.files(files)?,
                        read()?
                    ),
                    "메일 보내기",
                    format!("{sender}로 {n}명에게 메일을 보낼까요? 받는 사람과 내용은 화면에 있어요."),
                )
            }
            Act::MailMove { to, mails } => {
                let (word, label) = match to {
                    MailFolder::Trash => ("휴지통에 버릴까요?", "휴지통에 버리기"),
                    MailFolder::Archive => ("보관함으로 옮길까요?", "보관하기"),
                    MailFolder::Spam => ("스팸함으로 옮길까요?", "스팸으로 옮기기"),
                };
                let prefix = format!("메일 {}통을 {word}", mails.len());
                let mut shown = prefix.clone();
                for m in mails {
                    let sender =
                        if m.id.starts_with("company:") || m.id.starts_with("microsoft:") { Account::Company } else { Account::Google };
                    shown.push_str(&format!("\n{} · {} · {} · {}", sender.mail(), line(&m.from, 50), line(&m.subject, 80), m.at));
                }
                q(shown, label, format!("{prefix} 어느 메일인지는 화면에 있어요."))
            }
            Act::CalAdd { account, title, place, start, end, whole, busy } => {
                let name = account.calendar();
                let when = calendar_time(start, end, *whole)?;
                let place = if place.is_empty() { String::new() } else { format!("\n장소: {place}") };
                let part = if when.chars().next_back().is_some_and(|c| (i64::from(u32::from(c)) - 0xac00).rem_euclid(28) != 0) {
                    "이에요"
                } else {
                    "예요"
                };
                q(
                    format!("{name}에 넣을까요?\n{title}\n{when}{place}{}", taken(busy.as_ref().ok_or(Error::Key)?.as_deref())),
                    "일정 넣기",
                    format!("{name}에 넣을까요? {when}{part}. 내용은 화면에 있어요."),
                )
            }
            Act::CalChange { account, title, at, changes, people, recurring, busy } => {
                let mut rows = Vec::new();
                if let Some(s) = &changes.start {
                    rows.push(format!(
                        "시간: {}",
                        calendar_time(s, changes.end.as_deref().ok_or(Error::Key)?, changes.whole.unwrap_or(!s.contains('T')))?
                    ));
                }
                for (name, value) in [("제목", &changes.title), ("장소", &changes.place)] {
                    if let Some(v) = value {
                        rows.push(format!("{name}: {v}"));
                    }
                }
                let mut note = String::new();
                if *people != 0 {
                    note.push_str(&format!("\n참석자 {people}명에게 변경 알림이 가요."));
                }
                if *recurring {
                    note.push_str("\n반복 일정 가운데 이번 것만 바뀌어요.");
                }
                q(
                    format!(
                        "{}을 고칠까요?\n지금: {title}, {at}\n바꿀 것\n{}{note}{}",
                        account.calendar(),
                        rows.join("\n"),
                        taken(busy.as_ref().ok_or(Error::Key)?.as_deref())
                    ),
                    "일정 고치기",
                    "일정을 고칠까요? 무엇이 바뀌는지는 화면에 있어요.",
                )
            }
            Act::CalDelete { account, title, at, people, recurring, mine } => {
                let mut note = String::new();
                if *recurring {
                    note.push_str("\n반복 일정 가운데 이번 것만 지워져요.");
                }
                if !mine {
                    note.push_str("\n보스가 만든 일정이 아니라서 내 일정에서 지워져요.");
                } else if *people != 0 {
                    note.push_str(&format!("\n참석자 {people}명에게 취소 알림이 가요."));
                }
                q(
                    format!("{}에서 지울까요?\n{title}, {at}{note}", account.calendar()),
                    "일정 지우기",
                    "이 일정을 지울까요? 어느 일정인지는 화면에 있어요.",
                )
            }
            Act::Telegram { body, files } => q(
                format!("보스의 텔레그램으로 보낼까요?{}{}\n내용: {body}", self.files(files)?, read()?),
                "텔레그램 보내기",
                "보스의 텔레그램으로 보낼까요? 내용은 화면에 있어요.",
            ),
            Act::Web { what, body, searches, pages, more } => {
                let asks = if *more {
                    "그 사이 보스의 것을 더 읽었어요. 인터넷에서 계속 찾아볼까요?"
                } else {
                    "보스의 파일이나 탭을 읽은 일이에요. 이제 인터넷에서도 찾아볼까요?"
                };
                q(
                    format!(
                        "{asks} 검색 {searches}번, 페이지 {pages}쪽까지예요. 찾는 말에 읽은 내용이 섞일 수 있고, 어느 페이지를 여는지로도 조금은 새어 나갈 수 있어요.{}\n첫 {what}: {body}",
                        read()?
                    ),
                    "찾아보기",
                    "보스의 파일이나 탭을 읽은 일인데 인터넷에서도 찾아볼까요? 읽은 것과 처음 찾을 말은 화면에 있어요.",
                )
            }
            Act::Command { location } => {
                let device = if location == "mac" { "맥에서" } else { "컴퓨터에서" };
                let note = if a.about.is_none() {
                    " 무엇을 하는 작업인지 설명이 없으니, 모르시면 누르지 마세요."
                } else {
                    ""
                };
                let s = format!("{device} 이 작업을 해도 될까요?{note}");
                q(s.clone(), "실행하기", s)
            }
            Act::PhoneUse { name, device } => {
                let name = phone_name(name, device);
                q(
                    format!(
                        "{name}({device})을 원격으로 조작해 확인해도 될까요? 이 일에서는 지금 한 번만 물어요. 화면의 글과 사진은 언어 모델 회사로 보내져요. 보내기, 전화, 삭제, 결제처럼 되돌리기 어려운 것은 그때 다시 물을게요."
                    ),
                    "허락",
                    format!("{name}을 원격으로 조작해도 될까요?"),
                )
            }
            Act::PhoneStep { name, device, step, touches } => {
                let name = phone_name(name, device);
                let (asked, label) = match step.action.as_str() {
                    "text" => ("비밀번호 칸일 수 있는 곳에 글을 넣을까요?".into(), "넣기"),
                    "scroll" => ("전화 화면을 쓸어 넘길까요? 전화를 받거나 끊게 될 수 있어요.".into(), "넘기기"),
                    _ if !touches.label.is_empty() => (format!("'{}'을(를) 누를까요?", touches.label), "누르기"),
                    _ => (
                        format!(
                            "이름이 적혀 있지 않은 곳(가로 {}, 세로 {})을 누를까요? 무슨 일이 일어날지 화면의 글만으로는 알 수 없어요.",
                            step.x.ok_or(Error::Key)?,
                            step.y.ok_or(Error::Key)?
                        ),
                        "누르기",
                    ),
                };
                let prefix = format!("{name}에서 {asked}");
                let mut shown = prefix.clone();
                if !touches.app.is_empty() {
                    shown.push_str(&format!("\n앱: {}", touches.app));
                }
                if !touches.typed.is_empty() {
                    shown.push_str(&format!("\n입력해 둔 글: {}", touches.typed.join(" / ")));
                }
                if !touches.shows.is_empty() {
                    shown.push_str(&format!("\n화면에 적힌 것: {}", touches.shows.join(" · ")));
                }
                q(shown, label, format!("{prefix} 내용은 화면에 있어요."))
            }
            Act::MacPlace { to, files } => {
                q(format!("맥의 {to}에 파일을 놓을까요?{}", self.files(files)?), "맥에 놓기", "맥에 파일을 놓을까요?")
            }
            Act::TabNew { name, body } => {
                let prefix = format!("'{name}' 탭을 새로 만들까요?");
                let shown = if body.is_empty() { prefix.clone() } else { format!("{prefix}\n시킬 일: {body}") };
                q(shown, "탭 만들기", prefix)
            }
            Act::TabSay { tab, body } => q(
                format!("{}에 이렇게 전할까요?\n{body}", tab_name(tab)),
                "전하기",
                format!("'{}' 탭에 전할까요? 전할 말은 화면에 있어요.", tab.tab),
            ),
            Act::TabClose { tab } => {
                q(format!("{}을 닫을까요? 거기서 돌던 일도 끝나요.", tab_name(tab)), "탭 닫기", format!("'{}' 탭을 닫을까요?", tab.tab))
            }
        })
    }
}
fn tab_name(t: &Tab) -> String {
    let path = [t.session.as_str(), t.tab.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" / ");
    if t.title.is_empty() { format!("'{path}' 탭") } else { format!("'{path}' 탭({})", t.title) }
}
fn phone_name(name: &str, device: &str) -> String {
    let n = if name.is_empty() { device } else { name };
    format!("'{n}' 폰")
}
