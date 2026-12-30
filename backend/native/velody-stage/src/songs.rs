//! S7, songs heard and sung here (`songs.py`): the listener that is loaded once, where the words of a recording stand, and
//! a song of her own as it is written, sung and heard. What only reckons is `velody_logic::songs`.

use crate::foresight::{Later, raised, thread};
use crate::models::Models;
use crate::state::Stage;
use serde_json::{Map, Value, json};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::future::poll_fn;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::task::Poll;
use tokio::io::AsyncWriteExt;
use velody_logic::director::Object;
use velody_logic::music::lyrics::{Line, Lyrics as Found};
use velody_logic::py::re::{Flags, Re, ReError};
use velody_logic::py::{date, num, text, value};
use velody_logic::song_library::{self as library, Track};
use velody_logic::songs as rules;
use velody_logic::sys;
use velody_out::music::fetch::{self, Songs};
use velody_out::music::lyrics::{Sung, Words};
use velody_out::net::{self, Decode, Headers, HttpReq, HttpValue, Method};
use velody_out::run::{self, CommandSpec, EnvSpec, Row};
use velody_serve::{Cancel, Clock, Queue, Stop, Task, TaskSet, Turnstile, WhenFull, until};
use velody_store::songs::Library;

/// Of the singer.
const RATE: f64 = 48000.0;
/// So many other lyrics are held against the voice at a time.
const OTHER_WORDS: usize = 3;
/// When a source did not answer it is asked again, as long as the song goes on.
const AGAIN_S: [f64; 4] = [0.0, 30.0, 60.0, 120.0];
/// So much of a new song is enough to begin with.
const FIRST_HEARING_S: f64 = 18.0;
/// So long the listener may take.
const PATIENCE_S: f64 = 90.0;
const SONGWRITER: &str = include_str!("songs/songwriter.txt");

static REPLY: LazyLock<Result<Re, ReError>> =
    LazyLock::new(|| Re::new(r"TITLE:\s*(.+?)\s*\nSTYLE:\s*(.+?)\s*\nLYRICS:\s*\n(.+)", Flags::DOTALL));

fn fell(fault: rules::Fault) -> Stop {
    raised(match fault {
        rules::Fault::Key => "KeyError",
        rules::Fault::Type => "TypeError",
        rules::Fault::Memory => "MemoryError",
    })
}

fn key<'a>(of: &'a Object, name: &str) -> Result<&'a Value, Stop> {
    of.get(name).ok_or_else(|| raised("KeyError"))
}

fn words_of<'a>(of: &'a Object, name: &str) -> Result<&'a str, Stop> {
    key(of, name)?.as_str().ok_or_else(|| raised("TypeError"))
}

/// `str(why)[:200]`.
fn short(why: &impl std::fmt::Display) -> String {
    why.to_string().chars().take(200).collect()
}

fn one(name: &str, part: Value) -> Object {
    let mut out = Map::new();
    out.insert(name.to_owned(), part);
    out
}

// ------------------------------------------------------------------ a generator of the Python

type Body = Pin<Box<dyn Future<Output = Result<(), Stop>>>>;

/// A Python async generator: its body runs only while the next part is asked for, and is dropped where it waits when
/// whoever reads it goes, which is its `finally`.
pub(crate) struct Gen {
    body: Option<Body>,
    given: Rc<RefCell<Option<Object>>>,
}

/// The `yield` of a [`Gen`].
pub(crate) struct Give(Rc<RefCell<Option<Object>>>);

impl Give {
    pub(crate) async fn give(&self, part: Object) {
        *self.0.borrow_mut() = Some(part);
        let mut taken = false;
        poll_fn(|_| if std::mem::replace(&mut taken, true) { Poll::Ready(()) } else { Poll::Pending }).await;
    }
}

impl Gen {
    pub(crate) fn new<F>(body: impl FnOnce(Give) -> F) -> Self
    where
        F: Future<Output = Result<(), Stop>> + 'static,
    {
        let given = Rc::<RefCell<Option<Object>>>::default();
        let body = body(Give(Rc::clone(&given)));
        Self { body: Some(Box::pin(body)), given }
    }

    /// The next part; `None` when there is no more. A wait for it that is dropped leaves the body where it stands.
    pub(crate) async fn next(&mut self) -> Result<Option<Object>, Stop> {
        poll_fn(|cx| {
            let Some(body) = &mut self.body else { return Poll::Ready(Ok(None)) };
            match body.as_mut().poll(cx) {
                Poll::Ready(over) => {
                    self.body = None;
                    Poll::Ready(over.map(|()| None))
                }
                Poll::Pending => self.given.borrow_mut().take().map_or(Poll::Pending, |part| Poll::Ready(Ok(Some(part)))),
            }
        })
        .await
    }
}

// ------------------------------------------------------------------ a process that is loaded once

/// A running program that is asked line by line.
pub(crate) trait Proc {
    /// `returncode is not None`.
    fn has_exited(&mut self) -> bool;
    /// Never waits: what the program does not read yet is kept, as a transport of asyncio keeps it.
    fn write(&self, line: String);
}

pub(crate) struct Started {
    pub process: Box<dyn Proc>,
    /// What it says.
    pub rows: Queue<Row>,
}

/// Starts the program of a [`Resident`]; what runs beside it goes into the set.
pub(crate) type Start = Box<dyn Fn(&CommandSpec, &TaskSet) -> Result<Started, Stop>>;
/// Who waits for an answer, by the number of the question.
type Asked = Rc<RefCell<BTreeMap<u64, Queue<Object>>>>;

fn command(python: &Path, script: &Path, env: Vec<(OsString, OsString)>) -> CommandSpec {
    CommandSpec {
        argv: vec![python.into(), script.into()],
        env: EnvSpec::Overlay { set: env.into_iter().collect(), unset: Vec::new() },
        program_label: Some("listener"),
        ..CommandSpec::default()
    }
}

/// A process that is loaded once, when it is first needed, and then asked about one thing after the other
/// (`songs.Resident`). A clone is the same process.
#[derive(Clone)]
pub(crate) struct Resident(Rc<Loaded>);

struct Loaded {
    command: CommandSpec,
    start: Start,
    clock: Clock,
    starting: Turnstile,
    process: RefCell<Option<Box<dyn Proc>>>,
    asked: Asked,
    ids: Cell<u64>,
    tasks: TaskSet,
}

impl Resident {
    /// `home/venv/bin/python <script>`; `env` adds to the server's.
    pub(crate) fn new(python: PathBuf, script: PathBuf, env: Vec<(OsString, OsString)>, clock: Clock) -> Self {
        Self::with(command(&python, &script, env), Box::new(start), clock)
    }

    /// Use the same resident protocol, but only from the installed sibling, never from PATH or a linked build.
    pub(crate) fn native_palate(worker: &Path, clock: Clock) -> Self {
        let command = CommandSpec {
            argv: vec![worker.into(), "palate".into()],
            program_label: Some("velody-eyes palate"),
            ..CommandSpec::default()
        };
        let launch = |command: &CommandSpec, tasks: &TaskSet| {
            let binary = command.argv.first().ok_or_else(|| raised("missing velody-eyes worker"))?;
            let file = fs::symlink_metadata(binary)?;
            if !file.is_file() || file.len() == 0 {
                return Err(raised("invalid velody-eyes worker"));
            }
            start(command, tasks)
        };
        Self::with(command, Box::new(launch), clock)
    }

