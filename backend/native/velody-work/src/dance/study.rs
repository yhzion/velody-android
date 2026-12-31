//! W8 of `backend/stage/point_dance.py`: a song learned from its videos to the file that keeps its dance, and the learning that
//! whoever waits for a dance shares. The watcher is a process of its own: `dance_watch.py`, or `velody-eyes watch`.
//!
//! All of it runs on the loop thread of its caller; what reckons long goes beside it.

use crate::dance::judge::{measured, unfit};
use crate::dance::point::{self, AGAIN_S, BROKEN_S, Dancing, Halt, Places, Promise, Scouts, Told, Videos, beside};
use crate::dance::sync;
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tokio::task::JoinHandle;
use velody_logic::dance_sync::{self, Beats, Danced, Table};
use velody_logic::point_dance::moves::{self, Dancer, Heat, Judging, READ_OF, SEEN_OF, SongBeats, Window};
use velody_logic::point_dance::{self, Line, Phrase, Proof, Video};
use velody_logic::py::re::{Flags, Re, ReError};
use velody_logic::py::{num, text, value};
use velody_logic::skeleton::{self, POINTS};
use velody_logic::{catalog, sys};
use velody_out::run::{
    self, CollectSpec, CommandSpec, DetachedChild, DetachedOut, DetachedSpec, EnvSpec, HelperAsk, HelperSpec, JsonHelper, OnTimeout,
    OutError, OutputData, ReplyFraming,
};
use velody_out::temp;
use velody_store::npz;
use velody_store::songs::Library;

/// MB that stay free on the card beside the watcher's own 3 GB.
const ROOM_MB: i128 = 6000 + 3000;
const CARD_PATIENCE: Duration = Duration::from_secs(20);
/// The watcher has no end of its own: it ends when nobody wants it any more.
const UNBOUNDED: Duration = Duration::from_secs(365 * 86400);
/// Fetches at once, of one song.
const FETCHES: usize = 8;
/// A delay in milliseconds as the rules reckon with it.
fn milliseconds(of: i64) -> f64 {
    f64::from(i32::try_from(of).unwrap_or(i32::MAX))
}

/// What writing to a program that is gone raises.
const EPIPE: i32 = 32;
/// When he begins a song anew its old performance ends a moment before the new one asks, and nothing is given up for that.
const GRACE: Duration = Duration::from_secs(5);
const GIVEN_UP: &str = "it was given up for something that matters more";

/// What has to be known of the recording (`Song`).
pub struct Song {
    pub audio: PathBuf,
    pub beats: Arc<SongBeats>,
    /// How long it is, as the ear said it.
    pub seconds: Value,
    pub lines: Vec<Line>,
}

impl Song {
    /// From what the ear heard of a recording: its beats and its lines.
    pub fn new(audio: PathBuf, beats: &Value, lines: &[Value]) -> Result<Self, Halt> {
        let parsed: SongBeats = serde_json::from_value(beats.clone()).map_err(|why| Halt::crash(format!("KeyError: {why}")))?;
        let lines = lines
            .iter()
            .map(|line| serde_json::from_value(line.clone()).map_err(|why| Halt::crash(format!("KeyError: {why}"))))
            .collect::<Result<_, _>>()?;
        let seconds = beats.get("duration").cloned().unwrap_or_default();
        Ok(Self { audio, beats: Arc::new(parsed), seconds, lines })
    }
}

/// Whoever learns: told how far it is, and asked whether it is still wanted.
pub trait Host {
    /// A step is done, after so many seconds.
    fn step(&self, name: &str, seconds: f64);
    /// The dance is in this file; a second time when all of it is.
    fn ready(&self, file: &Path);
    fn wanted(&self) -> bool;
}

fn given_up() -> Halt {
    Halt::unlearned(GIVEN_UP, 0.0)
}

fn gone() -> Halt {
    Halt::unlearned("the watcher is gone", BROKEN_S)
}

// ------------------------------------------------------------------ the watcher

/// The process that reads bodies; it takes the graphics card only when there is room, and gives it back by ending.
pub struct Watcher {
    helper: JsonHelper,
    /// Its process has ended: it is not started anew.
    ended: bool,
}

/// What one video is asked to be surveyed in: its file, the seconds of it, and where its sheet goes.
pub struct Survey {
    pub video: PathBuf,
    pub spans: Vec<(f64, f64)>,
    pub sheet: PathBuf,
}

impl Watcher {
    pub async fn start(places: &Places) -> Result<Self, Halt> {
        let python = places.home.join("venv/bin/python");
        if let Some(missing) = [Some(&python), places.native.as_ref()].into_iter().flatten().find(|file| !file.is_file()) {
            return Err(Halt::unlearned(format!("the watcher is not installed ({})", missing.display()), 0.0));
        }
        let free = free_mb(&places.card).await?;
        let room = text::isdigit_all(&free) && num::int_of(&free).is_ok_and(|free| free >= ROOM_MB);
        if !room {
            let free = if free.is_empty() { "no answer" } else { &free };
            return Err(Halt::unlearned(format!("no room on the graphics card ({free} MB free)"), 0.0));
        }
        let set = [
            ("CUDA_VISIBLE_DEVICES", places.card.clone().into()),
            ("VELODY_DANCE", places.home.clone().into_os_string()),
            ("OMP_NUM_THREADS", "4".into()),
        ];
        let program = match &places.native {
            Some(native) => [native.clone().into_os_string(), "watch".into()],
            None => [python.into_os_string(), places.scripts.join("dance_watch.py").into()],
        };
        let command = CommandSpec {
            argv: ["nice".into(), "-n".into(), "19".into()].into_iter().chain(program).collect(),
            env: EnvSpec::Overlay { set: set.map(|(k, v)| (k.into(), v)).into(), unset: Vec::new() },
            program_label: Some("the dance watcher"),
            ..CommandSpec::default()
        };
        let mut helper = JsonHelper::new(HelperSpec {
            command,
            inherit_stderr: false,
            framing: ReplyFraming::KeyMatch,
            on_timeout: OnTimeout::Kill,
            max_line_bytes: HelperSpec::DEFAULT_MAX_LINE_BYTES,
        });
        helper.warm().map_err(|why| broke(&why))?;
        Ok(Self { helper, ended: false })
    }

    async fn ask(&mut self, payload: Value, answer: Option<&str>) -> Result<Value, OutError> {
        if self.ended {
            return Err(OutError::Spawn(io::Error::from_raw_os_error(EPIPE)));
        }
        let ask = HelperAsk {
            payload,
            timeout: UNBOUNDED,
            until_key: None,
            answer_key: answer.map(str::to_owned),
            item_key: None,
            done_key: None,
        };
        let answer = self.helper.ask(&ask).await;
        // an error in its answer leaves it running; anything else has ended it
        self.ended = match &answer {
            Ok(_) => false,
            Err(why) => !matches!(why.kind(), OutError::HelperError(said) if !said.is_empty()),
        };
        answer
    }

    /// The boxes of the people in each of these pictures.
    pub async fn look(&mut self, pictures: &[PathBuf]) -> Result<Vec<Vec<[f64; 4]>>, Halt> {
        let pictures: Vec<_> = pictures.iter().map(|p| p.to_string_lossy()).collect();
        let boxes = self.ask(json!({"pictures": pictures}), Some("boxes")).await.map_err(|why| broke(&why))?;
        let Value::Array(boxes) = boxes else { return Err(Halt::crash("TypeError")) };
        boxes
            .into_iter()
            .map(|one| {
                let rows: Vec<Vec<f64>> = serde_json::from_value(one).map_err(|_shape| Halt::crash("TypeError"))?;
                rows.iter().map(|b| b.first_chunk::<4>().copied().ok_or_else(|| Halt::crash("IndexError"))).collect()
            })
            .collect()
    }

    /// What `dance_watch.py` makes of every video; `null` for one in which nobody is.
    pub async fn survey(&mut self, videos: &[Survey]) -> Result<Vec<Value>, Halt> {
        let asked: Vec<Value> = videos
            .iter()
            .map(|v| json!({"video": v.video.to_string_lossy(), "spans": v.spans, "sheet": v.sheet.to_string_lossy()}))
            .collect();
        let seen = self.ask(json!({"surveys": asked}), Some("surveys")).await.map_err(|why| broke(&why))?;
        rows(seen)
    }

    /// What it reads in these windows of a video, seconds of it, one row a window.
    pub async fn read(&mut self, video: &Path, windows: &[(f64, f64)], out: &Path) -> Result<Vec<Value>, Halt> {
        let payload = json!({"video": video.to_string_lossy(), "windows": windows, "out": out.to_string_lossy()});
        let read = self.ask(payload, None).await.map_err(|why| {
            if let OutError::HelperError(said) = why.kind()
                && !said.is_empty()
            {
                return Halt::unlearned(format!("the video could not be read: {said}"), BROKEN_S);
            }
            broke(&why)
        })?;
        rows(read)
    }
}

/// An answer that is a list.
fn rows(answer: Value) -> Result<Vec<Value>, Halt> {
    if let Value::Array(rows) = answer { Ok(rows) } else { Err(Halt::crash("TypeError")) }
}

/// What a watcher that fails means to the learning.
fn broke(why: &OutError) -> Halt {
    match why.kind() {
        OutError::HelperEnded => gone(),
        OutError::HelperError(said) if said.is_empty() => {
            Halt::Broken("JSONDecodeError('Expecting value: line 1 column 1 (char 0)')".to_owned())
        }
        OutError::Spawn(wrong) => Halt::Broken(point::os_error(wrong)),
        OutError::NotFound => Halt::Broken("FileNotFoundError(2, 'No such file or directory')".to_owned()),
        OutError::NotExecutable => Halt::Broken("PermissionError(13, 'Permission denied')".to_owned()),
        other @ (OutError::InvalidArg
        | OutError::Timeout { .. }
        | OutError::Cancelled
        | OutError::Decode
        | OutError::HelperError(_)
        | OutError::Context { .. }) => Halt::Broken(format!("SubprocessError({})", text::repr_str(other.name()))),
    }
}

