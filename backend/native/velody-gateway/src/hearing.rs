//! G4, hearing: from frames to a request (`voice_gateway.py`): `on_audio` but for the refusal of half a sample
//! (`line`), `track_speech`, `early_check`, `hold_if_checked`, `early_watchdog`, `began`, `piece_begins`,
//! `piece_ends`, `close_speech`, `open_sentence`, `enqueue_segment`, `recognise`, `hearing`, `still_thinks`, `follow`,
//! `window`, `advance`, `hand_over`, `closing`, `take_back`, `take`, `on_user_text` and what stands around it, and the
//! workers `ticker` and `hearing` with `guarded`; `make_deps` asks `velody_out::voice` itself. Needs `modes` (G2), `speak`
//! (G3), `side_talk` (G5), `support` (G18) and B1.
//!
//! The log never says his words.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use serde_json::{Map, Value};
use velody_logic::audio::{Frames, pcm16_to_f32};
use velody_logic::handover::Stretch;
use velody_logic::memory::Role as Kept;
use velody_logic::phrases::{ALONE_LIST, CANCELS, Patterns};
use velody_logic::protocol::{SAMPLE_RATE, TAP_IDLE_SECONDS, msg};
use velody_logic::py::text;
use velody_logic::voice_gateway::segments::{END_FRAMES, QUICK_FRAMES};
use velody_logic::voice_gateway::sound::{FRAME_SECONDS, rms, wav_bytes};
use velody_logic::voice_gateway::turns::TurnClock;
use velody_serve::socket::Bytes;
use velody_serve::{Cancel, Stop, Task, Turnstile, WhenFull};

use crate::gateway::Core;
use crate::handover::{self, Frame, Handed, Sentence, SentenceRef};
use crate::passed::{Opening, Shows};
use crate::phone::{Answer, ECHO_TAIL_S, Line, Mode, Phone, PhoneRef, Role, Segment, State as PhoneState, Words};
use crate::{android_tasks, line, log, modes, question, side_talk, spawn, speak, support};

/// `TurnClock`: an early stop that no request follows is lifted after this.
const EARLY_HOLD_S: f64 = 5.0;
/// No look ahead before he has spoken 1.5 s,
const EARLY_FIRST_FRAMES: usize = 11;
/// then one per 1.2 s of speech (#89: one recognition per 3 frames starved the finals).
const EARLY_EVERY_FRAMES: usize = 9;
/// A look ahead hears at most so much of what was said last.
const EARLY_HEARS: usize = 45;
/// In a tap a request that is whole by itself is gone on with no longer than this.
const GOES_ON_S: f64 = 4.0;
/// Words that begin sooner than this after the last ones were recognised belong to the same request.
const MERGE_GAP_S: f64 = 0.8;
/// So often a sound without words ("음", a cough) lets him go on with his sentence for another `MERGE_GAP_S`.
const THINKS_TIMES: i64 = 2;
/// Every so many words of his the talk is turned into what she remembers.
const DISTILL_EVERY: u64 = 6;
/// Sound that played this long over his words makes them not surely his; a shorter ad does not.
const SOUND_MIN_S: f64 = 1.0;
/// Sooner after a question than this nobody has seen it: the word was meant for the one before.
const APPROVES_AFTER_S: f64 = 1.0;
/// After she has spoken to people who are there, a tapped talk waits so long for one of them.
const GUESTS_IDLE_S: f64 = 20.0;
/// To a waiting question: no, and stop.
const BARE_STOPS: [&str; 6] = ["그만", "그만해", "그만해요", "그만하세요", "그만해줘", "대화종료"];
/// What he had asked for and has taken back.
const STOPPED: [&str; 2] = ["네, 하지 않을게요.", "네, 그만둘게요."];
const STOP_WHAT: &str = "앞에 하신 말씀은 아직 하지 않았어요. 그만둘까요, 그대로 할까요?";
const GOODBYES: [&str; 2] = ["네, 이따 또 봬요.", "네, 쉬고 있을게요."];
const FAILED: &str = "앗, 그건 하다가 막혔어요. 한 번만 다시 말씀해 주세요.";

/// Of `Phone`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct State {
    /// `FrameAssembler`: the samples that do not fill a frame yet.
    pub uplink: Frames,
    /// What he has said of the utterance that is open, for the looks ahead,
    pub speech: Vec<Frame>,
    pub speech_frames: usize,
    /// the frame the last look ahead went out on,
    pub early_frame: usize,
    /// and the look that is under way.
    pub early_task: Option<Task>,
    /// Requests are taken up in the order he said them, however long one takes.
    pub turns: Turnstile,
    /// The sentence in a tap that is a request by now, and since when.
    pub whole_since: Option<(SentenceRef, f64)>,
    /// Frames of his segment heard while music or a video played.
    pub sound_frames: u32,
    /// His voiced frames since the utterance began.
    pub voiced_frames: u32,
}

fn core_of(phone: &PhoneRef) -> Rc<Core> {
    Rc::clone(&phone.borrow().core)
}

/// `sentence is self._sentence`
fn is_current(phone: &PhoneRef, sentence: &SentenceRef) -> bool {
    phone.borrow().sentence.as_ref().is_some_and(|now| Rc::ptr_eq(now, sentence))
}

/// `frames[from:to]`
fn part(frames: &[Frame], from: i64, to: i64) -> &[Frame] {
    let at = |n: i64| usize::try_from(n.max(0)).map_or(usize::MAX, |n| n.min(frames.len()));
    frames.get(at(from)..at(to)).unwrap_or_default()
}

/// The sound of some frames in one piece.
///
/// # Errors
/// Of no frame at all, as `np.concatenate`.
fn joined(frames: &[Frame]) -> Result<Vec<f32>, Stop> {
    if frames.is_empty() {
        return Err(Stop::Failed("need at least one array to concatenate".into()));
    }
    let mut audio = Vec::with_capacity(frames.iter().map(|frame| frame.len()).sum());
    frames.iter().for_each(|frame| audio.extend_from_slice(frame));
    Ok(audio)
}

/// `(await self.deps.transcribe(wav_bytes(audio))).strip()`
async fn ear(core: &Core, audio: &[f32]) -> Result<String, Stop> {
    let Some(transcribe) = &core.deps.transcribe else { return Err(Stop::Failed("there is no ear".into())) };
    let wav = wav_bytes(audio, SAMPLE_RATE).map_err(|why| Stop::Failed(why.text().into()))?;
    let heard = spawn::wait(transcribe(wav)).await??;
    Ok(text::strip(&heard).to_owned())
}

/// `" ".join(filter(None, (one, other)))`
fn both(one: &str, other: &str) -> String {
    [one, other].into_iter().filter(|words| !words.is_empty()).collect::<Vec<_>>().join(" ")
}

/// One message of sound from the phone.
///
/// # Errors
/// On half a sample, and what hearing it raises.
pub async fn on_audio(phone: &PhoneRef, sound: Bytes) -> Result<(), Stop> {
    receive(phone, |phone| {
        let now = phone.core.clock.mono();
        (phone.last_active, phone.last_uplink) = (now, now);
        android_tasks::private_echo(phone, sound)
    })
}

pub(crate) fn after_hello(phone: &PhoneRef) -> Result<(), Stop> {
    receive(phone, android_tasks::opening)
}

fn receive(phone: &PhoneRef, input: impl FnOnce(&mut Phone) -> android_tasks::Uplink) -> Result<(), Stop> {
    let (now, frames) = {
        let mut phone = phone.borrow_mut();
        // No assembly, recognition, look-ahead or support for possible private echo.
        let sound = match input(&mut phone) {
            android_tasks::Uplink::Hear(sound) => sound,
            android_tasks::Uplink::Wait => return Ok(()),
            android_tasks::Uplink::Discard => {
                phone.hearing.uplink = Frames::default();
                return Ok(());
            }
        };
        let audio = pcm16_to_f32(&sound).map_err(|why| Stop::Failed(format!("{why:?}").into()))?;
        (phone.last_uplink, phone.hearing.uplink.push::<Frame>(&audio))
    };
    for frame in frames {
        let (silent, held) = {
            let phone = phone.borrow();
            (phone.silent(), phone.turn.held == Some(true))
        };
        if silent {
            support::listen(phone, &frame, held);
            continue;
        }
        frame_heard(phone, frame, now);
    }
    Ok(())
}

