//! G15, songs made ready (`actions.py`): `stop_music`, `silence`, `curate`, `album`, `_which_album`, `_recordings`,
//! `_search`, `_likely`, `_fetch_early`, `_read_picks`, `_uploads`, `_found`, `_fill`, `_all_found`,
//! `_forget_unfound`, `sound`, `ready`, `_prepare`, `_look_for_words`, `_with_recording`, `_at_hand`, `_perform`,
//! `_stage_ahead`, `_forget_unplayed`, `with_words`, `get_ready`. Needs G8, O9 and O10.
//!
//! What Python runs with `asyncio.to_thread` is a task of its own here (`started`): whoever waits for it may leave,
//! the search or the download goes on.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use futures_util::StreamExt as _;
use serde_json::{Map, Value, json};
use velody_logic::actions::songs as rules;
use velody_logic::answer::talk;
use velody_logic::music::pick::AlbumSong;
use velody_logic::music::search;
use velody_logic::protocol::msg;
use velody_logic::py::{num, text, value};
use velody_logic::roles::{JSON_HINT, extract_json_object};
use velody_out::music::fetch::MusicError;
use velody_serve::{Cancel, Cancelled, Queue, Stop, Task, WhenFull};

use crate::actions::{ActionsRef, Command, Lyrics, SongReady, dev, phones, play};
use crate::answer::{TurnRef, mind};
use crate::device::{Song, Track};
use crate::gateway::Core;
use crate::passed::{Named, Picked, SongError};
use crate::phone::PhoneRef;
use crate::promise::Promise;
use crate::shared::HANDED_S;
use crate::spawn::{self, Tasks};
use crate::{handover, line, log};

const LOG: &str = "velody.actions";
/// How long the staging of a song waits for its lyrics; the sound never does.
const LYRICS_WAIT_S: f64 = 6.5;
/// Songs of an album that are looked for side by side, the first ones first.
const ALBUM_SEARCHES: usize = 4;
/// A list of songs is not longer than this.
const MOST_SONGS: usize = 12;

/// An upload as the search of YouTube tells it.
type Upload = search::Track;
/// What a task that goes on when nobody waits has made: taken once by the one who does.
type Made<T> = Rc<Promise<RefCell<Option<T>>>>;

/// Why a song could not be had, as all who wait for it hear it.
#[derive(Clone, Debug)]
pub enum Why {
    SignIn {
        why: String,
        signed: bool,
    },
    /// `MusicError`.
    Music(String),
    /// What Python's `except MusicError` lets through.
    Other(String),
    /// The task that made it ready was cancelled by one who waited for it, and so is everybody else who waits.
    Cancelled,
}

impl From<MusicError> for Why {
    fn from(error: MusicError) -> Self {
        match error {
            MusicError::SignIn { why, signed } => Self::SignIn { why, signed },
            MusicError::Failed(why) => Self::Music(why),
            other @ (MusicError::InvalidId(_) | MusicError::File(_) | MusicError::Net(_) | MusicError::Unread) => {
                Self::Other(other.to_string())
            }
        }
    }
}

impl Why {
    fn error(&self) -> SongError {
        match self {
            Self::SignIn { why, signed } => SongError::SignIn { why: why.clone(), signed: *signed },
            Self::Music(why) => SongError::Music(why.clone()),
            Self::Other(why) => SongError::Stop(Stop::Failed(why.clone().into())),
            Self::Cancelled => SongError::Stop(Stop::Cancelled),
        }
    }
}

/// What the exception says, for the log.
#[must_use]
pub fn said(error: &SongError) -> String {
    match error {
        SongError::SignIn { why, .. } | SongError::Music(why) => why.clone(),
        SongError::Stop(Stop::Failed(why)) => why.to_string(),
        SongError::Stop(Stop::Cancelled) => String::new(),
    }
}

/// A recording as it is being fetched.
pub type Sound = Rc<Promise<Result<PathBuf, Why>>>;

/// `_ready[track]`: the song made ready, and the task that does it (none for one that is ready from the start).
#[derive(Default)]
pub struct Readying {
    pub task: OnceCell<Task>,
    pub made: Promise<Result<Song, Why>>,
}

impl Readying {
    /// A future that is done already.
    #[must_use]
    pub fn done(song: Song) -> SongReady {
        let readying = Self::default();
        readying.made.set(Ok(song));
        Rc::new(readying)
    }
}

/// The lyrics of a song as they are being looked for. `late` is done when they come, before anybody who waits for
/// them goes on.
#[derive(Default)]
pub struct Words {
    pub found: Promise<Option<Value>>,
    late: RefCell<Vec<Late>>,
}

type Late = Box<dyn FnOnce(Option<&Value>)>;

impl Words {
    fn come(&self, found: Option<Value>) {
        self.found.set(found);
        let late = std::mem::take(&mut *self.late.borrow_mut());
        for late in late {
            late(self.found.get().and_then(Option::as_ref));
        }
    }
}

/// Of `Actions`, what only this slice reads and writes.
#[derive(Default)]
pub struct State {
    /// What is being fetched, by track.
    pub sounds: HashMap<String, Sound>,
    /// The lyrics that are still looked for, by track.
    pub words: HashMap<String, Lyrics>,
    /// Searches for the songs that follow a named one.
    pub filling: Vec<Task>,
}

fn core_of(actions: &ActionsRef) -> Rc<Core> {
    Rc::clone(&actions.borrow().core)
}

fn background(actions: &ActionsRef) -> Rc<Tasks> {
    Rc::clone(&actions.borrow().background)
}

fn stopped(cancelled: Cancelled) -> SongError {
    SongError::Stop(cancelled.into())
}

fn missing(what: &str) -> Stop {
    Stop::Failed(format!("a song without {what}").into())
}

fn wrong(why: impl std::fmt::Display) -> Stop {
    Stop::Failed(why.to_string().into())
}

/// `track["id"]`
pub(crate) fn id_of(track: &Song) -> Result<String, Stop> {
    track.borrow().get("id").map(value::str).ok_or_else(|| missing("id"))
}

pub(crate) fn has_id(track: &Song) -> bool {
    track.borrow().contains_key("id")
}

fn song(track: Track) -> Song {
    Rc::new(RefCell::new(track))
}

/// The place in a list of a song that is still being looked for.
fn place() -> Song {
    song(Map::from_iter([("title".to_owned(), "".into()), ("artist".to_owned(), "".into())]))
}

/// The upload as the dict that goes to the phone and the stage.
fn track_of(upload: &Upload) -> Result<Track, Stop> {
    let Value::Object(track) = serde_json::to_value(upload)? else { return Err(missing("its fields")) };
    Ok(track)
}