/// How many MB `nvidia-smi` says are free on the card.
async fn free_mb(card: &str) -> Result<String, Halt> {
    let argv = ["nvidia-smi".to_owned(), format!("--id={card}"), "--query-gpu=memory.free".into(), "--format=csv,noheader,nounits".into()];
    let spec = CollectSpec {
        command: CommandSpec { argv: argv.map(Into::into).into(), ..CommandSpec::default() },
        decode: run::Decode::Utf8Lossy,
        timeout: Some(CARD_PATIENCE),
        ..CollectSpec::default()
    };
    let done = run::collect(&spec).await.map_err(|why| {
        if matches!(why.kind(), OutError::Timeout { .. }) { Halt::unlearned("the graphics card did not answer", 0.0) } else { broke(&why) }
    })?;
    let said = if let Some(OutputData::Text(said)) = done.stdout { said } else { String::new() };
    Ok(text::strip(&said).to_owned())
}

// ------------------------------------------------------------------ the folder of a learning

/// Somebody who sweeps the folder away when this process is gone, however it ends: nobody else would delete the videos of one
/// that was killed.
pub async fn broom(folder: &Path) -> Result<DetachedChild, Halt> {
    let argv = ["/bin/sh", "-c", "trap \"\" TERM INT HUP; read -r _; rm -rf -- \"$1\"", "broom"];
    let argv = argv.iter().map(Into::into).chain([folder.into()]).collect();
    let spec = DetachedSpec::Broom { command: CommandSpec { argv, program_label: Some("the broom"), ..CommandSpec::default() } };
    match run::spawn_detached(&spec).await.map_err(|why| broke(&why))? {
        DetachedOut::Broom(child) => Ok(child),
        DetachedOut::Daemon(_) | DetachedOut::Unit { .. } => Err(Halt::crash("a broom that is none")),
    }
}

/// What somebody who was killed has left, videos among it: the folders `.*-<pid>` of a process that is gone.
fn sweep_left(dances: &Path) {
    let Ok(entries) = fs::read_dir(dances) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with('.') || !name.get(1..).is_some_and(|rest| rest.contains('-')) || !entry.path().is_dir() {
            continue;
        }
        let pid = name.rsplit_once('-').map_or(name, |(_, pid)| pid);
        if text::isdigit_all(pid) && !Path::new("/proc").join(pid).exists() {
            remove_tree(&entry.path());
        }
    }
}

fn remove_tree(folder: &Path) {
    if let Err(why) = fs::remove_dir_all(folder)
        && why.kind() != io::ErrorKind::NotFound
    {
        tracing::debug!("a folder of the dance stays: {why}");
    }
}

// ------------------------------------------------------------------ learning a song

/// A window the watcher has read, and the video of the arena it is from.
type Seen = Vec<(usize, Arc<Window>)>;

fn of_videos<T>(videos: &[Video], at: &[usize], of: impl Fn(&Video) -> T) -> Vec<T> {
    at.iter().filter_map(|&i| videos.get(i)).map(of).collect()
}

/// The videos of the song are taken out of what was looked for and put back however the learning ends.
struct Arena {
    from: Videos,
    videos: RefCell<Vec<Video>>,
}

impl Arena {
    fn take(from: Videos) -> Self {
        let videos = std::mem::take(&mut *from.lock().unwrap_or_else(PoisonError::into_inner));
        Self { from, videos: RefCell::new(videos) }
    }

    /// Reads one video; the borrow ends with `of`.
    fn read<T>(&self, i: usize, of: impl FnOnce(&Video) -> T) -> Result<T, Halt> {
        self.videos.borrow().get(i).map(of).ok_or_else(|| Halt::crash("IndexError"))
    }

    fn change(&self, i: usize, what: impl FnOnce(&mut Video)) -> Result<(), Halt> {
        self.videos.borrow_mut().get_mut(i).map(what).ok_or_else(|| Halt::crash("IndexError"))
    }
}

impl Drop for Arena {
    fn drop(&mut self) {
        *self.from.lock().unwrap_or_else(PoisonError::into_inner) = std::mem::take(self.videos.get_mut());
    }
}

/// Fetches and questions that go on beside the study, a few at a time.
struct Pool {
    places: Arc<Semaphore>,
    tasks: RefCell<Vec<JoinHandle<()>>>,
}

impl Pool {
    fn submit<T: Send + Sync + 'static>(&self, work: impl Future<Output = Result<T, Halt>> + Send + 'static) -> Promise<T> {
        let (tell, told) = watch::channel(None);
        let places = Arc::clone(&self.places);
        self.tasks.borrow_mut().push(sys::task(async move {
            // closed: the study is over, and what has not begun is not begun
            let Ok(_place) = places.acquire_owned().await else { return };
            tell.send_replace(Some(work.await));
        }));
        told
    }
}

#[derive(Default)]
struct Watch {
    idle: RefCell<Option<Watcher>>,
    asking: Cell<bool>,
    stop: Notify,
}

impl Watch {
    fn start(&self, watcher: Watcher) {
        *self.idle.borrow_mut() = Some(watcher);
    }

    async fn guard(&self, wanted: impl Fn() -> bool) {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if (self.asking.get() || self.idle.borrow().is_some()) && !wanted() {
                if self.asking.get() {
                    self.stop.notify_one();
                } else {
                    drop(self.idle.take());
                }
                return std::future::pending().await;
            }
        }
    }

    async fn ask<T>(&self, ask: impl AsyncFnOnce(&mut Watcher) -> Result<T, Halt>) -> Result<T, Halt> {
        let mut watcher = self.idle.take().ok_or_else(gone)?;
        self.asking.set(true);
        let result = tokio::select! {
            biased;
            () = self.stop.notified() => None,
            answer = ask(&mut watcher) => Some(answer),
        };
        self.asking.set(false);
        if let Some(answer) = result {
            *self.idle.borrow_mut() = Some(watcher);
            answer
        } else {
            if let Err(why) = watcher.helper.close().await {
                tracing::warn!("the watcher did not end: {why}");
            }
            Err(gone())
        }
    }
}

/// One song, from its videos to the file.
struct Study<'a, H: Host> {
    dancing: &'a Arc<Dancing>,
    track: &'a Map<String, Value>,
    title: &'a str,
    artist: &'a str,
    folder: &'a Path,
    host: &'a H,
    watcher: Watch,
    pool: Pool,
    /// The pictures of each video that have been asked for.
    files: RefCell<HashMap<String, Promise<PathBuf>>>,
    begun: Instant,
    last: Cell<Instant>,
}

/// What the study has heard of the song.
struct Heard {
    song: Arc<Song>,
    /// How the recording sounds.
    sound: Arc<Table<f32>>,
}

/// What the study knows of the videos it reads from.
struct Laid {
    arena: Arena,
    heard: Heard,
    /// The second of every count.
    at: Arc<Vec<f64>>,
}

