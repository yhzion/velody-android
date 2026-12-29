//! Validation and consent wording for frozen proposals, and the words of what came of them. `velody_out::acts` performs them.
use crate::{
    agent_reach::{in_home, line, secret_name, unseen},
    consent::_syllable,
    phrases::hour_ko,
    py::{
        date::DateTime,
        num,
        raised::Raised,
        re::{Flags, Re},
        text, value,
    },
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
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
    Index,
    Io(std::io::Error),
}
impl From<Raised> for Error {
    fn from(wrong: Raised) -> Self {
        match wrong {
            Raised::Ours("Refused", words) => Self::Refused(words),
            Raised::Python("FileNotFoundError") => Self::Io(std::io::ErrorKind::NotFound.into()),
            Raised::Python("OSError") => Self::Io(std::io::ErrorKind::Other.into()),
            Raised::Python("KeyError") => Self::Key,
            _ => Self::Value,
        }
    }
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
            let written: String = double_root.then_some('/').into_iter().chain(path.to_string_lossy().chars()).collect();
            Ok(in_home(self.home, &written, |_| resolve(path))?)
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
        if name.starts_with('.') || secret_name(&name)? {
            return Err(refuse("숨은 파일이나 비밀은 다룰 수 없다"));
        }
        if place.starts_with(self.code) || self.code.starts_with(&place) {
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
            .map(|a| Ok::<_, Error>(format!("{} ({}{})", a.name, size(a.size), self.copy_name(&a.file)?)))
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
            out.push_str(&format!(" 외 {}개", count.saturating_sub(12)));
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
    /// What runs there; a frozen act of before does not say.
    #[serde(default)]
    program: String,
    session: String,
    tab: String,
    title: String,
}
impl Tab {
    /// Whether what is typed at what runs there is taken as words. In any other program it may run as a command: at once in a shell or over
    /// ssh, and in a program that does not read what is typed when the shell behind it does.
    pub fn takes_words(&self) -> bool {
        const AGENTS: [&str; 7] = ["omp", "claude", "codex", "opencode", "gemini", "agy", "pi"];
        AGENTS.contains(&self.program.as_str())
    }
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
    text: Option<String>,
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
        let n = b.date().days_since(a.date()).saturating_sub(i64::from((b.hour(), b.minute()) < (a.hour(), a.minute())));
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
                let part = if when.chars().next_back().is_some_and(|c| _syllable(c).2 != 0) { "이에요" } else { "예요" };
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
                if step.action == "text" {
                    shown.push_str(&format!("\n넣을 글: {}", step.text.as_deref().ok_or(Error::Key)?));
                }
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

impl Paths<'_> {
    /// Whether `place` lies where new papers need no button.
    pub fn ours(&self, place: &Path) -> bool {
        place.starts_with(self.home.join("Documents/벨로디"))
    }