/// Starts `work` in a task that goes on when nobody waits for it.
fn started<T: 'static>(actions: &ActionsRef, work: impl Future<Output = T> + 'static) -> Made<T> {
    let made: Made<T> = Rc::default();
    let put = Rc::clone(&made);
    background(actions).spawn("music", move |_| async move {
        put.set(RefCell::new(Some(work.await)));
        Ok(())
    });
    made
}

async fn taken<T>(made: &Made<T>) -> Result<T, Cancelled> {
    let never = Cancel::new();
    let value = spawn::wait(made.wait(&never)).await??;
    value.borrow_mut().take().ok_or(Cancelled)
}

/// `_search`, begun now: what YouTube finds, nothing when it cannot be asked.
fn search_beside(actions: &ActionsRef, words: String, limit: usize) -> Made<Vec<Upload>> {
    let songs = Arc::clone(&core_of(actions).songs);
    started(actions, async move {
        songs.search(&words, limit).await.unwrap_or_else(|why| {
            tracing::warn!(target: LOG, "a search for songs failed: {why}");
            Vec::new()
        })
    })
}

/// Stops the music on the phone.
///
/// # Errors
/// What sending it raises.
pub async fn stop_music(actions: &ActionsRef, phone: &PhoneRef) -> Result<(), Stop> {
    silence(actions, phone, true)?;
    let stop: Command = Rc::new(|phone| {
        Box::pin(async move {
            let payload = msg("music", [("action", json!("stop")), ("track", Value::Null), ("tracks", json!([]))]);
            line::send_json(&phone, payload).await
        })
    });
    phones::hand(actions, phone, stop, HANDED_S, "stop").await
}

/// He is done with this playlist: nothing of it may start or be staged any more.
///
/// # Errors
/// When that the playlist is gone cannot be written down.
pub fn silence(actions: &ActionsRef, phone: &PhoneRef, invalidate: bool) -> Result<(), Stop> {
    if invalidate {
        let device = phone.borrow().device.clone();
        phones::invalidate(actions, &device, false);
    }
    {
        let phone = phone.borrow();
        let mut context = phone.context.borrow_mut();
        context.music_request = context.music_request.saturating_add(1);
        context.playlist = None;
        context.songs_found = None;
        context.now_playing = None;
    }
    let kept = {
        let mut actions = actions.borrow_mut();
        actions.playlist = actions.playlist.saturating_add(1);
        actions.state.shift_remove("playlist")
    };
    if kept.is_some_and(|kept| !kept.is_null()) {
        {
            let held = actions.borrow();
            phones::save_state(&held, &held.state)?;
        }
    }
    forget_unplayed(actions, &HashSet::new());
    play::clear_stage(actions, phone, false, false);
    Ok(())
}

/// What a pick of the model may name, told by his own words.
struct Naming {
    words: String,
    query: String,
    /// The talk before these words, as `_norm` has it.
    talk: String,
}

impl Naming {
    /// Whether his own words may name what he wants to hear, or point at the song they have just talked about
    /// ("노래로 틀어 줘").
    fn names(&self, core: &Core, title: &Value) -> Result<bool, Stop> {
        let patterns = &core.patterns.actions;
        if !rules::any_song(patterns, &self.words)? {
            return Ok(true);
        }
        if rules::any_song(patterns, &self.query)? {
            return Ok(false);
        }
        let title = title.as_str().ok_or_else(|| missing("a title that is text"))?;
        Ok(self.talk.contains(&patterns.norm(&rules::bare(patterns, title)?)?))
    }
}

/// One thing the reading of the pick has to tell: a song as soon as it is written, with the search for its uploads,
/// and at the end all of it without one. `head`: what stands before the songs.
struct Pick {
    head: Rc<Value>,
    /// Title, artist, and the uploads among which it is.
    song: Option<(String, String, Uploads)>,
}

/// `_uploads` under way.
type Uploads = Made<Result<Vec<Upload>, String>>;

/// The one that is probably meant, and all that have a song as it is on the record; many wait for it.
type Likely = Rc<Promise<Result<Rc<(Option<Upload>, Vec<Upload>)>, String>>>;

/// Real songs for a wish, picked as a DJ does.
///
/// Returns what to look up first, whether the boss named what he wants to hear (`Either` when he named one song and
/// it may be the first or the second), and the songs. A chart or list from the conversation is played as it is, in its
/// order and length; one the conversation has not covered yet has to be looked up. Otherwise his taste and recent
/// plays steer the pick, so that every request sounds a little different. `alone`: of a song he named only that one.
///
/// # Errors
/// What searching raises.
pub async fn curate(
    actions: &ActionsRef,
    phone: &PhoneRef,
    query: &str,
    text: &str,
    declined: &[Song],
    count: usize,
    alone: bool,
) -> Result<Picked, SongError> {
    let core = core_of(actions);
    let played = heard_lately(actions, declined).map_err(SongError::Stop)?;
    let taste = core
        .deps
        .memory
        .as_ref()
        .and_then(|memory| log::spared("her memory of his taste", false, memory.card_context(400, true)))
        .unwrap_or_default();
    // His own words are asked for first, as in Python, where the other search is only begun then.
    let plain = search_beside(actions, query.to_owned(), 8);
    let worded = search_beside(actions, format!("{query} 가사"), 8);
    let mut hits = taken(&plain).await.map_err(stopped)?;
    let name = rules::without_verb(&core.patterns.actions, query).map_err(|why| SongError::Stop(wrong(why)))?;
    // one word may be a thing as well: "키노트" brings talks about a program, and is a choir
    if !name.is_empty() && !name.contains(' ') && !any_sung(&hits).map_err(SongError::Stop)? {
        let mut more = taken(&search_beside(actions, format!("{name} 음악"), 8)).await.map_err(stopped)?;
        more.append(&mut hits);
        hits = more;
    }
    let hits = Rc::new(hits);
    let likely = likely_of(actions, Rc::clone(&hits), worded);
    let wish = Wish { query, text, count };
    let (prompt, naming) = asked_of_the_model(actions, phone, &wish, &hits, &taste, &played)?;
    // it has no bound today
    let picks = Queue::unbounded();
    let reading = {
        let (actions, picks) = (Rc::clone(actions), picks.clone());
        let tasks = background(&actions);
        tasks.spawn("music curation", move |_| read_picks(actions, prompt, naming, likely, picks))
    };
    let research = phone.borrow().context.borrow().research.clone();
    let found = Picks { queue: picks, research, heard: hits, seen: HashSet::new(), first: true };
    let mut reading = Some(reading);
    let chosen = choose(actions, found, text, count, alone, &mut reading).await;
    // `finally`
    if let Some(reading) = reading {
        reading.cancel();
    }
    chosen
}

