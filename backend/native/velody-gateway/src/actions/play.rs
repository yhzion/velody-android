//! G16, songs played and the screen's touches (`actions.py`): `play`, `prefetch`, `continue_local`, `_radio`,
//! `remember_played`, `keep_playlist`, `restage`, `stage_is_back`, `offer_repairs`, `decide_repair`, `on_support`,
//! `on_playback`, `_stage_local`, `song_due`, `clear_stage`, `on_song`, `on_sing`, `on_next`. Needs G15 and
//! `stage_link` (G19).

use std::cell::RefCell;
use std::collections::HashSet;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use sha1::{Digest as _, Sha1};
use velody_logic::protocol::msg;
use velody_logic::py::date::DateTime;
use velody_logic::py::{text, value};
use velody_logic::sys;
use velody_serve::{Cancel, Stop};
use velody_store::growth::{Proposal, Repairs};

use crate::actions::songs::{self, Readying, has_id, id_of};
use crate::actions::{ActionsRef, Command, Tell, dev, phones, queue};
use crate::answer::mind;
use crate::device::{Playlist, PlaylistRef, Song, Track};
use crate::gateway::Core;
use crate::passed::{About, SongError};
use crate::phone::{Mode, PhoneRef};
use crate::promise::Promise;
use crate::shared::{HANDED_S, LATE_S, NO_MODEL};
use crate::spawn::{self, Tasks};
use crate::{agent_jobs, haru, line, navigation, speak, support};

const LOG: &str = "velody.actions";
/// The next songs of a list that is playing are good for so long.
const QUEUED_S: f64 = 600.0;
/// Writing and singing a song never takes longer.
const SONG_S: f64 = 600.0;
/// Between two looks for a mistake of hers to ask him about.
const REPAIR_LOOK_S: f64 = 300.0;
/// So many of the songs heard are kept.
const KEPT_SONGS: usize = 100;

fn core_of(actions: &ActionsRef) -> Rc<Core> {
    Rc::clone(&actions.borrow().core)
}

fn background(actions: &ActionsRef) -> Rc<Tasks> {
    Rc::clone(&actions.borrow().background)
}

fn device_of(phone: &PhoneRef) -> String {
    phone.borrow().device.clone()
}

fn playing_on(phone: &PhoneRef) -> Option<PlaylistRef> {
    phone.borrow().context.borrow().playlist.clone()
}

fn is_playing(phone: &PhoneRef, track_id: &str) -> bool {
    phone.borrow().context.borrow().now_playing.as_deref() == Some(track_id)
}

fn current_playlist(actions: &ActionsRef) -> u64 {
    actions.borrow().playlist
}

fn generation_of(actions: &ActionsRef, device: &str) -> Option<u64> {
    actions.borrow().generation.get(device).copied()
}

fn missing(what: &str) -> Stop {
    Stop::Failed(format!("there is no {what}").into())
}

fn has_this_id(track: &Song, id: &str) -> bool {
    track.borrow().get("id").and_then(Value::as_str) == Some(id)
}

fn music(action: &str, track: Value, tracks: Vec<Value>) -> String {
    msg("music", [("action", json!(action)), ("track", track), ("tracks", Value::Array(tracks))])
}

/// The track as it stands now, with the list it belongs to.
fn item_of(track: &Song, token: &str) -> Value {
    let mut item = track.borrow().clone();
    item.insert("playlist".to_owned(), token.into());
    Value::Object(item)
}

/// What it takes to start a playlist on a phone, and to try again on the next line of it.
struct Start {
    actions: ActionsRef,
    playlist: u64,
    generation: Option<u64>,
    first: Song,
    token: String,
    tracks: Vec<Song>,
    found: Vec<Song>,
    query: String,
    started: f64,
}

impl Start {
    /// Another playlist, or silence, has been asked for since.
    fn superseded(&self, phone: &PhoneRef) -> bool {
        self.playlist != current_playlist(&self.actions) || self.generation != generation_of(&self.actions, &device_of(phone))
    }

    async fn on(&self, phone: PhoneRef) -> Result<bool, Stop> {
        if self.superseded(&phone) {
            return Ok(true);
        }
        speak::music_requested(&phone).await?;
        if self.superseded(&phone) {
            return Ok(true);
        }
        let item = item_of(&self.first, &self.token);
        if !line::send_json(&phone, music("play", item.clone(), vec![item])).await? {
            return Ok(false);
        }
        if self.superseded(&phone) {
            return Ok(true);
        }
        let core = core_of(&self.actions);
        let id = id_of(&self.first)?;
        {
            let playlist = Playlist {
                tracks: self.found.clone(),
                coming: self.tracks.iter().filter(|track| !has_id(track)).cloned().collect(),
                query: self.query.clone(),
                preparing: self.tracks.len() > 1,
                token: Some(self.token.clone()),
                filled_at: None,
                up_next: None,
                report: None,
            };
            let phone = phone.borrow();
            let mut context = phone.context.borrow_mut();
            context.playlist = Some(Rc::new(RefCell::new(playlist)));
            context.now_playing = Some(id.clone());
            context.played_at = core.clock.wall();
        }
        keep_playlist(&self.actions, &phone)?;
        tracing::info!(target: LOG, "play {id} sent to phone in {:.1}s", core.clock.mono() - self.started);
        let device = device_of(&phone);
        self.actions.borrow_mut().songs_due.remove(&device);
        songs::perform(&self.actions, &device, Rc::clone(&self.first), true);
        remember_played(&self.actions, &self.first.borrow())?;
        let told = {
            let first = self.first.borrow();
            let field = |key| first.get(key).map(value::str).unwrap_or_default();
            format!("노래가 재생되기 시작했다: {} - {}", field("title"), field("artist"))
        };
        haru::steer(&phone, &told);
        let (actions, rest, playlist, token) =
            (Rc::clone(&self.actions), self.tracks.iter().skip(1).cloned().collect(), self.playlist, self.token.clone());
        background(&self.actions).spawn("next songs", move |_| async move { prefetch(&actions, &phone, rest, playlist, &token).await });
        Ok(true)
    }
}

