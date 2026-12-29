//! Songs from YouTube: the resident yt-dlp and its command line, the cache on disk, the ways to sign in, the shop's albums.
//! The resident yt-dlp itself stays Python (`music.py helper`): it is made of yt-dlp's own classes.

use crate::net::{self, Decode, HttpReq, HttpValue};
use crate::run::{self, CollectSpec, CommandSpec, OutputData, ResolveSpec, SharedHelper, StdinSpec, Unanswered};
use serde_json::{Value, json};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::Instant;
use velody_logic::music::pick::{self, AlbumSong, Unread};
use velody_logic::music::search::{self, Cookie, Track};
use velody_logic::py::{re::ReError, text, value};
use velody_logic::sys;

const USER_AGENT: &str = "velody/1.0";
/// Taken as it is: turning the other formats into this one costs 4 to 6 s.
const FORMAT: &str = "bestaudio[ext=m4a]/bestaudio";
/// So long YouTube went on refusing this computer (2026-12-25: from 06:02 to 08:03).
const REFUSED: Duration = Duration::from_secs(2 * 3600);
/// So long his Mac is not asked for cookies again, whatever it has answered.
const REFRESH: Duration = Duration::from_secs(300);
const CACHE_CAP_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// The American shop: it finds a singer by the Korean name, too, and the Korean one tells nothing.
const SHOP: &str = "https://itunes.apple.com/";
const SHOP_ALBUMS: &str = "200"; // as many as it gives
/// The browser is asked for what it would send to YouTube, and for no cookie of Google's other sites.
const COOKIES_JS: &str = r#"const task = await createTaskSpace("velody-youtube-cookies-" + Date.now());
try {
  const got = await task.page("p1").cdp("Network.getCookies", {urls: ["https://www.youtube.com"]});
  console.log("VELODY_COOKIES:" + JSON.stringify(got.cookies));
} finally {
  await task.finish({keep: []});
}
"#;
const SIGN_IN_COOKIES: [&str; 3] = ["SID", "__Secure-1PSID", "__Secure-3PSID"];

/// Why a song, a list or its words cannot be had. No cookie is in it.
#[derive(Clone, Debug, thiserror::Error)]
pub enum MusicError {
    /// yt-dlp or an audio conversion failed: Python's `MusicError`.
    #[error("{0}")]
    Failed(String),
    /// YouTube would not give this computer the song as anybody: it asks him to sign in. `signed`: it would not as him either,
    /// with any of the cookies there are.
    #[error("{why}")]
    SignIn { why: String, signed: bool },
    #[error("invalid track id: {0}")]
    InvalidId(String),
    #[error("the file cannot be used: {0}")]
    File(ErrorKind),
    /// A service was not reached, or refused.
    #[error("{0}")]
    Net(String),
    /// An answer of a shape the Python only fell over.
    #[error("the answer cannot be read")]
    Unread,
}

impl From<Unread> for MusicError {
    fn from(_why: Unread) -> Self {
        Self::Unread
    }
}
impl From<ReError> for MusicError {
    fn from(_why: ReError) -> Self {
        Self::Unread
    }
}
impl From<io::Error> for MusicError {
    fn from(error: io::Error) -> Self {
        Self::File(error.kind())
    }
}

/// Where the things of this service are.
#[derive(Clone)]
pub struct Config {
    /// What starts the resident yt-dlp: a Python with yt-dlp, `music.py`, `helper`.
    pub helper: Vec<OsString>,
    pub home: PathBuf,
    /// The recordings.
    pub cache: PathBuf,
    pub cache_cap: u64,
    /// His YouTube sign-in, when he has exported it (README).
    pub cookie_file: PathBuf,
    /// That of the browser on his Mac, taken from there.
    pub mac_cookies: PathBuf,
    /// The command that runs a script in that browser.
    pub ego_browser: String,
    /// How long the command line and the helper are waited for, how long a search of the helper, and how long his Mac.
    pub patience: Duration,
    pub search_patience: Duration,
    pub mac_patience: Duration,
}