    fn with(command: CommandSpec, start: Start, clock: Clock) -> Self {
        Self(Rc::new(Loaded {
            command,
            start,
            clock,
            starting: Turnstile::default(),
            process: RefCell::default(),
            asked: Asked::default(),
            ids: Cell::default(),
            tasks: TaskSet::new(&Cancel::new(), sys::report),
        }))
    }

    pub(crate) async fn wake(&self, cancel: &Cancel) -> Result<(), Stop> {
        let _turn = until(cancel, self.0.starting.enter()).await?;
        if self.0.process.borrow_mut().as_mut().is_some_and(|process| !process.has_exited()) {
            return Ok(());
        }
        let Started { process, rows } = (self.0.start)(&self.0.command, &self.0.tasks)?;
        *self.0.process.borrow_mut() = Some(process);
        let asked = Rc::clone(&self.0.asked);
        self.0.tasks.spawn("listener", |cancel| async move {
            listen(&asked, rows, &cancel).await;
            Ok(())
        });
        Ok(())
    }

    /// The question is asked now; `last` is in the last part of its answer, which has `patience` seconds as a whole.
    pub(crate) async fn ask(&self, last: &'static str, patience: f64, question: Object, cancel: &Cancel) -> Result<Asking, Stop> {
        self.wake(cancel).await?;
        let id = self.0.ids.get();
        self.0.ids.set(id.wrapping_add(1));
        let answers = Queue::unbounded();
        self.0.asked.borrow_mut().insert(id, answers.clone());
        let mut line = one("id", id.into());
        line.extend(question);
        let mut line = num::json_dumps(&Value::Object(line), true, false, false);
        line.push('\n');
        if let Some(process) = &*self.0.process.borrow() {
            process.write(line);
        }
        Ok(Asking {
            asked: Rc::clone(&self.0.asked),
            id,
            answers,
            last,
            until: self.0.clock.mono() + patience,
            clock: self.0.clock.clone(),
            over: false,
        })
    }
}

/// Hands every answer to who asked for it, until the process says no more.
async fn listen(asked: &Asked, rows: Queue<Row>, cancel: &Cancel) {
    loop {
        let Ok(row) = until(cancel, rows.get()).await else { return };
        match row {
            Row::Line(row) => {
                // The Python's reader falls over such a line and reads no more: who waits, waits in vain.
                let Ok(Value::Object(part)) = serde_json::from_slice::<Value>(&row) else {
                    sys::report(format_args!("songs: the listener said what cannot be read"));
                    return;
                };
                let waits = part.get("id").and_then(Value::as_u64).and_then(|id| asked.borrow().get(&id).cloned());
                if let Some(answers) = waits {
                    drop(answers.put(part, WhenFull::Refuse));
                }
            }
            Row::TooLong => return,
            Row::End => break,
        }
    }
    for answers in asked.borrow().values() {
        drop(answers.put(one("error", "the listener is gone".into()), WhenFull::Refuse));
    }
}

/// One question on its way: its answer part by part.
pub(crate) struct Asking {
    asked: Asked,
    id: u64,
    answers: Queue<Object>,
    last: &'static str,
    until: f64,
    clock: Clock,
    over: bool,
}

impl Asking {
    /// The next part; `None` after the one that had `last`. An `Err` is the `RuntimeError` or `TimeoutError` of the Python.
    pub(crate) async fn next(&mut self, cancel: &Cancel) -> Result<Option<Object>, Stop> {
        if self.over {
            return Ok(None);
        }
        let left = self.until - self.clock.mono();
        let Ok(part) = until(cancel, self.clock.timeout(left, self.answers.get())).await? else {
            self.over = true;
            return Err(raised("TimeoutError"));
        };
        if let Some(error) = part.get("error") {
            self.over = true;
            return Err(Stop::Failed(value::str(error).into()));
        }
        self.over = part.contains_key(self.last);
        Ok(Some(part))
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.asked.borrow_mut().remove(&self.id);
    }
}

struct Running {
    child: RefCell<run::PipedChild>,
    input: Queue<String>,
    /// Writes its input; ends with it.
    _writer: TaskSet,
}

impl Proc for Running {
    fn has_exited(&mut self) -> bool {
        self.child.get_mut().has_exited()
    }

    fn write(&self, line: String) {
        drop(self.input.put(line, WhenFull::Refuse));
    }
}

fn start(command: &CommandSpec, tasks: &TaskSet) -> Result<Started, Stop> {
    let run::Piped { child, mut stdin, rows } = run::piped(command, true)?;
    let mut rows = rows.ok_or_else(|| raised("OSError"))?;
    let said = Queue::unbounded();
    let heard = said.clone();
    tasks.spawn("listener output", |cancel| async move {
        loop {
            let row = until(&cancel, rows.next()).await?.unwrap_or(Row::End);
            let over = matches!(row, Row::End);
            drop(heard.put(row, WhenFull::Refuse));
            if over {
                return Ok(());
            }
        }
    });
    let input = Queue::<String>::unbounded();
    let writer = TaskSet::new(&Cancel::new(), sys::report);
    let lines = input.clone();
    writer.spawn("listener input", |cancel| async move {
        loop {
            let line = until(&cancel, lines.get()).await?;
            // A process that is gone takes nothing, as a closed transport of asyncio does.
            if until(&cancel, stdin.write_all(line.as_bytes())).await?.is_err() {
                return Ok(());
            }
        }
    });
    Ok(Started { process: Box::new(Running { child: RefCell::new(child), input, _writer: writer }), rows: said })
}

// ------------------------------------------------------------------ what is asked of the outside

/// Other words of a recording, and the sources that did not answer.
pub(crate) type Others = (Vec<Found>, Vec<&'static str>);

/// What is looked for when the words at hand are not what is sung.
pub(crate) struct Looked {
    pub track: Object,
    /// Words that were refused.
    pub wrong: Vec<Vec<Value>>,
    /// Words of one hand that were refused only by the stricter bar.
    pub doubted: Vec<Vec<Value>>,
}

/// What the singer answered.
pub(crate) enum Answered {
    Json(Value),
    Bytes(Vec<u8>),
}

/// Who writes down what is sung: ffmpeg. Dropped before it is finished, it is killed.
pub(crate) trait Tape {
    fn write<'a>(&'a mut self, pcm: Vec<u8>) -> Pin<Box<dyn Future<Output = Result<(), Stop>> + 'a>>;
    /// Its input ends, and it is waited for.
    fn finish<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Result<(), Stop>> + 'a>>;
}

/// What the songs ask of others; a judge plays it.
pub(crate) trait Outside {
    /// `music.other_lyrics`.
    fn other_lyrics(&self, stage: &Rc<RefCell<Stage>>, looked: Looked) -> Later<Result<Others, Stop>>;
    fn models(&self, stage: &Rc<RefCell<Stage>>) -> Models;
    /// `_singer`: a `GET`, or a `POST` of `body`.
    fn singer(&self, url: String, body: Option<Value>) -> Later<Result<Answered, Stop>>;
    fn tape(&self, command: CommandSpec) -> Result<Box<dyn Tape>, Stop>;
    /// What starts the listener.
    fn listener(&self) -> Start;
}

struct Real;

impl Outside for Real {
    fn other_lyrics(&self, stage: &Rc<RefCell<Stage>>, looked: Looked) -> Later<Result<Others, Stop>> {
        let (_, words) = music(stage);
        Box::pin(async move { other_lyrics(&words, looked).await })
    }