fn heard_lately(actions: &ActionsRef, declined: &[Song]) -> Result<String, Stop> {
    let named = |track: &Map<String, Value>| -> Result<String, Stop> {
        let artist = track.get("artist").ok_or_else(|| missing("artist"))?;
        let title = track.get("title").ok_or_else(|| missing("title"))?;
        Ok(format!("{} - {}", value::str(artist), value::str(title)))
    };
    let mut played = Vec::new();
    {
        let actions = actions.borrow();
        let kept = actions.state.get("played").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        for track in kept.iter().skip(kept.len().saturating_sub(30)) {
            played.push(named(track.as_object().ok_or_else(|| missing("fields"))?)?);
        }
    }
    for track in declined {
        played.push(named(&track.borrow())?);
    }
    Ok(played.join(", "))
}

fn any_sung(hits: &[Upload]) -> Result<bool, Stop> {
    for hit in hits {
        if sung(hit)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn sung(hit: &Upload) -> Result<bool, Stop> {
    search::sung(&hit.title, &hit.artist, hit.duration_ms as f64).map_err(wrong)
}

/// `_likely`, begun now: the one that is probably meant, which is fetched while the model still picks, and all that
/// have a song as it is on the record. Of 19 requests of 2026-12-23 seven had one that came first both ways, and six
/// times it was the song.
fn likely_of(actions: &ActionsRef, hits: Rc<Vec<Upload>>, worded: Made<Vec<Upload>>) -> Likely {
    let likely: Likely = Rc::default();
    let (put, at_work) = (Rc::clone(&likely), Rc::clone(actions));
    background(actions).spawn("likely song", move |_| async move {
        let worded = taken(&worded).await?;
        put.set(match both_ways(&at_work, &hits, &worded) {
            Ok(found) => Ok(Rc::new(found)),
            Err(Stop::Failed(why)) => Err(why.to_string()),
            Err(Stop::Cancelled) => Err(String::new()),
        });
        Ok(())
    });
    likely
}

fn both_ways(actions: &ActionsRef, hits: &[Upload], worded: &[Upload]) -> Result<(Option<Upload>, Vec<Upload>), Stop> {
    let mut all = Vec::new();
    for hit in hits {
        if sung(hit)? {
            all.push(hit.clone());
        }
    }
    let seconds = all.len();
    for hit in worded {
        if sung(hit)? {
            all.push(hit.clone());
        }
    }
    // the first of either search
    let first = all.first().filter(|_| seconds > 0);
    let likely = first.filter(|first| all.get(seconds).is_some_and(|second| second.id == first.id)).cloned();
    if let Some(likely) = &likely {
        fetch_early(actions, likely.id.clone());
    }
    // his own words first: with "가사" another version may stand before the song
    Ok((likely, all))
}

/// `_fetch_early`: fetched once his sentence is over.
fn fetch_early(actions: &ActionsRef, track_id: String) {
    let at_work = Rc::clone(actions);
    background(actions).spawn("early fetch", move |_| async move {
        let never = Cancel::new();
        spawn::wait(handover::sentence_over(&never)).await??;
        sound(&at_work, &track_id);
        Ok(())
    });
}

/// A wish for songs: in short, in his words, and how many.
struct Wish<'a> {
    query: &'a str,
    text: &'a str,
    count: usize,
}

/// What the model is asked for the songs of a wish, and what its picks are held against.
fn asked_of_the_model(
    actions: &ActionsRef,
    phone: &PhoneRef,
    wish: &Wish<'_>,
    hits: &[Upload],
    taste: &str,
    played: &str,
) -> Result<(String, Naming), SongError> {
    let Wish { query, text, count } = *wish;
    let core = core_of(actions);
    let heard: Vec<String> = hits.iter().map(|hit| format!("- {} ({})", hit.title, hit.artist)).collect();
    let heard = if heard.is_empty() { "(none)".to_owned() } else { heard.join("\n") };
    let mut turns = last_lines(&core, phone, 10);
    let mut found = phone.borrow().context.borrow().research.clone();
    if dev::confides(actions, phone) {
        // what is chosen here is searched for on YouTube
        turns.retain(|(who, _)| who == "user");
        found.clear();
    }
    let found = if found.is_empty() { "(none)".to_owned() } else { text::slice_chars(&found, None, Some(4000)) };
    let taste = if taste.is_empty() { "nothing yet" } else { taste };
    let played = if played.is_empty() { "nothing" } else { played };
    let more = count.saturating_add(2);
    let history = talk::history(&core.phrases, &turns, 0);
    let prompt = format!(
        "He asked for music: \"{text}\" (in short: {query}).\n\
         Recent talk:\n{history}\n\
         Last facts found (in full):\n{found}\n\
         Videos YouTube found for the same words:\n{heard}\n\
         His words come from speech recognition, so a singer or song may be misspelled ('리셋느' is '리센느'): find the singer or song \
         he named among the videos above and write its right name. When nobody knows a song of the name that was heard, the song that most of the videos \
         are of is the one he meant, however different its name is written.\n\
         either: true when he named a song and no singer, and two well-known songs by different singers have that name or sound like it \
         ('헬로': Hello by Adele, Hello by 허각), and neither the talk nor what you know about him tells which; then write these two first. \
         False when nearly everybody who says it means the same one, and when it is one song sung by several.\n\
         If his words name no song but the talk is about one ('노래로 틀어 줘', '그거 틀어 줘'), he means that song: it is named, and comes first.\n\
         If he means a chart or list from the talk or the facts ('아까 그 차트', '1위부터 10위까지', '탑텐'), choose nothing new: write \
         those songs in that order, as many as he said. If he names a chart or ranking that is in neither, leave songs empty and write \
         in need_list one Korean sentence asking for that list ('지금 멜론 차트 1위부터 10위까지 알려 줘').\n\
         What you know about him: {taste}\n\
         Heard lately or not liked (do not repeat): {played}\n\
         If he named a song, put it first and go on with songs that fit. If he named a singer, choose songs of that singer. \
         For a mood choose {more} songs that really exist, by different singers, not the same choice as last time. \
         Write the original title and the original singer exactly. count: how many songs to play (the length of a list, else \
         {count}). named: true if he named a song, singer, chart or list, false if only a mood or genre.\n\
         Only one JSON object, without spaces between its parts: {{\"need_list\":\"\",\"named\":false,\"either\":false,\"count\":6,\"songs\":[{{\"title\":\"...\",\"artist\":\"...\"}}]}}"
    );
    let before: Vec<&str> = turns.iter().take(turns.len().saturating_sub(1)).map(|(_, line)| line.text.as_str()).collect();
    let talk = core.patterns.actions.norm(&before.join(" ")).map_err(|why| SongError::Stop(wrong(why)))?;
    Ok((prompt, Naming { words: text.to_owned(), query: query.to_owned(), talk }))
}

/// The last `most` lines of the conversation, as the rules read them.
fn last_lines(core: &Core, phone: &PhoneRef, most: usize) -> Vec<(String, velody_logic::answer::Line)> {
    let phone = phone.borrow();
    let from = phone.transcript.len().saturating_sub(most);
    phone.transcript.iter().skip(from).map(|line| line.for_mind(&core.phrases)).collect()
}

/// `_read_picks`: every song is told as soon as it is written, then all of it.
async fn read_picks(actions: ActionsRef, prompt: String, naming: Naming, likely: Likely, picks: Queue<Pick>) -> Result<(), Stop> {
    let mut whole = Value::Object(Map::new());
    let read = pick_songs(&actions, &prompt, &naming, &likely, &picks, &mut whole).await;
    let read = match read {
        Err(Stop::Failed(why)) => {
            tracing::warn!(target: LOG, "music curation failed: {why}");
            Ok(())
        }
        other => other,
    };
    // `finally`
    drop(picks.put(Pick { head: Rc::new(whole), song: None }, WhenFull::Refuse));
    read
}

async fn pick_songs(
    actions: &ActionsRef,
    prompt: &str,
    naming: &Naming,
    likely: &Likely,
    picks: &Queue<Pick>,
    whole: &mut Value,
) -> Result<(), Stop> {
    let core = core_of(actions);
    let (mut written, mut told) = (String::new(), 0);
    let messages = vec![json!({"role": "system", "content": JSON_HINT}), json!({"role": "user", "content": prompt})];
    let mut pieces = mind::written(&core, "quick", messages, 900, false);
    while let Some(piece) = spawn::wait(pieces.next()).await? {
        written.push_str(&piece?);
        let (head, songs) = rules::picked(&core.patterns.actions, &written).map_err(wrong)?;
        let mut head = mind::json_value(head);
        if head.get("named").is_some() {
            let songs = songs.into_iter().map(mind::json_value).collect();
            take(actions, &mut head, songs, &mut told, naming, likely, picks)?;
        }
    }
    drop(pieces);
    *whole = extract_json_object(&written).unwrap_or_else(|| Value::Object(Map::new()));
    let songs = match value::some(whole, "songs") {
        None => Vec::new(),
        Some(Value::Array(songs)) => songs.clone(),
        // walked over, none of its letters or keys is a song
        Some(Value::String(_) | Value::Object(_)) => Vec::new(),
        Some(Value::Null | Value::Bool(_) | Value::Number(_)) => return Err(missing("a list of songs")),
    };
    take(actions, whole, songs, &mut told, naming, likely, picks)
}

fn take(
    actions: &ActionsRef,
    head: &mut Value,
    songs: Vec<Value>,
    told: &mut usize,
    naming: &Naming,
    likely: &Likely,
    picks: &Queue<Pick>,
) -> Result<(), Stop> {
    let core = core_of(actions);
    let songs: Vec<Value> = songs
        .into_iter()
        .filter(|song| song.is_object() && value::some(song, "title").is_some() && value::some(song, "artist").is_some())
        .collect();
    let named = match songs.first().and_then(|first| first.get("title")) {
        Some(title) => naming.names(&core, title)?,
        None => false,
    };
    if !named && let Value::Object(head) = head {
        head.insert("named".to_owned(), false.into());
    }
    let head = Rc::new(head.clone());
    for song in songs.iter().skip(*told) {
        *told = told.saturating_add(1);
        let field = |key| song.get(key).map(|of| text::strip(&value::str(of)).to_owned()).unwrap_or_default();
        let (title, artist) = (field("title"), field("artist"));
        let uploads = uploads_beside(actions, title.clone(), artist.clone(), Rc::clone(likely));
        drop(picks.put(Pick { head: Rc::clone(&head), song: Some((title, artist, uploads)) }, WhenFull::Refuse));
    }
    Ok(())
}

/// `_uploads`, begun now: videos among which this song is. Those that were found with his words, if it is surely
/// there, and otherwise a search of its own.
fn uploads_beside(actions: &ActionsRef, title: String, artist: String, likely: Likely) -> Uploads {
    let at_work = Rc::clone(actions);
    started(actions, async move {
        let never = Cancel::new();
        let found = spawn::wait(likely.wait(&never)).await.and_then(|found| found).map_err(|_cancelled| String::new())?;
        let found = found.as_ref().map_err(Clone::clone)?;
        if let Some(known) = already(&core_of(&at_work), &found.0, &found.1, &title, &artist).map_err(|why| format!("{why:?}"))? {
            return Ok(vec![known]);
        }
        let search = search_beside(&at_work, format!("{artist} {title} 가사"), 4);
        taken(&search).await.map_err(|_cancelled| String::new())
    })
}

/// The upload of this song among those that are there already.
fn already(core: &Core, early: &Option<Upload>, sung: &[Upload], title: &str, artist: &str) -> Result<Option<Upload>, Stop> {
    // he has heard it in this recording, and it is there at once
    let here: Vec<&Upload> = sung.iter().filter(|hit| core.songs.here(&hit.id)).collect();
    for (videos, certain) in [(here, true), (early.iter().collect(), false), (sung.iter().collect(), true)] {
        if let Some(known) = fitting(&videos, title, artist, false, certain)? {
            return Ok(Some(known.clone()));
        }
    }
    Ok(None)
}

fn fitting<'a>(videos: &[&'a Upload], title: &str, artist: &str, by_anyone: bool, certain: bool) -> Result<Option<&'a Upload>, Stop> {
    let named = videos.iter().map(|video| (video.title.as_str(), video.artist.as_str()));
    let at = search::fitting(named, title, artist, by_anyone, certain).map_err(wrong)?;
    Ok(at.and_then(|at| videos.get(at).copied()))
}