/// Starts a playlist; false when its first song could not be fetched.
///
/// # Errors
/// [`SongError::SignIn`] when YouTube refuses this computer.
pub async fn play(actions: &ActionsRef, phone: &PhoneRef, mut tracks: Vec<Song>, query: &str) -> Result<bool, SongError> {
    let core = core_of(actions);
    let device = device_of(phone);
    phones::invalidate(actions, &device, false);
    let generation = generation_of(actions, &device);
    let playlist = {
        let mut actions = actions.borrow_mut();
        actions.playlist = actions.playlist.saturating_add(1);
        actions.playlist
    };
    let started = core.clock.mono();
    let first_has_id = tracks.first().map(has_id).ok_or_else(|| SongError::Stop(missing("song to play")))?;
    if !first_has_id {
        songs::all_found(actions).await.map_err(SongError::Stop)?;
        tracks.retain(has_id);
    }
    let Some(head) = tracks.first().cloned() else { return Ok(false) };
    let first = match songs::ready(actions, Rc::clone(&head)).await {
        Ok(first) => first,
        Err(SongError::Stop(Stop::Cancelled)) => return Err(SongError::Stop(Stop::Cancelled)),
        Err(why) => {
            let (id, title) = {
                let head = head.borrow();
                (head.get("id").map_or_else(|| "None".to_owned(), value::str), value::said(&head, "title"))
            };
            tracing::warn!(target: LOG, "music prepare failed for {id}: {}", songs::said(&why));
            haru::unsteer(phone, &title); // the card must not keep promising a song that will not play
            if matches!(why, SongError::SignIn { .. }) {
                return Err(why); // he is told why, in so many words
            }
            return Ok(false);
        }
    };
    let id = id_of(&first).map_err(SongError::Stop)?;
    tracing::info!(target: LOG, "play {id} ready in {:.1}s", core.clock.mono() - started);
    if playlist != current_playlist(actions) || generation != generation_of(actions, &device) {
        tracing::info!(target: LOG, "play {id} skipped: playlist superseded");
        return Ok(true); // another playlist, or silence, was asked for while this song was downloading
    }
    let found: Vec<Song> = tracks.iter().filter(|track| has_id(track)).cloned().collect();
    let but: HashSet<String> = found.iter().map(id_of).collect::<Result<_, _>>().map_err(SongError::Stop)?;
    songs::forget_unplayed(actions, &but);
    // `str(time.time_ns())`: tells this list from every other
    let token = Duration::try_from_secs_f64(core.clock.wall()).unwrap_or_default().as_nanos().to_string();
    let start =
        Rc::new(Start { actions: Rc::clone(actions), playlist, generation, first, token, tracks, found, query: query.to_owned(), started });
    let act: Command = Rc::new(move |phone| {
        let start = Rc::clone(&start);
        Box::pin(async move { start.on(phone).await })
    });
    phones::hand(actions, phone, act, HANDED_S, "play").await.map_err(SongError::Stop)?;
    Ok(true)
}

/// The songs after the first: each is made ready and queued on the phone.
async fn prefetch(actions: &ActionsRef, phone: &PhoneRef, mut tracks: Vec<Song>, playlist: u64, token: &str) -> Result<(), Stop> {
    if !tracks.iter().all(has_id) {
        songs::all_found(actions).await?;
        tracks.retain(has_id);
        if playlist != current_playlist(actions) {
            return Ok(());
        }
        let playing = playing_on(phone).ok_or_else(|| missing("playlist"))?;
        {
            let mut playing = playing.borrow_mut();
            let first = playing.tracks.first().cloned().ok_or_else(|| missing("song in the playlist"))?;
            playing.tracks = std::iter::once(first).chain(tracks.iter().cloned()).collect();
            playing.coming.clear();
        }
        keep_playlist(actions, phone)?;
    }
    for (position, track) in tracks.into_iter().enumerate() {
        let made = match songs::with_words(actions, Rc::clone(&track)).await {
            Ok(made) => made,
            Err(SongError::Stop(Stop::Cancelled)) => return Err(Stop::Cancelled),
            Err(why) => {
                let id = track.borrow().get("id").map(value::str).unwrap_or_default();
                tracing::warn!(target: LOG, "prefetch {id} failed: {}", songs::said(&why));
                continue;
            }
        };
        if playlist != current_playlist(actions) {
            return Ok(()); // another playlist took over while this song was downloading
        }
        let id = id_of(&made)?;
        let (at_work, item) = (Rc::clone(actions), item_of(&made, token));
        let enqueue: Command = Rc::new(move |phone| {
            let (actions, item) = (Rc::clone(&at_work), item.clone());
            Box::pin(async move {
                if playlist != current_playlist(&actions) {
                    return Ok(true);
                }
                line::send_json(&phone, music("queue", item.clone(), vec![item])).await
            })
        });
        phones::hand(actions, phone, enqueue, QUEUED_S, &format!("queue:{id}")).await?;
        if position == 0 && playlist == current_playlist(actions) {
            songs::stage_ahead(actions, &device_of(phone), &made);
        }
    }
    if playlist == current_playlist(actions)
        && let Some(playing) = playing_on(phone)
    {
        playing.borrow_mut().preparing = false;
    }
    Ok(())
}