    fn models(&self, stage: &Rc<RefCell<Stage>>) -> Models {
        let stage = stage.borrow();
        Models::new(stage.models.clone(), stage.clock.clone(), &stage.config.chat_url)
    }

    fn singer(&self, url: String, body: Option<Value>) -> Later<Result<Answered, Stop>> {
        Box::pin(singer(url, body))
    }

    fn tape(&self, command: CommandSpec) -> Result<Box<dyn Tape>, Stop> {
        let run::Piped { child, stdin, .. } = run::piped(&command, false)?;
        Ok(Box::new(Writing { child, stdin: Some(stdin) }))
    }

    fn listener(&self) -> Start {
        Box::new(start)
    }
}

struct Writing {
    child: run::PipedChild,
    stdin: Option<tokio::process::ChildStdin>,
}

impl Tape for Writing {
    fn write<'a>(&'a mut self, pcm: Vec<u8>) -> Pin<Box<dyn Future<Output = Result<(), Stop>> + 'a>> {
        Box::pin(async move {
            let stdin = self.stdin.as_mut().ok_or_else(|| raised("ValueError"))?;
            stdin.write_all(&pcm).await?;
            Ok(stdin.flush().await?)
        })
    }

    fn finish<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Result<(), Stop>> + 'a>> {
        Box::pin(async move {
            self.stdin = None;
            self.child.wait().await?;
            Ok(())
        })
    }
}

async fn singer(url: String, body: Option<Value>) -> Result<Answered, Stop> {
    let mut headers = Headers::default();
    headers.set("Content-Type", "application/json");
    let request = HttpReq {
        url: url.into(),
        method: if body.is_some() { Method::Post } else { Method::Get },
        headers,
        body: body.map(|body| num::json_dumps(&body, true, false, false).into_bytes()),
        timeout_s: 60.0,
        decode: Decode::Raw,
        error_body: false,
        ..HttpReq::default()
    };
    let answer = net::http(request).await?;
    let kind = answer.headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("content-type")).ok_or_else(|| raised("TypeError"))?;
    let HttpValue::Raw(data) = answer.value else { return Err(raised("TypeError")) };
    Ok(if kind.1.contains("json") { Answered::Json(serde_json::from_slice(&data)?) } else { Answered::Bytes(data) })
}

/// A line as the look-up of lyrics takes it.
fn line(of: &Value) -> Result<Line, Stop> {
    let text = of.get("text").and_then(Value::as_str).ok_or_else(|| raised("KeyError"))?.to_owned();
    let t_ms = of.get("t_ms").and_then(value::number).map(num::round).transpose().map_err(|_nan| raised("ValueError"))?;
    Ok(Line { t_ms, text })
}

fn lines(of: Vec<Vec<Value>>) -> Result<Vec<Vec<Line>>, Stop> {
    of.iter().map(|words| words.iter().map(line).collect()).collect()
}

async fn other_lyrics(words: &Arc<Words>, looked: Looked) -> Result<Others, Stop> {
    let track = &looked.track;
    let video = key(track, "video")?.as_object().ok_or_else(|| raised("TypeError"))?;
    let title = words_of(track, "title")?;
    let sung = Sung {
        id: words_of(track, "id")?,
        title,
        artist: track.get("artist").and_then(Value::as_str).unwrap_or(""),
        duration_ms: track.get("duration_ms").and_then(value::number).unwrap_or(0.0),
        video: (words_of(video, "title")?, words_of(video, "channel")?),
    };
    words
        .other_lyrics(&sung, lines(looked.wrong)?, lines(looked.doubted)?)
        .await
        .map_err(|why| Stop::Failed(format!("MusicError: {why:?}").into()))
}

// ------------------------------------------------------------------ what the songs keep

/// What the songs alone keep of the stage.
#[derive(Default)]
pub(crate) struct Process {
    ear: OnceCell<Resident>,
    outside: Option<Rc<dyn Outside>>,
    music: OnceCell<(Arc<Songs>, Arc<Words>)>,
    threads: Threads,
}

/// What Python does in threads and tasks that nobody holds: it goes on when whoever waits for it no longer does.
#[derive(Clone)]
struct Threads(Rc<TaskSet>);

impl Default for Threads {
    fn default() -> Self {
        Self(Rc::new(TaskSet::new(&Cancel::new(), sys::report)))
    }
}

impl Process {
    /// Another world around the songs, for a judge.
    #[cfg(test)]
    pub(crate) fn played(&mut self, outside: Rc<dyn Outside>) {
        self.outside = Some(outside);
    }
}

fn outside(stage: &Rc<RefCell<Stage>>) -> Rc<dyn Outside> {
    stage.borrow().songs.outside.clone().unwrap_or_else(|| Rc::new(Real))
}

fn threads(stage: &Rc<RefCell<Stage>>) -> Threads {
    stage.borrow().songs.threads.clone()
}

/// `songs.ear`.
fn ear(stage: &Rc<RefCell<Stage>>) -> Resident {
    let outside = outside(stage);
    let stage = stage.borrow();
    stage
        .songs
        .ear
        .get_or_init(|| {
            let home = stage.config.share.join("ear");
            let env = [("CUDA_VISIBLE_DEVICES".into(), "0".into()), ("TORCH_HOME".into(), home.join("weights").into())];
            let script = stage.config.scripts.join("align.py");
            let command = command(&home.join("venv/bin/python"), &script, env.into_iter().collect());
            Resident::with(command, outside.listener(), stage.clock.clone())
        })
        .clone()
}

/// The songs of YouTube and the look-up of their words: one of each for the stage.
fn music(stage: &Rc<RefCell<Stage>>) -> (Arc<Songs>, Arc<Words>) {
    let stage = stage.borrow();
    let (songs, words) = stage.songs.music.get_or_init(|| {
        // the resident yt-dlp stays Python: it is made of yt-dlp's own classes
        let helper = vec!["/usr/bin/python3".into(), stage.config.scripts.join("../music.py").into_os_string(), "helper".into()];
        let songs = Arc::new(Songs::new(fetch::Config::new(sys::home_dir(), helper)));
        let chooser = velody_out::model_choice::Models::new(velody_out::model_choice::BASE_URL, stage.config.models_file.clone());
        let words = Arc::new(Words::new(Arc::clone(&songs), Arc::new(chooser)));
        (songs, words)
    });
    (Arc::clone(songs), Arc::clone(words))
}

/// `music.py` for the slices that fetch a recording.
pub(crate) fn fetcher(stage: &Rc<RefCell<Stage>>) -> Arc<Songs> {
    music(stage).0
}

/// `song_library.DATABASE`: beside `DATA`, not in it.
fn kept_songs(stage: &Rc<RefCell<Stage>>) -> Library {
    let data = stage.borrow().config.data.clone();
    let mut name = data.file_name().unwrap_or_default().to_owned();
    name.push("-library.sqlite3");
    Library::new(&data.parent().unwrap_or(Path::new("")).join(name))
}

/// Makes the listener ready (`ear.wake`).
pub(crate) async fn wake(stage: &Rc<RefCell<Stage>>, cancel: &Cancel) -> Result<(), Stop> {
    ear(stage).wake(cancel).await
}

// ------------------------------------------------------------------ hearing

/// Words, and what speaks for them.
struct Lyrics {
    lines: Vec<Value>,
    check: Object,
}