/// `_found`: every song that can be played, in the order of the pick, then all of it.
struct Picks {
    queue: Queue<Pick>,
    research: String,
    /// What was found with his own words: the song he named is taken from there when the singer the model has written
    /// has none of that name.
    heard: Rc<Vec<Upload>>,
    seen: HashSet<String>,
    first: bool,
}

impl Picks {
    /// What stands before the songs, and the next of them; none once there is no further one.
    async fn next(&mut self, core: &Core) -> Result<(Rc<Value>, Option<Track>), Stop> {
        let patterns = &core.patterns.actions;
        loop {
            let Pick { head, song } = spawn::wait(self.queue.get()).await?;
            let Some((title, artist, uploads)) = song else { return Ok((head, None)) };
            let asked = self.first
                && value::some(&head, "named").is_some()
                && !patterns.norm(&self.research).map_err(wrong)?.contains(&patterns.norm(&title).map_err(wrong)?);
            self.first = false;
            let uploads = taken(&uploads).await?.map_err(wrong)?;
            let hits: Vec<&Upload> = uploads.iter().filter(|hit| !self.seen.contains(&hit.id)).collect();
            let mut hit = fitting(&hits, &title, &artist, asked, false)?;
            if hit.is_none() && asked {
                let heard: Vec<&Upload> = self.heard.iter().collect();
                hit = fitting(&heard, &title, &artist, true, false)?;
            }
            match hit {
                Some(hit) => {
                    let mut track = track_of(hit)?;
                    self.seen.insert(hit.id.clone());
                    track.insert("title".to_owned(), title.into());
                    track.insert("artist".to_owned(), artist.into());
                    return Ok((head, Some(track)));
                }
                None if asked => return Ok((head, None)), // what would follow is not what he asked for
                None => {}
            }
        }
    }
}