impl Config {
    /// As `music.py` reads it: `VELODY_YOUTUBE_COOKIES` and `VELODY_EGO_BROWSER` say otherwise.
    pub fn new(home: PathBuf, helper: Vec<OsString>) -> Self {
        let cookie_file =
            std::env::var_os("VELODY_YOUTUBE_COOKIES").map_or_else(|| home.join(".config/velody/youtube-cookies.txt"), PathBuf::from);
        Self {
            helper,
            cache: home.join(".local/share/velody/music"),
            cache_cap: CACHE_CAP_BYTES,
            mac_cookies: cookie_file.with_file_name("youtube-cookies-mac.txt"),
            cookie_file,
            ego_browser: sys::env_var("VELODY_EGO_BROWSER").unwrap_or_else(|_unset| "ego-browser".to_owned()),
            home,
            patience: Duration::from_secs(120),
            search_patience: Duration::from_secs(10), // a search takes about 1 s
            mac_patience: Duration::from_secs(30),    // it answers in 1 to 2 s; one that sleeps does not answer at all
        }
    }
}

type Fetched = watch::Receiver<Option<Result<PathBuf, MusicError>>>;

/// The songs of a service. One for the whole of it.
pub struct Songs {
    config: Config,
    helper: SharedHelper,
    /// When YouTube last refused this computer.
    refused_at: Mutex<Option<Instant>>,
    /// When his Mac was last asked. Held while it is asked: of two songs that are refused at once, the second waits for what the
    /// first one gets.
    mac_asked: tokio::sync::Mutex<Option<Instant>>,
    /// How often new cookies have come from there.
    mac_brought: AtomicU64,
    /// The recordings that are being fetched now, by id and by whether he may be signed in for them.
    fetching: Mutex<HashMap<(String, bool), Fetched>>,
    /// The fetches. One goes on when who asked for it has left: the file is for the next one.
    behind: Mutex<JoinSet<()>>,
}

/// Python's text mode: every line end is `\n`.
fn universal(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// What a JSON service answers to a GET, as `_lyrics_fetch` asks it.
pub(super) async fn json_at(url: String) -> Result<Value, MusicError> {
    let mut request = HttpReq { url: url.into(), timeout_s: 10.0, decode: Decode::Raw, error_body: false, ..HttpReq::default() };
    request.headers.set("User-Agent", USER_AGENT);
    let failed = |why: net::OutError| MusicError::Net(why.to_string());
    match net::http(request).await.map_err(failed)?.value {
        HttpValue::Raw(bytes) => serde_json::from_slice(&bytes).map_err(|_why| MusicError::Unread),
        HttpValue::Json(_) | HttpValue::Text(_) => Err(MusicError::Unread),
    }
}

/// `urlencode` of the shop's questions.
fn shop(path: &str, first: (&str, &str), entity: &str) -> String {
    let (key, what) = first;
    format!("{SHOP}{path}?{key}={}&entity={entity}&limit={SHOP_ALBUMS}&country=US", text::quote_plus(what))
}

async fn files<T: Send + 'static>(work: impl FnOnce() -> Result<T, MusicError> + Send + 'static) -> Result<T, MusicError> {
    sys::blocking(work).await.unwrap_or(Err(MusicError::File(ErrorKind::Other)))
}

/// Sets the times of a file: it was opened now, and `written` says whether it is as new as that.
fn touch(path: &Path, written: bool) -> io::Result<()> {
    use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, UTIME_NOW, UTIME_OMIT, utimensat};
    let at = |tv_nsec| Timespec { tv_sec: 0, tv_nsec };
    let times = Timestamps { last_access: at(UTIME_NOW), last_modification: at(if written { UTIME_NOW } else { UTIME_OMIT }) };
    Ok(utimensat(CWD, path, &times, AtFlags::empty())?)
}

