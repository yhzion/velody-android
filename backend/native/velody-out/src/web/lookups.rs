//! The requests of `stage/lookup.py`: encyclopedia, open search, Korea's search page, other people's pages, news.

use crate::net::{self, Headers, OutError, StrangerMode, StrangerReq, utf8_ignore};
use futures_util::future::try_join_all;
use serde_json::{Value, json as object};
use std::{
    collections::HashMap,
    fmt,
    future::Future,
    hash::Hash,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{
    sync::mpsc,
    task::JoinSet,
    time::{Instant, timeout_at},
};
use velody_logic::lookup::{self, Encyclopedia, Headline, Object, Page, Searched};
use velody_logic::py::{date::DateTime, num, value};
use velody_logic::sys;

/// Wikimedia and Photon want to know who calls.
const WHO: (&str, &str) = ("User-Agent", "velody/1.1 (https://github.com/yhzion/velody-android; personal voice assistant)");
const LARGEST: usize = 12_000_000;
const PATIENCE_S: f64 = 5.0;
/// Seconds for all pages of a query, whether the open search has them or they are read here.
const PAGES_PATIENCE: Duration = Duration::from_secs(3);
/// With empty hands a little longer.
const EMPTY_HANDED: Duration = Duration::from_secs(2);
const READS: usize = 5;

/// Why something could not be looked up.
#[derive(Debug)]
pub enum WebError {
    Net(OutError),
    /// The answer has a shape the Python only fell over.
    Rule(lookup::Error),
    /// The answer is no JSON.
    Unreadable,
    /// The open search has a limit; while it is spent nobody waits to hear so again.
    Spent,
    /// The open search said no.
    Refused,
}

impl fmt::Display for WebError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Net(why) => write!(f, "{why}"),
            Self::Rule(why) => write!(f, "the answer cannot be read ({})", why.name()),
            Self::Unreadable => f.write_str("the answer is no JSON"),
            Self::Spent => f.write_str("the open search is spent for now"),
            Self::Refused => f.write_str("search refused"),
        }
    }
}

impl std::error::Error for WebError {}

impl From<OutError> for WebError {
    fn from(error: OutError) -> Self {
        Self::Net(error)
    }
}

impl From<lookup::Error> for WebError {
    fn from(error: lookup::Error) -> Self {
        Self::Rule(error)
    }
}

/// `_fetch`: one request, with the whole of it bounded by `patience_s` and no more than 12 MB of its body. A `stranger`'s address
/// may lead anywhere in the world, but not into this house.
pub async fn fetch(
    url: String,
    headers: &[(&str, &str)],
    body: Option<&Value>,
    patience_s: f64,
    stranger: bool,
) -> Result<Vec<u8>, OutError> {
    let mut fields = Headers::default();
    for (name, value) in headers {
        fields.set(name, *value);
    }
    let body = body.filter(|body| value::truthy(body)).map(|body| num::json_dumps(body, true, false, false).into_bytes());
    let request = StrangerReq {
        mode: StrangerMode::Lookup { stranger },
        url: url.into(),
        headers: fields,
        body,
        timeout_s: patience_s,
        limit: LARGEST,
        into: None,
    };
    Ok(net::stranger(request).await?.body.unwrap_or_default())
}

/// `_json`
pub async fn json(url: String, headers: &[(&str, &str)], body: Option<&Value>) -> Result<Value, WebError> {
    let raw = fetch(url, headers, body, PATIENCE_S, false).await?;
    // `json.loads` of bytes passes over a byte order mark
    serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw)).map_err(|_why| WebError::Unreadable)
}

/// The same question to the same source within a time is answered from memory. It belongs to whoever asks.
pub struct Remembered<K, V> {
    lasts: Duration,
    kept: Mutex<HashMap<K, (Instant, V)>>,
}