/// The part of `curate` that takes the songs as they are found.
async fn choose(
    actions: &ActionsRef,
    mut found: Picks,
    text: &str,
    count: usize,
    alone: bool,
    reading: &mut Option<Task>,
) -> Result<Picked, SongError> {
    let core = core_of(actions);
    let mut tracks: Vec<Song> = Vec::new();
    let mut count = count;
    let mut head;
    loop {
        let (before, track) = found.next(&core).await.map_err(SongError::Stop)?;
        head = before;
        if let Some(wanted) = value::some(&head, "need_list") {
            return Ok(Picked { look_up: value::str(wanted), named: Named::Yes, tracks: Vec::new() });
        }
        let Some(track) = track else { break };
        tracks.push(song(track));
        count = how_many(&head, count);
        let named = head.get("named").map(value::truthy).ok_or_else(|| SongError::Stop(missing("named")))?;
        let either = named && head.get("either") == Some(&Value::Bool(true));
        if either && tracks.len() == 2 {
            return Ok(Picked { look_up: String::new(), named: Named::Either, tracks });
        }
        if named && alone && !either {
            return Ok(Picked { look_up: String::new(), named: Named::Yes, tracks });
        }
        let asks = || rules::asks_which(&core.patterns.actions, text).map_err(|why| SongError::Stop(wrong(why)));
        if named && !either && count > 1 && !asks()? {
            // The first one decides when the music begins: the others are found while he is told and it is fetched.
            let places: Vec<Song> = (1..count).map(|_| place()).collect();
            fill_beside(actions, places.clone(), Others::Picked(found), reading.take());
            tracks.extend(places);
            return Ok(Picked { look_up: String::new(), named: Named::Yes, tracks });
        }
        if tracks.len() == count.max(if either { 2 } else { 1 }) {
            break;
        }
    }
    let named = if !tracks.is_empty() && value::some(&head, "named").is_some() { Named::Yes } else { Named::No };
    Ok(Picked { look_up: String::new(), named, tracks })
}

/// `max(1, min(int(head.get("count") or count), 12))`, `count` where `int` refuses.
fn how_many(head: &Value, count: usize) -> usize {
    let written = match value::some(head, "count") {
        None => return count.clamp(1, MOST_SONGS),
        Some(Value::String(written)) => num::int_of(written).ok(),
        Some(written @ Value::Number(_)) => match (value::int(written), value::number(written)) {
            (Some(whole), _) => Some(whole),
            (None, Some(part)) => {
                return (1..=MOST_SONGS).rev().find(|most| u32::try_from(*most).is_ok_and(|most| f64::from(most) <= part)).unwrap_or(1);
            }
            (None, None) => None,
        },
        Some(written @ Value::Bool(_)) => value::int(written),
        Some(Value::Null | Value::Array(_) | Value::Object(_)) => None,
    };
    written.map_or(count, |written| usize::try_from(written.max(1)).map_or(MOST_SONGS, |written| written.min(MOST_SONGS)))
}

/// The songs of an album in its order, as [`curate`] returns what it has picked: the first that can be played, and
/// places for the others, which are looked for while it is fetched. Without a list of them, what the singer has under
/// the name of the album.
///
/// # Errors
/// What searching raises.
pub async fn album(actions: &ActionsRef, phone: &PhoneRef, singer: &str, title: &str) -> Result<Picked, SongError> {
    let core = core_of(actions);
    let started_at = core.clock.mono();
    let talk = talk::history(&core.phrases, &last_lines(&core, phone, 6), 0);
    let songs = listed(actions, singer.to_owned(), title.to_owned(), talk).await.map_err(stopped)?;
    tracing::info!(target: LOG, "an album: {} songs in {:.1}s", songs.len(), core.clock.mono() - started_at);
    let picked = |tracks| Picked { look_up: String::new(), named: Named::Yes, tracks };
    if songs.is_empty() {
        let (service, singer, title) = (Arc::clone(&core.songs), singer.to_owned(), title.to_owned());
        let under = started(actions, async move { service.under_the_name(&singer, &title).await });
        let under = taken(&under).await.map_err(stopped)?.map_err(|why| Why::from(why).error())?;
        let under: Result<Vec<Song>, Stop> = under.iter().map(|upload| track_of(upload).map(song)).collect();
        return Ok(picked(under.map_err(SongError::Stop)?));
    }
    let more = songs.len().saturating_sub(1);
    let mut found = Recordings::new(actions, songs);
    let Some(first) = found.next().await.map_err(SongError::Stop)? else { return Ok(picked(Vec::new())) };
    let mut tracks = vec![song(first)];
    if more > 0 {
        let places: Vec<Song> = (0..more).map(|_| place()).collect();
        fill_beside(actions, places.clone(), Others::Listed(found), None);
        tracks.extend(places);
    }
    Ok(picked(tracks))
}

/// The songs of the album as the shop lists them; none when no list is known.
async fn listed(actions: &ActionsRef, singer: String, title: String, talk: String) -> Result<Vec<AlbumSong>, Cancelled> {
    let core = core_of(actions);
    let made = started(actions, async move {
        let choose = |names| which_album(Rc::clone(&core), singer.clone(), title.clone(), talk, names);
        core.songs.album(&singer, &title, choose).await.unwrap_or_else(|why| {
            tracing::warn!(target: LOG, "no list of an album: {why}");
            Vec::new()
        })
    });
    taken(&made).await
}

/// Which of `names` he means, when none of them is written or sounds like `title` ("꽃갈피" is "A Flower Bookmark").
async fn which_album(core: Rc<Core>, singer: String, title: String, talk: String, names: Vec<String>) -> Option<usize> {
    let listed: Vec<String> = (1..).zip(&names).map(|(n, name): (usize, _)| format!("{n}. {name}")).collect();
    let asked = format!(
        "Recent talk:\n{talk}\n\nHe wants to hear the album \"{title}\" by {singer}. The albums of {singer} in a shop, which may name them in English:\n{}\n\
         Which one is it? Only one JSON object: {{\"album\":its number}}, 0 when it is none of them or you are not sure.",
        listed.join("\n")
    );
    let messages = [json!({"role": "user", "content": asked})];
    let reply = core.roles.call("quick", &messages, 60, true).await.map_err(|why| why.message);
    let reply = reply.and_then(|reply| serde_json::from_str::<Value>(&reply.text).map_err(|why| why.to_string()));
    match reply {
        Ok(reply) => {
            let number = reply.get("album").and_then(value::int)?;
            let number = usize::try_from(number).ok().filter(|number| (1..=names.len()).contains(number))?;
            number.checked_sub(1)
        }
        Err(why) => {
            tracing::warn!(target: LOG, "no list of an album: {why}");
            None
        }
    }
}