impl<H: Host> Study<'_, H> {
    fn told(&self, name: &str) -> Result<(), Halt> {
        let now = Instant::now();
        self.host.step(name, num::round_to(now.duration_since(self.last.get()).as_secs_f64(), 1).unwrap_or(0.0));
        self.last.set(now);
        if !self.host.wanted() {
            return Err(given_up());
        }
        Ok(())
    }

    async fn learn(&self, scouts: &Scouts, song: impl Future<Output = Result<Arc<Song>, Halt>>, whole: bool) -> Result<PathBuf, Halt> {
        let mut scout = scouts.scout(self.dancing, self.track, true)?;
        let videos = point::result(&mut scout.videos, Duration::from_secs(30)).await?;
        let arena = Arena::take(videos);
        if arena.videos.borrow().is_empty() {
            return Err(Halt::unlearned("no video of its dance was found", AGAIN_S));
        }
        self.told("find")?;
        let (laid, good, heat) = self.laid(arena, song).await?;
        let song = Arc::clone(&laid.heard.song);
        let mut loud = song.beats.hooks(&song.lines)?;
        if let Some(heat) = &heat {
            // the parts where people go back to come first
            loud.sort_by(|a, b| {
                let (a, b) = (moves::hottest(heat, *a), moves::hottest(heat, *b));
                b.partial_cmp(&a).unwrap_or(std::cmp::Ordering::Equal)
            });
        }
        let first: Vec<(f64, f64)> = loud.iter().take(2).copied().collect();
        let showing: Vec<usize> = good
            .iter()
            .copied()
            .filter(|&i| {
                laid.arena
                    .read(i, |v| first.iter().any(|&(a, z)| !point_dance::within(a, z.min(a + 12.0), &v.spans, 4.0).is_empty()))
                    .unwrap_or_default()
            })
            .collect();
        if showing.is_empty() {
            return Err(Halt::unlearned("no video shows the hook", AGAIN_S));
        }
        let shown: Vec<usize> = showing.iter().take(SEEN_OF).copied().collect();
        let order = self.chosen(&laid.arena, &shown).await?;
        let more: Vec<usize> = good.iter().copied().filter(|i| !shown.contains(i)).collect();
        let mut why = Halt::unlearned("nobody is seen in the hook of the video", AGAIN_S);
        let mut first = first;
        first.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        for (k, &best) in order.iter().take(READ_OF).enumerate() {
            let others: Vec<usize> = order.iter().skip(k.saturating_add(1)).chain(&more).copied().collect();
            let words = scout.words.clone().ok_or_else(|| Halt::crash("AttributeError"))?;
            match Box::pin(self.danced(&laid, best, &others, &first, heat.as_ref(), words, whole)).await {
                Ok(file) => return Ok(file),
                Err(this @ Halt::Unlearned { .. }) => {
                    if !self.host.wanted() {
                        return Err(this);
                    }
                    let title = laid.arena.read(best, |v| v.title.chars().take(60).collect::<String>())?;
                    tracing::info!("{title} is not the one: {this}");
                    why = this;
                    self.drop_video(&laid.arena, best)?;
                }
                Err(other) => return Err(other),
            }
        }
        Err(why)
    }

    // ---- which videos

    /// Those that have the sound of the recording, the most promising first, and what people watch again.
    async fn laid(
        &self,
        arena: Arena,
        song: impl Future<Output = Result<Arc<Song>, Halt>>,
    ) -> Result<(Laid, Vec<usize>, Option<Heat>), Halt> {
        // what many have watched tells which seconds they come for
        let crowd = {
            let videos = arena.videos.borrow();
            (0..videos.len()).reduce(|best, i| {
                let views = |i: usize| videos.get(i).map_or(0, |v| v.views);
                if views(i) > views(best) { i } else { best }
            })
        };
        let crowd = crowd.ok_or_else(|| Halt::Broken("ValueError('max() iterable argument is empty')".to_owned()))?;
        self.watcher.start(Watcher::start(&self.dancing.places).await?);
        self.alone(&arena).await?;
        let videos: Vec<usize> = {
            let all = arena.videos.borrow();
            let worth = |i: usize| all.get(i).map_or(0.0, |v| v.worth);
            let mut first: Vec<usize> = (0..all.len().min(14)).collect();
            first.sort_by(|&a, &b| worth(b).partial_cmp(&worth(a)).unwrap_or(std::cmp::Ordering::Equal));
            first.into_iter().filter(|&i| worth(i) > 0.0).take(moves::HEARD_OF).collect()
        };
        self.told("looked at")?;
        if videos.is_empty() {
            return Err(Halt::unlearned("no video of its dance was found", AGAIN_S));
        }
        let mut listened = videos.clone();
        if !listened.contains(&crowd) {
            listened.push(crowd);
        }
        let mut by_views = listened.clone();
        {
            let all = arena.videos.borrow();
            by_views.sort_by_key(|&i| std::cmp::Reverse(all.get(i).map_or(0, |v| v.views)));
        }
        let mut again = HashMap::new();
        for &i in by_views.iter().take(3) {
            let (songs, video) = (Arc::clone(&self.dancing.songs), arena.read(i, |v| v.id.clone())?);
            again.insert(i, self.pool.submit(async move { point::replayed(&songs, &video).await }));
        }
        let mut sounds = Vec::with_capacity(listened.len());
        for &i in &listened {
            sounds.push(self.fetching(arena.read(i, |v| v.id.clone())?, true));
        }
        let song = song.await?;
        let wave = sync::wave(&song.audio).await.map_err(|why| broken_sync(&why, &song.audio))?;
        let own = Arc::new(wave);
        let sound = {
            let own = Arc::clone(&own);
            Arc::new(beside(move || bands_of(&own)).await?)
        };
        self.told("the song is heard")?;
        let mut good = Vec::new();
        for (&i, mut fetched) in listened.iter().zip(sounds.iter().cloned()) {
            if let Err(why) = self.lay(&arena, i, &mut fetched, &own, &sound).await {
                let title = arena.read(i, |v| v.title.chars().take(60).collect::<String>())?;
                tracing::info!("{title}: {}", why.to_string().chars().take(100).collect::<String>());
                continue;
            }
            let (matched, drift) = arena.read(i, |v| (v.match_, v.drift))?;
            if matched >= 0.3 && drift <= dance_sync::DRIFT_MS {
                good.push(i);
            }
        }
        self.told("laid over the song")?;
        if good.is_empty() {
            let fetched = sounds.iter_mut().any(|p| matches!(&*p.borrow(), Some(Ok(_))));
            if !fetched {
                return Err(Halt::unlearned("the sound of no video could be fetched", BROKEN_S));
            }
            return Err(Halt::unlearned("no video has the sound of this recording: other versions or other speeds", AGAIN_S));
        }
        // a video of one part only is watched from its beginning, whatever is danced there
        let mut told = Vec::new();
        for &i in &good {
            let (offset, matched) = arena.read(i, |v| (v.offset, v.match_))?;
            if let Some(promise) = again.get_mut(&i)
                && matched >= 0.7
            {
                told.push((offset, point::result(promise, Duration::from_secs(30)).await?));
            }
        }
        let rows: Vec<moves::Told<'_>> = told.iter().map(|(offset, spans)| (*offset, spans.as_slice())).collect();
        let heat = moves::heat(&rows, song.beats.duration)?;
        let mut kept: Vec<usize> = good.iter().copied().filter(|i| videos.contains(i)).collect();
        if kept.is_empty() {
            kept = good;
        }
        {
            let all = arena.videos.borrow();
            let worth = |i: usize| all.get(i).map_or(0.0, |v| v.worth + 2.0 * v.match_);
            kept.sort_by(|&a, &b| worth(b).partial_cmp(&worth(a)).unwrap_or(std::cmp::Ordering::Equal));
        }
        let (at, _) = song.beats.grid()?;
        Ok((Laid { arena, heard: Heard { song, sound }, at: Arc::new(at) }, kept, heat))
    }

    /// Three pictures that `YouTube` shows of every video tell whether one dancer is seen whole. A group will do, but one alone
    /// is better.
    async fn alone(&self, arena: &Arena) -> Result<(), Halt> {
        let ids: Vec<String> = arena.videos.borrow().iter().take(14).map(|v| v.id.clone()).collect();
        let folder = self.folder;
        let names: Vec<(String, u8, PathBuf)> =
            ids.iter().flat_map(|id| (1..=3).map(move |n| (id.clone(), n, folder.join(format!("{id}-{n}.jpg"))))).collect();
        let at_once = Arc::new(Semaphore::new(12));
        let got: Vec<_> = names
            .iter()
            .map(|(video, n, into)| {
                let (at_once, video, n, into) = (Arc::clone(&at_once), video.clone(), *n, into.clone());
                sys::task(async move {
                    let _place = at_once.acquire_owned().await.ok();
                    point::preview(&video, n, into).await;
                })
            })
            .collect();
        for one in got {
            one.await.map_err(|why| Halt::crash(why.to_string()))?;
        }
        let pictures: Vec<PathBuf> = names.iter().map(|(_, _, p)| p.clone()).collect();
        let looks = self.watcher.ask(async |w| w.look(&pictures).await).await?;
        let mut seen: HashMap<&str, Vec<f64>> = HashMap::new();
        for ((video, ..), boxes) in names.iter().zip(&looks) {
            seen.entry(video.as_str()).or_default().push(moves::preview_worth(boxes));
        }
        for v in arena.videos.borrow_mut().iter_mut() {
            let scores = seen.get(v.id.as_str()).map_or(&[0.0][..], Vec::as_slice);
            let worth = v.worth + velody_logic::series::mean(scores);
            v.worth = if point_dance::numpy_worth(v.views) { num::round_numpy(worth, 2) } else { num::round_to(worth, 2).unwrap_or(worth) };
        }
        Ok(())
    }

    fn fetching(&self, video: String, sound: bool) -> Promise<PathBuf> {
        let (songs, folder) = (Arc::clone(&self.dancing.songs), self.folder.to_owned());
        self.pool.submit(async move { point::fetch(&songs, &video, &folder, sound).await.map_err(Halt::Broken) })
    }

    /// Lays the sound of one video over the song; what it finds stays with the video.
    async fn lay(
        &self,
        arena: &Arena,
        i: usize,
        fetched: &mut Promise<PathBuf>,
        own: &Arc<Vec<f32>>,
        sound: &Arc<Table<f32>>,
    ) -> Result<(), Halt> {
        let file = point::result(fetched, Duration::from_secs(90)).await?;
        let wave = sync::wave(&file).await.map_err(|why| broken_sync(&why, &file))?;
        let late = sync::begins(&file, "a").await.map_err(|why| broken_sync(&why, &file))?;
        fs::remove_file(&file)?;
        let wave = Arc::new(wave);
        let (offset, matched, spans) = {
            let (wave, sound) = (Arc::clone(&wave), Arc::clone(sound));
            beside(move || Ok(dance_sync::lay(&bands_of(&wave)?, &sound)?)).await?
        };
        arena.change(i, |v| {
            v.match_ = matched;
            v.spans = spans.iter().map(|&[a, z]| (a, z)).collect();
        })?;
        let (offset, drift, waves) = {
            let own = Arc::clone(own);
            beside(move || Ok(dance_sync::refined(&wave, &own, offset, &spans, 8.0, 0.06)?)).await?
        };
        arena.change(i, |v| {
            v.offset = offset + late;
            v.drift = drift;
            v.waves = waves;
            tracing::info!(
                "{}: offset {:.4} s, {:.0} % of the song lies there, waves {:.2}, drift {:.1} ms",
                v.title.chars().take(60).collect::<String>(),
                v.offset,
                v.match_ * 100.0,
                v.waves,
                v.drift
            );
        })
    }

    /// Its pictures; `None` when they cannot be had. From here on its times are those of the pictures.
    async fn fetched(&self, arena: &Arena, i: usize) -> Result<Option<PathBuf>, Halt> {
        let (id, title) = arena.read(i, |v| (v.id.clone(), v.title.chars().take(60).collect::<String>()))?;
        let known = self.files.borrow().get(&id).cloned();
        let mut promise = known.unwrap_or_else(|| {
            let promise = self.fetching(id.clone(), false);
            self.files.borrow_mut().insert(id, promise.clone()); // two that fetch the same one spoil it for each other
            promise
        });
        match point::result(&mut promise, Duration::from_secs(240)).await {
            Ok(file) => Ok(Some(file)),
            Err(why) => {
                tracing::info!("{title}: its pictures cannot be had: {}", why.to_string().chars().take(120).collect::<String>());
                Ok(None)
            }
        }
    }

    /// Its pictures are not needed any more; if they are after all, they are fetched again.
    fn drop_video(&self, arena: &Arena, i: usize) -> Result<(), Halt> {
        let id = arena.read(i, |v| v.id.clone())?;
        if let Some(promise) = self.files.borrow_mut().remove(&id)
            && let Some(Ok(file)) = &*promise.borrow()
            && let Err(why) = fs::remove_file(file)
        {
            tracing::debug!("the pictures of a video stay: {why}");
        }
        Ok(())
    }

    /// Those somebody can be read from, looked at in these parts of the song or in all they have.
    async fn surveyed(&self, arena: &Arena, videos: &[usize], parts: Option<&[(f64, f64)]>) -> Result<Vec<usize>, Halt> {
        for &i in videos {
            let id = arena.read(i, |v| v.id.clone())?;
            if !self.files.borrow().contains_key(&id) {
                let promise = self.fetching(id.clone(), false);
                self.files.borrow_mut().insert(id, promise);
            }
        }
        let mut there = Vec::new();
        for &i in videos {
            if let Some(file) = self.fetched(arena, i).await? {
                there.push((i, file));
            }
        }
        if !videos.is_empty() && there.is_empty() && parts.is_none() {
            return Err(Halt::unlearned("the pictures of no video could be fetched", BROKEN_S));
        }
        for (i, file) in &there {
            let late = sync::begins(file, "v").await.map_err(|why| broken_sync(&why, file))?;
            arena.change(*i, |v| v.offset -= late)?;
        }
        let asked = there
            .iter()
            .map(|(i, file)| {
                let (offset, spans, id) = arena.read(*i, |v| (v.offset, v.spans.clone(), v.id.clone()))?;
                let wanted = match parts.filter(|parts| !parts.is_empty()) {
                    Some(parts) => parts.iter().flat_map(|&(a, z)| point_dance::within(a, z, &spans, 1.0)).collect(),
                    None => spans,
                };
                Ok(Survey {
                    video: file.clone(),
                    spans: wanted.into_iter().map(|(a, z)| (a + offset, z + offset)).collect(),
                    sheet: self.folder.join(format!("{id}-sheet.jpg")),
                })
            })
            .collect::<Result<Vec<_>, Halt>>()?;
        let surveys = if there.is_empty() { Vec::new() } else { self.watcher.ask(async |w| w.survey(&asked).await).await? };
        static MIRRORS: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new("mirror|거울|좌우 ?반전|反転", Flags::IGNORECASE));
        let mirrors = MIRRORS.as_ref().map_err(|why| Halt::crash(why.to_string()))?;
        let mut fit = Vec::new();
        for (&(i, _), seen) in there.iter().zip(surveys) {
            let why =
                if seen.is_null() { "nobody is there".to_owned() } else { unfit(&seen).map_err(|why| Halt::crash(format!("{why:?}")))? };
            let (worth, matched, title) = arena.read(i, |v| (v.worth, v.match_, v.title.clone()))?;
            let points =
                if value::truthy(&seen) { measured(&seen, worth, matched).map_err(|why| Halt::crash(format!("{why:?}")))? } else { 0.0 };
            let seen = match seen {
                Value::Object(seen) => seen,
                Value::Null => Map::new(),
                Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => return Err(Halt::crash("TypeError")),
            };
            let mirrored = mirrors.search(&title)?.is_some();
            tracing::info!(
                "{}: {points:.0} points{}",
                title.chars().take(60).collect::<String>(),
                if why.is_empty() { String::new() } else { format!(": {why}") }
            );
            arena.change(i, |v| {
                v.seen = seen;
                v.mirrored = mirrored;
                v.points = points;
            })?;
            if why.is_empty() {
                fit.push(i);
            } else {
                self.drop_video(arena, i)?;
                arena.change(i, |v| v.said = Map::from_iter([("says".to_owned(), why.into())]))?;
            }
        }
        let all = arena.videos.borrow();
        let points = |i: usize| all.get(i).map_or(0.0, |v| v.points);
        fit.sort_by(|&a, &b| points(b).partial_cmp(&points(a)).unwrap_or(std::cmp::Ordering::Equal));
        Ok(fit)
    }

    /// The best first: measured, and then looked at by the judge, whose word counts for more.
    async fn chosen(&self, arena: &Arena, videos: &[usize]) -> Result<Vec<usize>, Halt> {
        let mut fit = self.surveyed(arena, videos, None).await?;
        self.told("the videos are looked through")?;
        if fit.is_empty() {
            let why = of_videos(&arena.videos.borrow(), videos, |v| {
                v.said.get("says").map_or_else(|| "its pictures cannot be had".to_owned(), value::str)
            });
            return Err(Halt::unlearned(format!("no video shows a dancer well enough: {}", why.join("; ")), AGAIN_S));
        }
        let about = fit.iter().map(|&i| arena.read(i, |v| Ok((v.title.clone(), about(v)?)))?).collect::<Result<Vec<_>, Halt>>()?;
        let mut sheets = Vec::with_capacity(fit.len());
        for &i in &fit {
            let id = arena.read(i, |v| v.id.clone())?;
            sheets.push(fs::read(self.folder.join(format!("{id}-sheet.jpg")))?);
        }
        let song = format!("\"{}\" by {}", self.title, self.artist);
        let judged = self.dancing.judge.pick(&song, &about, &sheets).await.map_err(|why| Halt::crash(format!("{why:?}")))?;
        if let Some(judged) = judged {
            for (&i, word) in fit.iter().zip(judged) {
                let backwards = word.as_ref().is_some_and(|w| w.backwards);
                let said = match word {
                    Some(word) => match serde_json::to_value(word) {
                        Ok(Value::Object(said)) => said,
                        _ => return Err(Halt::crash("TypeError")),
                    },
                    None => Map::new(),
                };
                arena.change(i, |v| {
                    tracing::info!("{}: the judge gives {said:?}", v.title.chars().take(60).collect::<String>());
                    v.said = said;
                    v.mirrored = v.mirrored || backwards;
                })?;
            }
            let all = arena.videos.borrow();
            let key = |i: usize| {
                let v = all.get(i);
                let place = v.and_then(|v| v.said.get("place")).and_then(value::number).unwrap_or(99.0);
                (place, -v.map_or(0.0, |v| v.points))
            };
            fit.sort_by(|&a, &b| key(a).partial_cmp(&key(b)).unwrap_or(std::cmp::Ordering::Equal));
            let good: Vec<usize> = fit
                .iter()
                .copied()
                .filter(|&i| all.get(i).and_then(|v| v.said.get("score")).and_then(value::number).unwrap_or(5.0) > 1.0)
                .collect();
            if good.is_empty() {
                fit.truncate(1);
            } else {
                fit = good;
            }
        }
        self.told("a video is chosen")?;
        Ok(fit)
    }

    // ---- reading them

    /// What is seen of the dancer in these windows, in seconds of the song.
    async fn read(&self, arena: &Arena, i: usize, windows: &[(f64, f64)]) -> Result<Seen, Halt> {
        if windows.is_empty() {
            return Ok(Vec::new());
        }
        let Some(file) = self.fetched(arena, i).await? else {
            return Err(Halt::unlearned("its pictures cannot be had", AGAIN_S));
        };
        let (offset, id) = arena.read(i, |v| (v.offset, v.id.clone()))?;
        let asked: Vec<(f64, f64)> = windows.iter().map(|&(a, z)| (a + offset, z + offset)).collect();
        let out = self.folder.join(id);
        let rows = self.watcher.ask(async |w| w.read(&file, &asked, &out).await).await?;
        let mut seen = Vec::new();
        for row in rows {
            if let Some(file) = row.get("file").filter(|f| value::truthy(f)) {
                let file = PathBuf::from(file.as_str().ok_or_else(|| Halt::crash("TypeError"))?);
                let (dancer, people) = (row.get("dancer").cloned(), row.get("people").cloned());
                let mirrored = arena.read(i, |v| v.mirrored)?;
                let window = beside(move || window_of(&file)).await?;
                seen.push((i, Arc::new(if mirrored { window.turned() } else { window })));
                let dancer = dancer.ok_or_else(|| Halt::crash("KeyError: 'dancer'"))?;
                let people = people.ok_or_else(|| Halt::crash("KeyError: 'people'"))?;
                arena.change(i, |v| {
                    v.said.entry("dancer").or_insert_with(|| json!({"box": dancer, "people": people}));
                })?;
            }
            if !self.host.wanted() {
                return Err(given_up());
            }
        }
        Ok(seen)
    }

    /// One body from all windows, in the time of the song.
    async fn body(&self, arena: &Arena, seen: &[(usize, Arc<Window>)]) -> Result<Option<Dancer>, Halt> {
        let windows = seen.iter().map(|(i, w)| Ok((arena.read(*i, |v| v.offset)?, Arc::clone(w)))).collect::<Result<Vec<_>, Halt>>()?;
        beside(move || Ok(moves::body(&windows.iter().map(|(o, w)| (*o, w.as_ref())).collect::<Vec<_>>())?)).await
    }

    /// The dance as this video shows it, completed from the others. The two likeliest hooks first, then whatever else there is.
    #[allow(clippy::too_many_arguments, reason = "the video, the others, the hooks, the heat and the words are all it reads")]
    async fn danced(
        &self,
        laid: &Laid,
        best: usize,
        others: &[usize],
        first: &[(f64, f64)],
        heat: Option<&Heat>,
        mut said: Promise<Arc<str>>,
        whole: bool,
    ) -> Result<PathBuf, Halt> {
        let arena = &laid.arena;
        let (at, song) = (Arc::clone(&laid.at), Arc::clone(&laid.heard.song));
        let file = self.dancing.places.file(point::id(self.track)?)?;
        let spans = arena.read(best, |v| v.spans.clone())?;
        let windows = moves::first_windows(first, heat, &spans)
            .ok_or_else(|| Halt::Broken("ValueError('attempt to get argmax of an empty sequence')".to_owned()))?;
        let mut seen = self.read(arena, best, &windows).await?;
        let Some(body) = self.body(arena, &seen).await?.map(Arc::new) else {
            return Err(Halt::unlearned("nobody is seen in the hook of the video", AGAIN_S));
        };
        self.told("watched")?;
        let rows = {
            let (body, at, song, title) = (Arc::clone(&body), Arc::clone(&at), Arc::clone(&song), self.title.to_owned());
            let (first, heat) = (first.to_vec(), heat.cloned());
            beside(move || {
                let by = Judging {
                    lines: &song.lines,
                    title: &title,
                    long: 8,
                    loud: &first,
                    heat: heat.as_ref(),
                    sections: &song.beats.sections,
                };
                Ok(moves::phrases(&body, &at, &by)?)
            })
            .await?
        };
        if rows.is_empty() {
            return Err(Halt::unlearned("the dancer is not seen clearly for eight counts", AGAIN_S));
        }
        let rows = moves::returning(rows, &at, &song.lines, 8)?;
        let (offset, mirrored, id) = arena.read(best, |v| (v.offset, v.mirrored, v.id.clone()))?;
        let shots = self.folder.join(&id);
        if self.dancing.places.look {
            self.show(&rows, &at, &shots, offset, mirrored, &mut said).await?;
        }
        let heard = point::result(&mut said, Duration::from_secs(20)).await?;
        let (point, about) =
            Box::pin(point::choose(&self.dancing.judge, rows, Arc::clone(&at), &shots, offset, mirrored, self.track, &heard)).await?;
        let second = |count: i64| {
            let count = usize::try_from(count).ok().filter(|c| *c < at.len());
            count.or_else(|| at.len().checked_sub(1)).and_then(|c| at.get(c)).map_or(f64::NAN, |t| t + offset)
        };
        let times = (second(point.count), second(point.count.saturating_add(about.long)));
        let (hands, hands_sure) = Box::pin(point::hands_of(&self.dancing.judge, &shots, times, mirrored, &about.says, &heard)).await?;
        let chosen = Arc::new(Chosen { point, about, hands, hands_sure });
        self.told("the point is known")?;
        let early = !file.exists(); // a dance that is learned anew stays as it was until all of the new one is known to be good
        if early || !whole {
            // without its points: so whoever learns ahead knows that it is not done
            self.keep(laid, &seen, &body, &chosen, json!({"says": "unproven"}), false).await?;
            self.host.ready(&file);
            self.told("kept")?;
        }
        if !whole {
            return Ok(file);
        }
        seen.extend(self.read(arena, best, &point_dance::besides(&windows, &spans)).await?);
        self.told("all of the video is read")?;
        let (seen, proofs) = self.completed(laid, seen, others).await?;
        let body = self.body(arena, &seen).await?.map(Arc::new).ok_or_else(|| Halt::crash("TypeError"))?;
        let sync = self.in_time(laid, &body, proofs).await?;
        let says = sync.get("says").and_then(Value::as_str).unwrap_or_default();
        // an old dance gives way only to one that is proven
        if says == "out of time" || (!early && says != "in time") {
            if early
                && let Err(why) = fs::remove_file(&file)
                && why.kind() != io::ErrorKind::NotFound
            {
                return Err(why.into());
            }
            let why = format!("what was seen is not proven to be in time with the song: {}", num::json_dumps(&sync, true, false, false));
            return Err(Halt::unlearned(why.chars().take(290).collect::<String>(), AGAIN_S));
        }
        self.keep(laid, &seen, &body, &chosen, sync, true).await?;
        self.host.ready(&file);
        self.told("the whole dance is kept")?;
        tracing::info!(
            "{}: {}, all of it kept after {:.1} s: {}",
            self.title,
            chosen.about.name,
            self.begun.elapsed().as_secs_f64(),
            chosen.about.says
        );
        Ok(file)
    }

    /// The rows as they are chosen from, for somebody who wants to see what was read (`VELODY_DANCE_LOOK`).
    async fn show(
        &self,
        rows: &[Phrase],
        at: &[f64],
        shots: &Path,
        offset: f64,
        mirrored: bool,
        said: &mut Promise<Arc<str>>,
    ) -> Result<(), Halt> {
        let sheet = point::strips(&rows.iter().take(8).collect::<Vec<_>>(), at, 8, shots, offset, mirrored)?;
        write(&self.folder.join("rows.jpg"), &sheet)?;
        let lines = rows
            .iter()
            .take(12)
            .zip(1..)
            .map(|(p, k)| {
                let begins = usize::try_from(p.count).ok().and_then(|c| at.get(c)).copied().unwrap_or(f64::NAN);
                format!("{k} {} s {}", num::fixed(begins, 1), shown(p))
            })
            .collect::<Vec<_>>()
            .join("\n");
        let heard = point::result(said, Duration::from_secs(20)).await?;
        write(&self.folder.join("rows.txt"), format!("{lines}\n{heard}").as_bytes())?;
        Ok(())
    }

    /// What the best video lacks, taken from the others. The first of those is read a little in any case: two who dance the same
    /// prove each other to be in time; when they do not agree, a third one is asked.
    async fn completed(&self, laid: &Laid, mut seen: Seen, others: &[usize]) -> Result<(Seen, Vec<Value>), Halt> {
        let arena = &laid.arena;
        let (at, song) = (&laid.at, &laid.heard.song);
        let mut proofs = Vec::new();
        let mut agreeing: Vec<Proof> = Vec::new();
        let mut used = 0;
        for &v in others {
            let body = self.body(arena, &seen).await?.map(Arc::new).ok_or_else(|| Halt::crash("TypeError"))?;
            let lacks = moves::missing(&body, at)?;
            let agreed = point_dance::agreed(&agreeing);
            if used >= READ_OF || (agreed != 0 && lacks.is_empty()) {
                break;
            }
            let spans = arena.read(v, |v| v.spans.clone())?;
            let has: Vec<(f64, f64)> =
                lacks.iter().flat_map(|&(a, z)| point_dance::within(a - 1.0, z + 1.0, &spans, moves::MISSING_S)).collect();
            let shared: Vec<(f64, f64)> =
                moves::shown(&body).iter().flat_map(|&(a, z)| point_dance::within(a, z, &spans, moves::PROOF_S / 2.0)).collect();
            let skip = shared.is_empty()
                || (has.is_empty() && agreed != 0)
                || (arena.read(v, |v| v.seen.is_empty())?
                    && self.surveyed(arena, &[v], (!has.is_empty()).then_some(&has[..])).await?.is_empty());
            if skip {
                self.drop_video(arena, v)?;
                continue;
            }
            used = used.saturating_add(1);
            let worth = |&(a, z): &(f64, f64)| (moves::PROOF_S.min(z - a), song.beats.level(a, z));
            let (a, z) = shared
                .iter()
                .copied()
                .reduce(|best, next| if worth(&next) > worth(&best) { next } else { best })
                .ok_or_else(|| Halt::crash("ValueError"))?;
            let mut windows = vec![(a, z.min(a + moves::PROOF_S))];
            windows.extend(has);
            let mut read = self.read(arena, v, &windows).await?;
            self.drop_video(arena, v)?;
            let offset = arena.read(v, |v| v.offset)?;
            let mut in_both = Vec::new();
            for (i, w) in &read {
                let (Some(&first), Some(&last)) = (w.t.first(), w.t.last()) else { return Err(Halt::crash("IndexError")) };
                if first - offset < z && last - offset > a {
                    in_both.push((*i, Arc::clone(w)));
                }
            }
            let Some(own) = self.body(arena, &in_both).await?.map(Arc::new) else { continue };
            let pair = {
                let (body, own) = (Arc::clone(&body), Arc::clone(&own));
                beside(move || Ok(dance_sync::between(&danced(&body), &danced(&own), 0.4)?)).await?
            };
            let Some(mut pair) = pair else { continue };
            if pair.unlike >= 0.2_f64.max(1.3 * pair.like) {
                // one of the two titles says nothing of a mirror
                arena.change(v, |v| v.mirrored = !v.mirrored)?;
                read = read.into_iter().map(|(i, w)| (i, Arc::new(w.turned()))).collect();
                std::mem::swap(&mut pair.like, &mut pair.unlike);
            }
            let proof = Proof { like: pair.like, late_ms: milliseconds(pair.late_ms) };
            let (like, late_ms) = (proof.like, proof.late_ms);
            agreeing.push(proof);
            let video = arena.read(v, |v| v.id.clone())?;
            let told = json!({"video": video, "late_ms": pair.late_ms, "like": pair.like, "unlike": pair.unlike,
                "seconds": pair.seconds});
            tracing::info!("{} beside the best: {told}", arena.read(v, |v| v.title.chars().take(60).collect::<String>())?);
            proofs.push(told);
            if like >= 0.2 && late_ms.abs() > 125.0 {
                continue;
            }
            for &(a, z) in &lacks {
                let offsets: Vec<f64> = arena.videos.borrow().iter().map(|v| v.offset).collect();
                seen = moves::filled(&seen, &read, |i| offsets.get(i).copied().unwrap_or(f64::NAN), a, z)?;
            }
        }
        self.told("what was missing is looked for")?;
        Ok((seen, proofs))
    }

    /// Whether all of it is in time, by the music and by those who dance the same elsewhere.
    async fn in_time(&self, laid: &Laid, body: &Arc<Dancer>, proofs: Vec<Value>) -> Result<Value, Halt> {
        let learned = self.dancing.places.scripts.join("dance_sync.npz");
        let heard = {
            let (body, sound, song) = (Arc::clone(body), Arc::clone(&laid.heard.sound), Arc::clone(&laid.heard.song));
            beside(move || {
                let way = sync::learned(&learned).map_err(|why| Halt::Broken(why.to_string()))?;
                let beats = Beats { duration: song.beats.duration, beats: &song.beats.beats, downbeats: &song.beats.downbeats };
                Ok(dance_sync::heard(&danced(&body), &sound, &beats, &way)?)
            })
            .await?
        };
        let others: Vec<Proof> = proofs
            .iter()
            .map(|p| Proof {
                like: p.get("like").and_then(Value::as_f64).unwrap_or_default(),
                late_ms: milliseconds(p.get("late_ms").and_then(Value::as_i64).unwrap_or_default()),
            })
            .collect();
        let says = moves::in_time(point_dance::agreed(&others), heard.says.words());
        let music = json!({"late_ms": heard.late_ms, "clear": heard.clear, "says": heard.says.words()});
        tracing::info!("{}: {says}; by the music {music}, by others {proofs:?}", self.title);
        Ok(json!({"says": says, "music": music, "others": proofs}))
    }

    async fn keep(
        &self,
        laid: &Laid,
        seen: &[(usize, Arc<Window>)],
        body: &Arc<Dancer>,
        chosen: &Arc<Chosen>,
        sync: Value,
        done: bool,
    ) -> Result<(), Halt> {
        let arena = &laid.arena;
        let (at, song) = (&laid.at, &laid.heard.song);
        let mut videos: Vec<usize> = Vec::new(); // the best first
        for (i, _) in seen {
            if !videos.contains(i) {
                videos.push(*i);
            }
        }
        let &best = videos.first().ok_or_else(|| Halt::crash("IndexError"))?;
        let file = self.dancing.places.file(point::id(self.track)?)?;
        let parts = {
            let (body, chosen, at, song, title) =
                (Arc::clone(body), Arc::clone(chosen), Arc::clone(at), Arc::clone(song), self.title.to_owned());
            beside(move || {
                let about = moves::About {
                    name: &chosen.about.name,
                    says: &chosen.about.says,
                    sure: chosen.about.sure,
                    long: chosen.about.long,
                    by: &chosen.about.by,
                    hands: &chosen.hands,
                    hands_sure: &chosen.hands_sure,
                };
                Ok(moves::parts(&body, &chosen.point, &about, &at, &song.beats, &song.lines, &title)?)
            })
            .await?
        };
        let head = self.head(laid, seen, &videos, best, body, sync, parts)?;
        let library = self.dancing.places.library();
        let points: Vec<(u8, f64, Arc<Window>)> = seen
            .iter()
            .map(|(i, w)| {
                let number = videos.iter().position(|v| v == i).and_then(|n| u8::try_from(n).ok());
                Ok((number.ok_or_else(|| Halt::crash("OverflowError"))?, arena.read(*i, |v| v.offset)?, Arc::clone(w)))
            })
            .collect::<Result<_, Halt>>()?;
        let (body, sound) = (Arc::clone(body), Arc::clone(&laid.heard.sound));
        beside(move || {
            let print = dance_sync::print_of(&sound)?;
            write_dance(&file, head, &print, &body)?;
            if done {
                write_points(&file, &points)?;
                index(&library, &file);
            }
            Ok(())
        })
        .await
    }

    /// The first line of a kept dance, but for what every file says alike.
    #[allow(clippy::too_many_arguments, reason = "the head tells of all of the learning")]
    fn head(
        &self,
        laid: &Laid,
        seen: &[(usize, Arc<Window>)],
        videos: &[usize],
        best: usize,
        body: &Dancer,
        sync: Value,
        parts: Value,
    ) -> Result<Map<String, Value>, Halt> {
        let arena = &laid.arena;
        let (at, song) = (&laid.at, &laid.heard.song);
        let spans = moves::shown(body);
        let (first, last) = (at.first().copied().unwrap_or(f64::NAN), at.last().copied().unwrap_or(f64::NAN));
        let covered = num::sum(spans.iter().map(|&(a, z)| 0.0_f64.max(z.min(last) - a.max(first))));
        let covers = covered / (last - first);
        let source = arena.read(best, |v| {
            // numpy's numbers stay numpy's where the sound was refined wave over wave
            let by = if point_dance::theirs(v, self.artist)? { "the artists" } else { "somebody else who dances it" };
            Ok::<_, Halt>(json!({"video": format!("https://www.youtube.com/watch?v={}", v.id), "title": v.title,
                "channel": v.channel, "offset": rounded(v.offset, 4, v.waves), "speed": 1.0, "by": by,
                "mirrored": v.mirrored, "dancer": v.said.get("dancer")}))
        })??;
        let mut told = Vec::with_capacity(videos.len());
        for &x in videos {
            let offset = arena.read(x, |v| v.offset)?;
            let mut gives = Vec::new();
            for (i, w) in seen {
                if *i == x {
                    let (Some(&first), Some(&last)) = (w.t.first(), w.t.last()) else { return Err(Halt::crash("IndexError")) };
                    gives.push([rounded(first - offset, 1, 0.0), rounded(last - offset, 1, 0.0)]);
                }
            }
            told.push(arena.read(x, |v| {
                let judge: Map<String, Value> =
                    ["score", "says"].into_iter().filter_map(|k| v.said.get(k).map(|said| (k.to_owned(), said.clone()))).collect();
                json!({"id": v.id, "title": v.title, "channel": v.channel, "offset": rounded(v.offset, 4, v.waves),
                    "mirrored": v.mirrored, "has": rounded(v.match_, 2, 0.0), "drift_ms": rounded(v.drift, 1, v.waves),
                    "waves": v.waves, "points": v.points, "seen": v.seen, "judge": judge, "gives": gives})
            })?);
        }
        let dancers = match self.track.get("members").filter(|m| value::truthy(m)) {
            Some(members) => members.clone(),
            None => catalog::members(self.artist).map_err(|why| Halt::crash(format!("{why:?}")))?.into(),
        };
        let lengths = serde_json::to_value(body.body.lengths).map_err(|_shape| Halt::crash("TypeError"))?;
        let head = json!({"song": {"id": point::id(self.track)?, "title": self.title, "artist": self.artist, "seconds": song.seconds},
            "source": source, "videos": told, "dancers": dancers, "covers": num::round_to(covers, 3).unwrap_or(covers),
            "sync": sync, "parts": parts, "lengths": lengths});
        if let Value::Object(head) = head { Ok(head) } else { Err(Halt::crash("TypeError")) }
    }
}