/// Fills the tail of the playlist from previously played recordings still in this library. Never searches or downloads
/// for the radio.
pub fn continue_local(actions: &ActionsRef, phone: &PhoneRef, report: &Map<String, Value>) {
    let Some(playing) = playing_on(phone) else { return };
    let now = report.get("track_id").filter(|now| value::truthy(now));
    let left = report.get("remaining");
    // `left in (0, 1)`, and a bool is one of them
    let near_the_end = match left {
        Some(Value::Bool(_)) => true,
        Some(Value::Number(left)) => left.as_f64().is_some_and(|left| [0.0, 1.0].contains(&left)),
        Some(Value::Null | Value::String(_) | Value::Array(_) | Value::Object(_)) | None => false,
    };
    let device = device_of(phone);
    if now.is_none() || !near_the_end || playing.borrow().preparing || actions.borrow().songs_due.contains_key(&device) {
        return;
    }
    let following = report.get("next_id").cloned().unwrap_or_default();
    if left.is_some_and(value::truthy) && !value::truthy(&following) {
        return;
    }
    let Some(now) = now.and_then(Value::as_str) else { return };
    {
        let mut playing = playing.borrow_mut();
        if playing.filled_at.as_deref() == Some(now)
            || !is_playing(phone, now)
            || !playing.tracks.iter().any(|track| has_this_id(track, now))
        {
            return;
        }
        playing.filled_at = Some(now.to_owned());
    }
    let generation = current_playlist(actions);
    let (at_work, phone, now) = (Rc::clone(actions), Rc::clone(phone), now.to_owned());
    background(actions).spawn("radio", move |_| async move { radio(&at_work, &phone, &playing, now, following, generation).await });
}

/// What the radio chooses its songs by.
struct Taste {
    now: String,
    following: Value,
    /// Of the song that plays, casefolded.
    artist: String,
    /// What he asked the list for, casefolded.
    words: HashSet<String>,
    token: Option<String>,
    media_dir: PathBuf,
    media_base: String,
}

/// The three of what he has heard that fit best and are still here.
fn rank(history: &[Value], taste: &Taste) -> Result<Vec<Track>, Stop> {
    let mut choices: Vec<(f64, usize, Track)> = Vec::new();
    for (age, item) in history.iter().rev().enumerate() {
        let Some(key) = value::some(item, "id") else { continue };
        let key = key.as_str().ok_or_else(|| missing("id that is text"))?;
        if key == taste.now || Some(key) == taste.following.as_str() || !local_id(key) {
            continue;
        }
        let name = format!("{key}.m4a");
        let file = taste.media_dir.join(&name);
        if !file.is_file() || file.is_symlink() {
            continue;
        }
        let mut track = item.as_object().cloned().ok_or_else(|| missing("fields of a song"))?;
        let by = text::casefold(&value::said(&track, "artist"));
        let title = track.get("title").map(value::str).ok_or_else(|| missing("title"))?;
        let heard = text::casefold(&format!("{by} {title}"));
        let heard: HashSet<&str> = text::split(&heard).into_iter().collect();
        let shared = taste.words.iter().filter(|word| heard.contains(word.as_str())).count();
        let shared = u32::try_from(shared).map_or(f64::from(u32::MAX), f64::from);
        let by_him = if !taste.artist.is_empty() && by == taste.artist { 3.0 } else { 0.0 };
        let long_ago = u32::try_from(age.min(20)).map_or(20.0, f64::from);
        let score = by_him + shared + long_ago * 0.2 - if age < 4 { 5.0 } else { 0.0 };
        track.insert("url".to_owned(), format!("{}{name}", taste.media_base).into());
        track.insert("radio".to_owned(), true.into());
        track.insert("playlist".to_owned(), taste.token.clone().map_or(Value::Null, Value::String));
        choices.push((score, age, track));
    }
    choices.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    Ok(choices.into_iter().take(3).map(|(_, _, track)| track).collect())
}