/// `_recordings`: every song of a list that can be played, in its order.
struct Recordings {
    looks: VecDeque<(AlbumSong, Task, Made<Option<Upload>>)>,
    seen: HashSet<String>,
}

/// One of the searches that may run side by side, given back when the look is over.
struct Permit(Queue<()>);

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.put((), WhenFull::Refuse);
    }
}

impl Recordings {
    fn new(actions: &ActionsRef, songs: Vec<AlbumSong>) -> Self {
        let at_once = Queue::bounded(ALBUM_SEARCHES);
        for _ in 0..ALBUM_SEARCHES {
            at_once.put((), WhenFull::Refuse);
        }
        let looks = songs
            .into_iter()
            .map(|song| {
                let made: Made<Option<Upload>> = Rc::default();
                let (put, at_once, asked, at_work) = (Rc::clone(&made), at_once.clone(), song.clone(), Rc::clone(actions));
                let task = background(actions).spawn("album song", move |_| async move {
                    spawn::wait(at_once.get()).await?;
                    let _permit = Permit(at_once);
                    let service = Arc::clone(&core_of(&at_work).songs);
                    let search = started(&at_work, async move {
                        service.recording(&asked).await.unwrap_or_else(|why| {
                            tracing::warn!(target: LOG, "a search for a song failed: {why}");
                            None
                        })
                    });
                    put.set(RefCell::new(Some(taken(&search).await?)));
                    Ok(())
                });
                (song, task, made)
            })
            .collect();
        Self { looks, seen: HashSet::new() }
    }

    async fn next(&mut self) -> Result<Option<Track>, Stop> {
        while let Some((song, _, made)) = self.looks.front() {
            let hit = taken(made).await?;
            let (title, artist) = (song.title.clone(), song.artist.clone());
            self.looks.pop_front();
            if let Some(hit) = hit
                && !self.seen.contains(&hit.id)
            {
                let mut track = track_of(&hit)?;
                self.seen.insert(hit.id);
                track.insert("title".to_owned(), title.into());
                track.insert("artist".to_owned(), artist.into());
                return Ok(Some(track));
            }
        }
        Ok(None)
    }
}

impl Drop for Recordings {
    fn drop(&mut self) {
        for (_, task, _) in &self.looks {
            task.cancel();
        }
    }
}

/// The songs that follow the first one of a list.
enum Others {
    Picked(Picks),
    Listed(Recordings),
}

impl Others {
    async fn next(&mut self, core: &Core) -> Result<Option<Track>, Stop> {
        match self {
            Self::Picked(picks) => Ok(picks.next(core).await?.1),
            Self::Listed(recordings) => recordings.next().await,
        }
    }
}

/// `_fill`, beside the answer: each place takes the next song, where all who hold the list see it.
fn fill_beside(actions: &ActionsRef, places: Vec<Song>, mut others: Others, reading: Option<Task>) {
    let core = core_of(actions);
    let task = background(actions).spawn("songs that follow", move |_| async move {
        let done = async {
            for place in places {
                let Some(track) = others.next(&core).await? else { break };
                place.borrow_mut().extend(track);
            }
            Ok(())
        }
        .await;
        // `finally`
        drop(others);
        if let Some(reading) = reading {
            reading.cancel();
        }
        done
    });
    let filling = &mut actions.borrow_mut().songs.filling;
    filling.retain(|task| !task.is_done());
    filling.push(task);
}

/// Returns once the searches for the songs that follow a named one are over (`_all_found`).
///
/// # Errors
/// When the wait cannot go on.
pub async fn all_found(actions: &ActionsRef) -> Result<(), Stop> {
    let filling = actions.borrow().songs.filling.clone();
    for task in filling {
        spawn::wait(task.done()).await?;
    }
    Ok(())
}

/// What was found for a request that was dropped is forgotten (`_forget_unfound`).
///
/// # Errors
/// When the wait cannot go on.
pub async fn forget_unfound(actions: &ActionsRef, turn: &TurnRef) -> Result<(), Stop> {
    all_found(actions).await?;
    let mut turn = turn.borrow_mut();
    let gone: Vec<i64> = turn.songs.iter().filter(|(_, track)| !has_id(track)).map(|(number, _)| *number).collect();
    for number in gone {
        turn.songs.shift_remove(&number);
        if let Value::Object(told) = &mut turn.rule.songs {
            told.shift_remove(&number.to_string());
        }
    }
    Ok(())
}

/// Fetches a recording once, whoever asks for it meanwhile. One that nobody plays is a file in the cache.
pub fn sound(actions: &ActionsRef, track_id: &str) {
    drop(fetching(actions, track_id));
}

fn fetching(actions: &ActionsRef, track_id: &str) -> Sound {
    if let Some(sound) = actions.borrow().songs.sounds.get(track_id) {
        return Rc::clone(sound);
    }
    let sound: Sound = Rc::default();
    actions.borrow_mut().songs.sounds.insert(track_id.to_owned(), Rc::clone(&sound));
    let fetch = core_of(actions).songs.prepare(track_id, true);
    let (at_work, put, id) = (Rc::clone(actions), Rc::clone(&sound), track_id.to_owned());
    background(actions).spawn("fetch of a song", move |_| async move {
        let made = fetch.await.map_err(Why::from);
        at_work.borrow_mut().songs.sounds.remove(&id);
        if let Err(why) = &made {
            tracing::warn!(target: LOG, "fetch of {id} failed: {}", said(&why.error()));
        }
        put.set(made);
        Ok(())
    });
    sound
}

/// Says that a task that made a song ready has ended without a word, so that nobody waits for ever.
struct Gone(SongReady);

impl Drop for Gone {
    fn drop(&mut self) {
        self.0.made.set(Err(Why::Cancelled));
    }
}