/// The move that was chosen and what her hands do in it.
struct Chosen {
    point: Phrase,
    about: Told,
    hands: Vec<&'static str>,
    hands_sure: Vec<f64>,
}

/// `round(x, digits)`, numpy's where `numpy` is not 0.
fn rounded(x: f64, digits: u8, numpy: f64) -> f64 {
    if numpy == 0.0 { num::round_to(x, i64::from(digits)).unwrap_or(x) } else { num::round_numpy(x, i32::from(digits)) }
}

/// What a video is told of to the judge.
fn about(v: &Video) -> Result<String, Halt> {
    let seen = |key: &str| v.seen.get(key).ok_or_else(|| Halt::crash(format!("KeyError: '{key}'")));
    let number = |key: &str| value::number(seen(key)?).ok_or_else(|| Halt::crash("TypeError"));
    Ok(format!(
        "by {}, {} views, has {} of the song, people in it: {}, the dancer fills {} of the height and is seen down to the feet in \
         {}, the camera moves {} pixels a picture, {} cuts, {} of 100 points by these measures",
        v.channel,
        v.views,
        num::percent(v.match_, 0),
        num::fixed(number("people")?, 0),
        num::percent(number("tall")?, 0),
        num::percent(number("whole")?, 0),
        value::str(seen("shake")?),
        value::str(seen("cuts")?),
        num::fixed(v.points, 0),
    ))
}

