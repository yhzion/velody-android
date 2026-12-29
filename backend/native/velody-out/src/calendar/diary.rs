//! What he is told of his company calendar, from `backend/company_calendar.py`: of his company account (`Company`), or else of the
//! calendar Outlook publishes under an address only he knows.
//!
//! The address lies in a file of this machine that nobody else may read. It is a key: whoever has it reads the calendar. So it is
//! in no error, no log and no answer. Nothing that is read is written down here; the last copy of each is kept in memory.

use super::{Company, Connector, Error, shape};
use crate::microsoft::Scope;
use crate::net::{self, Decode, Headers, HttpReq, HttpValue, OutError, ReadMode, Redirects, SecretString};
use crate::owned::Owned;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;
use tokio::time::Instant;
use velody_logic::company_calendar::{self, Days, Near, Span, days_of, edges, on_days, spans_of};
use velody_logic::company_read::seoul;
use velody_logic::py::{
    date::{Date, DateTime},
    re::{Flags, Re, ReError},
    text,
};
use velody_logic::sys;

const TIMEOUT_S: f64 = 6.0;
const MOST_BYTES: usize = 30 << 20;
/// It is fetched again after this.
const FRESH: Duration = Duration::from_secs(300);
/// And when that fails, not at every word of his.
const RETRY: Duration = Duration::from_secs(60);
/// So long the last copy helps out when the line is down.
const KEPT: Duration = Duration::from_secs(6 * 3600);
/// The calendar of the account is read again after this.
const QUICK_S: f64 = 60.0;
/// ... and after this when it comes through Claude: every time costs him some of his Claude quota.
const AGAIN_S: f64 = 600.0;
/// So old a copy may be told while the next one is on its way.
const USABLE_S: f64 = 3600.0;
/// Days that are read at once from the account: this week and the next.
const AHEAD: i64 = 14;

const UNREADABLE: &str = "회사 일정 주소가 든 파일을 읽을 수 없다";
const SHARED: &str = "회사 일정 주소가 든 파일을 이 컴퓨터의 다른 사람도 읽을 수 있어서 쓰지 않았다. 파일의 권한을 600으로 바꿔야 한다";
const NO_ADDRESS: &str = "회사 일정 주소가 https로 시작하는 주소 한 줄이 아니라서 쓰지 않았다";
const NO_CALENDAR: &str = "회사 일정 주소에서 일정이 아닌 것이 왔다. 주소를 다시 확인해야 한다";
const SHUT: &str = "회사 일정 주소가 열리지 않는다. 게시가 꺼졌거나 주소가 바뀌었을 수 있다";
const AWAY: &str = "회사 일정에 지금은 닿지 못했다";

/// The file of the address on this machine: `VELODY_CALENDAR_FILE`, or `~/.config/velody/outlook-ics-url`.
pub fn address_at_home() -> PathBuf {
    sys::env_var("VELODY_CALENDAR_FILE").map_or_else(|_unset| sys::home_dir().join(".config/velody/outlook-ics-url"), PathBuf::from)
}

/// The clock of the company, without a zone.
pub(super) fn his_now() -> Result<DateTime, Error> {
    let unknown = |_why| Error::Failed("the time cannot be told");
    let zone = seoul().map_err(|_why| Error::Failed("the zone cannot be read"))?;
    DateTime::from_timestamp_in(sys::wall_secs(), &zone).map_err(unknown)
}

fn unread(words: &str) -> Error {
    Error::Unread(words.to_owned())
}

/// Whether urllib can send this address as it is written: it knows no name and password in one, and `url` would quietly quote what
/// urllib refuses.
fn sendable(url: &str) -> bool {
    let bare = url.split_once('#').map_or(url, |(bare, _)| bare);
    let Some((_, rest)) = bare.split_once("://") else { return false };
    let (host, path) = rest.split_at_checked(rest.find(['/', '?']).unwrap_or(rest.len())).unwrap_or((rest, ""));
    !host.contains('@') && path.bytes().all(|byte| byte.is_ascii_graphic())
}

/// The calendar behind the address, as text. Its words may hold the address: of a failure only the kind is told.
async fn fetch(url: &SecretString) -> Result<String, Error> {
    let away = |why: &str| {
        tracing::warn!("not fetched: {why}");
        unread(AWAY)
    };
    if !sendable(url.expose_secret()) {
        return Err(away("an address that cannot be sent"));
    }
    let mut headers = Headers::default();
    headers.set("User-Agent", "calendar-reader/1.0");
    let request = HttpReq {
        url: url.clone(),
        headers,
        timeout_s: TIMEOUT_S,
        max_bytes: Some(MOST_BYTES),
        // It may be led on, but not onto a line others can read.
        redirects: Redirects::HttpsOnly,
        read_mode: ReadMode::Bounded,
        decode: Decode::Utf8Sig,
        error_body: false,
        ..HttpReq::default()
    };
    match net::http(request).await {
        Ok(answer) => match answer.value {
            HttpValue::Text(text) => Ok(text),
            HttpValue::Raw(_) | HttpValue::Json(_) => Err(away("text was asked for")),
        },
        Err(OutError::HttpStatus { status, .. }) => {
            tracing::warn!("not fetched: HTTP {status}");
            Err(unread(if matches!(status, 401 | 403 | 404 | 410) { SHUT } else { AWAY }))
        }
        Err(why) => Err(away(why.kind())),
    }
}