/// `{"beats"}` and then `{"lines"}` of a track, heard anew for every play. Lyrics from outside have to be confirmed: the
/// voice has to sing them, or where it cannot be asked, two hands have to have written the same. Until then the song goes on
/// without lines; others are looked for, and come as `{"lyrics"}` with their lines. Lyrics that are not what is sung after
/// all are taken back the same way. Words that the voice was heard to sing are kept (`song_library`). The next time they
/// stand in for lyrics that are missing or wrong, before others are looked for, and are held against the voice like those of
/// any single source. What nobody confirms is shown all the same, late if need be but at once when nothing better is known:
/// of those words the one that came nearest to being sung is placed by the wave of the voice (`align.py` glide), and gives
/// way to words that are confirmed.
pub(crate) fn hear(stage: &Rc<RefCell<Stage>>, track: Object) -> Gen {
    let stage = Rc::clone(stage);
    Gen::new(|give| async move { hearing(&stage, &track, &give).await })
}

fn listed(of: Option<&Value>) -> Result<Vec<Value>, Stop> {
    match of.filter(|of| value::truthy(of)) {
        None => Ok(Vec::new()),
        Some(Value::Array(list)) => Ok(list.clone()),
        Some(_) => Err(raised("TypeError")),
    }
}

fn texts(words: &[Value]) -> Result<Vec<&Value>, Stop> {
    words.iter().map(|line| line.get("text").ok_or_else(|| raised("KeyError"))).collect()
}

/// The words that are kept for this recording. Never `confirmed`: without the ear they are not shown.
async fn kept(stage: &Rc<RefCell<Stage>>, track: &Object) -> Result<Option<Lyrics>, Stop> {
    let track = Track::of(&Value::Object(track.clone())).ok_or_else(|| raised("AttributeError"))?;
    if !library::recognised(&library::said(&track), track.sung)? {
        return Ok(None);
    }
    let shelf = kept_songs(stage);
    let offer = sys::blocking(move || shelf.offered(&track)).await.map_err(|_gone| raised("the thread is gone"))??;
    offer
        .map(|offer| {
            let lines = offer
                .lines
                .into_iter()
                .map(|line| {
                    let at = line.t.as_f64().ok_or_else(|| raised("TypeError"))?;
                    let at = num::round(at * 1000.0).map_err(|_nan| raised("ValueError"))?;
                    let at = i64::try_from(at).map_err(|_beyond| raised("OverflowError"))?;
                    Ok(json!({"text": line.text, "t_ms": at}))
                })
                .collect::<Result<_, Stop>>()?;
            let mut check = one("by", json!([offer.source]));
            check.insert("confirmed".to_owned(), false.into());
            Ok(Lyrics { lines, check })
        })
        .transpose()
}

/// `_hear`: what the ear says of these words, merged into `heard`; the first measurements are passed on as they come.
async fn heard_of(
    stage: &Rc<RefCell<Stage>>,
    track: &Object,
    words: &[Value],
    check: &Object,
    settle: bool,
    heard: &mut Object,
    give: Option<&Give>,
) -> Result<(), Stop> {
    let known = rules::known(words).map_err(fell)?;
    let audio = track.get("path").filter(|path| value::truthy(path)).map_or_else(|| key(track, "url"), Ok)?.clone();
    let mut question = one("audio", audio);
    question.insert("lines".to_owned(), if known.is_empty() { Value::Null } else { Value::Array(known.clone()) });
    question.insert("partial".to_owned(), false.into());
    question.insert("transcribe".to_owned(), (!known.is_empty()).into());
    question.insert("agreed".to_owned(), check.get("confirmed").is_some_and(value::truthy).into());
    question.insert("settle".to_owned(), settle.into());

    let mut whole = Map::new();
    let never = Cancel::new();
    let lost = match ear(stage).ask("lines", PATIENCE_S, question, &never).await {
        Ok(mut asking) => loop {
            match asking.next(&never).await {
                Ok(Some(part)) => {
                    whole.extend(part.iter().map(|(name, v)| (name.clone(), v.clone())));
                    pass_on(part, heard, give).await;
                }
                Ok(None) => break None,
                Err(why) => break Some(why),
            }
        },
        Err(why) => Some(why),
    };
    let title = || track.get("title").map(value::str).ok_or_else(|| raised("KeyError"));
    if let Some(why) = lost {
        let Stop::Failed(why) = why else { return Err(why) };
        // no room on the graphics card, for instance
        sys::report(format_args!("songs: {} could not be heard: {}", title()?, short(&why)));
        let part = rules::unheard(track, &known).map_err(fell)?;
        pass_on(part, heard, give).await;
        return Ok(());
    }
    let took = value::number(key(&whole, "took")?).unwrap_or(f64::NAN);
    let count = key(&whole, "lines")?.as_array().ok_or_else(|| raised("TypeError"))?.len();
    let matched = value::number(key(&whole, "match")?).unwrap_or(f64::NAN);
    sys::report(format_args!("songs: heard {} in {took:.1}s: {count} lines, match {matched:.2}", title()?));
    Ok(())
}

async fn pass_on(part: Object, heard: &mut Object, give: Option<&Give>) {
    // an ear that goes away after measuring takes nothing back
    if let Some(give) = give
        && !heard.contains_key("beats")
        && let Some(beats) = part.get("beats")
    {
        give.give(one("beats", beats.clone())).await;
    }
    heard.extend(part);
}

async fn listened(stage: &Rc<RefCell<Stage>>, track: &Object, words: &Lyrics) -> Result<Object, Stop> {
    let mut heard = Map::new();
    heard_of(stage, track, &words.lines, &words.check, false, &mut heard, None).await?;
    Ok(heard)
}

fn told(track: &Object, check: &Object, heard: &Object, took: f64) -> Result<(), Stop> {
    let said = rules::said(check, heard).map_err(fell)?;
    let script = check.get("script").map_or_else(|| "?".to_owned(), value::str);
    let count = key(heard, "lines")?.as_array().ok_or_else(|| raised("TypeError"))?.len();
    let title = key(track, "title")?;
    sys::report(format_args!("songs: lyrics {}: confirmed by {said}, {script}, {count} lines in {took:.1}s", value::str(title)));
    Ok(())
}

/// Keeps the lines for the next time, if it was the voice that confirmed them, and not only two hands.
async fn keep(stage: &Rc<RefCell<Stage>>, track: &Object, check: &Object, heard: &Object) -> Result<(), Stop> {
    if !heard.get("fits").is_some_and(value::truthy) {
        return Ok(());
    }
    let track = Track::of(&Value::Object(track.clone())).ok_or_else(|| raised("AttributeError"))?;
    if !library::recognised(&library::said(&track), track.sung)? {
        return Ok(());
    }
    let source = match check.get("by") {
        Some(Value::Array(by)) => {
            by.iter().map(|name| name.as_str().ok_or_else(|| raised("TypeError"))).collect::<Result<Vec<_>, _>>()?.join(" + ")
        }
        Some(_) => return Err(raised("TypeError")),
        None => "an unknown source".to_owned(),
    };
    let lines = key(heard, "lines")?.clone();
    let shelf = kept_songs(stage);
    let now = stage.borrow().clock.wall();
    let done = sys::blocking(move || shelf.remember(&track, &lines, true, &source, now)).await;
    done.map_err(|_gone| raised("the thread is gone"))??;
    Ok(())
}