/// `ready` up to its first wait: the one that is made ready, or a task that begins to.
fn readying(actions: &ActionsRef, track: Song) -> Result<SongReady, Stop> {
    let id = id_of(&track)?;
    let known = actions.borrow().ready.get(&id).cloned();
    if let Some(known) = known {
        let Some(Ok(made)) = known.made.get() else { return Ok(known) };
        let path = made.borrow().get("path").and_then(Value::as_str).map(PathBuf::from).ok_or_else(|| missing("path"))?;
        if path.is_file() {
            return Ok(known);
        }
        // the media file was evicted from the cache: download again
    }
    let readying = SongReady::default();
    let gone = Gone(Rc::clone(&readying));
    let (at_work, put, key) = (Rc::clone(actions), Rc::clone(&readying), id.clone());
    let task = background(actions).spawn("song made ready", move |_| async move {
        let _gone = gone;
        prepare(&at_work, track, &key, &put).await;
        Ok(())
    });
    // set here alone
    drop(readying.task.set(task));
    actions.borrow_mut().ready.insert(id, Rc::clone(&readying));
    Ok(readying)
}

/// `_prepare`: the recording and, when they come in time, the lyrics.
async fn prepare(actions: &ActionsRef, track: Song, id: &str, readying: &Readying) {
    let started_at = core_of(actions).clock.mono();
    let words = look_for_words(actions, &track.borrow());
    let sound = fetching(actions, id);
    let never = Cancel::new();
    let made = match spawn::wait(sound.wait(&never)).await.and_then(|made| made) {
        Ok(made) => made.clone(),
        Err(Cancelled) => Err(Why::Cancelled),
    };
    match made {
        Ok(path) => {
            readying.made.set(Ok(with_recording(actions, track, &path, words, started_at)));
        }
        Err(why) => {
            actions.borrow_mut().ready.remove(id);
            readying.made.set(Err(why));
        }
    }
}

/// `await self.ready(track)`: a cancel of the one who waits goes on to the task that makes it ready.
async fn waited(readying: &Readying) -> Result<Song, SongError> {
    if let Some(task) = readying.task.get() {
        spawn::join(task).await.map_err(stopped)?;
    }
    match readying.made.get() {
        Some(Ok(song)) => Ok(Rc::clone(song)),
        Some(Err(why)) => Err(why.error()),
        None => Err(SongError::Stop(Stop::Cancelled)),
    }
}

/// The track with its recording, once per track and play; concurrent callers share the work. Its lyrics may still be
/// late ([`with_words`]).
///
/// # Errors
/// Why it cannot be had.
pub async fn ready(actions: &ActionsRef, track: Song) -> Result<Song, SongError> {
    let readying = readying(actions, track).map_err(SongError::Stop)?;
    waited(&readying).await
}

/// The track with its recording and its lyrics, for those that are in no hurry.
///
/// # Errors
/// Why it cannot be had.
pub async fn with_words(actions: &ActionsRef, track: Song) -> Result<Song, SongError> {
    let made = ready(actions, Rc::clone(&track)).await?;
    let id = id_of(&track).map_err(SongError::Stop)?;
    let words = actions.borrow().songs.words.get(&id).cloned();
    if let Some(words) = words {
        let clock = core_of(actions).clock.clone();
        let never = Cancel::new();
        // what has not come by then is not waited for
        drop(spawn::wait(clock.timeout(LYRICS_WAIT_S, words.found.wait(&never))).await.map_err(stopped)?);
    }
    Ok(made)
}

/// Begins to look for the lyrics of a track (`_look_for_words`).
pub fn look_for_words(actions: &ActionsRef, track: &Track) -> Lyrics {
    let field = |key| track.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let (title, artist) = (field("title"), field("artist"));
    let duration_ms = track.get("duration_ms").and_then(value::number).unwrap_or_default();
    let words = Lyrics::default();
    let (service, found) = (Arc::clone(&core_of(actions).words), Rc::clone(&words));
    background(actions).spawn("lyrics", move |_| async move {
        // one that fails brings none
        let lyrics = service.lyrics(&title, &artist, duration_ms).await.unwrap_or_default();
        found.come(lyrics.and_then(|lyrics| serde_json::to_value(lyrics).ok()));
        Ok(())
    });
    words
}

/// Writes the lyrics that have come into the track; how many lines they are.
fn take_words(track: &mut Track, found: Option<&Value>) -> usize {
    let part = |key| found.and_then(|found| found.get(key)).cloned();
    let lines = part("lines").unwrap_or_else(|| json!([]));
    let count = lines.as_array().map_or(0, Vec::len);
    track.insert("lyrics".to_owned(), lines);
    // what speaks for them; the stage hears whether they are sung
    track.insert("lyrics_check".to_owned(), part("check").unwrap_or_default());
    count
}

/// The track with its recording at `path`, and with its lyrics if they are found; else the stage is given them when
/// they are (`_with_recording`). `started`: when the fetch began.
pub fn with_recording(actions: &ActionsRef, track: Song, path: &Path, words: Lyrics, started: f64) -> Song {
    let core = core_of(actions);
    let id = {
        let mut held = track.borrow_mut();
        let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
        held.insert("url".to_owned(), format!("{}{name}", core.config.media_base).into());
        held.insert("path".to_owned(), path.to_string_lossy().into_owned().into());
        held.get("id").map(value::str).unwrap_or_default()
    };
    if let Some(found) = words.found.get() {
        let lines = take_words(&mut track.borrow_mut(), found.as_ref());
        tracing::info!(target: LOG, "prepared {id} in {:.1}s ({lines} lines)", core.clock.mono() - started);
        return track;
    }
    {
        let mut held = track.borrow_mut();
        take_words(&mut held, None);
        held.insert("lyrics_late".to_owned(), true.into());
    }
    tracing::info!(target: LOG, "prepared {id} in {:.1}s (lyrics to come)", core.clock.mono() - started);
    actions.borrow_mut().songs.words.insert(id.clone(), Rc::clone(&words));
    let (at_work, late, looked_for) = (Rc::clone(actions), Rc::clone(&track), Rc::downgrade(&words));
    // the stage takes them up wherever the song is
    words.late.borrow_mut().push(Box::new(move |found| {
        let lines = take_words(&mut late.borrow_mut(), found);
        let stage = {
            let mut actions = at_work.borrow_mut();
            if actions.songs.words.get(&id).is_some_and(|words| std::ptr::eq(Rc::as_ptr(words), looked_for.as_ptr())) {
                actions.songs.words.remove(&id);
            }
            Rc::clone(&actions.stage)
        };
        late.borrow_mut().shift_remove("lyrics_late");
        tracing::info!(target: LOG, "lyrics for {id}: {lines} lines in {:.1}s", core.clock.mono() - started);
        stage.lyrics(&late.borrow());
    }));
    track
}

/// The song as it has been made ready for the play that is coming (`_at_hand`).
#[must_use]
pub fn at_hand(actions: &ActionsRef, track_id: &str) -> Option<Song> {
    let readying = actions.borrow().ready.get(track_id).cloned()?;
    readying.made.get()?.as_ref().ok().map(Rc::clone)
}