/// A phrase as Python's `repr` of its dataclass says it.
fn shown(p: &Phrase) -> String {
    let again: Vec<String> = p.again.iter().map(ToString::to_string).collect();
    format!(
        "Phrase(count={}, again=[{}], far={}, moves={}, seen={}, lines={}, heat={}, worth={})",
        p.count,
        again.join(", "),
        num::float_str(p.far),
        num::float_str(p.moves),
        num::float_str(p.seen),
        text::repr_str(&p.lines),
        num::float_str(p.heat),
        num::float_str(p.worth)
    )
}

fn danced(dancer: &Dancer) -> Danced<'_> {
    Danced { t: &dancer.t, way: &dancer.body.way, turns: &dancer.body.turns, lengths: dancer.body.lengths }
}

/// `bands`, with the words it has for a recording without sound.
fn bands_of(wave: &[f32]) -> Result<Table<f32>, Halt> {
    dance_sync::bands(wave).map_err(|why| {
        if why == velody_logic::series::Fault::Value {
            Halt::Broken("ValueError('a recording without sound')".to_owned())
        } else {
            why.into()
        }
    })
}

/// `repr` of what `ffmpeg` and `ffprobe` fail with.
fn broken_sync(why: &sync::Failed, file: &Path) -> Halt {
    let file = text::repr_str(&file.to_string_lossy());
    Halt::Broken(match why.name {
        "CalledProcessError" => {
            let status = why.words.rsplit_once("status ").map_or("1", |(_, status)| status.trim_end_matches('.'));
            format!("CalledProcessError({status}, ['ffmpeg', '-v', 'error', '-i', {file}, '-ac', '1', '-ar', '11025', '-f', 'f32le', '-'])")
        }
        "TimeoutExpired" => format!("TimeoutExpired([{file}], 300)"),
        name => format!("{name}({})", text::repr_str(&why.words)),
    })
}