/// `asyncio.to_thread(music.other_lyrics, ...)`.
fn look_for(
    stage: &Rc<RefCell<Stage>>,
    track: &Object,
    tried: &[Vec<Value>],
    doubted: &[Vec<Value>],
) -> tokio::sync::oneshot::Receiver<Result<Others, Stop>> {
    let looked = Looked { track: track.clone(), wrong: tried.to_vec(), doubted: doubted.to_vec() };
    let asked = outside(stage).other_lyrics(stage, looked);
    thread(&threads(stage).0, asked)
}

fn with_lines(mut part: Object, heard: &Object) -> Result<Object, Stop> {
    part.insert("lines".to_owned(), key(heard, "lines")?.clone());
    Ok(part)
}

async fn hearing(stage: &Rc<RefCell<Stage>>, track: &Object, give: &Give) -> Result<(), Stop> {
    let clock = stage.borrow().clock.clone();
    let began = clock.mono();
    let mut words = listed(track.get("lyrics"))?;
    let mut check = match track.get("lyrics_check").filter(|check| value::truthy(check)) {
        Some(check) => check.as_object().ok_or_else(|| raised("AttributeError"))?.clone(),
        None => Map::new(),
    };
    let video = track.get("video").is_some_and(value::truthy);
    let late = track.get("lyrics_late").is_some_and(value::truthy);
    let mut shelved = if video && !late { kept(stage, track).await? } else { None };
    if let Some(found) = shelved.take_if(|_| words.is_empty()) {
        (words, check) = (found.lines, found.check);
    }
    let mut last = Map::new();
    heard_of(stage, track, &words, &check, false, &mut last, Some(give)).await?;
    // her own words, or none yet
    if !video || late {
        let part = ["lines", "match"].into_iter().filter_map(|name| Some((name.to_owned(), last.get(name)?.clone()))).collect();
        give.give(part).await;
        return Ok(());
    }
    let confirmed = check.get("confirmed").is_some_and(value::truthy);
    if rules::confirmed(track, &words, &check, &mut last).map_err(fell)? {
        told(track, &check, &last, clock.mono() - began)?;
        let mut part = with_lines(one("lyrics_check", Value::Object(check.clone())), &last)?;
        if !confirmed {
            part.insert("lyrics".to_owned(), Value::Array(words));
        }
        give.give(part).await;
        return keep(stage, track, &check, &last).await;
    }
    // those with two hands were on the screen already
    let mut none = one("lines", json!([]));
    if confirmed {
        none.insert("lyrics".to_owned(), json!([]));
    }
    give.give(none).await;

    let (mut tried, mut doubted, mut said) = (Vec::new(), Vec::new(), Vec::new());
    // what nobody confirmed: shown all the same if nothing better comes
    let mut unsure: Vec<(Lyrics, Object)> = Vec::new();
    if !words.is_empty() && rules::refused(&check, &last).map_err(fell)? {
        tried.push(words.clone());
    }
    let long = match track.get("duration_ms").filter(|ms| value::truthy(ms)) {
        Some(ms) => value::number(ms).ok_or_else(|| raised("TypeError"))? / 1000.0,
        None => 0.0,
    };
    let end = began + if long == 0.0 { 240.0 } else { long };
    if !words.is_empty() {
        if rules::doubted(&check, &last).map_err(fell)? {
            doubted.push(words.clone());
        }
        said.push(rules::said(&check, &last).map_err(fell)?);
        unsure.push((Lyrics { lines: words.clone(), check }, std::mem::take(&mut last)));
    }
    if let Some(kept) = shelved
        && texts(&kept.lines)? != texts(&words)?
    {
        let mut last = listened(stage, track, &kept).await?;
        if rules::confirmed(track, &kept.lines, &kept.check, &mut last).map_err(fell)? {
            return found(stage, track, kept, last, clock.mono() - began, give).await;
        }
        if rules::refused(&kept.check, &last).map_err(fell)? {
            tried.push(kept.lines.clone());
        }
        if rules::doubted(&kept.check, &last).map_err(fell)? {
            doubted.push(kept.lines.clone());
        }
        said.push(rules::said(&kept.check, &last).map_err(fell)?);
        unsure.push((kept, last));
    }

    // the look-out for other words, set going while the likeliest ones glide
    let mut looking = None;
    // what has been seen does not move, so this is never taken back, only gone beyond
    let best = rules::likeliest(unsure.iter().map(|(words, heard)| (&words.check, heard))).map_err(fell)?;
    if let Some((best, heard)) = best.and_then(|at| unsure.get(at)) {
        looking = Some(look_for(stage, track, &tried, &doubted));
        let mut glided = Map::new();
        // what the ear makes of words nobody confirms when it is to place them all the same
        heard_of(stage, track, &best.lines, &Map::new(), true, &mut glided, None).await?;
        if let Some(lines) = glided.remove("lines").filter(value::truthy) {
            let count = lines.as_array().map_or(0, Vec::len);
            sys::report(format_args!(
                "songs: lyrics {}: nobody confirms them, they glide over the voice: {}, {}, {count} lines in {:.1}s",
                value::str(key(track, "title")?),
                rules::said(&best.check, heard).map_err(fell)?,
                best.check.get("script").map_or_else(|| "?".to_owned(), value::str),
                clock.mono() - began
            ));
            let mut check = best.check.clone();
            check.insert("confirmed".to_owned(), false.into());
            let mut part = one("lyrics", Value::Array(best.lines.clone()));
            part.insert("lyrics_check".to_owned(), Value::Object(check));
            part.insert("lines".to_owned(), lines);
            give.give(part).await;
        }
    }
    for pause in AGAIN_S {
        if clock.mono() + pause > end {
            break;
        }
        let asked = match looking.take() {
            Some(asked) => asked,
            None => {
                clock.sleep(pause).await;
                look_for(stage, track, &tried, &doubted)
            }
        };
        let title = key(track, "title").map(value::str);
        let (others, silent) = match asked.await.map_err(|_gone| raised("the thread is gone")).and_then(|found| found) {
            Ok(found) => found,
            // the song goes on without words
            Err(Stop::Failed(why)) => {
                sys::report(format_args!("songs: no other lyrics for {}: {}", title?, short(&why)));
                (Vec::new(), vec!["all of them"])
            }
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        };
        for other in others.into_iter().take(OTHER_WORDS) {
            let words = lyrics_of(&other)?;
            let mut last = listened(stage, track, &words).await?;
            if rules::confirmed(track, &words.lines, &words.check, &mut last).map_err(fell)? {
                return found(stage, track, words, last, clock.mono() - began, give).await;
            }
            said.push(rules::said(&words.check, &last).map_err(fell)?);
            let refused = rules::refused(&words.check, &last).map_err(fell)?;
            if rules::doubted(&words.check, &last).map_err(fell)? {
                doubted.push(words.lines.clone());
            }
            if refused {
                tried.push(words.lines);
            }
        }
        let asked = if said.is_empty() { "nobody has any".to_owned() } else { said.join("; ") };
        let unanswered = if silent.is_empty() { String::new() } else { format!("; no answer from {}", silent.join(", ")) };
        sys::report(format_args!("songs: no lyrics for {}: {asked}{unanswered}", value::str(key(track, "title")?)));
        if silent.is_empty() {
            break;
        }
    }
    Ok(())
}

fn lyrics_of(found: &Found) -> Result<Lyrics, Stop> {
    let Value::Array(lines) = serde_json::to_value(&found.lines)? else { return Err(raised("TypeError")) };
    let Value::Object(check) = serde_json::to_value(&found.check)? else { return Err(raised("TypeError")) };
    Ok(Lyrics { lines, check })
}