fn frame_heard(phone: &PhoneRef, frame: Frame, now: f64) {
    let level = rms(&frame);
    let (was_active, cut) = {
        let mut phone = phone.borrow_mut();
        let was_active = phone.vad.active;
        if let Some(sentence) = &phone.sentence {
            let mut sentence = sentence.borrow_mut();
            if let Some(stretch) = sentence.rule.current.and_then(|at| sentence.rule.kept.get_mut(at)) {
                stretch.frames.push(Rc::clone(&frame));
            }
        }
        (was_active, phone.vad.feed(Rc::clone(&frame)))
    };
    if was_active && !phone.borrow().vad.active {
        piece_ends(phone, cut);
    }
    if phone.borrow().vad.active {
        if !was_active {
            piece_begins(phone);
            let mut phone = phone.borrow_mut();
            phone.voiced_since = now;
            (phone.hearing.sound_frames, phone.hearing.voiced_frames) = (0, 0);
        }
        let mut phone = phone.borrow_mut();
        if level > phone.vad.threshold() {
            phone.voiced_at = now;
            let sounds = u32::from(phone.sounds.any());
            phone.hearing.sound_frames = phone.hearing.sound_frames.saturating_add(sounds);
            phone.hearing.voiced_frames = phone.hearing.voiced_frames.saturating_add(1);
        }
    }
    let sounded = {
        let phone = phone.borrow();
        let piece = if phone.vad.active { phone.voiced_since } else { now };
        (phone.vad.active || level > phone.vad.threshold()).then(|| began(&phone, piece))
    };
    if let Some(began) = sounded
        && side_talk::counts(phone, began)
    {
        phone.borrow_mut().turn.user_voice(now);
    }
    track_speech(phone, frame);
}

/// While he is still speaking, keeps the utterance and looks ahead for requests that must be checked.
fn track_speech(phone: &PhoneRef, frame: Frame) {
    let audio = {
        let mut phone = phone.borrow_mut();
        let phone = &mut *phone;
        let state = &mut phone.hearing;
        if !phone.vad.active {
            state.speech.clear();
            (state.speech_frames, state.early_frame) = (0, 0);
            return;
        }
        state.speech.push(frame);
        state.speech_frames = state.speech_frames.saturating_add(1);
        // `is_check` is there when the actions are (`actions.install`)
        if phone.core.deps.on_user_text.is_none() || phone.mode == Mode::Idle || phone.early_held || phone.transcribing {
            return;
        }
        let since = state.early_frame.max(EARLY_FIRST_FRAMES.saturating_sub(EARLY_EVERY_FRAMES));
        if state.speech_frames.saturating_sub(since) < EARLY_EVERY_FRAMES {
            return;
        }
        if state.early_task.as_ref().is_some_and(|task| !task.is_done()) {
            return; // one look ahead in flight at a time; the next goes out as soon as it is done
        }
        state.early_frame = state.speech_frames;
        let older = state.speech.len().saturating_sub(EARLY_HEARS);
        state.speech.get(older..).unwrap_or_default().iter().flat_map(|frame| frame.iter().copied()).collect::<Vec<_>>()
    };
    let task = crate::phone::spawn(phone, "early check", |phone| async move { early_check(&phone, &audio).await });
    phone.borrow_mut().hearing.early_task = Some(task);
}

/// Transcribes what has been said so far; a check request stops the conversation at once. The conversation answers well
/// before the utterance is over, so waiting for the final transcript lets it guess at facts that are still being looked
/// up.
async fn early_check(phone: &PhoneRef, audio: &[f32]) -> Result<(), Stop> {
    let core = core_of(phone);
    {
        let mut phone = phone.borrow_mut();
        let (since, now) = (phone.voiced_since, core.clock.mono());
        if comes_and_goes_with_her(&mut phone, since, now) {
            return Ok(()); // it may be she; when it goes on after her, the next look tells
        }
    }
    let heard = match ear(&core, audio).await {
        Ok(heard) => heard,
        Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        Err(Stop::Failed(why)) => {
            tracing::debug!(target: log::GATEWAY, "early check failed: {why}");
            return Ok(());
        }
    };
    let speech = phone.borrow().speech.clone();
    if let Some(speech) = speech {
        // applause does not end, and "그만" in it counts; the sentence as a whole is looked at later
        let _early = speech.hears(&heard, false);
        return Ok(());
    }
    let (words, began) = {
        let mut phone = phone.borrow_mut();
        if heard.is_empty() || !phone.vad.active || core.phrases.is_hallucination(&heard) {
            return Ok(());
        }
        let sing = phone.context.borrow().sing.clone();
        if phone.side.to_sing(sing.as_ref(), phone.voiced_since).is_some() {
            return Ok(()); // while he is asked to sing only the whole of what he says can tell
        }
        phone.words_at = core.clock.mono();
        let sentence = phone.sentence.as_ref().map(|sentence| sentence.borrow().rule.text()).unwrap_or_default();
        (both(&sentence, &heard), began(&phone, phone.voiced_since))
    };
    side_talk::hears(phone, &words, began);
    hold_if_checked(phone, &heard).await
}

/// Holds the conversation the moment what he is saying needs checking or asks something: the phone shows that she thinks
/// before the mind has decided. In continuous mode it goes on, and the action runs beside it.
async fn hold_if_checked(phone: &PhoneRef, heard: &str) -> Result<(), Stop> {
    {
        let mut phone = phone.borrow_mut();
        // they are to hear her first word, and not the one with which she would have answered him
        let to_people = velody_logic::speech::likely(&phone.core.patterns.speech, heard)?;
        if phone.mode == Mode::Continuous && !to_people || phone.mode == Mode::Idle || phone.early_held {
            return Ok(());
        }
        if phone.mode == Mode::Tap && !phone.side.turned_to_her() {
            return Ok(()); // talk in the room
        }
        let checked = phone.core.deps.on_user_text.is_some() && phone.core.phrases.needs_checking(heard);
        if !to_people && !checked {
            return Ok(());
        }
        tracing::info!(target: log::GATEWAY, "session {} early hold", phone.id);
        phone.early_held = true;
    }
    modes::hold(phone).await?;
    drop(crate::phone::spawn(phone, "early watchdog", |phone| async move { early_watchdog(&phone).await }));
    Ok(())
}

async fn early_watchdog(phone: &PhoneRef) -> Result<(), Stop> {
    let clock = phone.borrow().core.clock.clone();
    spawn::wait(clock.sleep(EARLY_HOLD_S)).await?;
    if !std::mem::take(&mut phone.borrow_mut().early_held) {
        return Ok(());
    }
    modes::release(phone, true).await
}

/// When the sentence began that goes on with the utterance that began at `piece`. Once she has begun to answer it, what
/// he adds stands alone.
fn began(phone: &Phone, piece: f64) -> f64 {
    let Some(sentence) = &phone.sentence else { return piece };
    let sentence = sentence.borrow();
    if !sentence.rule.open() || sentence.rule.handed.as_ref().is_some_and(|handed| !handed.rule.borrow().said.is_empty()) {
        return piece;
    }
    // begun before he muted
    if phone.side.held(piece) && !phone.side.held(sentence.rule.began) { piece } else { sentence.rule.began }
}