/// Whether this is the id of a recording that may stand in the library.
fn local_id(id: &str) -> bool {
    (6..=20).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

async fn radio(
    actions: &ActionsRef,
    phone: &PhoneRef,
    playing: &PlaylistRef,
    now: String,
    following: Value,
    generation: u64,
) -> Result<(), Stop> {
    let core = core_of(actions);
    let history = actions.borrow().state.get("played").and_then(Value::as_array).cloned().unwrap_or_default();
    let taste = {
        let playing = playing.borrow();
        let seed = playing.tracks.iter().find(|track| has_this_id(track, &now)).ok_or_else(|| missing("song that plays"))?;
        let artist = text::casefold(&value::said(&seed.borrow(), "artist"));
        let query = text::casefold(&playing.query);
        Taste {
            now: now.clone(),
            following: following.clone(),
            artist,
            words: text::split(&query).into_iter().map(str::to_owned).collect(),
            token: playing.token.clone(),
            media_dir: core.config.media_dir.clone(),
            media_base: core.config.media_base.clone(),
        }
    };
    let ranked = spawn::wait(sys::blocking(move || rank(&history, &taste))).await???;
    if generation != current_playlist(actions) || !is_playing(phone, &now) || ranked.is_empty() {
        return Ok(());
    }
    let device = device_of(phone);
    let newest = actions.borrow().phones.get(&device).is_none_or(|newest| Rc::ptr_eq(newest, phone));
    let same = playing_on(phone).is_some_and(|held| Rc::ptr_eq(&held, playing));
    let still_said = playing.borrow().report.as_ref().is_some_and(|(plays, next)| plays.as_str() == Some(&now) && *next == following);
    if phone.borrow().closed || !newest || !same || !still_said {
        playing.borrow_mut().filled_at = None;
        return Ok(());
    }
    let tracks: Vec<Song> = ranked.into_iter().map(|track| Rc::new(RefCell::new(track))).collect();
    {
        let mut playing = playing.borrow_mut();
        let existing: HashSet<String> = playing.tracks.iter().map(id_of).collect::<Result<_, _>>()?;
        for track in &tracks {
            if !existing.contains(&id_of(track)?) {
                playing.tracks.push(Rc::clone(track));
            }
        }
    }
    keep_playlist(actions, phone)?;
    let first = tracks.first().ok_or_else(|| missing("song of the radio"))?;
    if !value::truthy(&following) {
        stage_local(actions, phone, Rc::clone(first), false);
        playing.borrow_mut().up_next = Some(id_of(first)?);
    }
    let listed: Vec<Value> = tracks.iter().map(|track| Value::Object(track.borrow().clone())).collect();
    let payload = music("queue", Value::Object(first.borrow().clone()), listed);
    if !line::send_json(phone, payload).await? {
        playing.borrow_mut().filled_at = None;
    }
    Ok(())
}

/// Notes what he has heard, the last one last.
fn remember_played(actions: &ActionsRef, track: &Track) -> Result<(), Stop> {
    let id = track.get("id").cloned().unwrap_or_default();
    let ts = core_of(actions).clock.wall();
    let mut entry = Map::new();
    let kept = |key: &str, absent: Value| track.get(key).cloned().unwrap_or(absent);
    entry.insert("id".to_owned(), id.clone());
    entry.insert("title".to_owned(), kept("title", "".into()));
    entry.insert("artist".to_owned(), kept("artist", "".into()));
    entry.insert("duration_ms".to_owned(), kept("duration_ms", 0.into()));
    entry.insert("ts".to_owned(), ts.into());
    if let Some(video) = track.get("video") {
        // by which the stage looks for its lyrics
        entry.insert("video".to_owned(), video.clone());
    }
    let mut actions = actions.borrow_mut();
    let mut played: Vec<Value> = match actions.state.get("played") {
        None => Vec::new(),
        Some(Value::Array(played)) => played.iter().filter(|one| one.get("id").unwrap_or(&Value::Null) != &id).cloned().collect(),
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_)) => {
            return Err(missing("list of the songs heard"));
        }
    };
    played.push(Value::Object(entry));
    played.drain(..played.len().saturating_sub(KEPT_SONGS));
    actions.state.insert("played".to_owned(), Value::Array(played));
    Ok(phones::save_state(&actions, &actions.state)?)
}

/// The phone has its songs and plays them without us; whoever stages them must know them after a restart, too.
fn keep_playlist(actions: &ActionsRef, phone: &PhoneRef) -> Result<(), Stop> {
    let playing = playing_on(phone).ok_or_else(|| missing("playlist"))?;
    let device = device_of(phone);
    let kept = {
        let playing = playing.borrow();
        let tracks: Vec<Value> = playing
            .tracks
            .iter()
            .map(|track| {
                let track = track.borrow();
                let fields = ["id", "title", "artist", "duration_ms", "radio"];
                Value::Object(fields.iter().filter_map(|&key| Some((key.to_owned(), track.get(key)?.clone()))).collect())
            })
            .collect();
        json!({"device": device, "query": playing.query, "token": playing.token, "tracks": tracks})
    };
    let mut actions = actions.borrow_mut();
    actions.state.insert("playlist".to_owned(), kept);
    Ok(phones::save_state(&actions, &actions.state)?)
}

/// Stages a song that plays already; its file and its words have to be found again first.
async fn restage(actions: &ActionsRef, phone: &PhoneRef, track: Song) -> Result<(), Stop> {
    let made = match songs::ready(actions, Rc::clone(&track)).await {
        Ok(made) => made,
        Err(SongError::SignIn { .. } | SongError::Music(_)) => return Ok(()), // as in `get_ready`
        Err(SongError::Stop(stop)) => return Err(stop),
    };
    if is_playing(phone, &id_of(&track)?) {
        songs::perform(actions, &device_of(phone), made, false);
    }
    Ok(())
}