impl<K: Eq + Hash, V: Clone> Remembered<K, V> {
    pub fn new(lasts: Duration) -> Self {
        Self { lasts, kept: Mutex::new(HashMap::new()) }
    }

    /// What is known under `key`, or else what `ask` finds; a failure is not remembered.
    pub async fn through<E>(&self, key: K, ask: impl Future<Output = Result<V, E>>) -> Result<V, E> {
        let known = {
            let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
            kept.get(&key).filter(|(at, _)| at.elapsed() < self.lasts).map(|(_, known)| known.clone())
        };
        if let Some(known) = known {
            return Ok(known);
        }
        let found = ask.await?;
        {
            let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
            if kept.len() > 200 {
                kept.clear();
            }
            kept.insert(key, (Instant::now(), found.clone()));
        }
        Ok(found)
    }
}

struct Kept {
    /// The name the open search knows this run of the service by.
    session: String,
    spent_until: Mutex<Option<Instant>>,
    articles: Remembered<(String, String), Option<Arc<Object>>>,
    naver: Remembered<String, Arc<(Page, Vec<String>)>>,
}

impl Kept {
    /// The article with this title, or one found by it that really speaks of it.
    async fn article(&self, lang: &str, title: &str) -> Result<Option<Arc<Object>>, WebError> {
        let key = (lang.to_owned(), title.to_owned());
        self.articles
            .through(key, async {
                let want = [
                    ("action", "query"),
                    ("format", "json"),
                    ("formatversion", "2"),
                    ("prop", "extracts|revisions|pageprops"),
                    ("explaintext", "1"),
                    ("rvprop", "timestamp"),
                    ("ppprop", "disambiguation"),
                    ("redirects", "1"),
                ];
                let by_title: &[_] = &[("titles", title)];
                let by_search: &[_] = &[("generator", "search"), ("gsrsearch", title), ("gsrlimit", "1")];
                for (how, named) in [(by_title, true), (by_search, false)] {
                    let fields: Vec<_> = want.iter().chain(how).copied().collect();
                    let url = format!("https://{lang}.wikipedia.org/w/api.php?{}", lookup::query(&fields));
                    let found = json(url, &[WHO], None).await?;
                    if let Some(page) = lookup::article(&found, title, named)? {
                        return Ok(Some(Arc::new(page.clone())));
                    }
                }
                Ok(None)
            })
            .await
    }

    /// Pages about a query with the passages that matter, from Parallel's open search.
    async fn search(&self, words: &str) -> Result<Vec<Page>, WebError> {
        if self.spent_until.lock().unwrap_or_else(PoisonError::into_inner).is_some_and(|until| Instant::now() < until) {
            return Err(WebError::Spent);
        }
        let today = DateTime::from_timestamp(sys::wall_secs())
            .and_then(|now| now.strftime("%Y-%m-%d"))
            .map_err(|why| WebError::Rule(why.into()))?;
        let body = object!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "web_search", "arguments": {
            "objective": format!("{words} (today is {today}; newest and first-hand sources)"), "search_queries": [words],
            "session_id": self.session}}});
        let accept = [("Accept", "application/json, text/event-stream")];
        let found = match json("https://search.parallel.ai/mcp".to_owned(), &accept, Some(&body)).await {
            Err(WebError::Net(why)) => {
                if let OutError::HttpStatus { status: 429, retry_after, .. } = &why {
                    self.spent(retry_after.map_or(60.0, |after| after.min(600.0)));
                }
                return Err(why.into());
            }
            found => found?,
        };
        match lookup::searched(&found)? {
            Searched::Pages(pages) => Ok(pages),
            Searched::Refused { spent } => {
                if spent {
                    self.spent(60.0);
                }
                Err(WebError::Refused)
            }
        }
    }

    fn spent(&self, seconds: f64) {
        *self.spent_until.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now().checked_add(Duration::from_secs_f64(seconds));
    }

    /// What Korea's search page shows, and the pages it leads to.
    async fn naver(&self, words: &str) -> Result<Arc<(Page, Vec<String>)>, WebError> {
        self.naver
            .through(words.to_owned(), async {
                let url = format!("https://m.search.naver.com/search.naver?{}", lookup::query(&[("query", words)]));
                let page = fetch(url, &[], None, PATIENCE_S, false).await?;
                Ok(Arc::new(lookup::naver(&utf8_ignore(&page), words)?))
            })
            .await
    }
}