/// He starts to speak: a new sentence, or more of the one he may still go on with.
fn piece_begins(phone: &PhoneRef) {
    let sentence = open_sentence(phone);
    // and it stays so to the end of the sentence
    if !sentence.borrow().rule.open() {
        // A wake call, a song and, without the playback reference, her own voice are left the longer pause.
        let may = {
            let phone = phone.borrow();
            phone.aecho && !phone.sounds.any()
        };
        let quick = may && answers_at_once(phone);
        let mut sentence = sentence.borrow_mut();
        sentence.rule.quick = quick;
        if !quick {
            sentence.rule.current = None;
        }
    }
    let mut phone = phone.borrow_mut();
    let mut sentence = sentence.borrow_mut();
    phone.vad.end_frames = if sentence.rule.quick { QUICK_FRAMES } else { END_FRAMES };
    if sentence.rule.quick && sentence.rule.current.is_none() {
        let at = sentence.rule.keep(Stretch { frames: phone.vad.speech.clone(), ..Stretch::new("") });
        sentence.rule.current = Some(at);
        sentence.rule.stretches.push(at);
    }
}

/// He pauses, or has finished. `audio`: what he has just said; `None` when it is too short to be an utterance.
fn piece_ends(phone: &PhoneRef, audio: Option<Vec<f32>>) {
    let Some(sentence) = phone.borrow().sentence.clone() else { return };
    let current = sentence.borrow().rule.current;
    let Some(at) = current else {
        if let Some(audio) = audio {
            enqueue_segment(phone, audio);
        }
        return;
    };
    let (size, last) = {
        let phone = phone.borrow();
        let mut sentence = sentence.borrow_mut();
        let Some(stretch) = sentence.rule.kept.get(at) else { return };
        let frames = i64::try_from(stretch.frames.len()).unwrap_or(i64::MAX);
        let size = frames.saturating_sub(i64::try_from(phone.vad.tail).unwrap_or(i64::MAX));
        // 30 s: what follows is recognised by itself
        let last = frames.saturating_sub(stretch.skip) >= i64::try_from(phone.vad.max_frames).unwrap_or(i64::MAX);
        if last {
            sentence.rule.current = None;
        }
        (size, last)
    };
    recognise(phone, &sentence, at, size, audio.is_none(), last);
}

/// Hands over what he said so far as it is.
pub fn close_speech(phone: &PhoneRef) {
    let audio = {
        let mut phone = phone.borrow_mut();
        if !phone.vad.active {
            return;
        }
        phone.vad.flush()
    };
    piece_ends(phone, audio);
}

fn open_sentence(phone: &PhoneRef) -> SentenceRef {
    let sentence = {
        let mut phone = phone.borrow_mut();
        if let Some(sentence) = &phone.sentence {
            return Rc::clone(sentence);
        }
        let sentence = SentenceRef::new(RefCell::new(Sentence::default()));
        sentence.borrow_mut().rule.heard_at = phone.core.clock.mono();
        phone.sentence = Some(Rc::clone(&sentence));
        sentence
    };
    let followed = Rc::clone(&sentence);
    drop(crate::phone::spawn(phone, "follow", |phone| async move { follow(&phone, &followed).await }));
    sentence
}

/// An utterance that is recognised by itself.
fn enqueue_segment(phone: &PhoneRef, audio: Vec<f32>) {
    let sentence = open_sentence(phone);
    let at = {
        let mut sentence = sentence.borrow_mut();
        let at = sentence.rule.keep(Stretch { frames: vec![Frame::from(audio)], ..Stretch::new("") });
        sentence.rule.stretches.push(at);
        at
    };
    recognise(phone, &sentence, at, 1, false, true);
}

fn recognise(phone: &PhoneRef, sentence: &SentenceRef, stretch: usize, size: i64, short: bool, last: bool) {
    let phone = phone.borrow();
    let now = phone.core.clock.mono();
    // Sound over his words makes them not surely his: a second of it, or half of what he said (a video's short last
    // line), whichever is less. A shorter ad over a longer answer does not.
    let least = SOUND_MIN_S.min(f64::from(phone.hearing.voiced_frames) * FRAME_SECONDS / 2.0);
    let over = f64::from(phone.hearing.sound_frames) * FRAME_SECONDS >= least && least > 0.0;
    let seconds = {
        let sentence = sentence.borrow();
        let samples: usize =
            sentence.rule.kept.get(stretch).map_or(0, |one| part(&one.frames, one.skip, size).iter().map(|frame| frame.len()).sum());
        samples as f64 / f64::from(SAMPLE_RATE)
    };
    let segment = Segment {
        sentence: Rc::clone(sentence),
        stretch,
        size,
        // `or`: 0.0 is none
        began: if phone.voiced_since == 0.0 { now - seconds } else { phone.voiced_since },
        ended: if phone.voiced_at == 0.0 { now } else { phone.voiced_at },
        over: phone.sounds.any() || over,
        short,
        last,
    };
    drop(phone.segments.put(segment, WhenFull::DropOldest));
}

/// Recognises the utterances, one after the other.
async fn hearing(phone: PhoneRef) -> Result<(), Stop> {
    let segments = phone.borrow().segments.clone();
    loop {
        let segment = spawn::wait(segments.get()).await?;
        take_in(&phone, &segment).await?;
    }
}

async fn take_in(phone: &PhoneRef, segment: &Segment) -> Result<(), Stop> {
    let sentence = &segment.sentence;
    if !is_current(phone, sentence) {
        return Ok(()); // he has taken it back
    }
    let core = core_of(phone);
    let heard_at = core.clock.mono();
    let with_her = comes_and_goes_with_her(&mut phone.borrow_mut(), segment.began, segment.ended);
    if with_her && !speaks_to_her(phone, segment).await? {
        if !sentence.borrow().rule.open() {
            sentence.borrow_mut().rule.heard_at = core.clock.mono();
        }
        still_thinks(&core, sentence);
        return Ok(());
    }
    let audio = {
        let mut sentence = sentence.borrow_mut();
        let Some(stretch) = sentence.rule.kept.get_mut(segment.stretch) else {
            return Err(Stop::Failed("a segment of no stretch".into()));
        };
        let audio = joined(part(&stretch.frames, stretch.skip, segment.size))?;
        if segment.last {
            stretch.frames = Vec::new();
        }
        audio
    };
    phone.borrow_mut().transcribing = true;
    let told = ear(&core, &audio).await;
    phone.borrow_mut().transcribing = false;
    {
        let mut sentence = sentence.borrow_mut();
        if let Some(stretch) = sentence.rule.kept.get_mut(segment.stretch) {
            stretch.read = segment.size;
        }
        if !sentence.rule.open() {
            sentence.rule.heard_at = core.clock.mono(); // a sound that he may still go on from
        }
    }
    let mut heard = match told {
        Ok(heard) => heard,
        Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        Err(Stop::Failed(why)) => {
            tracing::warn!(target: log::GATEWAY, "stt failed: {why}");
            phone.borrow_mut().invited_at = core.clock.mono(); // what he said is not known: she need not wait for it
            return Ok(());
        }
    };
    if !is_current(phone, sentence) {
        return Ok(()); // and so he has while it was recognised
    }
    if sentence.borrow().rule.open() {
        heard = core.phrases.without_fillers(&heard);
    }
    if heard.is_empty() {
        still_thinks(&core, sentence);
        return Ok(());
    }
    let id = phone.borrow().id.clone();
    let seconds = audio.len() as f64 / f64::from(SAMPLE_RATE);
    tracing::info!(target: log::GATEWAY, "session {id} heard {seconds:.1}s in {:.2}s", core.clock.mono() - heard_at);
    if core.phrases.is_hallucination(&heard) {
        tracing::info!(target: log::GATEWAY, "session {id} dropped a speech recognition phantom");
        still_thinks(&core, sentence);
        return Ok(());
    }
    let speech = phone.borrow().speech.clone();
    if speech.is_some_and(|speech| !speech.hears(&heard, true)) {
        return Ok(()); // laughter, applause and talk in the room ask for nothing
    }
    // Her own voice coming back through the microphone is told by timing alone: she was speaking in the second before
    // he stopped, so what was heard while he "spoke" was her. Judged by when he stopped speaking, not by when
    // recognition finished: words he finished before she replied are his, however long recognition took, and a slow
    // recognition does not let her voice pass as his. A phone with a playback reference cancels it there (`aecho`), and
    // what shares words with her last sentence is never dropped for that (measured 2026-12-22: the text rule caught no
    // echo and dropped 5 real utterances).
    let echo = {
        let mut phone = phone.borrow_mut();
        !phone.aecho && phone.velody_spoke_around(segment.ended)
    };
    if echo {
        tracing::info!(target: log::GATEWAY, "session {id} dropped words heard while Velody speaks");
        return Ok(());
    }
    if side_talk::sings(phone, &heard, segment.began).await? {
        return Ok(());
    }
    if segment.short && !sentence.borrow().rule.open() && !ALONE_LIST.contains(&core.phrases.normalize(&heard).as_str()) {
        tracing::info!(target: log::GATEWAY, "session {id} dropped a short sound taken for words");
        return Ok(());
    }
    merge(phone, segment, heard).await
}