/// The arrays of a window of the watcher's (`np.load`).
fn window_of(file: &Path) -> Result<Window, Halt> {
    let zip = fs::read(file)?;
    let unreadable = || Halt::Broken("ValueError('the window cannot be read')".to_owned());
    let load = |name| npz::load(&zip, name).ok_or_else(unreadable);
    let (t, xy, z, score, boxes, who, size) =
        (load("t")?, load("xy")?, load("z")?, load("score")?, load("box")?, load("who")?, load("size")?);
    let n = t.floats().len();
    if xy.shape != [n, POINTS, 2] || z.shape != [n, POINTS] || score.shape != [n, POINTS] || boxes.shape != [n, 4] {
        return Err(unreadable());
    }
    fn rows<const W: usize>(values: &[f64]) -> Vec<[f32; W]> {
        values.as_chunks::<W>().0.iter().map(|row| row.map(num::to_f32)).collect()
    }
    let xy = xy.floats();
    let (xy, _) = xy.as_chunks::<{ POINTS * 2 }>();
    let size = size.int64();
    let &[lines, columns] = size.as_slice() else { return Err(unreadable()) };
    let window = Window {
        t: t.floats(),
        xy: xy
            .iter()
            .map(|row| {
                let (points, _) = row.as_chunks::<2>();
                std::array::from_fn(|k| points.get(k).map_or([f32::NAN; 2], |p| p.map(num::to_f32)))
            })
            .collect(),
        z: rows(&z.floats()),
        score: rows(&score.floats()),
        boxes: rows(&boxes.floats()),
        who: who.int64(),
        size: [lines, columns],
    };
    if !window.whole() {
        return Err(unreadable());
    }
    Ok(window)
}