/// The stage has forgotten what it showed: what still plays is staged again at the phone's next report.
pub fn stage_is_back(actions: &ActionsRef) {
    let core = core_of(actions);
    let (phones, stage, developing, queued) = {
        let actions = actions.borrow();
        let phones: Vec<PhoneRef> = actions.phones.values().cloned().collect();
        (phones, Rc::clone(&actions.stage), actions.devloop.is_some(), actions.queue.clone())
    };
    for phone in &phones {
        let (closed, device, location, supported) = {
            let phone = phone.borrow();
            phone.context.borrow_mut().now_playing = None;
            (phone.closed, phone.device.clone(), phone.location.clone(), phone.support.is_some())
        };
        if !closed {
            stage.outside(&device, location);
        }
        if supported {
            support::tell_stage(phone);
        }
        if developing && actions.borrow().state.get("dev_kept").is_some_and(value::truthy) {
            let at_work = Rc::clone(actions);
            background(actions).spawn("kept news", move |_| async move { dev::lay_kept(&at_work, &device).await });
        }
    }
    navigation::stage_is_back(actions);
    let mut devices: Vec<String> = actions.borrow().phones.keys().cloned().collect();
    for job in agent_jobs::recent(&core) {
        let job = job.borrow();
        if job.state == "working" {
            devices.push(job.device.clone());
        }
    }
    if let Some(queued) = queued {
        for job in queued.jobs() {
            devices.extend(job.get("device").map(value::str));
        }
    }
    queue::queue(actions, &devices);
}

/// One question to her own mistakes, off the loop: their file is locked against the night's look.
async fn of_repairs<T: Send + 'static>(
    actions: &ActionsRef,
    ask: impl FnOnce(&Repairs) -> velody_store::Result<T> + Send + 'static,
) -> Result<T, Stop> {
    let repairs = Arc::clone(&actions.borrow().repairs);
    let answer = spawn::wait(sys::blocking(move || ask(&repairs))).await??;
    answer.map_err(|why| Stop::Failed(format!("her own mistakes cannot be read: {}", why.as_python().0).into()))
}

/// In a quiet moment of the day he is asked about a mistake of hers that comes again and again (`growth.py`). It is a
/// card and makes no sound. For as long as the gateway lives.
///
/// # Errors
/// What ends it.
pub async fn offer_repairs(actions: &ActionsRef) -> Result<(), Stop> {
    let core = core_of(actions);
    loop {
        spawn::wait(core.clock.sleep(REPAIR_LOOK_S)).await?;
        let hour = DateTime::from_timestamp(core.clock.wall()).map_err(|_why| missing("time that can be told"))?.hour();
        if actions.borrow().devloop.is_none() || !(8..22).contains(&hour) {
            continue;
        }
        let quiet = |phone: &&PhoneRef| {
            let phone = phone.borrow();
            !phone.closed && phone.mode == Mode::Idle && !phone.busy() && !phone.silent()
        };
        let phone = actions.borrow().phones.values().find(quiet).cloned();
        let Some(phone) = phone else { continue };
        let now = core.clock.wall();
        let Some(Proposal { key, text, .. }) = of_repairs(actions, move |repairs| repairs.next(now)).await? else { continue };
        let card = json!({
            "id": format!("repair-{key}"), "at": core.clock.wall(), "kind": "repair", "title": "고쳐도 될까요?", "text": text, "asked": false,
            "buttons": [{"label": "고쳐 줘", "do": "repair", "value": key}, {"label": "괜찮아요", "do": "leave", "value": key}],
        });
        let stage = Rc::clone(&actions.borrow().stage);
        stage.card(&device_of(&phone), &card);
    }
}

/// He has pressed one of the two buttons. A repair is made ready like every wish of his, and he is asked again before
/// it is applied.
async fn decide_repair(actions: &ActionsRef, phone: &PhoneRef, chosen: &str, key: &str) -> Result<(), Stop> {
    let about = key.to_owned();
    if let Some(one) = of_repairs(actions, move |repairs| repairs.decided(&about)).await?
        && chosen == "repair"
    {
        dev::start_dev(actions, phone, &one.order).await?;
    }
    Ok(())
}