/// What a sentence of his ends with after the part he had said already.
enum Closing {
    Cancel(String),
    Farewell(String),
}

/// The words recognised for `segment` go into its sentence.
async fn merge(phone: &PhoneRef, segment: &Segment, heard: String) -> Result<(), Stop> {
    let sentence = &segment.sentence;
    let core = core_of(phone);
    let (was_open, before, was_fresh) = {
        let mut sentence = sentence.borrow_mut();
        let was = (sentence.rule.open(), sentence.rule.text(), sentence.rule.fresh);
        if let Some(stretch) = sentence.rule.kept.get_mut(segment.stretch) {
            stretch.text.clone_from(&heard);
        }
        was
    };
    if core.phrases.normalize(&sentence.borrow().rule.text()) == core.phrases.normalize(&before) {
        still_thinks(&core, sentence);
        return Ok(());
    }
    let mut closed = None;
    let mut whole = None;
    let mut said = before.clone();
    if was_open {
        if said.is_empty() {
            said = sentence.borrow().rule.handed.as_ref().map(|handed| handed.all_words()).unwrap_or_default();
        }
        // A reply to a question is a sentence by itself, and so is a stop word.
        whole = if phone.borrow().question.is_some() || CANCELS.contains(&core.phrases.normalize(&said).as_str()) {
            Some(true)
        } else {
            core.phrases.complete(&said)
        };
        if whole != Some(false) {
            closed = closing(&core.phrases, &sentence.borrow().rule.text(), &before);
        }
    }
    let cancels = matches!(closed, Some(Closing::Cancel(_)));
    let cut = match &closed {
        Some(Closing::Cancel(words)) => {
            let phone = phone.borrow();
            tracing::info!(target: log::GATEWAY, "session {} stopped", phone.id);
            let reply = if whole == Some(true) { Patterns::another(&STOPPED, &phone.said).unwrap_or(STOP_WHAT) } else { STOP_WHAT };
            sentence.borrow_mut().rule.stop(segment.stretch, segment.size, words, reply)
        }
        Some(Closing::Farewell(words)) => sentence.borrow_mut().rule.closes(segment.stretch, segment.size, &before, words),
        None => true,
    };
    if !cut {
        // as `list.index` of a stretch that `answered` has let go
        return Err(Stop::Failed("the stretch is not of the sentence".into()));
    }
    let joined = {
        let mut sentence = sentence.borrow_mut();
        let rule = &mut sentence.rule;
        let farewell = match &closed {
            Some(Closing::Farewell(words)) => words.as_str(),
            _ => {
                rule.farewell = None;
                ""
            }
        };
        if closed.is_none()
            && let Some(stop) = rule.stop_word
            && core.phrases.complete(&heard) == Some(true)
            && !core.phrases.leans(&heard)
        {
            // it has done its work, and what he says now stands alone
            if let Some(stop) = rule.kept.get_mut(stop) {
                stop.text.clear();
            }
            rule.stop_word = None;
        }
        if !was_open || cancels {
            (rule.began, rule.over_sound) = (segment.began, false);
        }
        rule.over_sound = rule.over_sound || segment.over;
        rule.fresh = was_fresh || !matches!(closed, Some(Closing::Farewell(_)));
        both(&rule.text(), farewell)
    };
    {
        let now = core.clock.mono();
        let mut sentence = sentence.borrow_mut();
        (sentence.rule.heard_at, sentence.rule.waited) = (now, 0);
        phone.borrow_mut().words_at = now;
    }
    let began = began(&phone.borrow(), segment.began);
    side_talk::hears(phone, &joined, began); // invites her to answer when they are for her
    let text = sentence.borrow().rule.text();
    hold_if_checked(phone, &text).await?;
    advance(phone, sentence);
    Ok(())
}

/// A sound without words after what he has said: he may be looking for the rest of it. With a pause of 0.7 to 1.0 s on
/// either side of an "음" half an order went out in 24 of 60 sentences. Coughs do not hold an order up for ever.
fn still_thinks(core: &Core, sentence: &SentenceRef) {
    let mut sentence = sentence.borrow_mut();
    if sentence.rule.open() && sentence.rule.waited < THINKS_TIMES {
        sentence.rule.waited = sentence.rule.waited.saturating_add(1);
        sentence.rule.heard_at = core.clock.mono();
    }
}

/// Whether his words are for Velody whatever they are: he tapped, or a conversation is open. While music plays in one,
/// what is heard may be the song.
fn answers_at_once(phone: &PhoneRef) -> bool {
    let (mode, music) = {
        let phone = phone.borrow();
        (phone.mode, phone.music_playing())
    };
    mode == Mode::Tap || mode == Mode::Continuous && (!music || modes::addressed(phone))
}

/// Looks again and again whether the sentence is over.
async fn follow(phone: &PhoneRef, sentence: &SentenceRef) -> Result<(), Stop> {
    let clock = phone.borrow().core.clock.clone();
    while is_current(phone, sentence) {
        let left = {
            let sentence = sentence.borrow();
            sentence.rule.heard_at + window(&sentence) - clock.mono()
        };
        spawn::wait(clock.sleep(if 0.0 < left && left < 0.05 { left } else { 0.05 })).await?;
        advance(phone, sentence);
    }
    Ok(())
}

/// He may go on with it so long after its last words were recognised. What is found out sooner by the quicker detector
/// is waited for longer: he may pause as long as ever.
fn window(sentence: &Sentence) -> f64 {
    let frames = if sentence.rule.quick { END_FRAMES.saturating_sub(QUICK_FRAMES) } else { 0 };
    MERGE_GAP_S + frames as f64 * FRAME_SECONDS
}

/// Hands over what he said. A pause in the middle of a sentence cuts it into pieces, and each piece alone makes a wrong
/// request: words that are not surely for Velody wait until he has stopped for `MERGE_GAP_S`. Those that are go out at
/// once, and until then the request may be taken back (`handover`).
fn advance(phone: &PhoneRef, sentence: &SentenceRef) {
    if !is_current(phone, sentence) {
        return;
    }
    let goes_on_too_long = {
        let phone = phone.borrow();
        phone.side.one_request(phone.side_mode())
            && phone
                .hearing
                .whole_since
                .as_ref()
                .is_some_and(|(whole, since)| Rc::ptr_eq(whole, sentence) && phone.core.clock.mono() - since > GOES_ON_S)
            && !(sentence.borrow().rule.fresh || phone.transcribing || !phone.segments.is_empty())
    };
    if goes_on_too_long {
        // people go on talking, and he would never be answered: what is being said now stands alone
        if let Some(handed) = &sentence.borrow().rule.handed {
            handed.settle();
        }
        let active = {
            let mut phone = phone.borrow_mut();
            phone.sentence = None;
            phone.vad.active
        };
        if active {
            piece_begins(phone);
        }
        return;
    }
    if phone.borrow().boss_goes_on() {
        return;
    }
    let over = phone.borrow().core.clock.mono() - sentence.borrow().rule.heard_at >= window(&sentence.borrow());
    if over {
        phone.borrow_mut().sentence = None;
    }
    if sentence.borrow().rule.fresh && (over || answers_at_once(phone)) {
        hand_over(phone, sentence);
    }
    if !over {
        return;
    }
    let Some(request) = sentence.borrow().rule.handed.clone() else { return };
    request.settle();
    let bye = {
        let sentence = sentence.borrow();
        let rule = &sentence.rule;
        rule.farewell
            .and_then(|at| rule.kept.get(at))
            .map(|farewell| Handed::new(farewell.text.clone(), rule.heard_at, rule.over_sound, &Sentence::default()))
    };
    if let Some(bye) = bye {
        bye.settle();
        let mut held = phone.borrow_mut();
        held.busy_actions = held.busy_actions.saturating_add(1);
        drop(held);
        drop(crate::phone::spawn(phone, "take", |phone| async move { take(&phone, bye, Some(request)).await }));
    }
}

