//! `agent_reach.Web`: the web for one job. It opens only addresses that a search, a page before or his own words have named.

use super::charset;
use crate::net::{self, Headers, OutError, StrangerMode, StrangerReq, StrangerResp};
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};
use velody_logic::agent_reach::{self as rules, refused};
use velody_logic::py::{date::DateTime, raised::Raised, text, value};
use velody_logic::sys;

const PAGE_BYTES: usize = 8 << 20;
const PAGES: i64 = 40;
const SEARCHES: i64 = 40;

#[derive(Debug, thiserror::Error)]
pub enum ReachError {
    /// Not to be read, or not there; the words are for the model.
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Net(OutError),
    #[error("{0}")]
    File(#[from] io::Error),
    /// An exception of the Python's own.
    #[error("{0}")]
    Raised(&'static str),
}

impl From<OutError> for ReachError {
    fn from(error: OutError) -> Self {
        if let OutError::Refused(words) = error { Self::Refused(words) } else { Self::Net(error) }
    }
}

impl From<Raised> for ReachError {
    fn from(wrong: Raised) -> Self {
        match wrong {
            Raised::Ours("Refused", words) => Self::Refused(words),
            Raised::Python(name) | Raised::Ours(name, _) => Self::Raised(name),
            Raised::Pattern(_) => Self::Raised("PatternError"),
        }
    }
}

struct State {
    web: rules::Web,
    /// How often the job has become shy: what was asked before is named in a list that is gone.
    age: u64,
}

impl State {
    /// Names what a request has brought, unless the job has read something of his since it was sent.
    fn name<'a>(&mut self, age: u64, addresses: impl IntoIterator<Item = &'a str>) -> Result<(), Raised> {
        if self.age == age { self.web.name(addresses) } else { Ok(()) }
    }
}

pub struct Web {
    state: Mutex<State>,
}

async fn get(address: &str, headers: Headers, body: Option<Vec<u8>>, into: Option<PathBuf>) -> Result<StrangerResp, OutError> {
    net::stranger(StrangerReq {
        mode: StrangerMode::AgentReach,
        url: address.into(),
        headers,
        body,
        timeout_s: 20.0,
        limit: PAGE_BYTES,
        into,
    })
    .await
}

fn today() -> Result<DateTime, ReachError> {
    DateTime::from_timestamp(sys::wall_secs()).map_err(|why| Raised::from(why).into())
}

impl Web {
    pub fn new(order: &str) -> Result<Self, ReachError> {
        let mut web =
            rules::Web { named: BTreeMap::new(), said: order.to_owned(), number: 0, pages: PAGES, searches: SEARCHES, shy: false };
        web.name(rules::urls(order)?)?;
        Ok(Self { state: Mutex::new(State { web, age: 0 }) })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The job has read something of his.
    pub fn little(&self) -> Result<(), ReachError> {
        let mut state = self.state();
        state.age = state.age.saturating_add(1);
        Ok(state.web.little()?)
    }

    /// How many searches and pages are left, which he is told when he is asked.
    pub fn left(&self) -> (i64, i64) {
        let state = self.state();
        (state.web.searches, state.web.pages)
    }

    /// Refused when this would be refused also after he has allowed it.
    pub fn check(&self, name: &str, given: &Map<String, Value>) -> Result<(), ReachError> {
        Ok(self.state().web.check(name, given)?)
    }

    pub async fn search(&self, given: &Map<String, Value>) -> Result<String, ReachError> {
        let words = text::split(&value::said(given, "query")).join(" ");
        let words = text::slice_chars(&words, None, Some(200));
        if words.is_empty() {
            return Err(refused("query가 없다").into());
        }
        let now = today()?;
        let age = {
            let mut state = self.state();
            if state.web.shy {
                let number = rules::number_in(&words, &state.web.said, now.date().year())?;
                if !number.is_empty() {
                    return Err(refused(format!("보스가 말하지 않은 긴 숫자는 찾을 수 없다: {number}")).into());
                }
            }
            state.web.searches = state.web.searches.saturating_sub(1);
            if state.web.searches < 0 {
                return Err(refused("한 일에서 찾을 수 있는 만큼 찾았다. 찾은 것으로 끝낸다").into());
            }
            state.age
        };
        let day = now.strftime("%Y-%m-%d").map_err(Raised::from)?;
        if let Some(told) = self.open_search(&words, &day, age).await? {
            return Ok(told);
        }
        // its limit is spent, or it is away
        let page = get(&rules::naver_address(&words), Headers::default(), None, None).await?.body.unwrap_or_default();
        let (told, links) = rules::naver(&String::from_utf8_lossy(&page))?;
        self.state().name(age, links.iter().map(String::as_str))?;
        Ok(told)
    }

    /// What the open search tells; `None` when it is not to be had.
    async fn open_search(&self, words: &str, day: &str, age: u64) -> Result<Option<String>, ReachError> {
        let mut headers = Headers::default();
        headers.set("Content-Type", "application/json");
        headers.set("Accept", "application/json, text/event-stream");
        let body = rules::search_body(words, day).into_bytes();
        let Ok(reply) = get("https://search.parallel.ai/mcp", headers, Some(body), None).await else { return Ok(None) };
        let found = rules::searched(&String::from_utf8_lossy(&reply.body.unwrap_or_default()))?;
        if self.state().name(age, found.addresses.iter().map(String::as_str)).is_err() {
            return Ok(None);
        }
        Ok(found.told)
    }

    /// Opens a page he or a search has named; a file is laid under `into`.
    pub async fn open(&self, given: &Map<String, Value>, into: &Path) -> Result<String, ReachError> {
        let (address, age, number) = {
            let mut state = self.state();
            let address = state.web.known(given)?.to_owned();
            state.web.pages = state.web.pages.saturating_sub(1);
            if state.web.pages < 0 {
                return Err(refused("한 일에서 열 수 있는 만큼 열었다. 읽은 것으로 끝낸다").into());
            }
            state.web.number = state.web.number.saturating_add(1);
            (address, state.age, state.web.number)
        };
        let folder = into.join("web");
        tokio::fs::create_dir_all(&folder).await?;
        let name = format!("{number}-{}", rules::file_name(&address)?);
        let reply = get(&address, Headers::default(), None, Some(folder.join(&name))).await?;
        if let Some(bytes) = reply.file_bytes {
            return Ok(format!("파일로 받았다: /in/web/{name} ({}, {bytes} bytes)", reply.kind));
        }
        let content = reply.body.unwrap_or_default();
        let named = rules::charset(&content)?.and_then(|encoding| charset::decode(&encoding, &content));
        let page = named.unwrap_or_else(|| String::from_utf8_lossy(&content));
        let shy = self.state().web.shy;
        let (told, links) = rules::opened(&reply.kind, &page, reply.url.expose_secret(), shy)?;
        self.state().name(age, links.iter().map(String::as_str))?;
        Ok(told)
    }
}
