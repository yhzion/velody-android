//! The words of a song, asked of who may have them: the store of lyrics (LRCLIB), the web's search, a model that reads what it
//! found, the video itself. Which version is right is `velody_logic::music::lyrics`.

use super::fetch::{MusicError, Songs, json_at};
use crate::model_choice::Models;
use crate::net::{self, Decode, HttpReq, HttpValue, Method};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout_at};
use velody_logic::music::gather;
use velody_logic::music::lyrics::{self, Line, Lyrics, Names, Version};
use velody_logic::music::names::called;
use velody_logic::py::{date, num, text};
use velody_logic::sys;

const USER_AGENT: &str = "velody/1.0";
const SEARCH_MCP_URL: &str = "https://search.parallel.ai/mcp";
/// What has not answered by then is not waited for, if there are lyrics already.
const SOURCES: Duration = Duration::from_secs(4);
/// The same for the look-up of other lyrics, while the song is playing.
const OTHERS: Duration = Duration::from_secs(15);

/// A recording that is playing and of which other words are looked for.
pub struct Sung<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub artist: &'a str,
    pub duration_ms: f64,
    /// What the video is called, and its channel: a song may be called otherwise, its video never is.
    pub video: (&'a str, &'a str),
}

/// The look-up of lyrics. One for the whole service.
pub struct Words {
    songs: Arc<Songs>,
    models: Option<Arc<Models>>,
    /// What the web search knows this service by.
    pub search_id: String,
    /// Until when the web search's free quota is used up.
    rests: Mutex<Option<Instant>>,
    /// What was asked: it goes on when the answer is not waited for, as the Python's threads do.
    behind: Mutex<JoinSet<()>>,
}

impl Words {
    pub fn new(songs: Arc<Songs>, models: Arc<Models>) -> Self {
        Self::with_reader(songs, Some(models))
    }

    /// Background lessons may use the store and page metadata but never send a page to a model.
    pub fn without_reader(songs: Arc<Songs>) -> Self {
        Self::with_reader(songs, None)
    }

    fn with_reader(songs: Arc<Songs>, models: Option<Arc<Models>>) -> Self {
        let mut id = [0_u8; 16];
        if let Err(why) = getrandom::fill(&mut id) {
            tracing::warn!("the web search has no name for this service: {why}");
        }
        let search_id = id.iter().map(|byte| format!("{byte:02x}")).collect();
        Self { songs, models, search_id, rests: Mutex::default(), behind: Mutex::default() }
    }

    fn start(&self, work: impl Future<Output = ()> + Send + 'static) {
        let mut behind = self.behind.lock().unwrap_or_else(PoisonError::into_inner);
        while behind.try_join_next().is_some() {}
        behind.spawn(work);
    }