/// Hands the words of `sentence` over, in the place of the request that was made of its beginning.
fn hand_over(phone: &PhoneRef, sentence: &SentenceRef) {
    let (text, earlier, stopped, reply, began, over_sound) = {
        let mut sentence = sentence.borrow_mut();
        let rule = &mut sentence.rule;
        let text = rule.text();
        let earlier = rule.handed.clone();
        rule.fresh = false;
        let stopped = std::mem::take(&mut rule.stopped);
        (text, earlier, stopped, std::mem::take(&mut rule.reply), rule.began, rule.over_sound)
    };
    let core = core_of(phone);
    let handed = match &earlier {
        Some(earlier) if !stopped => earlier.goes_on(text.clone(), over_sound),
        _ => {
            let seq = earlier.as_ref().and_then(|earlier| {
                let rule = earlier.rule.borrow();
                rule.seq.filter(|_| rule.said.is_empty())
            });
            let only_stops = CANCELS.contains(&core.phrases.normalize(&text).as_str()) && phone.borrow().question.is_none();
            let handed = Handed::new(text.clone(), began, over_sound, &sentence.borrow());
            {
                let mut rule = handed.rule.borrow_mut();
                rule.seq = seq;
                if only_stops {
                    rule.reply = reply;
                }
            }
            handed
        }
    };
    if let Some(earlier) = &earlier {
        let what = if stopped {
            "stopped"
        } else if earlier.rule.borrow().said.is_empty() {
            "taken back"
        } else {
            "answered already"
        };
        {
            let mut phone = phone.borrow_mut();
            tracing::info!(target: log::GATEWAY, "session {} goes on: {what}", phone.id);
            // until `take` ends: the conversation is not given back between the two
            phone.busy_actions = phone.busy_actions.saturating_add(1);
        }
        take_back(phone, earlier);
    }
    sentence.borrow_mut().rule.handed = Some(Rc::clone(&handed));
    {
        let mut phone = phone.borrow_mut();
        let another = phone.hearing.whole_since.as_ref().is_none_or(|(whole, _)| !Rc::ptr_eq(whole, sentence));
        if another && core.phrases.complete(&text) == Some(true) {
            phone.hearing.whole_since = Some((Rc::clone(sentence), core.clock.mono()));
        }
    }
    phone.borrow_mut().taking.push(Rc::clone(&handed));
    drop(crate::phone::spawn(phone, "take", |phone| async move { take(&phone, handed, earlier).await }));
}

/// What `text` ends with after `before`, the part of it he had said already (it may be spelled a little differently now):
/// `None` when he has said anything else.
fn closing(phrases: &Patterns, text: &str, before: &str) -> Option<Closing> {
    let without = phrases.without_call(text);
    let words = text::split(&without);
    let said = phrases.normalize(before).chars().count();
    for n in (0..words.len()).rev() {
        let (head, tail) = words.split_at_checked(n)?;
        if phrases.normalize(&head.join(" ")).chars().count().abs_diff(said)
            > said.checked_div(6).unwrap_or(0).saturating_add(usize::from(said != 0))
        {
            continue;
        }
        let rest = tail.join(" ");
        let plain = phrases.normalize(&rest);
        if CANCELS.contains(&plain.as_str()) {
            return Some(Closing::Cancel(rest));
        }
        if phrases.match_stop(&rest) || BARE_STOPS.contains(&plain.as_str()) {
            return Some(Closing::Farewell(rest));
        }
    }
    None
}

/// Nothing more is done for `handed`. Unless she has begun to answer it, no trace of it is left.
fn take_back(phone: &PhoneRef, handed: &Handed) {
    handed.withdraw();
    let Some(line) = handed.line.borrow().clone() else { return };
    let answered = !handed.rule.borrow().said.is_empty();
    side_talk::taken_back(phone, line.id, answered);
    if !answered {
        phone.borrow_mut().transcript.retain(|one| !Rc::ptr_eq(one, &line));
    }
}

/// Handles one request, once nothing works for the one it replaces any more, and after the ones he said before.
async fn take(phone: &PhoneRef, handed: Rc<Handed>, earlier: Option<Rc<Handed>>) -> Result<(), Stop> {
    let done = handle(phone, &handed, earlier.as_deref()).await;
    phone.borrow_mut().taking.retain(|one| !Rc::ptr_eq(one, &handed));
    let done = match done {
        Err(Stop::Failed(why)) => {
            tracing::error!(target: log::GATEWAY, "session {} failed to handle a request: {why}", phone.borrow().id);
            Ok(())
        }
        other => other,
    };
    if earlier.is_some() {
        work_ends(phone).await?;
    }
    done
}

async fn handle(phone: &PhoneRef, handed: &Rc<Handed>, earlier: Option<&Handed>) -> Result<(), Stop> {
    handed.enter()?;
    if let Some(earlier) = earlier {
        spawn::wait(earlier.gone()).await?;
    }
    let turns = phone.borrow().hearing.turns.clone();
    let _turn = spawn::wait(turns.enter()).await?;
    let (text, began, over_sound, stops) = {
        let rule = handed.rule.borrow();
        (rule.text.clone(), rule.began, rule.over_sound, !rule.reply.is_empty())
    };
    if stops { tell_stopped(phone, handed).await } else { on_user_text(phone, &text, false, Some(began), over_sound, None).await }
}

/// What he had asked for is not done: he hears that, and the conversation keeps it.
async fn tell_stopped(phone: &PhoneRef, handed: &Rc<Handed>) -> Result<(), Stop> {
    let (text, reply) = {
        let mut rule = handed.rule.borrow_mut();
        let text = rule.text.clone();
        rule.words.clone_from(&text);
        (text, rule.reply.clone())
    };
    speak::show_said(phone, &text, Some(Rc::clone(handed))).await?;
    spawn::wait(handover::sentence_over(&Cancel::new())).await??;
    {
        let mut phone = phone.borrow_mut();
        phone.early_held = false;
        phone.transcript.push(Line::new(Role::User, Words::Plain(text.clone())));
    }
    keep_said(phone, &text, false);
    speak::report(phone, &reply, false, false).await?;
    Ok(())
}

/// He cannot go on. `line_lost`: the line has dropped, and a request he had finished is still carried out, and half of one
/// is not. When he has left himself, what he has just said is cancelled with the conversation.
///
/// # Errors
/// What taking it back raises.
pub async fn sentence_ends(phone: &PhoneRef, line_lost: bool) -> Result<(), Stop> {
    // what is still being recognised of it belongs to nobody
    let Some(sentence) = phone.borrow_mut().sentence.take() else { return Ok(()) };
    let (handed, fresh) = {
        let sentence = sentence.borrow();
        (sentence.rule.handed.clone(), sentence.rule.fresh)
    };
    let Some(handed) = handed else { return Ok(()) };
    if line_lost && !phone.borrow().boss_goes_on() && !fresh {
        handed.settle();
        return Ok(());
    }
    take_back(phone, &handed);
    spawn::wait(handed.gone()).await?;
    Ok(())
}

/// Whether an utterance began while she could be heard in his car, and was over when she was. While he holds the screen
/// she is silent and all of it is his.
///
/// In his car her voice comes out of the loudspeakers and goes back in through the microphone, and what the canceller
/// leaves of it was taken for his words on 2026-12-24. A sound cuts her short (`play_clip`): he goes on then, and what
/// comes back of her ends with her.
fn comes_and_goes_with_her(phone: &mut Phone, began: f64, ended: f64) -> bool {
    phone.in_car
        && phone.speech.is_none()
        && !phone.side.held(began)
        && phone.voice_marks().iter().any(|&at| began - ECHO_TAIL_S <= at && at <= began)
        && phone.velody_spoke_around(ended)
}