    /// Whether `place` lies in one of his folders, where things may be moved.
    pub fn own(&self, place: &Path) -> Result<bool, Error> {
        let first = place.strip_prefix(self.home).map_err(|_| Error::Value)?.iter().next();
        Ok(first.ok_or(Error::Index)?.to_str().is_some_and(|first| folder(first).is_some()))
    }
}

/// `Path(name).name`
fn file_name(path: &str) -> &str {
    path.rsplit('/').find(|part| !part.is_empty() && *part != ".").unwrap_or_default()
}

/// (name, text) of what is a program's in this act. He is not shown it but told what it does; such files are marked `code`.
pub fn programs(act: &mut Map<String, Value>) -> Result<Vec<(Value, Value)>, Error> {
    let kind = act.get("kind").ok_or(Error::Key)?.clone();
    if kind == "command" {
        return Ok(vec![("command".into(), act.get("command").ok_or(Error::Key)?.clone())]);
    }
    let to = act.get("to").cloned();
    let mut found = Vec::new();
    let mut of = |item: &mut Value| -> Result<(), Error> {
        let item = item.as_object_mut().ok_or(Error::Value)?;
        // what it becomes
        let name = if kind == "mac_place" {
            to.clone().ok_or(Error::Key)?
        } else {
            match item.get("to").filter(|to| value::truthy(to)) {
                Some(to) => to.clone(),
                None => item.get("name").ok_or(Error::Key)?.clone(),
            }
        };
        let name = name.as_str().ok_or(Error::Value)?.to_owned();
        let mut note = |file: &mut Value, becomes: Option<&str>| -> Result<(), Error> {
            let file = file.as_object_mut().ok_or(Error::Value)?;
            let becomes = match becomes {
                Some(becomes) => becomes,
                None => file.get("name").ok_or(Error::Key)?.as_str().ok_or(Error::Value)?,
            };
            let becomes = file_name(becomes).to_owned();
            if let Some(text) = file.get("text").filter(|_| !paper(&becomes)).cloned() {
                file.insert("code".to_owned(), Value::Bool(true));
                found.push((becomes.into(), text));
            }
            Ok(())
        };
        if item.get("holds").is_some_and(value::truthy) {
            let held = item.get_mut("holds").and_then(Value::as_array_mut).ok_or(Error::Value)?;
            held.iter_mut().try_for_each(|file| note(file, None))
        } else {
            let mut whole = Value::Object(std::mem::take(item));
            let noted = note(&mut whole, Some(&name));
            if let Value::Object(whole) = whole {
                *item = whole;
            }
            noted
        }
    };
    if let Some(files) = act.get_mut("files") {
        files.as_array_mut().ok_or(Error::Value)?.iter_mut().try_for_each(&mut of)?;
    }
    if let Some(moves) = act.get_mut("moves") {
        for item in moves.as_array_mut().ok_or(Error::Value)? {
            if value::truthy(item.get("asks").ok_or(Error::Key)?) {
                of(item)?;
            }
        }
    }
    Ok(found)
}

/// Characters of a text that goes out, of a text that a program may take for its own, and of a command line.
const TEXT: i64 = 3000;
const COMMAND: i64 = 400;

/// What a job has written for `key`, as `clean` takes it: a text or a whole number; anything else is nothing.
pub fn given_text(said: Option<&Value>) -> String {
    match said {
        Some(said) if (said.is_string() || value::int(said).is_some()) && value::truthy(said) => value::str(said),
        _ => String::new(),
    }
}

fn cleaned(given: &Map<String, Value>, key: &str, what: &str, limit: i64) -> Result<String, Error> {
    clean(&given_text(given.get(key)), what, limit, false, false).map(str::to_owned)
}

fn body(given: &Map<String, Value>) -> Result<String, Error> {
    clean(&given_text(given.get("text")), "내용", TEXT, true, false).map(str::to_owned)
}

/// A mail as it is to be sent, but for its files.
#[derive(Serialize)]
pub struct Mail {
    pub from: Account,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub body: String,
}

pub fn mail(given: &Map<String, Value>) -> Result<Mail, Error> {
    let address = Regex::new(r"^(?:[A-Za-z0-9._%+\-]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)+)$").map_err(|_| Error::Value)?;
    let people = |key: &str| -> Result<Vec<String>, Error> {
        let named: Vec<&Value> = match given.get(key).filter(|v| value::truthy(v)) {
            Some(one @ Value::String(_)) => vec![one],
            Some(Value::Array(many)) => many.iter().collect(),
            _ => Vec::new(),
        };
        named
            .into_iter()
            .map(|one| one.as_str().filter(|one| address.is_match(one)).map(str::to_owned))
            .collect::<Option<_>>()
            .ok_or_else(|| refuse(format!("{key}에는 메일 주소만 적는다")))
    };
    let (to, cc, bcc) = (people("to")?, people("cc")?, people("bcc")?);
    if to.is_empty() || to.len().saturating_add(cc.len()).saturating_add(bcc.len()) > 10 {
        return Err(refuse("받는 사람은 한 명에서 열 명까지다"));
    }
    let subject = cleaned(given, "subject", "제목", 150)?;
    if subject.contains("=?") {
        return Err(refuse("제목: =?는 쓸 수 없다. 받는 쪽에서 다른 글자로 풀린다"));
    }
    // a connector takes no files: with them, Gmail
    let files = given.get("files").is_some_and(value::truthy);
    let unsaid = if files { "google" } else { "company" };
    let said = Some(value::said(given, "from")).filter(|said| !said.is_empty()).unwrap_or_else(|| unsaid.to_owned());
    let from = account(&said, "from")?;
    if files && matches!(from, Account::Company) {
        return Err(refuse("회사 메일에는 파일을 붙일 수 없다. 파일 없이 보내거나, 지메일에서 보내도 되는지 보스에게 말한다"));
    }
    let body = clean(&given_text(given.get("body")), "내용", TEXT, true, false)?.to_owned();
    Ok(Mail { from, to, cc, bcc, subject, body })
}

/// The words of a message to his Telegram.
pub fn telegram(given: &Map<String, Value>) -> Result<String, Error> {
    body(given)
}

/// `shlex.split` of a line without backslashes; none when a quote is not closed.
fn words_of_shell(line: &str) -> Option<Vec<String>> {
    let (mut words, mut word, mut quote) = (Vec::new(), None::<String>, None);
    for c in line.chars() {
        match quote {
            Some(end) if c == end => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            None if matches!(c, '\'' | '"') => {
                word.get_or_insert_default();
                quote = Some(c);
            }
            None if matches!(c, ' ' | '\t' | '\r' | '\n') => words.extend(word.take()),
            None => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

#[derive(Serialize)]
pub struct Command {
    pub command: String,
    #[serde(rename = "where")]
    pub place: Value,
}

/// A line for a shell. Only words that say what they are: nothing that the shell makes something else of, and no program that has others
/// run something outside.
pub fn command(given: &Map<String, Value>) -> Result<Command, Error> {
    let command = cleaned(given, "command", "명령", COMMAND)?;
    let found = |pattern: &str, text: &str| -> Result<bool, Error> {
        let pattern = Re::new(pattern, Flags::EMPTY).map_err(|_| Error::Value)?;
        Ok(pattern.search(text).map_err(|_| Error::Value)?.is_some())
    };
    if found(r"[^\x20-\x7e가-힣ㄱ-ㅎㅏ-ㅣ]", &command)? {
        return Err(refuse("명령에는 영문자, 한글, 보통 기호만 쓴다"));
    }
    if found(r"[*?\[\]{}$`\\]", &command)? {
        return Err(refuse("명령에는 *, ?, [ ], { }, $, `, \\를 쓸 수 없다. 적힌 그대로가 하는 일이어야 한다"));
    }
    let words = words_of_shell(&command).ok_or_else(|| refuse("명령의 따옴표가 맞지 않는다"))?.join(" ");
    if found(
        r"(?:^|[;|&(]\s*|(?<!\w)(?:-c|sudo|env|exec|nohup|time|xargs)\s+)(?:\S*/)?(?:tmux|screen|systemd-run|at|batch|crontab|busctl|gdbus|dbus-send|docker\s+(?:run|exec|create))(?:\s|$)",
        &words,
    )? {
        return Err(refuse("다른 프로그램에게 시켜서 돌리는 명령은 쓸 수 없다"));
    }
    if found(
        r"velody/(?:jobs|work)|velody-jobs|/proc\b|/work/|/in/|Documents|Downloads|Desktop|Pictures|Music|Videos",
        &format!("{command} {words}"),
    )? {
        return Err(refuse(
            "명령은 상자 안이나 문서, 다운로드 같은 폴더의 파일을 쓸 수 없다. 그 파일은 상자 안으로 가져와 다루고 place, move, delete로 바꾼다",
        ));
    }
    let place = given.get("where").cloned().unwrap_or_else(|| "here".into());
    if place != "here" && place != "mac" {
        return Err(refuse("where는 here나 mac이다"));
    }
    Ok(Command { command, place })
}

#[derive(Serialize)]
pub struct NewTab {
    pub name: String,
    pub body: String,
}

pub fn tab_new(given: &Map<String, Value>) -> Result<NewTab, Error> {
    let name = words(&given_text(given.get("name")), "이름", 40)?.to_owned();
    let asked = given.get("text").is_some_and(value::truthy);
    let body = if asked { words(&given_text(given.get("text")), "시킬 일", 600)?.to_owned() } else { String::new() };
    Ok(NewTab { name, body })
}

/// Whether a job that has read his files may use the web; asked by the broker, not by the job.
pub fn web(given: &Map<String, Value>) -> Result<Map<String, Value>, Error> {
    let what = if given.get("what").and_then(Value::as_str) == Some("open_page") { "페이지" } else { "검색" };
    let mut out = Map::from_iter([("what".to_owned(), what.into()), ("body".to_owned(), cleaned(given, "text", "찾을 말", 500)?.into())]);
    for key in ["searches", "pages", "more"] {
        out.insert(key.to_owned(), given.get(key).ok_or(Error::Key)?.clone());
    }
    Ok(out)
}

#[derive(Serialize)]
pub struct Choice {
    pub question: String,
    pub options: Vec<String>,
}

/// A decision that is his, put to him as choices. It changes nothing: the job is told which one he pressed.
pub fn choose(given: &Map<String, Value>) -> Result<Choice, Error> {
    let options = given.get("options").and_then(Value::as_array).filter(|options| (2..=4).contains(&options.len()));
    let options = options.ok_or_else(|| refuse("options에는 고를 것을 두 개에서 네 개까지 적는다"))?;
    let options = options
        .iter()
        .map(|option| clean(&given_text(Some(option)), "고를 것", 40, false, false).map(str::to_owned))
        .collect::<Result<Vec<_>, _>>()?;
    if options.iter().collect::<BTreeSet<_>>().len() < options.len() {
        return Err(refuse("options에 같은 것이 두 번 있다"));
    }
    Ok(Choice { question: cleaned(given, "question", "물음", 200)?, options })
}

/// His folders, where things may be moved and thrown away.
pub const FOLDERS: [&str; 6] = ["Documents", "Downloads", "Desktop", "Pictures", "Music", "Videos"];
/// New papers in here need no button.
pub const OURS: &str = "Documents/벨로디";
/// How many files one proposal places or renames, and how many it moves.
pub const FILES: usize = 40;
pub const MOVES: usize = 500;
/// Characters of a text file that he reads before he presses.
pub const SCRIPT: usize = 8000;
/// What the proposals of one job may hold in all, and what goes with a mail, a Telegram message and to the Mac.
pub const JOB_BYTES: u64 = 1 << 30;
pub const MAIL_FILES: u64 = 20 << 20;
pub const TELEGRAM_FILES: u64 = 45 << 20;
pub const MAC_FILES: u64 = 1 << 30;

/// How a paper that is no plain text begins. Anything else under such a name is text, or nothing that he should be told is a paper.
pub fn is_document(name: &str, head: &[u8]) -> bool {
    let file = file_name(name);
    let suffix = file.trim_start_matches('.').rsplit_once('.').map(|(_, after)| text::lower(after));
    let begins: &[&[u8]] = match suffix.as_deref() {
        Some("pdf") => &[b"%PDF-"],
        Some("png") => &[b"\x89PNG"],
        Some("jpg" | "jpeg") => &[b"\xff\xd8\xff"],
        Some("gif") => &[b"GIF8"],
        Some("webp" | "wav") => &[b"RIFF"],
        Some("mp3") => &[b"ID3", b"\xff\xfb", b"\xff\xf3", b"\xff\xf2"],
        Some("xlsx" | "docx" | "pptx" | "zip") => &[b"PK\x03\x04", b"PK\x05\x06"],
        Some("mp4" | "m4a") => &[b"\0\0\0"],
        _ => &[],
    };
    paper(name) && begins.iter().any(|one| head.starts_with(one))
}

/// All that stands in a text file, to the last sign, as he reads it: refused when he could not.
pub fn checked_text(name: &str, raw: &[u8]) -> Result<String, Error> {
    let raw = std::str::from_utf8(raw)
        .map_err(|_why| refuse(format!("{name}: 보스가 읽을 수 있는 글이 아니고, 이름과 같은 종류의 문서도 아니다")))?;
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw).replace("\r\n", "\n");
    let limit = i64::try_from(SCRIPT).unwrap_or(i64::MAX);
    let shown = clean(&raw, name, limit, true, true)?;
    if shown != raw.strip_suffix('\n').unwrap_or(&raw) {
        return Err(refuse(format!("{name}: 앞이나 뒤에 빈칸이나 빈 줄이 붙어 있다")));
    }
    Ok(shown.to_owned())
}

/// What is said of an act that did less than it was asked to, or of which nobody knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Short {
    Partly,
    NotDone,
    Unsure,
}

impl Short {
    /// As `agent_jobs.settle` keeps it.
    pub fn note(self) -> &'static str {
        match self {
            Self::Partly => "partly",
            Self::NotDone => "not done",
            Self::Unsure => "unsure",
        }
    }
}

/// It was sent off, and no answer says whether it was done.
pub const NOBODY_KNOWS: &str =
    "실패했다는 답이 왔거나 답이 오지 않았다. 됐는지 확인하지 못했다. 다시 하지 말고, 보스에게 직접 확인해 달라고 한다";

/// What is said of `count` mails moved to `to`, of which `missed` were not.
pub fn mail_moved(count: usize, missed: i64, to: crate::mails::Folder) -> (String, Option<Short>) {
    use crate::mails::Folder;
    let folder = match to {
        Folder::Trash => "휴지통",
        Folder::Archive => "보관함",
        Folder::Spam => "스팸함",
    };
    let moved = i64::try_from(count).unwrap_or(i64::MAX).saturating_sub(missed);
    let said = format!("메일 {moved}통을 {folder}으로 옮겼다");
    if missed == 0 {
        return (said, None);
    }
    (format!("{said}. {missed}통은 옮기지 못했다"), Some(if moved == 0 { Short::NotDone } else { Short::Partly }))
}

/// What came of a line in a shell: a command that failed may have done part of what it does.
pub fn command_ended(code: i32, out: &[u8]) -> (String, Option<Short>) {
    let said = String::from_utf8_lossy(out);
    let said = text::strip(&said);
    let skipped = text::len_chars(said).saturating_sub(6000);
    let last: String = said.chars().skip(skipped).collect();
    (format!("끝났다(코드 {code}). {last}"), (code != 0).then_some(Short::Unsure))
}