    fn ask<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static) -> oneshot::Receiver<T> {
        let (tell, hear) = oneshot::channel();
        self.start(async move { drop(tell.send(work.await)) });
        hear
    }

    /// Waits for what is still being asked.
    pub async fn settle(&self) {
        loop {
            let behind = std::mem::take(&mut *self.behind.lock().unwrap_or_else(PoisonError::into_inner));
            if behind.is_empty() {
                return;
            }
            behind.join_all().await;
        }
    }

    /// The words of a song, with their times where those are known, and what speaks for them. The web is asked only for what the
    /// store does not have: its search has a small quota. Its pages may tell under what other name the store has the song after
    /// all.
    pub async fn lyrics(self: &Arc<Self>, title: &str, artist: &str, duration_ms: f64) -> Result<Option<Lyrics>, MusicError> {
        let mut best = lyrics::agreed(self.store(title, artist, duration_ms).await?)?;
        if best.is_empty() {
            best = lyrics::agreed(self.web(title, artist, duration_ms).await?)?;
        }
        Ok(best.into_iter().next())
    }

    /// For a recording of which `wrong` is not what is sung: what the video says itself, and what is known under its own name and
    /// the song's. And which sources could not be asked, so that it is worth trying again. `doubted`: see `gather::others`.
    pub async fn other_lyrics(
        self: &Arc<Self>,
        track: &Sung<'_>,
        wrong: Vec<Vec<Line>>,
        doubted: Vec<Vec<Line>>,
    ) -> Result<(Vec<Lyrics>, Vec<&'static str>), MusicError> {
        let mut names = vec![track.video];
        if (track.title, track.artist) != track.video {
            names.push((track.title, track.artist));
        }
        let (id, words) = (track.id.to_owned(), Arc::clone(self));
        let video = ("the video", self.ask(async move { words.video(&id).await }));
        let mut asked = vec![video];
        for (title, artist) in names {
            let (title, artist, words, length) = (title.to_owned(), artist.to_owned(), Arc::clone(self), track.duration_ms);
            asked.push(("LRCLIB", self.ask(async move { words.store(&title, &artist, length).await })));
        }
        let (title, artist, words, length) = (track.video.0.to_owned(), track.video.1.to_owned(), Arc::clone(self), track.duration_ms);
        asked.push(("the web", self.ask(async move { words.web(&title, &artist, length).await })));
        let end = Instant::now().checked_add(OTHERS).ok_or(MusicError::Unread)?;
        let (mut found, mut silent) = (Vec::new(), Vec::new());
        for (name, answer) in asked {
            match timeout_at(end, answer).await {
                Ok(Ok(Ok(versions))) => found.extend(versions),
                _ => {
                    if !silent.contains(&name) {
                        silent.push(name);
                    }
                }
            }
        }
        if self.resting() {
            silent.push("the web");
        }
        Ok((gather::others(found, wrong, doubted)?, silent))
    }

    /// What LRCLIB has under every way the song may be called, all asked at once: by the exact name, and by search.
    async fn store(self: &Arc<Self>, title: &str, artist: &str, duration_ms: f64) -> Result<Vec<Version>, MusicError> {
        let candidates = lyrics::candidates(title, artist)?;
        let mut names = Names::new();
        for (name, _) in &candidates {
            names.extend(called(name)?);
        }
        let mut asked = Vec::new();
        for (name, by) in &candidates {
            asked.push(lyrics::store_url(name, by, duration_ms).map_err(|_why| MusicError::Unread)?);
        }
        for (name, by) in &candidates {
            let both = format!("{name} {by}");
            asked.push(format!("https://lrclib.net/api/search?q={}", text::quote_plus(text::strip(&both))));
        }
        if asked.is_empty() {
            return Ok(Vec::new());
        }
        let (tell, mut hear) = mpsc::channel(asked.len());
        let names = Arc::new(names);
        for url in asked {
            let (tell, names) = (tell.clone(), Arc::clone(&names));
            self.start(async move {
                let versions = json_at(url).await.and_then(|reply| Ok(gather::stored(&reply, duration_ms, &names)?));
                // nobody hears it after the time is up
                drop(tell.send(versions).await);
            });
        }
        drop(tell);
        let end = Instant::now().checked_add(SOURCES).ok_or(MusicError::Unread)?;
        let mut found = Vec::new();
        loop {
            let next = if found.is_empty() { hear.recv().await } else { timeout_at(end, hear.recv()).await.unwrap_or(None) };
            match next {
                Some(Ok(versions)) => found.extend(versions),
                Some(Err(_)) => {}
                None => return Ok(found),
            }
        }
    }

    fn resting(&self) -> bool {
        self.rests.lock().unwrap_or_else(PoisonError::into_inner).is_some_and(|until| Instant::now() < until)
    }

    /// Searches the live web for lyric pages and joins their excerpts into one reference text; empty when nothing comes.
    async fn search(&self, query: &str) -> String {
        if self.resting() {
            return String::new();
        }
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "web_search", "arguments": {
            "objective": format!("official lyrics: {query}"), "search_queries": [query], "session_id": self.search_id}}});
        let mut request = HttpReq {
            url: SEARCH_MCP_URL.into(),
            method: Method::Post,
            body: Some(num::json_dumps(&body, true, false, false).into_bytes()),
            timeout_s: 10.0,
            decode: Decode::Raw,
            any_status: true,
            ..HttpReq::default()
        };
        request.headers.set("Accept", "application/json, text/event-stream");
        request.headers.set("Content-Type", "application/json");
        request.headers.set("User-Agent", USER_AGENT);
        let reply = match net::http(request).await {
            Ok(reply) => reply,
            Err(why) => {
                tracing::warn!("the web search for lyrics brought nothing: {}", why.kind());
                return String::new();
            }
        };
        if reply.status == 429 {
            self.rest(reply.headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("retry-after")).map(|(_, v)| v.as_str()));
        }
        let HttpValue::Raw(bytes) = reply.value else {
            return String::new();
        };
        serde_json::from_slice::<Value>(&bytes).ok().as_ref().and_then(gather::reference).unwrap_or_default()
    }

    fn rest(&self, after: Option<&str>) {
        let after = after.filter(|after| !after.is_empty());
        let Ok(seconds) = after.map_or(Ok(600), num::int_of) else {
            return;
        };
        let seconds = u64::try_from(seconds.max(0)).unwrap_or(u64::MAX).min(365 * 86400);
        let mut rests = self.rests.lock().unwrap_or_else(PoisonError::into_inner);
        if rests.is_some_and(|until| Instant::now() < until) {
            return;
        }
        *rests = Instant::now().checked_add(Duration::from_secs(seconds));
        drop(rests);
        let until = date::strftime_system("%H:%M", sys::wall_secs() + Duration::from_secs(seconds).as_secs_f64()).unwrap_or_default();
        tracing::warn!("the web search for lyrics rests until {until}: rate limit");
    }

    /// The words of the song out of web pages that have no headings, read by the fast model; empty when it does not.
    async fn read(&self, title: &str, artist: &str, reference: &str) -> Vec<String> {
        let Some(models) = &self.models else { return Vec::new() };
        let song = format!("{title} - {artist}");
        let song = text::strip_of(&song, " -");
        let messages = [
            json!({"role": "system", "content": "You extract song lyrics from web evidence. Respond with exactly one JSON object {\"lines\": [...]} and nothing else."}),
            json!({"role": "user", "content": format!("Extract the full lyrics of the song {song} in order from the web search excerpts below. Use ONLY the excerpts as evidence. Return JSON {{\"lines\": [...]}} with one lyric line per string; an empty list when they are not there.\n\nWeb search excerpts:\n{reference}")}),
        ];
        let answer = match models.chosen("lyrics") {
            Ok(model) => models.ask(&model, &messages, 2400, Some("low"), 15.0).await,
            Err(why) => Err(why),
        };
        let lines =
            answer.map_err(|why| why.to_string()).and_then(|answer| gather::lines_read(&answer).map_err(|_why| "unreadable".to_owned()));
        lines.unwrap_or_else(|why| {
            tracing::warn!("no model took the lyrics out of the web pages: {why}");
            Vec::new()
        })
    }

    /// What the web has; and what the store has under another name the web's pages give the song: one that has "체포하겠어" only
    /// as "You’re Under Arrest" is asked under that (2026-12-26).
    async fn web(self: &Arc<Self>, title: &str, artist: &str, duration_ms: f64) -> Result<Vec<Version>, MusicError> {
        let (name, by) = lyrics::web_identity(title, artist)?;
        let mut page = String::new();
        for query in lyrics::web_queries(&name, &by) {
            page = self.search(&query).await;
            if !text::strip(&page).is_empty() {
                break;
            }
            page.clear();
        }
        let mut names = Names::new();
        for (called_so, _) in lyrics::candidates(title, artist)? {
            names.extend(called(&called_so)?);
        }
        let mut texts = lyrics::from_reference(&page, &names)?;
        if texts.is_empty() && !page.is_empty() {
            let lines = self.read(&name, &by, &page).await; // a model reads them: that takes seconds
            if !lines.is_empty() {
                texts.push(lines);
            }
        }
        let mut found = gather::from_web(texts);
        let mut waiting = Vec::new();
        for other in lyrics::otherwise(&page, &names, &by)? {
            let (words, by) = (Arc::clone(self), by.clone());
            waiting.push(self.ask(async move { words.store(&other, &by, duration_ms).await }));
        }
        // what the web has is not held back for long by a store that does not answer
        let end = Instant::now().checked_add(SOURCES).ok_or(MusicError::Unread)?;
        let bounded = !found.is_empty();
        for answer in waiting {
            let told = if bounded { timeout_at(end, answer).await.ok() } else { Some(answer.await) };
            if let Some(Ok(Ok(versions))) = told {
                found.extend(versions);
            }
        }
        Ok(found)
    }

    /// The words that stand under the video itself, and the subtitles that somebody has written for it; never automatic ones.
    async fn video(&self, track_id: &str) -> Result<Vec<Version>, MusicError> {
        let url = format!("https://www.youtube.com/watch?v={track_id}");
        let printed = self.songs.run_ytdlp(&["--skip-download", "--dump-single-json", &url]).await?;
        let info: Value = serde_json::from_str(&printed).map_err(|_why| MusicError::Unread)?;
        let mut found = gather::under_video(&info)?;
        for kinds in gather::subtitled(&info)? {
            if let Some(url) = gather::json3(kinds)? {
                found.extend(gather::subtitles(&json_at(url.to_owned()).await?)?);
            }
        }
        Ok(found)
    }
}