/// Whether the last piece of `segment`, heard while she spoke, is something he says into her words all the same: her
/// name, an order, a stop, an answer of one word, and she is not saying that herself. If not, it is silence from here on.
async fn speaks_to_her(phone: &PhoneRef, segment: &Segment) -> Result<bool, Stop> {
    let core = core_of(phone);
    let sentence = &segment.sentence;
    let (from, audio) = {
        let sentence = sentence.borrow();
        let Some(stretch) = sentence.rule.kept.get(segment.stretch) else { return Ok(true) };
        let from = stretch.skip.max(stretch.read);
        (from, joined(part(&stretch.frames, from, segment.size)))
    };
    phone.borrow_mut().transcribing = true;
    let told = match audio {
        Ok(audio) => ear(&core, &audio).await,
        Err(why) => Err(why),
    };
    phone.borrow_mut().transcribing = false;
    let heard = match told {
        Ok(heard) => heard,
        Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        Err(Stop::Failed(why)) => {
            tracing::warn!(target: log::GATEWAY, "stt failed: {why}");
            return Ok(true);
        }
    };
    let phrases = &core.phrases;
    let n = phrases.normalize(&heard);
    let id = {
        let phone = phone.borrow();
        let saying = &phone.said;
        // "네" is in many a word
        let hers = if n.chars().count() > 3 {
            phrases.normalize(saying).contains(&n)
        } else {
            text::split(saying).into_iter().any(|word| phrases.normalize(word) == n)
        };
        let to_her = !n.is_empty()
            && !hers
            && (ALONE_LIST.contains(&n.as_str())
                || BARE_STOPS.contains(&n.as_str())
                || phrases.called(&heard)
                || phrases.requests(&heard)
                || phrases.withdraws(&heard)
                || phrases.match_stop(&heard));
        if to_her {
            return Ok(true);
        }
        phone.id.clone()
    };
    tracing::info!(target: log::GATEWAY, "session {id} dropped words that came and went with Velody's own");
    let mut sentence = sentence.borrow_mut();
    if let Some(stretch) = sentence.rule.kept.get_mut(segment.stretch) {
        let to = usize::try_from(segment.size.max(0)).unwrap_or(usize::MAX).min(stretch.frames.len());
        let from = usize::try_from(from.max(0)).unwrap_or(usize::MAX).min(to);
        for frame in stretch.frames.get_mut(from..to).unwrap_or_default() {
            *frame = Frame::from(vec![0.0; frame.len()]);
        }
        stretch.read = segment.size;
    }
    Ok(false)
}

/// Words that did not come through the microphone, handled as if he had said them. The conversation did not hear them,
/// so it is muted and Velody answers. `touched`: he touched a button the screen's model wrote.
///
/// # Errors
/// What the request raises.
pub async fn unheard(phone: &PhoneRef, text: &str, touched: bool) -> Result<(), Stop> {
    // Neither a model-written button nor the operator's injection may open a task or answer a question with one.
    if android_tasks::request(&phone.borrow(), text).is_some() {
        return Ok(());
    }
    let core = core_of(phone);
    let corrected = corrected_words(&core, text);
    if corrected != text && android_tasks::request(&phone.borrow(), &corrected).is_some() {
        return Ok(());
    }
    if phone.borrow().silent() {
        return support::heard(phone, text, core.clock.wall(), true).await;
    }
    let opened = {
        let mut phone = phone.borrow_mut();
        let idle = phone.mode == Mode::Idle;
        if idle {
            phone.mode = Mode::Tap;
            phone.turn = TurnClock::new(core.clock.mono());
        }
        idle
    };
    if opened {
        line::send_json(phone, msg("mode", [("mode", Value::from("tap")), ("reason", Value::from("say"))])).await?;
    }
    {
        let mut phone = phone.borrow_mut();
        phone.cut = true;
        phone.context.borrow_mut().unheard = Some(text.to_owned());
        phone.busy_actions = phone.busy_actions.saturating_add(1);
    }
    let done = as_said(phone, text, touched, corrected).await;
    work_ends(phone).await?;
    done
}

async fn as_said(phone: &PhoneRef, text: &str, touched: bool, corrected: String) -> Result<(), Stop> {
    let muted = touched || phone.borrow().mode != Mode::Continuous;
    if muted {
        modes::hold(phone).await?;
    }
    let (now, over_sound) = {
        let phone = phone.borrow();
        (phone.core.clock.mono(), phone.sounds.any())
    };
    on_user_text(phone, text, touched, Some(now), over_sound, Some(corrected)).await
}

/// Whether `text`, heard after the waiting question was asked and over no other sound, presses its first button: it is
/// `consent.APPROVAL`, nobody else is there to have said it, it is not her saying it, and the question has stood there
/// long enough to be the one he means.
fn approved_aloud(phone: &mut Phone, text: &str, began: Option<f64>) -> Result<bool, Stop> {
    let Some(question) = phone.question.clone() else { return Ok(false) };
    let Some(began) = began else { return Ok(false) };
    if !question.by_word || began - question.posted_at < APPROVES_AFTER_S {
        return Ok(false);
    }
    let core = Rc::clone(&phone.core);
    let consent = &core.patterns.actions.consent;
    let approves = consent.approves_aloud(text).map_err(|why| Stop::Failed(format!("{why:?}").into()))?;
    if !approves || phone.has_guests() {
        return Ok(false);
    }
    let aloud = format!("{} {}", question.text, phone.said);
    Ok(!(consent.quotes_approval(&aloud) && phone.velody_spoke_around(began)))
}

fn corrected_words(core: &Core, heard: &str) -> String {
    core.deps
        .memory
        .as_ref()
        .and_then(|memory| log::spared("the corrections he has taught her", false, memory.apply_corrections(heard)))
        .unwrap_or_else(|| heard.to_owned())
}