/// Removes the oldest files until the cache holds no more than `cap`; never `keep`.
fn trim(cache: &Path, keep: &Path, cap: u64) -> io::Result<()> {
    let mut entries = Vec::new();
    let mut total: u64 = 0;
    for entry in std::fs::read_dir(cache)? {
        let path = entry?.path();
        let Ok(file) = std::fs::metadata(&path) else {
            continue;
        };
        if file.is_file() {
            total = total.saturating_add(file.len());
            entries.push((file.modified()?, file.len(), path));
        }
    }
    if total <= cap {
        return Ok(());
    }
    entries.sort_by_key(|(written, ..)| *written);
    for (_, size, path) in entries {
        if total <= cap {
            break;
        }
        if path != keep && std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
    Ok(())
}

impl Songs {
    pub fn new(config: Config) -> Self {
        let command = CommandSpec { argv: config.helper.clone(), program_label: Some("yt-dlp helper"), ..CommandSpec::default() };
        Self {
            helper: SharedHelper::new(command),
            config,
            refused_at: Mutex::default(),
            mac_asked: tokio::sync::Mutex::default(),
            mac_brought: AtomicU64::new(0),
            fetching: Mutex::default(),
            behind: Mutex::default(),
        }
    }

    /// Starts the resident yt-dlp before it is needed.
    pub fn warm(&self) {
        if let Err(why) = self.helper.warm() {
            tracing::debug!("the yt-dlp helper is not warmed: {why}");
        }
    }

    /// Whether YouTube has refused this computer lately.
    pub fn refused(&self) -> bool {
        self.refused_at.lock().unwrap_or_else(PoisonError::into_inner).is_some_and(|at| at.elapsed() < REFUSED)
    }

    /// Whether this recording is in the cache.
    pub fn here(&self, track_id: &str) -> bool {
        self.recording_file(track_id).exists()
    }

    fn recording_file(&self, track_id: &str) -> PathBuf {
        self.config.cache.join(format!("{track_id}.m4a"))
    }

    /// The same error, as `SignIn` when it is YouTube's refusal of this computer (in it, or in all that yt-dlp has `said`); that
    /// is remembered (`refused`).
    fn told_apart(&self, why: String, said: &str) -> MusicError {
        if !pick::is_refusal(if said.is_empty() { &why } else { said }) {
            return MusicError::Failed(why);
        }
        *self.refused_at.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        MusicError::SignIn { why, signed: false }
    }

    /// One run of yt-dlp's command line; what it prints.
    pub async fn run_ytdlp(&self, args: &[&str]) -> Result<String, MusicError> {
        // The user-site (pip) build is kept current; the distro package goes stale and YouTube then answers 403. systemd units do
        // not put ~/.local/bin on PATH.
        let own = self.config.home.join(".local/bin/yt-dlp");
        let program = if own.exists() {
            own
        } else {
            let found = ResolveSpec { names: vec!["yt-dlp".to_owned()], ..ResolveSpec::default() };
            run::resolve(&found).ok().flatten().unwrap_or_else(|| "yt-dlp".into())
        };
        let argv = std::iter::once(program.into_os_string()).chain(args.iter().map(OsString::from)).collect();
        let spec = CollectSpec {
            command: CommandSpec { argv, program_label: Some("yt-dlp"), ..CommandSpec::default() },
            decode: run::Decode::Utf8Strict,
            timeout: Some(self.config.patience),
            ..CollectSpec::default()
        };
        let done = run::collect(&spec).await.map_err(|why| MusicError::Failed(format!("yt-dlp could not run: {why}")))?;
        let (Some(OutputData::Text(stdout)), Some(OutputData::Text(stderr))) = (done.stdout, done.stderr) else {
            return Err(MusicError::Failed("yt-dlp could not run: its output is no text".to_owned()));
        };
        if done.exit.ok() {
            return Ok(universal(&stdout));
        }
        let said = universal(if stderr.is_empty() { &stdout } else { &stderr });
        let said = text::strip(&said);
        let signed = args.contains(&"--cookies");
        let shown = if signed { pick::without_cookies(said) } else { said.to_owned() };
        let shown: String = shown.chars().take(500).collect();
        Err(self.told_apart(format!("yt-dlp failed ({}): {shown}", done.exit.python_rc()), said))
    }

    async fn ask_helper(&self, fields: &[Value], patience: Duration) -> Result<Value, MusicError> {
        match self.helper.ask(fields, patience).await {
            Ok((true, result)) => Ok(result),
            Ok((false, why)) => Err(self.told_apart(value::str(&why), "")),
            Err(Unanswered::NotStarted(why)) => Err(MusicError::Failed(format!("the yt-dlp helper does not start: {why}"))),
            Err(Unanswered::Gone) => Err(MusicError::Failed("the yt-dlp helper is gone".to_owned())),
            Err(Unanswered::Silent) => Err(MusicError::Failed("the yt-dlp helper does not answer".to_owned())),
            Err(Unanswered::Ended) => Err(self.told_apart("the yt-dlp helper has ended".to_owned(), "")),
        }
    }

    /// The songs that YouTube finds for `query`, the likeliest first.
    pub async fn search(&self, query: &str, limit: usize) -> Result<Vec<Track>, MusicError> {
        let query = text::strip(query);
        if query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let asked = [json!("search"), json!(query), json!(limit)];
        let helped = match self.ask_helper(&asked, self.config.search_patience).await {
            Ok(Value::Null) => None,
            Ok(Value::Array(entries)) => Some(entries),
            Ok(_) => return Err(MusicError::Unread),
            Err(why) => {
                tracing::warn!(target: "velody.music", "search without the helper: {why}");
                None
            }
        };
        let entries = match helped {
            Some(entries) => entries,
            None => {
                let query = format!("ytsearch{limit}:{query}");
                let printed = self.run_ytdlp(&["--flat-playlist", "--dump-single-json", &query]).await?;
                pick::entries_of(&printed).ok_or_else(|| MusicError::Failed("yt-dlp returned invalid JSON".to_owned()))?
            }
        };
        Ok(pick::ranked(&entries, limit)?)
    }

    /// Songs for a mood.
    pub async fn playlist(&self, mood: &str, count: usize) -> Result<Vec<Track>, MusicError> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for query in search::queries(mood) {
            found.extend(self.search(&query, count.saturating_mul(2).max(8)).await?);
        }
        Ok(pick::varied(found, count)?)
    }

    /// The songs of an album in their order; none when no list is known. `choose` is given the names of all the singer's albums
    /// when none of them is called so, and tells which it is.
    pub async fn album<F: Future<Output = Option<usize>>>(
        &self,
        singer: &str,
        title: &str,
        choose: impl FnOnce(Vec<String>) -> F,
    ) -> Result<Vec<AlbumSong>, MusicError> {
        let found = json_at(shop("search", ("term", singer), "album")).await?;
        let albums = pick::albums_of(&found, singer)?;
        if albums.is_empty() {
            return Ok(Vec::new());
        }
        let at = match pick::album_called(&albums, title)? {
            Some(at) => at,
            None => match choose(pick::album_names(&albums)?).await {
                Some(at) => at,
                None => return Ok(Vec::new()),
            },
        };
        let best = albums.get(at).ok_or(MusicError::Unread)?;
        let id = best.get("collectionId").map(value::str).ok_or(MusicError::Unread)?;
        let listed = json_at(shop("lookup", ("id", &id), "song")).await?;
        let songs = pick::album_songs(&listed, singer)?;
        let said = |key| best.get(key).map(value::str).ok_or(MusicError::Unread);
        tracing::info!("{title} by {singer} is {} by {}: {} songs", said("collectionName")?, said("artistName")?, songs.len());
        Ok(songs)
    }

    /// The upload of one song of an album.
    pub async fn recording(&self, song: &AlbumSong) -> Result<Option<Track>, MusicError> {
        let mut videos = self.search(&format!("{} {}", song.artist, song.title), 6).await?;
        Ok(pick::recording_of(&videos, song)?.map(|at| videos.swap_remove(at)))
    }

    /// What the singer has under the name of an album nobody has a list of.
    pub async fn under_the_name(&self, singer: &str, title: &str) -> Result<Vec<Track>, MusicError> {
        let videos = self.search(&format!("{singer} {title}"), 10).await?;
        Ok(pick::under_the_name(videos, singer, title)?)
    }

    /// The recording, fetched with yt-dlp when it is not in the cache. Where YouTube refuses this computer as anybody the song is
    /// asked for with his YouTube cookies, those he has exported or those of his Mac, and for a while so are the next ones.
    /// `sign_in` false: as anybody only, as for a night of learning, which asks for so much that it must not be as him.
    ///
    /// Who asks for a recording that is being fetched waits for that fetch. It begins at this call and goes on when the answer is
    /// not waited for.
    pub fn prepare(self: &Arc<Self>, track_id: &str, sign_in: bool) -> impl Future<Output = Result<PathBuf, MusicError>> + Send + use<> {
        let key = (track_id.to_owned(), sign_in);
        let mut fetching = self.fetching.lock().unwrap_or_else(PoisonError::into_inner);
        let mut done = match fetching.get(&key) {
            Some(done) => done.clone(),
            None => {
                let (tell, done) = watch::channel(None);
                fetching.insert(key.clone(), done.clone());
                let songs = Arc::clone(self);
                let mut behind = self.behind.lock().unwrap_or_else(PoisonError::into_inner);
                while behind.try_join_next().is_some() {}
                behind.spawn(async move {
                    let made = songs.fetch(&key.0, key.1).await;
                    if let Err(why) = &made {
                        tracing::warn!("fetch of {} failed: {why}", key.0);
                    }
                    songs.fetching.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
                    tell.send_replace(Some(made));
                });
                done
            }
        };
        drop(fetching);
        async move {
            let gone = || MusicError::Failed("the fetch has ended without a word".to_owned());
            done.wait_for(Option::is_some).await.map_err(|_why| gone())?.clone().unwrap_or_else(|| Err(gone()))
        }
    }

    /// Waits for what is still being fetched.
    pub async fn settle(&self) {
        let behind = std::mem::take(&mut *self.behind.lock().unwrap_or_else(PoisonError::into_inner));
        behind.join_all().await;
    }

    async fn fetch(&self, track_id: &str, sign_in: bool) -> Result<PathBuf, MusicError> {
        if !(1..=64).contains(&track_id.len()) || !track_id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-') {
            return Err(MusicError::InvalidId(text::repr_str(track_id)));
        }
        let (cache, cap) = (self.config.cache.clone(), self.config.cache_cap);
        let target = self.recording_file(track_id);
        let cached = {
            let (cache, target) = (cache.clone(), target.clone());
            files(move || {
                std::fs::create_dir_all(&cache)?;
                if !target.exists() {
                    return Ok(false);
                }
                // opened now, but as old as it was: a day after it was fetched it goes (tools/stage/tidy.py)
                touch(&target, false)?;
                trim(&cache, &target, cap)?;
                Ok(true)
            })
            .await?
        };
        if cached {
            return Ok(target);
        }
        let pattern = cache.join(format!("{track_id}.%(ext)s")).to_string_lossy().into_owned();
        self.download(track_id, &pattern, sign_in).await?;
        files(move || {
            if !target.exists() {
                let name = target.file_name().unwrap_or_default().to_string_lossy().into_owned();
                return Err(MusicError::Failed(format!("yt-dlp did not produce {name}")));
            }
            touch(&target, true)?;
            trim(&cache, &target, cap)?;
            Ok(target)
        })
        .await
    }

    /// The cookies that are here, the last written first.
    fn cookies_here(&self) -> Vec<PathBuf> {
        let mut here: Vec<_> = [&self.config.cookie_file, &self.config.mac_cookies]
            .into_iter()
            .filter_map(|file| Some((std::fs::metadata(file).ok()?.modified().ok()?, file.clone())))
            .collect();
        here.sort_by_key(|(written, _)| Reverse(*written));
        here.into_iter().map(|(_, file)| file).collect()
    }

    /// As anybody, unless YouTube has just refused this computer and there are cookies; then as him: with the cookies that are
    /// here, and after those with new ones from his Mac.
    async fn download(&self, track_id: &str, pattern: &str, sign_in: bool) -> Result<(), MusicError> {
        let mut refusal = None;
        let any = || self.config.cookie_file.exists() || self.config.mac_cookies.exists();
        if !(sign_in && self.refused() && any()) && self.attempt(track_id, pattern, None, &mut refusal).await? {
            return Ok(());
        }
        if sign_in {
            let before = self.mac_brought.load(Ordering::SeqCst);
            for cookies in self.cookies_here() {
                if self.attempt(track_id, pattern, Some(&cookies), &mut refusal).await? {
                    return Ok(());
                }
            }
            self.ask_the_mac(before).await?;
            if self.mac_brought.load(Ordering::SeqCst) != before
                && self.attempt(track_id, pattern, Some(&self.config.mac_cookies), &mut refusal).await?
            {
                return Ok(());
            }
        }
        Err(refusal.unwrap_or(MusicError::Unread))
    }

    /// Asks his Mac for new cookies, unless some have come since `before`, or it has been asked lately.
    async fn ask_the_mac(&self, before: u64) -> Result<(), MusicError> {
        let mut asked = self.mac_asked.lock().await;
        if self.mac_brought.load(Ordering::SeqCst) == before && asked.is_none_or(|at| at.elapsed() >= REFRESH) {
            *asked = Some(Instant::now());
            if self.refresh_cookies_from_mac().await? {
                self.mac_brought.fetch_add(1, Ordering::SeqCst);
            }
        }
        drop(asked);
        Ok(())
    }

    /// One way of asking. `false`: YouTube refused, and `refusal` says how.
    async fn attempt(
        &self,
        track_id: &str,
        pattern: &str,
        cookies: Option<&Path>,
        refusal: &mut Option<MusicError>,
    ) -> Result<bool, MusicError> {
        if cookies.is_some() && matches!(refusal, Some(MusicError::SignIn { signed: false, .. })) {
            tracing::warn!(target: "velody.music", "YouTube refuses this computer as anybody: {track_id} is asked for signed in");
        }
        match self.ask_for(track_id, pattern, cookies).await {
            Ok(()) => Ok(true),
            Err(MusicError::SignIn { why, signed }) => {
                *refusal = Some(match cookies {
                    Some(cookies) => {
                        let name = cookies.file_name().unwrap_or_default().to_string_lossy();
                        MusicError::SignIn { why: format!("{why} (signed in with {name})"), signed: true }
                    }
                    None => MusicError::SignIn { why, signed },
                });
                Ok(false)
            }
            Err(why) => Err(why),
        }
    }

    /// One try with yt-dlp: by the helper, and by its command line when it cannot. `cookies`: as the account whose cookies are in
    /// this file, else as anybody. What YouTube has refused is not asked for a second way.
    async fn ask_for(&self, track_id: &str, pattern: &str, cookies: Option<&Path>) -> Result<(), MusicError> {
        let cookies = cookies.map(|file| file.to_string_lossy());
        let asked = match &cookies {
            Some(cookies) => [json!("sign in"), json!(track_id), json!([pattern, cookies])],
            None => [json!("fetch"), json!(track_id), json!(pattern)],
        };
        match self.ask_helper(&asked, self.config.patience).await {
            Ok(why) => {
                if value::truthy(&why) {
                    tracing::info!("fetch of {track_id} took the long way: {}", value::str(&why));
                }
                return Ok(());
            }
            Err(why @ MusicError::Failed(_)) => tracing::warn!(target: "velody.music", "fetch of {track_id} without the helper: {why}"),
            Err(why) => return Err(why),
        }
        let url = format!("https://www.youtube.com/watch?v={track_id}");
        let mut args = vec!["-f", FORMAT, "-x", "--audio-format", "m4a"];
        if let Some(cookies) = &cookies {
            args.extend(["--cookies", cookies]);
        }
        args.extend(["-o", pattern, &url]);
        self.run_ytdlp(&args).await.map(drop)
    }

    /// Puts the YouTube cookies of the browser on his Mac into their file. `false` when there are none to be had, or only those
    /// that are in it already. No cookie is ever logged.
    async fn refresh_cookies_from_mac(&self) -> Result<bool, MusicError> {
        let named = ResolveSpec { names: vec![self.config.ego_browser.clone()], ..ResolveSpec::default() };
        let Some(browser) = run::resolve(&named).ok().flatten() else {
            return Ok(false);
        };
        let spec = CollectSpec {
            command: CommandSpec {
                argv: vec![browser.into_os_string(), "nodejs".into()],
                program_label: Some("ego-browser"),
                ..CommandSpec::default()
            },
            stdin: StdinSpec::Bytes(COOKIES_JS.into()),
            decode: run::Decode::Utf8Strict,
            timeout: Some(self.config.mac_patience),
            ..CollectSpec::default()
        };
        let done = match run::collect(&spec).await {
            Ok(done) => done,
            Err(why) => {
                tracing::warn!("no cookies from the Mac: {why}");
                return Ok(false);
            }
        };
        let (Some(OutputData::Text(stdout)), Some(OutputData::Text(stderr))) = (done.stdout, done.stderr) else {
            return Ok(false);
        };
        // what a script prints comes by either
        let printed = universal(&format!("{stdout}\n{stderr}"));
        let Some(told) = printed.split('\n').find_map(|line| line.strip_prefix("VELODY_COOKIES:")) else {
            let stderr = universal(&stderr);
            let stderr = text::strip(&stderr);
            let end = text::slice_chars(stderr, Some(-200), None);
            tracing::warn!("no cookies from the Mac ({}): {end}", done.exit.python_rc());
            return Ok(false);
        };
        let Ok(cookies) = serde_json::from_str::<Value>(told) else {
            tracing::warn!("no cookies from the Mac: what it says cannot be read");
            return Ok(false);
        };
        if !signed_in(&cookies)? {
            tracing::warn!("no cookies from the Mac: its browser is not signed in to YouTube");
            return Ok(false);
        }
        let cookies: Vec<Cookie> = serde_json::from_value(cookies).map_err(|_why| MusicError::Unread)?;
        let (file, text, count) = (self.config.mac_cookies.clone(), search::netscape(&cookies), cookies.len());
        let written = files(move || {
            match std::fs::read_to_string(&file) {
                Ok(old) if universal(&old) == text => return Ok(false),
                Ok(_) => {}
                // one that cannot be read is left as it is
                Err(why) if why.kind() != ErrorKind::NotFound => return Err(why.into()),
                Err(_) => {}
            }
            sys::replace_file(&file, 0o600, text.as_bytes())?;
            Ok(true)
        })
        .await;
        Ok(match written {
            Ok(written) => {
                if written {
                    tracing::info!("{count} cookies taken from the Mac");
                }
                written
            }
            Err(why) => {
                tracing::warn!("no cookies from the Mac: {why}");
                false
            }
        })
    }
}

/// Whether one of these cookies is of a sign-in.
fn signed_in(cookies: &Value) -> Result<bool, MusicError> {
    match cookies {
        Value::Array(cookies) => {
            let mut signed = false;
            for cookie in cookies {
                let name = cookie.get("name").ok_or(MusicError::Unread)?;
                signed |= name.as_str().is_some_and(|name| SIGN_IN_COOKIES.contains(&name));
            }
            Ok(signed)
        }
        other if !value::truthy(other) && (other.is_object() || other.is_string()) => Ok(false),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => Err(MusicError::Unread),
    }
}