/// The last copy of the published calendar.
#[derive(Default)]
struct Published {
    url: SecretString,
    text: Option<Arc<str>>,
    at: Option<Instant>,
    /// When it was last asked for in vain, or is being asked for.
    tried: Option<Instant>,
}

struct Inner<C> {
    company: Arc<Company<C>>,
    address: PathBuf,
    published: tokio::sync::Mutex<Published>,
    near: Mutex<company_calendar::Diary>,
    /// Held by the one who reads the account.
    reading: tokio::sync::Mutex<()>,
    /// Where the seconds of the copy's age are counted from.
    since: Instant,
    behind: Owned,
}

/// The calendar of the account, or behind the address.
pub struct Diary<C>(Arc<Inner<C>>);

impl<C: Connector> Diary<C> {
    pub fn new(company: Arc<Company<C>>, address: PathBuf) -> Self {
        Self(Arc::new(Inner {
            company,
            address,
            published: tokio::sync::Mutex::default(),
            near: Mutex::default(),
            reading: tokio::sync::Mutex::default(),
            since: Instant::now(),
            behind: Owned::default(),
        }))
    }

    /// Runs `work` to its end, whether or not the one who asked stays: what it has learned is kept.
    async fn owned<T: Send + 'static, F>(&self, work: impl FnOnce(Arc<Inner<C>>) -> F) -> Result<T, Error>
    where
        F: Future<Output = Result<T, Error>> + Send + 'static,
    {
        self.0.behind.start(work(Arc::clone(&self.0))).await.map_err(|_lost| Error::Failed("the calendar's work was lost"))?
    }

    /// Waits for what is still under way.
    pub async fn settle(&self) {
        self.0.behind.settle().await;
        self.0.company.microsoft.settle().await;
    }

    pub fn there(&self) -> Result<bool, Error> {
        Ok(self.0.address.is_file() || self.0.company.way(Scope::Calendar)?.is_some())
    }

    /// An entry has been put in, moved or taken out: the copy of the account is read again when he next asks.
    pub fn forget(&self) {
        self.0.near.lock().unwrap_or_else(PoisonError::into_inner).forget();
    }

    /// He may be about to ask.
    pub async fn warm(&self) {
        drop(self.owned(|inner| async move { inner.warm().await }).await);
    }

    /// What stands on the days a spoken period refers to.
    pub async fn look(&self, when: Option<&str>) -> Result<Days, Error> {
        let when = when.map(str::to_owned);
        self.owned(|inner| async move { inner.look(when.as_deref()).await }).await
    }

    /// Whether the address works, for the one who has just put it there. Of the entries it tells only how many there are.
    pub async fn checked(&self) -> Result<(bool, String), Error> {
        if !self.there()? {
            return Ok((false, format!("주소를 넣은 파일이 없습니다: {}", self.0.address.display())));
        }
        let mut counts = [0_usize; 2];
        for (count, when) in counts.iter_mut().zip(["오늘", "이번 주"]) {
            *count = match self.look(Some(when)).await {
                Ok(told) => told.days.iter().map(|day| day.events.len()).sum(),
                Err(Error::Unread(why)) => return Ok((false, format!("읽지 못했습니다. {why}."))),
                Err(why) => return Err(why),
            };
        }
        let [today, week] = counts;
        Ok((true, format!("회사 일정을 읽었습니다. 오늘 일정 {today}개, 오늘부터 일요일까지 {week}개입니다.")))
    }
}

impl<C: Connector> Inner<C> {
    fn address(&self) -> Result<SecretString, Error> {
        static ADDRESS: LazyLock<Result<Re, ReError>> =
            LazyLock::new(|| Re::new(r"https://[^\s/]+/\S+|http://127\.0\.0\.1:\d+/\S*", Flags::EMPTY));
        let shared = std::fs::metadata(&self.address).map(|file| file.permissions().mode() & 0o077);
        let (Ok(shared), Ok(written)) = (shared, std::fs::read_to_string(&self.address)) else { return Err(unread(UNREADABLE)) };
        if shared != 0 {
            return Err(unread(SHARED));
        }
        let written = text::strip(&written);
        let url = written
            .strip_prefix("webcals://")
            .or_else(|| written.strip_prefix("webcal://"))
            .map_or_else(|| written.to_owned(), |rest| format!("https://{rest}"));
        let fits = ADDRESS.as_ref().ok().and_then(|pattern| pattern.fullmatch(&url).ok()).is_some_and(|found| found.is_some());
        if fits { Ok(url.into()) } else { Err(unread(NO_ADDRESS)) }
    }