/// What he has touched on the screen about conversation support, a repair or a card.
pub fn on_support(actions: &ActionsRef, device: &str, message: &Map<String, Value>) {
    let chosen = message.get("do").and_then(Value::as_str).unwrap_or_default();
    // `str(message.get("value") or "")`
    let what = value::said(message, "value");
    let named = message.get("value").and_then(Value::as_str);
    match chosen {
        "job_ask" | "job_answer" => {
            let (at_work, device, chosen) = (Rc::clone(actions), device.to_owned(), chosen.to_owned());
            let press = Box::pin(async move { queue::queue_press(&at_work, &device, &chosen, &what).await });
            queue::queue_work(actions, press, None);
            return;
        }
        "nav_stop" => {
            navigation::stop(actions, device);
            return;
        }
        "nav_mode" => {
            navigation::set_mode(actions, device, &what);
            return;
        }
        // he has put a card away: one that is kept for him is not laid again
        "card_away" | "card_read" => {
            put_away(actions, device, chosen, named, &what);
            return;
        }
        _ => {}
    }
    let (phone, developing) = {
        let actions = actions.borrow();
        (actions.phones.get(device).cloned(), actions.devloop.is_some())
    };
    let Some(phone) = phone else { return };
    let (closed, supported) = {
        let phone = phone.borrow();
        (phone.closed, phone.support.is_some())
    };
    let at_work = Rc::clone(actions);
    let chosen = chosen.to_owned();
    match chosen.as_str() {
        "dev_work" => {
            if !closed && developing {
                actions.borrow_mut().work_open.insert(device.to_owned());
                dev::show_work(actions, device);
            }
        }
        "dev_list" | "dev_ask" | "dev_next" | "dev_join" | "dev_apart" | "dev_drop" if developing => {
            background(actions)
                .spawn("changes", move |_| async move { dev::decide_waiting(&at_work, &phone, &chosen, &what).await.map(drop) });
        }
        "repair" | "leave" => {
            background(actions).spawn("repair", move |_| async move { decide_repair(&at_work, &phone, &chosen, &what).await });
        }
        _ if supported && !closed => {
            let chosen = value::said(message, "do");
            background(actions).spawn("support touched", move |_| async move { support::touched(&phone, &chosen, &what).await });
        }
        _ => {}
    }
}

/// A card that he has put away or read.
fn put_away(actions: &ActionsRef, device: &str, chosen: &str, named: Option<&str>, what: &str) {
    match named {
        Some("job-ask") => {
            if chosen == "card_away" {
                queue::clear_queue_question(actions, device);
            }
        }
        Some("dev-work") => {
            actions.borrow_mut().work_open.remove(device);
        }
        _ => {
            let mut actions = actions.borrow_mut();
            let card = what.strip_prefix("dev-").unwrap_or(what);
            let gone = actions.state.get_mut("dev_kept").and_then(Value::as_object_mut).and_then(|kept| kept.shift_remove(card));
            if gone.is_some_and(|gone| value::truthy(&gone))
                && let Err(why) = phones::save_state(&actions, &actions.state)
            {
                tracing::error!(target: LOG, "a card that was put away could not be written down: {why}");
            }
        }
    }
}

/// The phone went on to its next song by itself: stage it, and get the one after it ready.
///
/// # Errors
/// When what was played cannot be written down.
pub fn on_playback(actions: &ActionsRef, phone: &PhoneRef, track_id: Option<&str>, next_id: Option<&str>) -> Result<(), Stop> {
    let Some(track_id) = track_id.filter(|id| !id.is_empty() && !is_playing(phone, id)) else { return Ok(()) };
    let device = device_of(phone);
    if actions.borrow().phones.get(&device).is_some_and(|newest| !Rc::ptr_eq(newest, phone)) {
        return Ok(());
    }
    if playing_on(phone).is_none()
        && let Some(kept) = kept_playlist(actions, &device)?
    {
        // this gateway was restarted, the phone plays on
        phone.borrow().context.borrow_mut().playlist = Some(Rc::new(RefCell::new(kept)));
    }
    let Some(playing) = playing_on(phone) else { return Ok(()) };
    let (track, after) = {
        let playing = playing.borrow();
        let mut at = None;
        for (n, track) in playing.tracks.iter().enumerate() {
            if id_of(track)? == track_id {
                at = Some(n);
                break;
            }
        }
        let Some(at) = at else { return Ok(()) };
        let track = playing.tracks.get(at).cloned().ok_or_else(|| missing("song in the playlist"))?;
        (track, playing.tracks.get(at.saturating_add(1)).cloned())
    };
    phone.borrow().context.borrow_mut().now_playing = Some(track_id.to_owned());
    {
        let mut playing = playing.borrow_mut();
        playing.filled_at = None;
        playing.up_next = None;
    }
    let radio = |track: &Song| track.borrow().get("radio").is_some_and(value::truthy);
    // her own song is being made, and the next stage is for that
    if !actions.borrow().songs_due.contains_key(&device) {
        if radio(&track) {
            stage_local(actions, phone, Rc::clone(&track), true);
        } else if let Some(made) = songs::at_hand(actions, track_id) {
            songs::perform(actions, &device, made, false);
        } else {
            let (at_work, phone, track) = (Rc::clone(actions), Rc::clone(phone), Rc::clone(&track));
            background(actions).spawn("song staged again", move |_| async move { restage(&at_work, &phone, track).await });
        }
    }
    remember_played(actions, &track.borrow())?;
    if let Some(after) = after.filter(|after| next_id.is_none() && !radio(after)) {
        let (at_work, phone) = (Rc::clone(actions), Rc::clone(phone));
        background(actions).spawn("next song", move |_| async move { songs::get_ready(&at_work, &phone, after).await.map(drop) });
    }
    Ok(())
}

/// The list that was written down for this device.
fn kept_playlist(actions: &ActionsRef, device: &str) -> Result<Option<Playlist>, Stop> {
    let actions = actions.borrow();
    let Some(kept) = actions.state.get("playlist") else { return Ok(None) };
    if kept.get("device").and_then(Value::as_str) != Some(device) {
        return Ok(None);
    }
    let tracks = kept.get("tracks").and_then(Value::as_array).ok_or_else(|| missing("songs in what was kept"))?;
    let tracks = tracks
        .iter()
        .map(|track| track.as_object().map(|track| Rc::new(RefCell::new(track.clone()))).ok_or_else(|| missing("fields of a song")))
        .collect::<Result<_, _>>()?;
    Ok(Some(Playlist {
        tracks,
        coming: Vec::new(),
        query: kept.get("query").map(value::str).ok_or_else(|| missing("query in what was kept"))?,
        preparing: false,
        token: kept.get("token").and_then(Value::as_str).map(str::to_owned),
        filled_at: None,
        up_next: None,
        report: None,
    }))
}