// ------------------------------------------------------------------ the file that is kept

/// What every file of this version says alike, after what tells of its song (`skeleton.write`).
const TREE: &str = include_str!("tree.json");

fn write(path: &Path, bytes: &[u8]) -> Result<(), Halt> {
    let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).open(path)?;
    file.write_all(bytes)?;
    Ok(())
}

/// A file beside `file` for what is not whole yet, `.{name}.{pid}{ending}`.
fn beside_file(file: &Path, ending: &str) -> Result<PathBuf, Halt> {
    let name = file.file_name().ok_or_else(|| Halt::crash("ValueError"))?;
    let mut part = std::ffi::OsString::from(".");
    part.push(name);
    part.push(format!(".{}{ending}", std::process::id()));
    Ok(file.with_file_name(part))
}

/// The whole file or none. First line: the song, where this comes from, the joints; second: how the recording sounds, to lay
/// another one over it; then a row of whole numbers a picture.
fn write_dance(file: &Path, head: Map<String, Value>, sound: &str, dancer: &Dancer) -> Result<(), Halt> {
    let mut first = Map::from_iter([("version".to_owned(), 1.into())]);
    first.extend(head);
    let mut out = num::json_dumps(&Value::Object(first), false, false, false);
    out.pop();
    out.push_str(", ");
    out.push_str(TREE.trim_end().strip_prefix('{').unwrap_or_default());
    out.push('\n');
    out.push_str(&num::json_dumps(&json!({"sound": sound}), true, false, false));
    out.push('\n');
    for row in skeleton::rows(&dancer.t, &dancer.body) {
        out.push_str(&num::json_dumps(&json!(row.as_slice()), true, true, false));
        out.push('\n');
    }
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let part = beside_file(file, "")?;
    write(&part, out.as_bytes())?;
    sys::rename_file(&part, file)?;
    Ok(())
}

/// The points themselves beside a dance, from (number of the video, its second at which the song begins, window of the
/// watcher's, turned back).
fn write_points(file: &Path, windows: &[(u8, f64, Arc<Window>)]) -> Result<(), Halt> {
    let windows: Vec<skeleton::Window> = windows
        .iter()
        .map(|(video, offset, w)| skeleton::Window {
            video: *video,
            offset: *offset,
            t: &w.t,
            xy: &w.xy,
            z: &w.z,
            score: &w.score,
            boxes: &w.boxes,
            who: &w.who,
            size: w.size,
        })
        .collect();
    let kept = skeleton::kept_points(&windows);
    let n = kept.t.len();
    let arrays = [
        npz::Named::new("size", &[kept.size.len(), 2], kept.size.iter().flatten().copied())?,
        npz::Named::new("t", &[n], kept.t.iter().copied())?,
        npz::Named::new("xyz", &[n, POINTS, 3], kept.xyz.iter().flatten().flatten().copied())?,
        npz::Named::new("score", &[n, POINTS], kept.score.iter().flatten().copied())?,
        npz::Named::new("box", &[n, 4], kept.boxes.iter().flatten().copied())?,
        npz::Named::new("video", &[n], kept.video.iter().copied())?,
        npz::Named::new("who", &[n], kept.who.iter().copied())?,
    ];
    let path = file.to_str().and_then(skeleton::keypoints).ok_or_else(|| Halt::crash("ValueError"))?;
    let part = beside_file(file, ".npz")?;
    let mut out = io::BufWriter::new(fs::File::create(&part)?);
    npz::save(&mut out, &arrays)?;
    out.flush()?;
    sys::rename_file(&part, Path::new(&path))?;
    Ok(())
}

/// The dance is in the library of the songs; one that cannot be entered is kept all the same, and can be indexed later.
fn index(library: &Path, file: &Path) {
    let library = Library::new(library);
    if let Err(why) = library.index_dance(file) {
        tracing::warn!("{}: its dance is not in the library: {why}", file.display());
    }
}

/// Learns the dance of a song and keeps it. `song` may still be measured when this begins: it is asked for when it is needed, and
/// may wait. `host` hears of the file as soon as the point is known; then the rest of the dance is read, if `whole`, and it hears
/// of it again.
pub async fn learn(
    dancing: &Arc<Dancing>,
    scouts: &Scouts,
    track: &Map<String, Value>,
    song: impl Future<Output = Result<Arc<Song>, Halt>>,
    host: &impl Host,
    whole: bool,
) -> Result<PathBuf, Halt> {
    let (title, artist) = (point::said(track, "title")?, point::said(track, "artist")?);
    let dances = &dancing.places.dances;
    sweep_left(dances);
    fs::create_dir_all(dances).map_err(|why| Halt::crash(point::os_error(&why)))?;
    let id = point::id(track)?;
    let folder = temp::folder_between(dances, &format!(".{id}-"), &format!("-{}", std::process::id()))
        .map_err(|why| Halt::crash(point::os_error(&why)))?;
    let broom = if dancing.places.look { None } else { Some(broom(&folder).await?) };
    let study = Study {
        dancing,
        track,
        title,
        artist,
        folder: &folder,
        host,
        watcher: Watch::default(),
        pool: Pool { places: Arc::new(Semaphore::new(FETCHES)), tasks: RefCell::default() },
        files: RefCell::default(),
        begun: Instant::now(),
        last: Cell::new(Instant::now()),
    };
    let learned = tokio::select! {
        learned = study.learn(scouts, song, whole) => learned,
        () = study.watcher.guard(|| study.host.wanted()) => Err(gone()),
    };
    let learned = match learned {
        Ok(file) => Ok(file),
        Err(why @ Halt::Unlearned { .. }) => {
            // what has been found of it is good for the next time
            if host.wanted() {
                scouts.forget(&point_dance::name(title, artist)?);
                Err(why)
            } else {
                Err(given_up())
            }
        }
        Err(Halt::Broken(why)) => {
            if host.wanted() {
                tracing::warn!("{title}: learning broke: {why}");
                Err(Halt::unlearned(format!("it broke: {why}").chars().take(200).collect::<String>(), BROKEN_S))
            } else {
                Err(given_up()) // its watcher has been stopped for that
            }
        }
        Err(why @ Halt::Crash(_)) => Err(why),
    };
    let watcher = study.watcher.idle.take();
    if let Some(mut watcher) = watcher
        && let Err(why) = watcher.helper.close().await
    {
        tracing::warn!("the watcher did not end: {why}");
    }
    study.pool.places.close();
    let tasks = study.pool.tasks.take();
    if let Some(broom) = broom {
        // longer only when something is still being fetched; then it goes on without us
        let mut sweeper = sys::local(sweep(tasks, folder.clone(), broom));
        match tokio::time::timeout(Duration::from_secs(1), &mut sweeper).await {
            Ok(Ok(())) => {}
            Ok(Err(why)) => tracing::warn!("the sweeper ended badly: {why}"),
            Err(_late) => scouts.hold(sweeper),
        }
    }
    learned
}