/// Words that were not the song's own are confirmed.
async fn found(stage: &Rc<RefCell<Stage>>, track: &Object, words: Lyrics, heard: Object, took: f64, give: &Give) -> Result<(), Stop> {
    told(track, &words.check, &heard, took)?;
    let mut part = one("lyrics", Value::Array(words.lines));
    part.insert("lyrics_check".to_owned(), Value::Object(words.check.clone()));
    give.give(with_lines(part, &heard)?).await;
    keep(stage, track, &words.check, &heard).await
}

/// What is known of a recording without listening: the lines at the times they came with, and no beat.
pub(crate) fn unheard(track: &Object, known: &[Value]) -> Result<Object, Stop> {
    rules::unheard(track, known).map_err(fell)
}

// ------------------------------------------------------------------ singing

/// A new song: `{"title", "style", "lyrics"}`.
pub(crate) async fn write_song(stage: &Rc<RefCell<Stage>>, wish: String, model: String, cancel: &Cancel) -> Result<Object, Stop> {
    let models = outside(stage).models(stage);
    let asked = thread(&threads(stage).0, async move {
        let user = format!("The person's wish: {wish}");
        models.complete(&model, SONGWRITER, &user, 2500, None, &Cancel::new()).await
    });
    let raw = until(cancel, asked).await?.map_err(|_gone| raised("the thread is gone"))??;
    let reply = REPLY.as_ref().map_err(|why| Stop::from(why.clone()))?.search(&raw)?;
    let (Some(title), Some(style), Some(words)) =
        (reply.as_ref().and_then(|m| m.group(1)), reply.as_ref().and_then(|m| m.group(2)), reply.as_ref().and_then(|m| m.group(3)))
    else {
        return Err(raised("ValueError: no song in the reply"));
    };
    let mut song = one("title", title.into());
    song.insert("style".to_owned(), style.into());
    song.insert("lyrics".to_owned(), text::strip(words).into());
    Ok(song)
}

/// The track of a song that is about to be sung. Its audio is a growing HLS playlist, playable from its first seconds.
pub(crate) fn new_track(stage: &Rc<RefCell<Stage>>, song: &Object) -> Result<Object, Stop> {
    let (songs, token, address, wall) = {
        let stage = stage.borrow();
        (stage.config.songs.clone(), stage.config.token.clone(), stage.config.stage_url.clone(), stage.clock.wall())
    };
    let name = date::strftime_system("%Y%m%d-%H%M%S", wall).map_err(|why| raised(why.py_exception()))?;
    let folder = songs.join(&name);
    fs::create_dir_all(&songs)?;
    fs::create_dir(&folder)?;
    let lines = Value::Array(rules::written_lines(words_of(song, "lyrics")?));
    let title = key(song, "title")?;
    let mut sheet = one("title", title.clone());
    sheet.insert("artist".to_owned(), "벨로디".into());
    sheet.insert("lines".to_owned(), lines.clone());
    let sheet = num::json_dumps(&Value::Object(sheet), false, false, false);
    sys::replace_file_unsynced(&folder.join("lyrics.json"), 0o666, sheet.as_bytes())?;
    let token = fs::read_to_string(token)?;
    let mut track = one("id", format!("velody-{name}").into());
    track.insert("title".to_owned(), title.clone());
    track.insert("artist".to_owned(), "벨로디".into());
    track.insert("duration_ms".to_owned(), 0.into());
    track.insert("lyrics".to_owned(), lines);
    track.insert("url".to_owned(), format!("{address}/songs/{name}/song.m3u8?token={}", text::strip(&token)).into());
    track.insert("path".to_owned(), folder.join("song.m4a").to_string_lossy().into_owned().into());
    Ok(track)
}

/// Cancels a task when it goes (`finally: recording.cancel()`).
struct Ends(Task);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Sings a song and hears it at the same time: yields its measurements like [`hear`], first of its beginning, then of ever
/// more of it. The singer is about five times faster than the song, so it can be played long before it is finished.
/// `track` is the one the caller holds: its length is written into it when all is sung.
pub(crate) fn sing(stage: &Rc<RefCell<Stage>>, song: Object, track: Rc<RefCell<Object>>) -> Gen {
    let stage = Rc::clone(stage);
    Gen::new(|give| async move { singing(&stage, song, track, &give).await })
}

async fn singing(stage: &Rc<RefCell<Stage>>, song: Object, track: Rc<RefCell<Object>>, give: &Give) -> Result<(), Stop> {
    let (known, wav, title) = {
        let track = track.borrow();
        let lines = key(&track, "lyrics")?.as_array().ok_or_else(|| raised("TypeError"))?;
        let known = texts(lines)?.into_iter().map(|words| Value::Object(one("text", words.clone()))).collect::<Vec<_>>();
        let wav = Path::new(words_of(&track, "path")?).with_extension("wav").to_string_lossy().into_owned();
        (known, wav, song.get("title").map_or_else(String::new, value::str))
    };
    let seconds = Rc::new(Cell::new(0.0_f64));
    let grown = Queue::<()>::bounded(1);
    let over = Rc::new(RefCell::new(Ok(())));
    let recording = {
        let (stage, track, seconds, grown, over) =
            (Rc::clone(stage), Rc::clone(&track), Rc::clone(&seconds), grown.clone(), Rc::clone(&over));
        let tasks = threads(&stage);
        tasks.0.spawn("record", |cancel| async move {
            let sung = record(&stage, &song, &track, &seconds, &grown, &cancel).await;
            *over.borrow_mut() = sung;
            Ok(())
        })
    };
    let recording = Ends(recording);
    let never = Cancel::new();
    let mut heard = 0.0_f64;
    while !recording.0.is_done() {
        while grown.try_get().is_some() {}
        tokio::select! {
            biased;
            () = recording.0.done() => {}
            () = grown.get() => {}
        }
        if recording.0.is_done() || seconds.get() < FIRST_HEARING_S.max(2.0 * heard) {
            continue;
        }
        heard = seconds.get();
        let mut question = one("audio", wav.clone().into());
        question.insert("lines".to_owned(), Value::Array(known.clone()));
        for (name, on) in [("partial", true), ("transcribe", true), ("agreed", false), ("settle", false)] {
            question.insert(name.to_owned(), on.into());
        }
        let mut whole = Map::new();
        let lost = match ear(stage).ask("lines", PATIENCE_S, question, &never).await {
            Ok(mut asking) => loop {
                match asking.next(&never).await {
                    Ok(Some(part)) => whole.extend(part),
                    Ok(None) => break None,
                    Err(why) => break Some(why),
                }
            },
            Err(why) => Some(why),
        };
        if let Some(why) = lost {
            let Stop::Failed(why) = why else { return Err(why) };
            // then it begins when all of it is sung
            sys::report(format_args!("songs: {title} could not be heard yet: {}", short(&why)));
            continue;
        }
        // the last seconds may cut a line in two
        let duration = key(&whole, "beats")?.get("duration").and_then(value::number).ok_or_else(|| raised("KeyError"))?;
        let mut before = Vec::new();
        for line in key(&whole, "lines")?.as_array().ok_or_else(|| raised("TypeError"))? {
            if line.get("end").and_then(value::number).ok_or_else(|| raised("KeyError"))? < duration - 1.5 {
                before.push(line.clone());
            }
        }
        whole.insert("partial".to_owned(), true.into());
        whole.insert("lines".to_owned(), Value::Array(before));
        give.give(whole).await;
    }
    recording.0.done().await;
    std::mem::replace(&mut *over.borrow_mut(), Ok(()))?;
    let mut whole = Map::new();
    let full = track.borrow().clone();
    let mut parts = hear(stage, full);
    while let Some(part) = parts.next().await? {
        whole.extend(part);
    }
    give.give(whole).await;
    Ok(())
}