/// What came of asking Korea's search page.
type Shown = Result<Arc<(Page, Vec<String>)>, WebError>;

/// A page somebody else has named.
async fn read(address: &str) -> Result<Page, WebError> {
    if !lookup::sendable(address) {
        return Err(OutError::Decode("the address has other letters than plain ones".into()).into());
    }
    let page = fetch(address.to_owned(), &[], None, 2.0, true).await?;
    Ok(lookup::read_page(address, &utf8_ignore(&page))?)
}

/// What one of the askings of [`Lookups::pages`] came back with.
enum Came {
    Search(Result<Vec<Page>, WebError>),
    Naver(usize, Shown),
    Read(usize, Result<Page, WebError>),
}

/// The web as `stage/lookup.py` asks it, with what it remembers.
pub struct Lookups {
    kept: Arc<Kept>,
    /// What was asked and is not waited for any more: it goes on, as the Python's threads do, and is remembered.
    behind: Mutex<JoinSet<()>>,
}

impl Default for Lookups {
    fn default() -> Self {
        Self::in_session(format!("{:032x}", rand_id()))
    }
}

/// `uuid.uuid4().int`
fn rand_id() -> u128 {
    let mut bytes = [0u8; 16];
    if let Err(why) = getrandom::fill(&mut bytes) {
        tracing::warn!("no chance for the name of this run: {why}");
    }
    u128::from_le_bytes(bytes) & !(0xf000_c000 << 48) | (0x4000_8000 << 48)
}

impl Lookups {
    pub fn in_session(session: String) -> Self {
        Self {
            kept: Arc::new(Kept {
                session,
                spent_until: Mutex::new(None),
                articles: Remembered::new(Duration::from_secs(3600)),
                naver: Remembered::new(Duration::from_secs(60)),
            }),
            behind: Mutex::new(JoinSet::new()),
        }
    }

    /// Starts `work` at once; it is finished even when the one who asked has left.
    fn start(&self, work: impl Future<Output = ()> + Send + 'static) {
        let mut behind = self.behind.lock().unwrap_or_else(PoisonError::into_inner);
        while behind.try_join_next().is_some() {}
        behind.spawn(work);
    }

    /// Waits for what is still being asked.
    pub async fn settle(&self) {
        let behind = std::mem::take(&mut *self.behind.lock().unwrap_or_else(PoisonError::into_inner));
        behind.join_all().await;
    }

    pub async fn wikipedia(&self, lang: &str, title: &str, about: &str) -> Result<Option<Encyclopedia>, WebError> {
        match self.kept.article(lang, title).await? {
            Some(page) => Ok(Some(lookup::encyclopedia(&page, lang, about)?)),
            None => Ok(None),
        }
    }

    /// The open search alone; [`Lookups::pages`] is what is usually wanted.
    pub async fn search(&self, words: &str) -> Result<Vec<Page>, WebError> {
        self.kept.search(words).await
    }

    /// Korea's search page alone: what it shows and the pages it leads to.
    pub async fn naver(&self, words: &str) -> Result<Arc<(Page, Vec<String>)>, WebError> {
        self.kept.naver(words).await
    }