/// `began`: when he started to say `heard` (`None`: unknown, counted as now). `over_sound`: music or a video played on
/// the phone while it was heard, so the microphone may carry that and not him. Typed words were checked before
/// opening a turn and carry their correction already.
async fn on_user_text(
    phone: &PhoneRef,
    heard: &str,
    touched: bool,
    began: Option<f64>,
    over_sound: bool,
    supplied: Option<String>,
) -> Result<(), Stop> {
    let core = core_of(phone);
    let phrases = &core.phrases;
    let typed = supplied.is_some();
    let text = supplied.unwrap_or_else(|| corrected_words(&core, heard));
    // Neither spelling may fall through to planning. A correction cannot supply a wake, target or action,
    // or turn an inquiry into a guide. Never transmit a corrected question in place of the original.
    let mut task = android_tasks::request(&phone.borrow(), heard);
    if heard != text {
        let corrected = android_tasks::request(&phone.borrow(), &text);
        if task.iter().chain(&corrected).any(android_tasks::Request::inquiry)
            || (task.is_some() || corrected.is_some()) && phrases.match_wake(heard) != phrases.match_wake(&text)
        {
            return Ok(());
        }
        task = task.or_else(|| corrected.map(android_tasks::Request::unclear));
    }
    if task.as_ref().is_some_and(android_tasks::Request::refused) {
        return Ok(());
    }
    if task.is_some() && (typed || touched || over_sound || !android_tasks::private_voice(&phone.borrow())) {
        if typed {
            phone.borrow().context.borrow_mut().unheard = None;
        }
        return Ok(());
    }
    if phrases.match_wake(&text) || phrases.called(&text) {
        phone.borrow_mut().called_at = core.clock.mono();
    }
    let mut request = text.clone();
    let handed = spawn::current();
    let mut shown = false;
    let idle = {
        let phone = phone.borrow();
        (phone.mode == Mode::Idle).then_some(phone.wake)
    };
    if let Some(wake) = idle {
        if !(wake && phrases.match_wake(&text)) {
            return Ok(());
        }
        // "헤이 벨로디, 날씨 알려줘": wake, then handle what was asked as if said next; or "날씨 알려줘 벨로디"
        request = phrases.strip_wake(&text).unwrap_or_else(|| phrases.without_call(&text));
        if task.is_none() {
            speak::show_said(phone, &text, handed.clone()).await?;
            shown = true;
        }
        phone.borrow_mut().wake_request.clone_from(&request);
        modes::set_mode(phone, Mode::Continuous, "wake").await?;
        phone.borrow_mut().wake_request.clear();
        if request.is_empty() {
            return Ok(());
        }
    }
    if let Some(task) = task {
        let done = phone_request(phone, task, heard, &request).await;
        if !handover::withdrawn() && std::mem::take(&mut phone.borrow_mut().early_held) {
            modes::release(phone, false).await?;
        }
        return done;
    }
    let supported = phone.borrow().support.is_some();
    if supported && core.patterns.support.wish(&text)?.is_some() {
        spawn::wait(handover::sentence_over(&Cancel::new())).await??; // "대화 지원 켜" may go on with "지 마"
        let silent = phone.borrow().silent();
        if let Some(on) = core.patterns.support.wish(&text)?
            && on != silent
        {
            speak::show_said(phone, &text, handed).await?;
            let occasion = core.patterns.support.occasion(&text)?;
            return support::switch(phone, on, &occasion).await;
        }
    }
    let entry = Line::new(Role::User, Words::Plain(text.clone()));
    phone.borrow_mut().transcript.push(Rc::clone(&entry));
    if let Some(handed) = &handed {
        handed.rule.borrow_mut().words.clone_from(&text);
        *handed.line.borrow_mut() = Some(Rc::clone(&entry));
    }
    // What the Python's `keep` reads when it is called: after a wake call, from the line `text = request` on, that is
    // the request.
    let kept = Rc::new(RefCell::new(text.clone()));
    let shows = shows(phone, &text, &kept, handed.clone(), shown, touched);
    let typed_words = touched || phone.borrow().context.borrow().unheard.as_deref() == Some(text.as_str());
    let words = side_talk::handed_over(phone, &request, &entry, shows, typed_words);
    if !side_talk::lets_in(phone, words).await? {
        return Ok(());
    }
    let leaves = |phone: &Phone| phone.mode == Mode::Continuous && phrases.match_stop(&text);
    let waits = {
        let phone = phone.borrow();
        leaves(&phone) || phone.question.is_some() && !touched
    };
    if waits {
        spawn::wait(handover::sentence_over(&Cancel::new())).await??; // neither a goodbye nor an answer can be taken back
    }
    let goodbye = leaves(&phone.borrow());
    if goodbye {
        return say_goodbye(phone).await;
    }
    if !touched && answers_question(phone, &text, began, over_sound, typed).await? {
        return Ok(());
    }
    kept.borrow_mut().clone_from(&request);
    if core.deps.on_user_text.is_some() {
        // Actions run beside the conversation: hearing keeps transcribing (barge-in, follow-ups) while weather, music
        // and Rex work proceeds.
        {
            let mut phone = phone.borrow_mut();
            phone.busy_actions = phone.busy_actions.saturating_add(1);
            let mut context = phone.context.borrow_mut();
            if touched {
                context.touched.push(request.clone());
            }
            if over_sound && handed.is_none() {
                context.over_sound.push(request.clone()); // it may be the song or the video that said it
            }
        }
        drop(crate::phone::spawn(phone, "act", |phone| async move { act(&phone, &request).await }));
    } else {
        // nobody waits for the verdict
        let _verdict = side_talk::judged(phone, &request, "nobody read them");
    }
    Ok(())
}

/// A task draft is not an answer to a standing question, a support switch or a conversational turn for the mind.
/// Keep the normal side-talk checks and the handover window, but never put these words in recall or a later prompt.
async fn phone_request(phone: &PhoneRef, task: android_tasks::Request, heard: &str, request: &str) -> Result<(), Stop> {
    let Some(handed) = spawn::current() else { return Ok(()) };
    // Side-talk settlement may consume the tap, and the call window may close while the sentence settles.
    let addressed = if task.inquiry() {
        // Neither an active task nor an earlier call in the conversation lends a read its authority.
        let began = handed.rule.borrow().began;
        let here = phone.borrow();
        let tap =
            here.mode == Mode::Tap && (here.side.held(began) || here.side.one_request(here.side_mode()) && side_talk::counts(phone, began));
        (tap || here.core.phrases.match_wake(heard)) && !here.side.speaking.as_ref().is_some_and(|words| words.denied)
    } else {
        modes::addressed(phone)
    };
    let entry = Line::new(Role::User, Words::Plain(heard.to_owned()));
    request.clone_into(&mut handed.rule.borrow_mut().words);
    *handed.line.borrow_mut() = Some(Rc::clone(&entry));
    let shows = Shows { show: Box::new(|| {}), keep: Box::new(|| {}), unshow: None };
    let words = side_talk::handed_over(phone, request, &entry, shows, false);
    if !side_talk::lets_in(phone, words).await? {
        return Ok(());
    }
    spawn::wait(handover::sentence_over(&Cancel::new())).await??;
    if !side_talk::reads(phone, request, "agent").await? {
        return Ok(());
    }
    if !addressed && !task.follows() {
        return Ok(());
    }
    task.send(phone, heard).await
}

/// What `SideTalk` may do with the words `text` handed over to it: show them, keep them, take the caption down.
fn shows(phone: &PhoneRef, text: &str, kept: &Rc<RefCell<String>>, handed: Option<Rc<Handed>>, shown: bool, touched: bool) -> Shows {
    // the closures are kept by the phone itself
    let weak = Rc::downgrade(phone);
    let show: Box<dyn FnOnce()> = if shown {
        Box::new(|| {})
    } else {
        let (weak, text, handed) = (Weak::clone(&weak), text.to_owned(), handed.clone());
        Box::new(move || {
            if let Some(phone) = weak.upgrade() {
                drop(crate::phone::spawn(&phone, "show said", |phone| async move { speak::show_said(&phone, &text, handed).await }));
            }
        })
    };
    let keep = {
        let (weak, kept) = (Weak::clone(&weak), Rc::clone(kept));
        Box::new(move || {
            if let Some(phone) = weak.upgrade() {
                keep_said(&phone, &kept.borrow(), touched);
            }
        })
    };
    let unshow: Box<dyn FnOnce()> = Box::new(move || {
        if let Some(phone) = weak.upgrade() {
            drop(crate::phone::spawn(&phone, "unshow said", |phone| async move { speak::unshow_said(&phone, handed).await }));
        }
    });
    Shows { show, keep, unshow: Some(unshow) }
}

/// He says goodbye in a conversation that stays open.
async fn say_goodbye(phone: &PhoneRef) -> Result<(), Stop> {
    let core = core_of(phone);
    if let Some(on_control) = &core.deps.on_control {
        let goodbye = Map::from_iter([("type".to_owned(), Value::from("goodbye"))]);
        on_control(Rc::clone(phone), goodbye).await?;
    }
    question::end_question(phone, None, None).await?; // a question nobody answers now is over, whatever is said next
    if core.deps.synthesize.is_some() {
        let words = Patterns::another(&GOODBYES, &phone.borrow().said).unwrap_or_default();
        speak::speak(phone, words, true, true).await?;
    } else {
        phone.borrow_mut().close_after_speech = true;
        modes::open(phone, Opening { farewell: true, ..Opening::default() }).await?;
    }
    Ok(())
}