/// Deletes the folder when nothing is fetched into it any more: a fetch that loses its file takes the long way, and makes the
/// folder anew.
async fn sweep(tasks: Vec<JoinHandle<()>>, folder: PathBuf, broom: DetachedChild) {
    for task in tasks {
        if let Err(why) = task.await {
            tracing::debug!("a fetch ended badly: {why}");
        }
    }
    remove_tree(&folder);
    if let Err(why) = broom.close().await {
        tracing::warn!("the broom did not end: {why}");
    }
}

// ------------------------------------------------------------------ for a song that is being prepared

/// Asked again and again whether the one who waits hears the song now.
pub type Playing = Rc<dyn Fn() -> bool>;

struct Waiter {
    number: u64,
    tell: mpsc::Sender<Option<PathBuf>>,
    playing: Playing,
}

/// A dance that is being learned, for everybody who waits for it.
struct Learning {
    track: Map<String, Value>,
    song: Arc<Song>,
    file: RefCell<Option<PathBuf>>,
    waiting: RefCell<Vec<Waiter>>,
    /// When the last of them went away.
    left: Cell<Instant>,
}

/// The dances being learned, one at a time: the graphics card belongs to others. The song he hears goes first: one that is only
/// prepared makes room for it, and has its turn again afterwards.
pub struct Learnings {
    under_way: RefCell<Vec<Rc<Learning>>>,
    one: Semaphore,
    numbers: Cell<u64>,
}

impl Default for Learnings {
    fn default() -> Self {
        Self { under_way: RefCell::default(), one: Semaphore::new(1), numbers: Cell::new(0) }
    }
}

/// One who waits for a dance. He leaves when this is dropped; then the learning ends, if nobody else waits.
pub struct Member {
    learning: Rc<Learning>,
    number: u64,
    /// The file as soon as there is something to dance, again when all of it is; `None`: nothing more comes.
    pub news: mpsc::Receiver<Option<PathBuf>>,
}

impl Drop for Member {
    fn drop(&mut self) {
        self.learning.waiting.borrow_mut().retain(|w| w.number != self.number);
        self.learning.left.set(Instant::now());
    }
}

impl Learning {
    fn awaited(&self) -> bool {
        !self.waiting.borrow().is_empty() || self.left.get().elapsed() < GRACE
    }

    fn played(&self) -> bool {
        let waiting: Vec<Playing> = self.waiting.borrow().iter().map(|w| Rc::clone(&w.playing)).collect();
        waiting.iter().any(|playing| playing())
    }

    fn tell(&self, news: &Option<PathBuf>) {
        for waiter in self.waiting.borrow().iter() {
            // at most the file twice and the end: the channel is never full
            if waiter.tell.try_send(news.clone()).is_err() {
                tracing::debug!("one who waited for a dance has left");
            }
        }
    }
}

/// The learning of a song as `learn` sees it.
struct Shared<'a> {
    learnings: &'a Learnings,
    learning: &'a Rc<Learning>,
    steps: RefCell<Vec<String>>,
}

impl Host for Shared<'_> {
    fn step(&self, name: &str, seconds: f64) {
        self.steps.borrow_mut().push(format!("{name} {}", num::float_str(seconds)));
    }

    fn ready(&self, file: &Path) {
        *self.learning.file.borrow_mut() = Some(file.to_owned());
        self.learning.tell(&Some(file.to_owned()));
    }

    fn wanted(&self) -> bool {
        self.learnings.wanted(self.learning)
    }
}

impl Learnings {
    fn wanted(&self, learning: &Rc<Learning>) -> bool {
        if !learning.awaited() {
            return false;
        }
        if learning.played() {
            return true;
        }
        let others: Vec<Rc<Learning>> = self.under_way.borrow().iter().filter(|other| !Rc::ptr_eq(other, learning)).cloned().collect();
        !others.iter().any(|other| other.played())
    }

    /// Waits for the dance of `track`, with the learning of it that is under way, or a new one: then the second value is its work,
    /// which the caller runs.
    pub fn join(
        self: &Rc<Self>,
        dancing: &Arc<Dancing>,
        scouts: &Rc<Scouts>,
        track: &Map<String, Value>,
        song: Arc<Song>,
        playing: Playing,
    ) -> Result<(Member, Option<impl Future<Output = ()> + use<>>), Halt> {
        let id = point::id(track)?;
        let known = self.under_way.borrow().iter().find(|l| l.track.get("id").and_then(Value::as_str) == Some(id)).cloned();
        let (learning, new) = match known {
            Some(learning) => (learning, false),
            None => {
                let learning = Rc::new(Learning {
                    track: track.clone(),
                    song,
                    file: RefCell::default(),
                    waiting: RefCell::default(),
                    left: Cell::new(Instant::now()),
                });
                self.under_way.borrow_mut().push(Rc::clone(&learning));
                (learning, true)
            }
        };
        let number = self.numbers.get();
        self.numbers.set(number.wrapping_add(1));
        let (tell, news) = mpsc::channel(8);
        let already = learning.file.borrow().clone();
        if let Some(file) = already
            && tell.try_send(Some(file)).is_err()
        {
            tracing::debug!("one who waited for a dance has left");
        }
        learning.waiting.borrow_mut().push(Waiter { number, tell, playing });
        let work = new.then(|| {
            let (learnings, learning, dancing, scouts) = (Rc::clone(self), Rc::clone(&learning), Arc::clone(dancing), Rc::clone(scouts));
            async move { learnings.work(&dancing, &scouts, &learning).await }
        });
        Ok((Member { learning, number, news }, work))
    }

    async fn learned(&self, dancing: &Arc<Dancing>, scouts: &Scouts, learning: &Rc<Learning>) -> Result<(), Halt> {
        let title = learning.track.get("title").map(value::str).unwrap_or_default();
        while learning.awaited() {
            if !self.wanted(learning) {
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            let Ok(place) = tokio::time::timeout(Duration::from_millis(500), self.one.acquire()).await else { continue };
            let _place = place.map_err(|why| Halt::crash(why.to_string()))?;
            let began = Instant::now();
            let host = Shared { learnings: self, learning, steps: RefCell::default() };
            let song = std::future::ready(Ok(Arc::clone(&learning.song)));
            match learn(dancing, scouts, &learning.track, song, &host, true).await {
                Ok(_) => {
                    let steps = host.steps.borrow().join(", ");
                    tracing::info!("{title}: learned in {:.1} s ({steps})", began.elapsed().as_secs_f64());
                    return Ok(());
                }
                Err(why @ Halt::Unlearned { .. }) => {
                    if learning.file.borrow().is_some() || !learning.awaited() || self.wanted(learning) {
                        return Err(why);
                    }
                    tracing::info!("{title}: its dance waits for that of the song he hears");
                }
                Err(why) => return Err(why),
            }
        }
        Ok(())
    }

    async fn work(&self, dancing: &Arc<Dancing>, scouts: &Scouts, learning: &Rc<Learning>) {
        let title = learning.track.get("title").map(value::str).unwrap_or_default();
        match self.learned(dancing, scouts, learning).await {
            Ok(()) => {}
            Err(Halt::Unlearned { why, again_s }) => {
                tracing::info!("{title}: its dance was not learned: {why}");
                if again_s != 0.0
                    && let Err(why) = point::failed(&dancing.places, &learning.track, &why, again_s)
                {
                    tracing::error!("{title}: learning its dance broke: {why}");
                }
            }
            Err(why) => tracing::error!("{title}: learning its dance broke: {why}"), // the song goes on
        }
        self.under_way.borrow_mut().retain(|l| !Rc::ptr_eq(l, learning));
        learning.tell(&None);
    }
}

/// Which recordings are being learned now.
#[must_use]
pub fn under_way(learnings: &Learnings) -> HashSet<String> {
    learnings.under_way.borrow().iter().filter_map(|l| l.track.get("id").and_then(Value::as_str).map(str::to_owned)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_unwanted_python_watcher_is_reaped_while_waiting_for_boxes() -> Result<(), Box<dyn std::error::Error>> {
        let room = tempfile::tempdir()?;
        let sent = room.path().join("request");
        let code = "import pathlib,sys,time; pathlib.Path('request').write_text(sys.stdin.readline()); time.sleep(30)";
        let command = CommandSpec {
            argv: ["python3", "-I", "-B", "-c", code].map(Into::into).into(),
            cwd: Some(room.path().to_owned()),
            ..CommandSpec::default()
        };
        let mut helper = JsonHelper::new(HelperSpec {
            command,
            inherit_stderr: false,
            framing: ReplyFraming::KeyMatch,
            on_timeout: OnTimeout::Kill,
            max_line_bytes: HelperSpec::DEFAULT_MAX_LINE_BYTES,
        });
        let pid = helper.warm()?.ok_or_else(|| io::Error::other("no watcher"))?;
        let watch = Watch::default();
        watch.start(Watcher { helper, ended: false });
        let result = tokio::select! {
            result = watch.ask(async |w| w.look(&[PathBuf::from("picture.jpg")]).await) => result,
            () = watch.guard(|| !sent.exists()) => panic!("the guard must interrupt the request, not the entire study"),
            () = tokio::time::sleep(Duration::from_secs(4)) => panic!("the watcher still owns the card"),
        };
        assert_eq!(serde_json::from_slice::<Value>(&fs::read(sent)?)?, json!({"pictures":["picture.jpg"]}));
        assert!(matches!(result, Err(Halt::Unlearned { why, .. }) if why == "the watcher is gone"));
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        assert!(matches!(watch.ask(async |_| Ok(())).await, Err(Halt::Unlearned { .. })));
        Ok(())
    }
}