/// Asks the singer; the request goes on when whoever waits for it is gone, as the Python's thread does.
async fn asked(stage: &Rc<RefCell<Stage>>, path: String, body: Option<Value>, cancel: &Cancel) -> Result<Answered, Stop> {
    let url = format!("{}{path}", stage.borrow().config.singer_url);
    let answer = thread(&threads(stage).0, outside(stage).singer(url, body));
    until(cancel, answer).await?.map_err(|_gone| raised("the thread is gone"))?
}

fn said_by_singer(answer: Answered) -> Result<Value, Stop> {
    match answer {
        Answered::Json(said) => Ok(said),
        Answered::Bytes(_) => Err(raised("TypeError")),
    }
}

fn field<'a>(of: &'a Value, name: &str) -> Result<&'a Value, Stop> {
    of.as_object().ok_or_else(|| raised("TypeError"))?.get(name).ok_or_else(|| raised("KeyError"))
}

fn number(of: &Value) -> Result<f64, Stop> {
    value::number(of).ok_or_else(|| raised("TypeError"))
}

/// Sings into the track's folder; `seconds` says how many can be heard already.
async fn record(
    stage: &Rc<RefCell<Stage>>,
    song: &Object,
    track: &Rc<RefCell<Object>>,
    seconds: &Cell<f64>,
    grown: &Queue<()>,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let folder = Path::new(words_of(&track.borrow(), "path")?).parent().map(Path::to_path_buf).unwrap_or_default();
    let clock = stage.borrow().clock.clone();
    let began = clock.mono();
    let mut wanted = one("caption", key(song, "style")?.clone());
    wanted.insert("lyrics".to_owned(), key(song, "lyrics")?.clone());
    for (name, on) in [("music", true), ("abc", false), ("streaming", true)] {
        wanted.insert(name.to_owned(), on.into());
    }
    let session = said_by_singer(asked(stage, String::new(), Some(Value::Object(wanted)), cancel).await?)?;
    let session = value::str(field(&session, "id")?);
    let mut tape = outside(stage).tape(taping(&folder))?;
    let mut status = Value::from("running");
    let sung = async {
        let (mut done, mut seen) = (Value::from(0), Value::from(0));
        while status != "complete" && status != "stopped" {
            let path = format!("/{session}/events?since={}&progress=1", value::str(&seen));
            let mut answer = said_by_singer(asked(stage, path, None, cancel).await?)?;
            let Some(Value::Array(events)) = answer.get_mut("events").map(Value::take) else { return Err(raised("KeyError")) };
            for event in &events {
                let seq = field(event, "seq")?;
                if number(seq)? > number(&seen)? {
                    seen = seq.clone();
                }
                if field(event, "event")? == "status" {
                    status = field(event, "status")?.clone();
                }
                if status == "failed" || status == "error" {
                    return Err(raised("RuntimeError: the singer failed"));
                }
                if field(event, "event")? == "audio" && number(field(event, "end")?)? > number(&done)? {
                    let end = field(event, "end")?;
                    let path = format!("/{session}/pcm?start={}&end={}&mix=preview", value::str(&done), value::str(end));
                    let Answered::Bytes(pcm) = asked(stage, path, None, cancel).await? else { return Err(raised("TypeError")) };
                    until(cancel, tape.write(pcm)).await??;
                    done = end.clone();
                    seconds.set(number(&done)? / RATE);
                    grown.put((), WhenFull::Refuse);
                }
            }
            until(cancel, clock.sleep(0.15)).await?;
        }
        until(cancel, tape.finish()).await??;
        sys::rename_file(&folder.join("whole.m4a"), &folder.join("song.m4a"))?;
        fs::remove_file(folder.join("song.wav"))?;
        let long = number(&done)? / RATE;
        let long_ms = num::round(long * 1000.0).map_err(|_nan| raised("ValueError"))?;
        let long_ms = i64::try_from(long_ms).map_err(|_beyond| raised("OverflowError"))?;
        track.borrow_mut().insert("duration_ms".to_owned(), long_ms.into());
        let title = key(song, "title").map(value::str)?;
        sys::report(format_args!("songs: sang {title}, {long:.0}s long, in {:.1}s", clock.mono() - began));
        Ok(())
    }
    .await;
    drop(tape);
    if status == "running" {
        // What she can do without (`spared`, often).
        let path = format!("/{session}/stop");
        if let Err(Stop::Failed(why)) = asked(stage, path, Some(json!({})), &Cancel::new()).await {
            sys::report(format_args!("spared: went on without telling the singer to stop: {why}"));
        }
    }
    sung
}

/// The ffmpeg that writes down what is sung: the playlist that is heard at once, the file that stays, and the wave that the
/// ear listens to.
fn taping(folder: &Path) -> CommandSpec {
    let words = |said: &'static str| said.split(' ').map(OsString::from);
    let at = |name| folder.join(name).into_os_string();
    let mut argv: Vec<OsString> = words("ffmpeg -loglevel error -y -f f32le -ar 48000 -ac 2 -i - -c:a aac -b:a 224k -f hls -hls_time 3 -hls_playlist_type event -hls_flags temp_file -hls_segment_filename").collect();
    argv.extend([at("part%03d.ts"), at("song.m3u8")]);
    argv.extend(words("-c:a aac -b:a 224k -movflags +faststart"));
    argv.push(at("whole.m4a"));
    argv.extend(words("-c:a pcm_s16le -flush_packets 1"));
    argv.push(at("song.wav"));
    CommandSpec { argv, program_label: Some("ffmpeg"), ..CommandSpec::default() }
}

#[cfg(test)]
mod process_tests {
    use super::*;
    use std::time::Duration;
    use tokio::task::LocalSet;

    const MEASURE: &str = r#"#!/usr/bin/python3
import json, os, pathlib, sys
root = pathlib.Path(__file__).parent
name = pathlib.Path(__file__).stem
if name == 'velody-eyes':
    assert sys.argv[1:] == ['palate']
    name = 'native'
if name != 'align':
    print(json.dumps({'ready':True}), flush=True)
for row in sys.stdin:
    request = json.loads(row)
    with (root / name).open('a') as log:
        print(json.dumps([os.getpid(), request, os.getenv('CUDA_VISIBLE_DEVICES'), os.getenv('TORCH_HOME')]), file=log)
    key = request['id']
    if request['audio'] == 'lost' and request.get('part') is None:
        print(json.dumps({'id':key, 'error':'no more measurements'}), flush=True)
    elif name == 'align':
        print(json.dumps({'id':key+1, 'error':'another song'}), flush=True)
        print(json.dumps({'id':key, 'beats':{'tempo':80}}), flush=True)
        print(json.dumps({'id':key, 'lines':[{'text':'example','t':0.25}], 'match':0.8,'took':0.1}), flush=True)
    else:
        steps = {k:[0.6] for k in ['valence','arousal','dance','voice','female','acoustic','electronic']}
        print(json.dumps({'id':key, 'took':0.1, 'styles':{}, 'genre':{'kpop':1}, 'steps':steps, 'words':{'sunny':0.8}, 'every':2.048}), flush=True)
"#;