/// A song of the phone's own library goes on the stage (`_stage_local`); `perform`: it plays now.
pub fn stage_local(actions: &ActionsRef, phone: &PhoneRef, track: Song, perform: bool) {
    let core = core_of(actions);
    let Some(id) = track.borrow().get("id").and_then(Value::as_str).filter(|id| local_id(id)).map(str::to_owned) else { return };
    let name = format!("{id}.m4a");
    let file = core.config.media_dir.join(&name);
    if !file.is_file() || file.is_symlink() {
        return;
    }
    let cached = actions.borrow().ready.get(&id).cloned();
    if let Some(cached) = &cached
        && cached.made.get().is_none()
    {
        // it is being made ready just now: staged when that is done
        let (at_work, phone, cached) = (Rc::clone(actions), Rc::clone(phone), Rc::clone(cached));
        background(actions).spawn("staged when ready", move |_| async move {
            let never = Cancel::new();
            spawn::wait(cached.made.wait(&never)).await??;
            if !perform || is_playing(&phone, &id) {
                stage_local(&at_work, &phone, track, perform);
            }
            Ok(())
        });
        return;
    }
    let made = cached.and_then(|cached| cached.made.get().and_then(|made| made.as_ref().ok().cloned()));
    let made = made.unwrap_or_else(|| ready_from_file(actions, &track, id, &file));
    let mut copy = made.borrow().clone();
    let radio = track.borrow().get("radio").is_some_and(value::truthy);
    copy.insert("radio".to_owned(), radio.into());
    copy.insert("path".to_owned(), file.to_string_lossy().into_owned().into());
    copy.insert("url".to_owned(), format!("{}{name}", core.config.media_base).into());
    let device = device_of(phone);
    if perform {
        songs::perform(actions, &device, Rc::new(RefCell::new(copy)), false);
    } else {
        let stage = Rc::clone(&actions.borrow().stage);
        stage.prepare(&device, &copy);
    }
}

/// Nobody has asked for its lyrics yet: a song of the radio, or one that was played before the gateway was restarted.
fn ready_from_file(actions: &ActionsRef, track: &Song, id: String, file: &Path) -> Song {
    let mut kept = track.borrow().clone();
    kept.shift_remove("radio");
    kept.shift_remove("playlist");
    if !kept.contains_key("video") {
        let field = |key| kept.get(key).cloned().unwrap_or_else(|| "".into());
        let video = json!({"title": field("title"), "channel": field("artist")});
        kept.insert("video".to_owned(), video);
    }
    let words = songs::look_for_words(actions, &kept);
    let started = core_of(actions).clock.mono();
    let made = songs::with_recording(actions, Rc::new(RefCell::new(kept)), file, words, started);
    actions.borrow_mut().ready.insert(id, Readying::done(Rc::clone(&made)));
    made
}

/// The stage says nothing when a song fails, so Velody must notice that it never came.
pub fn song_due(actions: &ActionsRef, phone: &PhoneRef, about: &str) {
    let failed: Rc<Promise<()>> = Rc::default();
    let device = device_of(phone);
    actions.borrow_mut().songs_due.insert(device.clone(), Rc::clone(&failed));
    let (at_work, phone, about) = (Rc::clone(actions), Rc::clone(phone), about.to_owned());
    background(actions).spawn("song overdue", move |_| async move {
        let clock = core_of(&at_work).clock.clone();
        let never = Cancel::new();
        // failed or too late: the same to him
        drop(spawn::wait(clock.timeout(SONG_S, failed.wait(&never))).await?);
        let due = at_work.borrow().songs_due.get(&device).is_some_and(|due| Rc::ptr_eq(due, &failed));
        if due {
            at_work.borrow_mut().songs_due.remove(&device);
            let mut news = About::new(about, json!({"failed": "노래를 짓다가 막혔다. 한 번 더 말하면 다시 지어 본다"}));
            NO_MODEL.clone_into(&mut news.plain);
            mind::tell_about(&at_work, &phone, news).await?;
        }
        Ok(())
    });
}

/// What was on the screen, and a song that was still to come, are not wanted any more.
pub fn clear_stage(actions: &ActionsRef, phone: &PhoneRef, anew: bool, song: bool) {
    let device = device_of(phone);
    let stage = {
        let mut actions = actions.borrow_mut();
        actions.songs_due.remove(&device);
        Rc::clone(&actions.stage)
    };
    stage.clear(&device, anew, song);
}