    /// The published calendar, from the copy or fetched.
    async fn copy(&self) -> Result<Arc<str>, Error> {
        let mut copy = self.published.lock().await;
        let url = self.address()?;
        let now = Instant::now();
        if url != copy.url {
            *copy = Published { url: url.clone(), at: copy.at, ..Published::default() };
        }
        let age = copy.at.map(|at| now.duration_since(at));
        let fresh = age.is_some_and(|age| age < FRESH || copy.tried.is_some_and(|tried| now.duration_since(tried) < RETRY) && age < KEPT);
        if fresh && let Some(text) = &copy.text {
            return Ok(Arc::clone(text));
        }
        copy.tried = Some(now);
        let why = match fetch(&url).await {
            Ok(text) => {
                let head = text.char_indices().nth(1000).map_or(text.as_str(), |(at, _)| text.split_at(at).0);
                if head.contains("BEGIN:VCALENDAR") {
                    let text: Arc<str> = text.into();
                    (copy.text, copy.at, copy.tried) = (Some(Arc::clone(&text)), Some(now), None);
                    return Ok(text);
                }
                tracing::warn!("what came is no calendar");
                unread(NO_CALENDAR)
            }
            Err(why) => why,
        };
        match &copy.text {
            Some(text) if age.is_some_and(|age| age < KEPT) => Ok(Arc::clone(text)),
            _ => Err(why),
        }
    }

    /// What the account says of these days.
    async fn read_days(&self, days: &[Date]) -> Result<Vec<Span>, Error> {
        let (first, last) = edges(days).map_err(|_why| shape())?;
        match self.company.events(first, last).await {
            Ok(events) => spans_of(&events).map_err(|_why| shape()),
            Err(why) => Err(why.unread().map_or(why, Error::Unread)),
        }
    }

    /// How many seconds old the copy of the account is.
    fn age(&self, today: Date) -> Result<f64, Error> {
        let near = self.near.lock().unwrap_or_else(PoisonError::into_inner);
        near.age(self.since.elapsed().as_secs_f64(), today).map_err(|_why| shape())
    }

    /// Reads the account, unless somebody has just done it.
    async fn read(&self) -> Result<(), Error> {
        let _reading = self.reading.lock().await;
        let today = his_now()?.date();
        let after = if self.company.quick()? { QUICK_S } else { AGAIN_S };
        if self.age(today)? > after {
            let at = self.since.elapsed().as_secs_f64();
            let days = (0..=AHEAD).map(|n| today.add_days(n)).collect::<Result<Vec<_>, _>>().map_err(|_why| shape())?;
            let spans = self.read_days(&days).await?;
            self.near.lock().unwrap_or_else(PoisonError::into_inner).near = Some(Near(at, today, spans));
        }
        Ok(())
    }

    /// What the account says of these days. Through Claude that takes seconds: then a copy that is not too old does, and the next
    /// one is on its way.
    async fn spans(self: &Arc<Self>, days: &[Date], today: Date) -> Result<Vec<Span>, Error> {
        let ahead = today.add_days(AHEAD).map_err(|_why| shape())?;
        if days.first().is_some_and(|first| *first < today) || days.last().is_some_and(|last| *last >= ahead) {
            return self.read_days(days).await;
        }
        let age = self.age(today)?;
        if age > USABLE_S {
            self.read().await?;
        } else if self.company.quick()? {
            if let Err(why) = self.read().await {
                let Error::Unread(words) = &why else { return Err(why) };
                tracing::warn!("a copy of {:.0} minutes ago instead: {words}", age / 60.0);
            }
        } else if age > AGAIN_S && self.reading.try_lock().is_ok() {
            let inner = Arc::clone(self);
            drop(self.behind.start(async move { inner.warm().await }));
        }
        let near = self.near.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(near.near.as_ref().ok_or_else(shape)?.2.clone())
    }

    async fn warm(&self) -> Result<(), Error> {
        let warmed = async {
            self.company.look().await?;
            if self.company.way(Scope::Calendar)?.is_some() {
                self.read().await
            } else if self.address.is_file() {
                self.copy().await.map(drop)
            } else {
                Ok(())
            }
        };
        if let Err(why) = warmed.await {
            tracing::warn!("{why}");
        }
        Ok(())
    }

    async fn look(self: &Arc<Self>, when: Option<&str>) -> Result<Days, Error> {
        let now = his_now()?;
        let days = days_of(when, now.date()).map_err(|_why| shape())?;
        if self.company.way(Scope::Calendar)?.is_some() {
            match self.spans(&days, now.date()).await {
                Ok(spans) => return on_days(&spans, &days, now, false).map_err(|_why| shape()),
                Err(why @ Error::Unread(_)) => {
                    if !self.address.is_file() {
                        return Err(why);
                    }
                    tracing::warn!("the published one instead: {why}");
                }
                Err(why) => return Err(why),
            }
        }
        let text = self.copy().await?;
        let looked = company_calendar::look(&text, &days, now).map_err(|_why| shape())?;
        if looked.unread_entries > 0 {
            tracing::warn!("{} entries cannot be read", looked.unread_entries);
        }
        if looked.unread_series > 0 {
            tracing::warn!("a series cannot be read");
        }
        Ok(looked.told)
    }
}