    fn listener_trace(file: PathBuf) -> Vec<Value> {
        fs::read_to_string(file)
            .expect("listener trace")
            .lines()
            .map(|line| serde_json::from_str(line).expect("listener request"))
            .collect()
    }

    async fn measured(stage: &Rc<RefCell<Stage>>, audio: &str) -> Object {
        let track =
            Object::from_iter([("path".into(), json!(audio)), ("duration_ms".into(), json!(35000)), ("title".into(), json!("Test"))]);
        let mut heard = Object::new();
        let words = [json!({"text":"example", "t_ms":250})];
        heard_of(stage, &track, &words, &one("confirmed", true.into()), false, &mut heard, None).await.expect("a result or fallback");
        let cancel = Cancel::new();
        let mut taste =
            crate::direction::taste_of(stage, Box::new(move || track.clone()), Box::pin(async { Object::new() }), None, &cancel);
        let first = taste.recv().await.expect("preview").expect("valid preview");
        assert_eq!(first.get("from"), Some(&json!("part")));
        assert_eq!(first.get("mood").and_then(|mood| mood.get("words")), Some(&json!(["sunny"])));
        if audio != "lost" {
            let full = taste.recv().await.expect("whole song").expect("valid measurement");
            assert_eq!(full.get("from"), Some(&json!("whole")));
        }
        assert!(taste.recv().await.is_none());
        heard
    }

    #[tokio::test]
    async fn a_play_reuses_the_listeners_until_the_stage_ends() -> Result<(), Box<dyn std::error::Error>> {
        play(false).await
    }

    #[tokio::test]
    async fn the_native_palate_stays_resident_and_never_retries_through_python() -> Result<(), Box<dyn std::error::Error>> {
        play(true).await
    }

    async fn play(native: bool) -> Result<(), Box<dyn std::error::Error>> {
        let room = tempfile::tempdir()?;
        let root = room.path();
        let mut config = crate::Config::at(root)?;
        config.scripts = root.to_owned();
        config.native_palate = native.then(|| root.join("velody-eyes"));
        for (folder, script) in [("ear", "align.py"), ("palate", "palate.py")] {
            let bin = config.share.join(folder).join("venv/bin");
            fs::create_dir_all(&bin)?;
            std::os::unix::fs::symlink("/usr/bin/python3", bin.join("python"))?;
            sys::replace_file(&root.join(script), 0o600, MEASURE.as_bytes())?;
        }
        let weights = config.share.join("ear/weights");
        let stage = Rc::new(RefCell::new(Stage::new(Arc::new(config), Clock::system())));
        let exercise = async {
            if native {
                // The incumbent would answer. A missing worker must not silently switch the stage back to it.
                let track = Box::new(|| one("path", "missing".into()));
                let mut taste = crate::direction::taste_of(&stage, track, Box::pin(async { Object::new() }), None, &Cancel::new());
                assert!(taste.recv().await.is_none(), "a missing native worker must not yield a Python measurement");
            }
            sys::replace_file(&root.join("velody-eyes"), 0o700, MEASURE.as_bytes()).expect("install the fixture worker");
            let heard = measured(&stage, "sample").await;
            assert_eq!(heard.get("beats"), Some(&json!({"tempo":80})));
            assert_eq!(heard.get("lines"), Some(&json!([{"text":"example","t":0.25}])));
            let fallback = measured(&stage, "lost").await;
            assert_eq!(fallback.get("beats").and_then(|value| value.get("tempo")), Some(&json!(0)));
            assert_eq!(fallback.get("lines").and_then(|value| value.pointer("/0/text")), Some(&json!("example")));
        };
        let local = LocalSet::new();
        tokio::time::timeout(Duration::from_secs(8), local.run_until(exercise)).await?;
        let ear = listener_trace(root.join("align"));
        let (used, idle) = if native { ("native", "palate") } else { ("palate", "native") };
        assert!(!root.join(idle).exists(), "the unselected palate received a request");
        let palate = listener_trace(root.join(used));
        let [first, second] = ear.as_slice() else { return Err("expected two recordings".into()) };
        assert_eq!(first.get(0), second.get(0));
        assert_eq!(
            first.get(1),
            Some(
                &json!({"id":0,"audio":"sample","lines":[{"text":"example","t":0.25}],"partial":false,"transcribe":true,"agreed":true,"settle":false})
            )
        );
        assert_eq!(first.get(2), Some(&json!("0")));
        assert_eq!(first.get(3), Some(&json!(weights)));
        assert_eq!(palate.len(), 4);
        let taste = palate.first().ok_or("no preview")?;
        for (n, row) in palate.iter().enumerate() {
            let audio = if n < 2 { "sample" } else { "lost" };
            let part = (n % 2 == 0).then(|| json!([6.0, 15]));
            assert_eq!(row.get(0), taste.get(0));
            assert_eq!(row.get(1), Some(&json!({"id":n,"audio":audio,"part":part})));
        }
        drop(stage);
        drop(local);
        for record in [first, taste] {
            let pid = record.get(0).and_then(Value::as_u64).ok_or("listener pid")?;
            let proc = PathBuf::from(format!("/proc/{pid}"));
            tokio::time::timeout(Duration::from_secs(3), async {
                while proc.exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await?;
        }
        Ok(())
    }

    /// Answers every question in two parts; `die` ends it and `hang` is never answered.
    const LISTENER: &str = r#"while IFS= read -r line; do
  case "$line" in
    *die*) exit 0 ;;
    *hang*) continue ;;
  esac
  id=${line#*\"id\": }; id=${id%%,*}
  printf '{"id": %s, "beats": 1}\n{"id": %s, "lines": []}\n' "$id" "$id"
done
"#;

    async fn answer(resident: &Resident, patience: f64, audio: &str) -> Result<Vec<Value>, String> {
        let cancel = Cancel::new();
        let told = |why: Stop| match why {
            Stop::Failed(why) => why.to_string(),
            Stop::Cancelled => "cancelled".to_owned(),
        };
        let mut asking = resident.ask("lines", patience, one("audio", audio.into()), &cancel).await.map_err(told)?;
        let mut parts = Vec::new();
        while let Some(part) = asking.next(&cancel).await.map_err(told)? {
            parts.push(Value::Object(part));
        }
        Ok(parts)
    }

    #[test]
    fn a_resident_process_answers_each_question_and_says_when_it_is_gone() {
        let home = tempfile::tempdir().expect("a folder");
        let script = home.path().join("listener.sh");
        sys::replace_file_unsynced(&script, 0o600, LISTENER.as_bytes()).expect("a script");
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        LocalSet::new().block_on(&runtime, async {
            let resident = Resident::new("/bin/sh".into(), script, Vec::new(), Clock::system());
            for id in 0..2 {
                let parts = answer(&resident, 20.0, "a.wav").await;
                assert_eq!(parts, Ok(vec![json!({"id": id, "beats": 1}), json!({"id": id, "lines": []})]));
            }
            let hung = answer(&resident, 0.2, "hang").await;
            assert!(hung.is_err_and(|why| why.contains("TimeoutError")));
            assert_eq!(answer(&resident, 20.0, "die").await, Err("the listener is gone".to_owned()));
        });
    }
}