/// What he says to a waiting question. Whether that was all of it.
///
/// What he himself says in reply is the answer; whoever asked decides what it means. Words a page wrote for him are not
/// his answer, nor a call of her name alone, nor words he began before the question was asked, nor anything heard while
/// music or a video plays (lyrics, dialogue): only a button answers then. They go on as any other words do.
async fn answers_question(phone: &PhoneRef, text: &str, began: Option<f64>, over_sound: bool, typed: bool) -> Result<bool, Stop> {
    let core = core_of(phone);
    let phrases = &core.phrases;
    let Some(posted_at) = phone.borrow().question.as_ref().map(|question| question.posted_at) else { return Ok(false) };
    let bare_call = phrases.strip_wake(text).is_some_and(|rest| rest.is_empty())
        || (phrases.called(text) && text::strip(&phrases.without_call(text)).is_empty());
    if !(began.is_none_or(|began| began >= posted_at) && !bare_call && !over_sound) {
        return Ok(false);
    }
    let bare_stop = BARE_STOPS.contains(&phrases.normalize(text).as_str());
    if phrases.match_stop(text) || bare_stop {
        question::end_question(phone, None, None).await?; // "그만" to a question is not its answer: the question is dropped
        return Ok(phone.borrow().mode == Mode::Tap && bare_stop);
    }
    let approved = !typed && approved_aloud(&mut phone.borrow_mut(), text, began)?;
    let answer = if approved {
        let phone = phone.borrow();
        let pressed = phone.question.as_ref().and_then(|question| {
            question.buttons.first().map(|button| Answer { words: button.answer.clone(), pressed: Some(question.id.clone()) })
        });
        if let Some(question) = &phone.question {
            tracing::info!(target: log::GATEWAY, "session {} question {} approved by voice", phone.id, question.id);
        }
        pressed
    } else {
        Some(Answer { words: text.to_owned(), pressed: None })
    };
    question::end_question(phone, answer, None).await?;
    Ok(true)
}

fn keep_said(phone: &PhoneRef, text: &str, touched: bool) {
    let core = core_of(phone);
    let Some(memory) = &core.deps.memory else { return };
    let (role, id) = {
        let phone = phone.borrow();
        // What is written on a button is not the boss's own way to put it: nothing is learned about him from it, nor
        // from what a guest says.
        (if touched || phone.has_guests() { Kept::System } else { Kept::User }, phone.id.clone())
    };
    log::spared("keeping what he said", false, memory.record(role, text, &id, "voice", core.clock.wall()));
    let turns = {
        let mut phone = phone.borrow_mut();
        phone.user_turns = phone.user_turns.saturating_add(1);
        phone.user_turns
    };
    if turns.is_multiple_of(DISTILL_EVERY) {
        // not one of the session: it goes on when the phone hangs up
        let phone = Rc::clone(phone);
        core.learning.spawn("distill", |_| async move { modes::distill(&phone).await });
    }
}

/// His words for an action, done beside the talk.
///
/// # Errors
/// What the request raises.
pub async fn act(phone: &PhoneRef, text: &str) -> Result<(), Stop> {
    let done = match run_action(phone, text).await {
        Err(Stop::Failed(why)) => {
            tracing::error!(target: log::GATEWAY, "session {} action failed: {why}", phone.borrow().id);
            speak::report(phone, FAILED, false, false).await.map(|_told| ())
        }
        other => other,
    };
    if !handover::withdrawn() {
        side_talk::done_with(phone, text); // unless the router has told before
    }
    work_ends(phone).await?;
    done
}

async fn run_action(phone: &PhoneRef, text: &str) -> Result<(), Stop> {
    if let Some(handed) = spawn::current() {
        handed.enter()?;
        let waits = android_tasks::may_become(&phone.borrow(), text);
        if waits {
            spawn::wait(handover::sentence_over(&Cancel::new())).await??;
        }
    }
    let core = core_of(phone);
    let Some(on_user_text) = &core.deps.on_user_text else { return Err(Stop::Failed("there are no actions".into())) };
    on_user_text(Rc::clone(phone), text.to_owned()).await
}

/// Whatever was counted in `busy_actions` ends here, done or taken back: the last one gives the conversation back.
async fn work_ends(phone: &PhoneRef) -> Result<(), Stop> {
    {
        let mut phone = phone.borrow_mut();
        phone.busy_actions = phone.busy_actions.saturating_sub(1);
    }
    modes::release(phone, true).await?;
    let thinks = {
        let phone = phone.borrow();
        phone.state == PhoneState::Thinking && phone.busy_actions == 0
    };
    if thinks {
        modes::rest(phone).await?; // a conversation that was not muted has nothing to be given back
    }
    Ok(())
}

/// What goes by the time: the end of an utterance when the phone sends no more, and of an exchange.
async fn ticker(phone: PhoneRef) -> Result<(), Stop> {
    let core = core_of(&phone);
    loop {
        spawn::wait(core.clock.sleep(0.25)).await?;
        let now = core.clock.mono();
        let quiet = {
            let mut phone = phone.borrow_mut();
            phone.android_tasks.expire_lookup(now);
            if phone.android_tasks.expire_opening(now) {
                phone.hearing.uplink = Frames::default();
            }
            now - phone.last_uplink > 0.6
        };
        if quiet {
            close_speech(&phone);
            let silent = phone.borrow().silent();
            if silent {
                support::flush(&phone, false);
            }
        }
        let exchange = {
            let phone = phone.borrow();
            (phone.mode == Mode::Tap || phone.turn.held == Some(false)) && !phone.clip_playing
        };
        if exchange && exchange_over(&phone, now) {
            modes::set_mode(&phone, Mode::Idle, "turn_end").await?;
        }
        let farewell = {
            let mut phone = phone.borrow_mut();
            let due = phone.close_after_speech
                && phone.mode != Mode::Idle
                && phone.turn.assistant_spoke
                && now - phone.assistant_last_voice > 1.5;
            if due {
                phone.close_after_speech = false;
            }
            due
        };
        if farewell {
            modes::set_mode(&phone, Mode::Idle, "stop_phrase").await?;
        }
    }
}

/// Whether an exchange that is not a continuous conversation has come to its end.
fn exchange_over(phone: &PhoneRef, now: f64) -> bool {
    let (finished, until) = {
        let mut phone = phone.borrow_mut();
        let phone = &mut *phone;
        phone.turn.busy = phone.busy_actions > 0 || phone.question.is_some(); // a waiting question keeps the turn
        if phone.turn.held == Some(false) {
            // What he has said is still being recognised, or put together; or she has something to say that does not
            // sound yet.
            phone.turn.busy = phone.turn.busy
                || phone.boss_goes_on()
                || phone.sentence.is_some()
                || phone.speak_lock.locked()
                || phone.shown_task.as_ref().is_some_and(|task| !task.is_done());
            phone.turn.last_words = phone.side.last_words(phone.words_at);
            return phone.turn.finished(now, TAP_IDLE_SECONDS); // and no guest is heard either
        }
        let idle = if phone.has_guests() { GUESTS_IDLE_S } else { TAP_IDLE_SECONDS };
        let until = phone.turn.last_user_voice.max(phone.turn.last_assistant_voice) + idle;
        (phone.turn.finished(now, idle), until)
    };
    finished && !side_talk::holds(phone, until)
}

/// `run`'s workers, which end with the line.
pub fn workers(phone: &PhoneRef) {
    guarded(phone, "ticker", ticker);
    guarded(phone, "hearing", hearing);
}

/// Keeps a worker alive for the whole phone link: a dead worker means a phone that hears nothing, answers nothing or
/// never ends a turn.
fn guarded<F>(phone: &PhoneRef, name: &'static str, worker: fn(PhoneRef) -> F)
where
    F: Future<Output = Result<(), Stop>> + 'static,
{
    drop(crate::phone::spawn(phone, name, move |phone| async move {
        loop {
            match worker(Rc::clone(&phone)).await {
                Err(Stop::Failed(why)) => {
                    let clock = {
                        let phone = phone.borrow();
                        tracing::error!(target: log::GATEWAY, "session {} worker {name} crashed; restarting: {why}", phone.id);
                        phone.core.clock.clone()
                    };
                    spawn::wait(clock.sleep(0.5)).await?;
                }
                other => return other,
            }
        }
    }));
}

#[cfg(test)]
mod android_task_tests;