/// Puts a song on the stage (`_perform`). What was found for this play is used up with it: for the next one its lyrics
/// are looked for anew. Only a song of her own keeps its words, which she has written, and its stage, which has begun
/// while she recorded it. `anew`: he has asked for the song, which may be on the stage already.
pub fn perform(actions: &ActionsRef, device: &str, track: Song, anew: bool) {
    let stage = Rc::clone(&actions.borrow().stage);
    let id = track.borrow().get("id").map(value::str).unwrap_or_default();
    if !id.starts_with("velody-") {
        actions.borrow_mut().ready.remove(&id);
        if anew {
            let mut copy = track.borrow().clone();
            copy.insert("anew".to_owned(), true.into());
            stage.perform(device, &copy);
            return;
        }
    }
    stage.perform(device, &track.borrow());
}

/// The stage begins with a song that is to come; not when it was put there while its lyrics were looked for: a second
/// performance would take the late lyrics away from the one that is seen (`_stage_ahead`).
pub fn stage_ahead(actions: &ActionsRef, device: &str, track: &Song) {
    let id = track.borrow().get("id").map(value::str).unwrap_or_default();
    if at_hand(actions, &id).is_some_and(|ready| Rc::ptr_eq(&ready, track)) {
        let stage = Rc::clone(&actions.borrow().stage);
        stage.prepare(device, &track.borrow());
    }
}

/// What was found for songs he did not hear after all is not kept (`_forget_unplayed`), but for `but`.
pub fn forget_unplayed(actions: &ActionsRef, but: &HashSet<String>) {
    actions.borrow_mut().ready.retain(|id, _| but.contains(id) || id.starts_with("velody-"));
}

/// The song and, on the stage, its performance. One that cannot be fetched is left as it is: [`sound`] has written
/// down why, and `play` tells him. It is no fault of hers, so no traceback.
///
/// # Errors
/// When the wait cannot go on.
pub async fn get_ready(actions: &ActionsRef, phone: &PhoneRef, track: Song) -> Result<Song, Stop> {
    if !has_id(&track) {
        all_found(actions).await?;
        if !has_id(&track) {
            return Ok(track);
        }
    }
    let made = match with_words(actions, Rc::clone(&track)).await {
        Ok(made) => made,
        Err(SongError::SignIn { .. } | SongError::Music(_)) => return Ok(track),
        Err(SongError::Stop(stop)) => return Err(stop),
    };
    let device = phone.borrow().device.clone();
    stage_ahead(actions, &device, &made);
    Ok(made)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::error::Error;
    use std::rc::Rc;

    use serde_json::{Value, json};
    use velody_logic::music::search::Video;
    use velody_serve::{Chance, Clock, Ids, Queue, WhenFull};

    use super::{Made, Naming, Pick, Picks, Upload, how_many};
    use crate::config::Config;
    use crate::deps::Deps;
    use crate::gateway::Core;
    use crate::promise::Promise;

    fn core() -> Result<Rc<Core>, Box<dyn Error>> {
        Ok(Core::new(Config::read()?, Clock::system(), Ids::Random, Chance::Random, Deps::default())?)
    }

    fn upload(id: &str, title: &str, artist: &str) -> Upload {
        let video = Video { title: title.to_owned(), channel: artist.to_owned() };
        Upload {
            id: id.to_owned(),
            title: title.to_owned(),
            artist: artist.to_owned(),
            duration_ms: 200_000,
            thumbnail: String::new(),
            video,
        }
    }

    fn pick(named: bool, title: &str, artist: &str, uploads: Vec<Upload>) -> Pick {
        let made: Made<Result<Vec<Upload>, String>> = Rc::new(Promise::default());
        made.set(RefCell::new(Some(Ok(uploads))));
        Pick { head: Rc::new(json!({"named": named})), song: Some((title.to_owned(), artist.to_owned(), made)) }
    }

    /// The ids of what a pick of two songs brings, when nothing is found for the first and `heard` was found with his words.
    async fn brought(core: &Core, named: bool, heard: Vec<Upload>) -> Result<Vec<Value>, Box<dyn Error>> {
        let queue = Queue::unbounded();
        let found = vec![upload("palette", "Palette", "IU")];
        for one in [pick(named, "Through the Night", "IU", Vec::new()), pick(named, "Palette", "IU", found)] {
            queue.put(one, WhenFull::Refuse);
        }
        queue.put(Pick { head: Rc::new(json!({})), song: None }, WhenFull::Refuse);
        let mut picks = Picks { queue, research: String::new(), heard: Rc::new(heard), seen: HashSet::new(), first: true };
        let mut ids = Vec::new();
        while let (_, Some(track)) = picks.next(core).await.map_err(|why| format!("{why:?}"))? {
            ids.extend(track.get("id").cloned());
        }
        Ok(ids)
    }

    #[tokio::test(flavor = "current_thread")]
    async fn nothing_else_plays_in_place_of_the_song_he_named() -> Result<(), Box<dyn Error>> {
        let core = core()?;
        assert_eq!(brought(&core, true, Vec::new()).await?, Vec::<Value>::new());
        // a mood: what cannot be had is left out
        assert_eq!(brought(&core, false, Vec::new()).await?, vec![json!("palette")]);
        // the singer the model wrote has none of that name: it is the one found with his own words
        let other = vec![upload("cover", "Through the Night", "Somebody")];
        assert_eq!(brought(&core, true, other).await?, vec![json!("cover"), json!("palette")]);
        Ok(())
    }

    #[test]
    fn a_pick_names_what_his_words_or_the_talk_point_at() -> Result<(), Box<dyn Error>> {
        let core = core()?;
        let naming =
            |words: &str, query: &str, talk: &str| Naming { words: words.to_owned(), query: query.to_owned(), talk: talk.to_owned() };
        let names = |naming: Naming| naming.names(&core, &json!("밤편지 (Through the Night)")).map_err(|why| format!("{why:?}"));
        assert!(names(naming("아이유 밤편지 틀어 줘", "아이유 밤편지", ""))?);
        assert!(names(naming("노래로 틀어 줘", "밤편지", "아까밤편지얘기했지"))?);
        assert!(!names(naming("노래로 틀어 줘", "밤편지", "오늘비온다"))?);
        // only a wish for any song: the talk does not say which
        assert!(!names(naming("노래 틀어 줘", "노래", "아까밤편지얘기했지"))?);
        Ok(())
    }

    #[test]
    fn the_models_count_is_read_as_int_reads_it() {
        for (count, songs) in [(json!("7"), 7), (json!(5.9), 5), (json!(40), 12), (json!(-2), 1), (json!("많이"), 6), (json!(0), 6)] {
            assert_eq!(how_many(&json!({"count": count}), 6), songs, "{count}");
        }
    }
}