/// Her song is recorded: it is played like any other. Without a track it has failed.
///
/// # Errors
/// What playing it raises.
pub async fn on_song(actions: &ActionsRef, device: &str, track: Option<Track>) -> Result<(), Stop> {
    let Some(mut track) = track else {
        let due = actions.borrow().songs_due.get(device).cloned();
        if let Some(due) = due {
            due.set(());
        }
        return Ok(());
    };
    actions.borrow_mut().songs_due.remove(device);
    if !value::said(&track, "url").starts_with("http") {
        let core = core_of(actions);
        let path = track.get("path").and_then(Value::as_str).ok_or_else(|| missing("path of her song"))?;
        let digest: String = Sha1::digest(path.as_bytes()).iter().take(6).map(|byte| format!("{byte:02x}")).collect();
        let source = PathBuf::from(path);
        let suffix = source.extension().map(|suffix| format!(".{}", suffix.to_string_lossy())).unwrap_or_default();
        let name = format!("song-{digest}{suffix}");
        let media = core.config.media_dir.join(&name);
        match std::fs::remove_file(&media) {
            Ok(()) => {}
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
            Err(why) => return Err(why.into()),
        }
        symlink(&source, &media)?;
        track.insert("url".to_owned(), format!("{}{name}", core.config.media_base).into());
    }
    let generation = generation_of(actions, device).unwrap_or(0);
    let tell = sung(actions, device.to_owned(), Rc::new(RefCell::new(track)), generation);
    phones::deliver(actions, device, tell, LATE_S).await
}

/// What tells her new song to whatever line the phone has then.
fn sung(actions: &ActionsRef, device: String, track: Song, generation: u64) -> Tell {
    let actions = Rc::clone(actions);
    Rc::new(move |phone| {
        let (actions, device, track) = (Rc::clone(&actions), device.clone(), Rc::clone(&track));
        Box::pin(async move { sing(&actions, device, track, generation, &phone).await })
    })
}

async fn sing(actions: &ActionsRef, device: String, track: Song, generation: u64, phone: &PhoneRef) -> Result<(), Stop> {
    let title = track.borrow().get("title").map(value::str).ok_or_else(|| missing("title of her song"))?;
    let mut news = About::new(title.clone(), json!({"state": "벨로디가 지은 노래가 다 됐고 이 말이 끝나면 바로 재생된다"}));
    news.keep = false;
    if !mind::tell_about(actions, phone, news).await? {
        let again = sung(actions, device.clone(), track, generation);
        return phones::deliver(actions, &device, again, LATE_S).await;
    }
    if generation != generation_of(actions, &device).unwrap_or(0) {
        return Ok(());
    }
    let id = id_of(&track)?;
    actions.borrow_mut().ready.insert(id, Readying::done(Rc::clone(&track)));
    match play(actions, phone, vec![track], &title).await {
        Ok(_) => Ok(()),
        Err(SongError::Stop(stop)) => Err(stop),
        Err(why) => Err(Stop::Failed(songs::said(&why).into())),
    }
}

/// In this song she will hold the microphone out to him: what he sings then is no request (`side_talk`).
pub fn on_sing(actions: &ActionsRef, device: &str, moment: &Map<String, Value>) {
    let phone = actions.borrow().phones.get(device).cloned();
    if let Some(phone) = phone {
        // what the stage sends without its fields is no moment
        let moment = serde_json::from_value(Value::Object(moment.clone())).ok();
        phone.borrow().context.borrow_mut().sing = moment;
    }
}

/// What may be asked next of the screen of this device.
pub fn on_next(actions: &ActionsRef, device: &str, asks: Vec<String>) {
    actions.borrow_mut().prepared.insert(device.to_owned(), asks);
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::error::Error;
    use std::os::unix::fs::symlink;

    use serde_json::{Value, json};

    use super::{Taste, rank};

    #[test]
    fn the_radio_takes_his_singer_and_not_what_has_just_played() -> Result<(), Box<dyn Error>> {
        let folder = std::env::temp_dir().join(format!("velody-radio-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        for id in ["older1", "older2", "heard4", "newer5", "nowone"] {
            std::fs::File::create(folder.join(format!("{id}.m4a")))?;
        }
        symlink(folder.join("older1.m4a"), folder.join("linked.m4a"))?;
        // the oldest first; "gone3x" has no file any more
        let history: Vec<Value> = [
            ("older1", "IU", "Blueming"),
            ("older2", "BTS", "Dynamite"),
            ("gone3x", "IU", "좋은 날"),
            ("linked", "IU", "Celebrity"),
            ("heard4", "Day6", "밤 노래"),
            ("newer5", "IU", "Palette"),
            ("nowone", "IU", "밤편지"),
        ]
        .into_iter()
        .map(|(id, artist, title)| json!({"id": id, "artist": artist, "title": title}))
        .collect();
        let taste = Taste {
            now: "nowone".to_owned(),
            following: Value::Null,
            artist: "iu".to_owned(),
            words: HashSet::from(["밤".to_owned(), "노래".to_owned()]),
            token: Some("7".to_owned()),
            media_dir: folder.clone(),
            media_base: "http://m/".to_owned(),
        };
        let ranked = rank(&history, &taste).map_err(|why| format!("{why:?}"));
        std::fs::remove_dir_all(&folder)?;
        let urls: Vec<Value> = ranked?.iter().filter_map(|track| track.get("url").cloned()).collect();
        assert_eq!(urls, [json!("http://m/older1.m4a"), json!("http://m/older2.m4a"), json!("http://m/newer5.m4a")]);
        Ok(())
    }
}