    /// What the live web has on a query: Korea's search page, and passages from other pages, fetched here if the open search is
    /// spent.
    pub async fn pages(&self, words: &str) -> Result<Vec<Page>, WebError> {
        let queries = lookup::page_queries(words)?;
        // one search, two askings of Korea's page and five pages read at the most: nobody waits to say what came
        let (tell, mut hear) = mpsc::channel(queries.len().saturating_add(1 + READS));
        let (kept, asked, say) = (Arc::clone(&self.kept), words.to_owned(), tell.clone());
        self.start(async move { drop(say.send(Came::Search(kept.search(&asked).await)).await) });
        let mut naver: Vec<Option<Shown>> = Vec::new();
        for (at, query) in queries.into_iter().enumerate() {
            naver.push(None);
            let (kept, say) = (Arc::clone(&self.kept), tell.clone());
            self.start(async move { drop(say.send(Came::Naver(at, kept.naver(&query).await)).await) });
        }
        let mut search = None;
        let mut reading: Vec<(String, Option<Result<Page, WebError>>)> = Vec::new();
        let mut left = naver.len().saturating_add(1);
        let now = Instant::now();
        let end = now.checked_add(PAGES_PATIENCE).unwrap_or(now);
        let longer = end.checked_add(EMPTY_HANDED).unwrap_or(end);
        while left > 0 {
            let good = matches!(search, Some(Ok(_))) || naver.iter().any(|came| matches!(came, Some(Ok(_))));
            let Ok(Some(came)) = timeout_at(if good { end } else { longer }, hear.recv()).await else { break };
            let mut came = Some(came);
            while let Some(one) = came {
                left = left.saturating_sub(1);
                match one {
                    Came::Search(found) => search = Some(found),
                    Came::Naver(at, found) => {
                        if let Some(slot) = naver.get_mut(at) {
                            *slot = Some(found);
                        }
                    }
                    Came::Read(at, found) => {
                        if let Some(slot) = reading.get_mut(at) {
                            slot.1 = Some(found);
                        }
                    }
                }
                came = hear.try_recv().ok();
            }
            if matches!(search, Some(Err(_))) {
                let named = naver.iter().filter_map(|came| came.as_ref()?.as_ref().ok()).flat_map(|shown| &shown.1);
                for address in named {
                    if reading.len() < READS && !reading.iter().any(|(known, _)| known == address) {
                        let (at, say, address) = (reading.len(), tell.clone(), address.clone());
                        reading.push((address.clone(), None));
                        left = left.saturating_add(1);
                        self.start(async move { drop(say.send(Came::Read(at, read(&address).await)).await) });
                    }
                }
            }
        }
        for why in search.iter().filter_map(|came| came.as_ref().err()).chain(naver.iter().filter_map(|came| came.as_ref()?.as_ref().err()))
        {
            tracing::warn!("a search failed: {why}");
        }
        let shown = naver.into_iter().filter_map(|came| came?.ok()).map(|shown| shown.0.clone());
        let open = search.and_then(Result::ok).into_iter().flatten();
        let read = reading.into_iter().filter_map(|(_, came)| came?.ok());
        Ok(shown.chain(open).chain(read).collect())
    }

    /// What the web says to these queries, as passages to read, the pages that speak of one of `names` first.
    pub async fn sources(&self, queries: &[String], names: &[String], room: i64, most: i64) -> Result<Vec<Page>, WebError> {
        let found = try_join_all(queries.iter().map(|words| self.pages(words))).await?;
        let mut found = found.into_iter();
        Ok(lookup::sources(queries, names, room, most, |_| Ok(found.next().unwrap_or_default()))?)
    }

    /// The headlines of the day, or of the last three days about `topic`.
    pub async fn news(&self, topic: &str) -> Result<Vec<Headline>, WebError> {
        let path =
            if topic.is_empty() { "?".to_owned() } else { format!("/search?{}&", lookup::query(&[("q", &format!("{topic} when:3d"))])) };
        let url = format!("https://news.google.com/rss{path}hl=ko&gl=KR&ceid=KR:ko");
        let feed = fetch(url, &[], None, PATIENCE_S, false).await?;
        Ok(lookup::headlines(&feed)?)
    }
}
