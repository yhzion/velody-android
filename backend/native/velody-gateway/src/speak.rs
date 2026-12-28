//! G3, speaking and the sounds of the phone (`voice_gateway.py`): `address`, `play_frame`, `music_requested`,
//! `music_reported`, `video_reported`, `_sound`, `_sound_ended`, `ack`, `report`, `let_haru_finish`,
//! `let_boss_finish`, `haru_answers`, `out_of_patience`, `words_begin`, `speak`, `watch_remute`,
//! `mute_under_question`, `_speak_locked`, `play_clip`, `_stopped`, `was_noise`, `show_said` and the captions. Needs
//! `haru` (G2) and `speech` (G22), which call into it.
//!
//! What plays is cut by what he says (`play_clip` looks before every frame), and nothing of hers begins while he speaks
//! (`let_boss_finish`).

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::Value;
use velody_logic::handover::Said;
use velody_logic::haru_realtime::f32_to_pcm16;
use velody_logic::memory::Role as Kept;
use velody_logic::protocol::msg;
use velody_logic::py::text;
use velody_logic::voice_gateway::sound::{FRAME_SAMPLES, FRAME_SECONDS, pcm16, rms};
use velody_logic::voice_gateway::turns::TurnClock;
use velody_serve::{Cancel, Stop, Task};

use crate::deps::Synthesize;
use crate::gateway::Core;
use crate::handover::{self, Handed, SaidRef};
use crate::passed::Opening;
use crate::phone::{Line, Mode, Phone, PhoneRef, Role, Sounds, State as PhoneState, Words};
use crate::shared::{ASSISTANT_TURN_GAP, PATIENCE_S, VOICE_RMS};
use crate::spawn::{self, TaskRef};
use crate::speech::Speech;
use crate::{haru, line, log, support};

/// Between two songs the phone reports a stop; the conversation reopens only after this.
const MUSIC_GAP_S: f64 = 3.0;
/// A song sent to the phone that never plays gives the conversation back after this.
const MUSIC_START_S: f64 = 15.0;
/// An answer waits this long in all for somebody who goes on talking (of the boss's utterances 99% are under 9 s).
const TALK_S: f64 = 15.0;
/// Haru has this long after his last word to begin its answer to small talk.
const HARU_BEGINS_S: f64 = 1.3;
/// Within this time Velody does not say the same sentence again.
const REPEAT_S: f64 = 120.0;
/// Seconds of Haru silence before a spoken report takes over.
const HANDOFF_PAUSE: f64 = 0.45;
/// A report Haru should speak itself has this long to begin before it is given up: a second longer than Haru may start to
/// speak after his words.
const REPORT_START_S: f64 = 7.0;

/// Of `Phone`, what only this slice reads and writes.
#[derive(Debug)]
pub struct State {
    /// The answer that waits for him to finish,
    pub waits: Option<TaskRef>,
    /// how long it has in all,
    pub waited_s: f64,
    /// and how long since words of his were recognised.
    pub wordless_s: f64,
    /// When the phone will have played the clips it has been sent.
    pub plays_until: f64,
    pub said_seq: u64,
    /// The wait that ends the muting for a sound that has stopped, for music
    pub music_ends: Option<Task>,
    /// and for video.
    pub video_ends: Option<Task>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            waits: None,
            waited_s: 0.0,
            wordless_s: 0.0,
            plays_until: f64::NEG_INFINITY,
            said_seq: 0,
            music_ends: None,
            video_ends: None,
        }
    }
}

fn core_of(phone: &PhoneRef) -> Rc<Core> {
    Rc::clone(&phone.borrow().core)
}

/// `_stopped`
fn stopped(phone: &Phone) -> bool {
    phone.cut || phone.closed || phone.mode == Mode::Idle
}

/// A frame of hers that sounds goes to the phone.
fn sounds_at(phone: &mut Phone, now: f64) {
    phone.turn.assistant_voice(now);
    phone.assistant_last_voice = now;
    phone.voice_heard(now);
}

/// `talk` has her voice until it is over. The talk with the boss is closed meanwhile: Haru serves two talks at a time,
/// and this one needs a card of its own.
///
/// # Errors
/// What speaking raises.
pub async fn address(phone: &PhoneRef, talk: &Rc<Speech>) -> Result<(), Stop> {
    if phone.borrow().silent() {
        return support::tell(phone, "대화 지원 중에는 소리 내어 말하지 않아요. 끄고 다시 부탁해 주세요.").await;
    }
    let lock = phone.borrow().speak_lock.clone();
    let _floor = spawn::wait(lock.enter()).await?;
    haru::flush_assistant_turn(phone);
    haru::close_haru(phone).await?;
    {
        let mut phone = phone.borrow_mut();
        phone.speech = Some(Rc::clone(talk));
        phone.cut = false;
        (phone.held, phone.clip_playing) = (true, true);
    }
    haru::set_state(phone, PhoneState::Speaking).await?;
    let done = talk.perform(phone).await;
    {
        let mut phone = phone.borrow_mut();
        phone.speech = None;
        phone.clip_playing = false;
        let now = phone.core.clock.mono();
        (phone.said_at, phone.assistant_last_voice) = (now, now);
    }
    haru::rest(phone).await?;
    done
}

/// One frame of her voice in a speech, at the pace it is played; no sound of the room cuts it. False once she has been
/// stopped.
///
/// # Errors
/// When the wait cannot go on.
pub async fn play_frame(phone: &PhoneRef, audio: &[f32]) -> Result<bool, Stop> {
    if stopped(&phone.borrow()) {
        return Ok(false);
    }
    line::send_audio(phone, f32_to_pcm16(audio).into()).await?;
    let (clock, ahead) = {
        let mut phone = phone.borrow_mut();
        let now = phone.core.clock.mono();
        phone.speaking.plays_until = now.max(phone.speaking.plays_until) + FRAME_SECONDS;
        if rms(audio) > VOICE_RMS {
            sounds_at(&mut phone, now);
        }
        (phone.core.clock.clone(), phone.speaking.plays_until - 2.0 * FRAME_SECONDS - now)
    };
    if ahead > 0.0 {
        spawn::wait(clock.sleep(ahead)).await?;
    }
    Ok(!stopped(&phone.borrow()))
}

#[derive(Clone, Copy)]
enum Source {
    Music,
    Video,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Self::Music => "music",
            Self::Video => "video",
        }
    }

    fn playing(self, sounds: &mut Sounds) -> &mut bool {
        match self {
            Self::Music => &mut sounds.music,
            Self::Video => &mut sounds.video,
        }
    }

    fn ends(self, state: &mut State) -> &mut Option<Task> {
        match self {
            Self::Music => &mut state.music_ends,
            Self::Video => &mut state.video_ends,
        }
    }
}

/// A song was just sent to the phone: the conversation closes before it starts. A song the phone never reports playing
/// gives the conversation back after `MUSIC_START_S`.
///
/// # Errors
/// What muting raises.
pub async fn music_requested(phone: &PhoneRef) -> Result<(), Stop> {
    sound(phone, Source::Music, true, Some(MUSIC_START_S)).await
}

/// The phone reports playback every 250 ms while a song plays and once when it stops. It also reports a stop between two
/// songs, so the conversation waits `MUSIC_GAP_S`.
///
/// # Errors
/// What muting raises.
pub async fn music_reported(phone: &PhoneRef, playing: bool) -> Result<(), Stop> {
    sound(phone, Source::Music, playing, (!playing).then_some(MUSIC_GAP_S)).await
}

/// The page reports a video with sound once when it starts and once when it stops.
///
/// # Errors
/// What muting raises.
pub async fn video_reported(phone: &PhoneRef, playing: bool) -> Result<(), Stop> {
    sound(phone, Source::Video, playing, (!playing).then_some(0.0)).await
}

/// The conversation hears a song through the microphone and answers it. While music plays it stays muted (one Haru
/// session, #87) and Velody speaks only through clips (`report`).
async fn sound(phone: &PhoneRef, source: Source, playing: bool, ends_after: Option<f64>) -> Result<(), Stop> {
    let ending = source.ends(&mut phone.borrow_mut().speaking).take();
    if let Some(ending) = ending {
        ending.cancel();
    }
    let muted = {
        let mut phone = phone.borrow_mut();
        let muted = playing && !phone.sounds.any(); // the first sound: it is new then
        if playing {
            *source.playing(&mut phone.sounds) = true;
        }
        if muted {
            tracing::info!(target: log::GATEWAY, "session {} {} playing: conversation muted", phone.id, source.as_str());
        }
        muted
    };
    if muted {
        haru::hold_haru(phone).await?;
    }
    let delay = ends_after.filter(|_| *source.playing(&mut phone.borrow_mut().sounds));
    if let Some(delay) = delay {
        let task = crate::phone::spawn(phone, "a sound ends", |phone| async move { sound_ended(&phone, source, delay).await });
        *source.ends(&mut phone.borrow_mut().speaking) = Some(task);
    }
    Ok(())
}

async fn sound_ended(phone: &PhoneRef, source: Source, delay: f64) -> Result<(), Stop> {
    let clock = phone.borrow().core.clock.clone();
    spawn::wait(clock.sleep(delay)).await?;
    {
        let lock = phone.borrow().speak_lock.clone();
        let _floor = spawn::wait(lock.enter()).await?; // a clip still being spoken finishes first
        let mut phone = phone.borrow_mut();
        *source.ends(&mut phone.speaking) = None; // from here on a later report must not cancel the reopening
        *source.playing(&mut phone.sounds) = false;
    }
    {
        let phone = phone.borrow();
        if phone.sounds.any() {
            return Ok(());
        }
        tracing::info!(target: log::GATEWAY, "session {} {} stopped: conversation resumes", phone.id, source.as_str());
    }
    haru::release_haru(phone, true).await
}

/// A short spoken acknowledgement while the action is still running; pointless once Velody is speaking anyway.
///
/// # Errors
/// What speaking raises.
pub async fn ack(phone: &PhoneRef, text: &str) -> Result<(), Stop> {
    let resume = {
        let phone = phone.borrow();
        if phone.closed || phone.silent() || phone.speak_lock.locked() {
            return Ok(());
        }
        phone.busy_actions > 0 || phone.haru_open
    };
    speak(phone, text, false, false).await?;
    if resume {
        haru::release_haru(phone, false).await?; // it may have ended without a word meanwhile
    }
    Ok(())
}

/// Makes her say `speech` exactly, then keeps the conversation going. False when the phone went away before all of it was
/// said.
///
/// Facts go through the workstation TTS (the same voice Haru clones) so numbers and names are never paraphrased; a fresh
/// Haru session that knows what was just said picks up the follow-up conversation. Sentences she has just said are left
/// out, unless the boss asked for them `again`. When all of it was just said, it is said again. `passing`: a word on the
/// way (`navigation`), after which a muted conversation is muted again.
///
/// # Errors
/// What speaking raises.
pub async fn report(phone: &PhoneRef, speech: &str, again: bool, passing: bool) -> Result<bool, Stop> {
    let (closed, silent) = {
        let phone = phone.borrow();
        (phone.closed, phone.silent())
    };
    if closed {
        return Ok(false);
    }
    if silent {
        support::tell(phone, speech).await?;
        return Ok(true);
    }
    let (speech, muted) = {
        let mut phone = phone.borrow_mut();
        let core = Rc::clone(&phone.core);
        let mut speech = core.phrases.spoken(speech);
        if !again && core.clock.mono() - phone.said_at < REPEAT_S {
            let new = core.phrases.not_yet_said(&speech, &phone.said);
            if !new.is_empty() {
                speech = new;
            }
        }
        let muted = phone.mode == Mode::Idle;
        if muted {
            phone.mode = Mode::Tap;
            phone.turn = TurnClock::new(core.clock.mono());
        }
        (speech, muted)
    };
    if muted {
        line::send_json(phone, msg("mode", [("mode", Value::from("tap")), ("reason", Value::from("report"))])).await?;
    }
    // a question keeps the conversation, and would end with it
    let back = passing && muted && !phone.borrow().question_waits();
    speak(phone, &speech, back, !back).await
}

/// Does not cut Haru mid-sentence: waits for a short pause in its voice.
async fn let_haru_finish(phone: &PhoneRef) -> Result<(), Stop> {
    let clock = phone.borrow().core.clock.clone();
    let deadline = clock.mono() + 4.0;
    loop {
        {
            let phone = phone.borrow();
            let now = clock.mono();
            if !phone.haru_open || now >= deadline || now - phone.assistant_last_voice > HANDOFF_PAUSE {
                return Ok(());
            }
        }
        spawn::wait(clock.sleep(0.05)).await?;
    }
}

fn out_of_patience(state: &State) -> bool {
    state.waited_s > TALK_S || state.wordless_s > PATIENCE_S
}

/// Returns when she may speak: not into his sentence, nor between two halves of it: only what answers the first half may
/// come before the second. Noise opens the voice detector as well, a television talks on and a song never ends: one
/// answer, whatever the number of its pieces, waits for them `PATIENCE_S` or `TALK_S` in all. Words of his after
/// `unless_words_since` end the wait. A voice that reads a question also waits for what may answer it
/// (`spawn::hold_back`), whoever else talks.
///
/// # Errors
/// When what she would answer is a half sentence.
pub async fn let_boss_finish(phone: &PhoneRef, unless_words_since: f64) -> Result<(), Stop> {
    if !phone.borrow().aecho {
        // on this phone a short second half would be taken for the echo of her answer
        spawn::wait(handover::sentence_over(&Cancel::new())).await??;
    }
    let clock = {
        let mut phone = phone.borrow_mut();
        let answer = spawn::this_task();
        if answer != phone.speaking.waits {
            phone.speaking.waits = answer;
            (phone.speaking.waited_s, phone.speaking.wordless_s) = (0.0, 0.0);
        }
        phone.core.clock.clone()
    };
    let mut then = clock.mono();
    let but = spawn::current();
    loop {
        {
            let phone = phone.borrow();
            let busy = phone.only_listens() || phone.boss_goes_on() || phone.unsettled(but.as_ref());
            if (!busy || phone.side.others_talk(clock.mono(), phone.side_mode())) && !spawn::held_back() {
                return Ok(());
            }
            if handover::withdrawn() {
                return Err(Stop::Cancelled); // this answers a half sentence, and must not hold up the answer to the whole
            }
            if phone.closed || !phone.only_listens() && out_of_patience(&phone.speaking) || phone.invited_at >= unless_words_since {
                return Ok(());
            }
        }
        spawn::wait(clock.sleep(0.05)).await?;
        let now = clock.mono();
        let mut phone = phone.borrow_mut();
        if phone.only_listens() {
            then = now; // he says himself when he is done: that uses up no patience
            continue;
        }
        phone.speaking.waited_s += now - then;
        // An early hold has recognised words in what he is saying, and there is no look-ahead after it.
        let words = phone.words_at > then || phone.early_held && phone.vad.active;
        phone.speaking.wordless_s = if words && !phone.music_playing() { 0.0 } else { phone.speaking.wordless_s + now - then };
        then = now;
    }
}

/// Whether Haru has begun to answer his last words `HARU_BEGINS_S` after their end. In a tap turn Velody says her own
/// answer otherwise: of ten remarks of small talk Haru answered one within 1.3 s, five after 1.7 to 4.1 s, and four not
/// at all. What Haru has begun comes with Haru.
///
/// # Errors
/// When the wait cannot go on.
pub async fn haru_answers(phone: &PhoneRef) -> Result<bool, Stop> {
    let clock = phone.borrow().core.clock.clone();
    loop {
        {
            let phone = phone.borrow();
            if !phone.haru_open || clock.mono() - phone.voiced_at > HARU_BEGINS_S {
                return Ok(false);
            }
        }
        spawn::wait(clock.sleep(0.05)).await?;
    }
}

/// Something of hers is about to be heard for the request of the running task.
///
/// # Errors
/// When that request is taken back.
fn words_begin(phone: &PhoneRef, text: &str) -> Result<SaidRef, Stop> {
    let said = Rc::new(RefCell::new(Said { text: text.to_owned(), ..Said::default() }));
    if let Some(handed) = spawn::current() {
        handed.speaks(&said)?;
        let sentence = phone.borrow().sentence.clone();
        if let Some(sentence) = sentence {
            let mut sentence = sentence.borrow_mut();
            if sentence.rule.handed.as_ref().is_some_and(|of_it| Rc::ptr_eq(of_it, &handed)) {
                sentence.rule.answered();
            }
        }
    }
    Ok(said)
}

/// False when the phone went away before all of `text` was said.
///
/// # Errors
/// What speaking raises.
pub async fn speak(phone: &PhoneRef, text: &str, then_idle: bool, reopen: bool) -> Result<bool, Stop> {
    if phone.borrow().silent() {
        support::tell(phone, text).await?;
        if then_idle {
            haru::set_mode(phone, Mode::Idle, "stop_phrase", None).await?;
        }
        return Ok(true);
    }
    let core = core_of(phone);
    let Some(synthesize) = &core.deps.synthesize else {
        let_boss_finish(phone, f64::INFINITY).await?;
        words_begin(phone, text)?.borrow_mut().give(); // Haru says it, and how far he gets is not known
        return haru_says(phone, text).await;
    };
    let told = {
        let lock = phone.borrow().speak_lock.clone();
        let _floor = spawn::wait(lock.enter()).await?;
        speak_locked(phone, synthesize, text, then_idle).await?
    };
    let asks = {
        let phone = phone.borrow();
        (reopen && phone.mode != Mode::Idle && phone.busy_actions == 0).then(|| phone.question_waits())
    };
    match asks {
        Some(true) => haru::rest(phone).await?,
        Some(false) => haru::open_haru(phone, Opening::default()).await?,
        None => {}
    }
    Ok(told)
}

/// Haru says `text` itself; false when the phone has gone.
async fn haru_says(phone: &PhoneRef, text: &str) -> Result<bool, Stop> {
    haru::open_haru(phone, Opening { report: Some(text.to_owned()), ..Opening::default() }).await?;
    watch_remute(phone);
    Ok(!phone.borrow().closed)
}

/// One watcher for the latest report Haru speaks itself: an older one would mute this one in its place.
fn watch_remute(phone: &PhoneRef) {
    let older = phone.borrow_mut().remute_task.take();
    if let Some(older) = older {
        older.cancel();
    }
    let task = crate::phone::spawn(phone, "mute under a question", |phone| async move { mute_under_question(&phone).await });
    phone.borrow_mut().remute_task = Some(task);
}

/// A report Haru speaks itself (no synthesis) is heard whatever is asked for. Once it has been said, a question that
/// still waits mutes the conversation again.
async fn mute_under_question(phone: &PhoneRef) -> Result<(), Stop> {
    let clock = phone.borrow().core.clock.clone();
    let start = clock.mono();
    while clock.mono() - start < 30.0 {
        let voice = phone.borrow().assistant_last_voice;
        if voice > start {
            // A pause longer than one between sentences ends the report. Text Haru sends without voice is stray and is
            // not waited for; a voice that begins after such a pause reaches the phone only when the boss said something
            // meanwhile (`heard_from_haru`), and his words start whatever is to follow by themselves.
            if clock.mono() - voice > ASSISTANT_TURN_GAP {
                break;
            }
        } else if clock.mono() - start > REPORT_START_S {
            break; // Haru was invited to speak and has not begun: the report is not coming
        }
        spawn::wait(clock.sleep(0.1)).await?;
    }
    let mutes = {
        let mut phone = phone.borrow_mut();
        let mutes = phone.question.is_some() && phone.mode != Mode::Idle && !phone.clip_playing && !phone.music_playing();
        phone.held = phone.held || mutes;
        mutes
    };
    if mutes {
        haru::rest(phone).await?;
    }
    Ok(())
}

/// What the synthesis answered, once it has.
type Made = Rc<RefCell<Option<Result<Rc<[f32]>, Stop>>>>;

/// The next piece of what she says, made while this one is heard.
struct Following {
    task: Task,
    sound: Made,
}

impl Following {
    fn make(core: &Core, synthesize: &Synthesize, text: String) -> Self {
        let sound = Made::default();
        let (made, making) = (Rc::clone(&sound), synthesize(text));
        // a task of the core: that the line is gone ends it only through the speech that made it
        let task = core.learning.spawn("the next breath", |_| async move {
            let sound = spawn::wait(making).await?;
            *made.borrow_mut() = Some(sound);
            Ok(())
        });
        Self { task, sound }
    }

    /// `await following`: a cancel of the one who waits goes on to it.
    async fn sound(&self) -> Result<Rc<[f32]>, Stop> {
        spawn::join(&self.task).await?;
        self.sound.borrow_mut().take().unwrap_or(Err(Stop::Cancelled))
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        self.task.cancel();
    }
}

async fn speak_locked(phone: &PhoneRef, synthesize: &Synthesize, text: &str, then_idle: bool) -> Result<bool, Stop> {
    let core = core_of(phone);
    let pieces = core.phrases.breaths(text);
    let first = match pieces.first() {
        Some(first) => spawn::wait(synthesize(first.clone())).await?,
        None => Err(Stop::Failed("nothing to say".into())),
    };
    let audio = match first {
        Ok(audio) => audio,
        Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        Err(Stop::Failed(why)) => {
            tracing::warn!(target: log::GATEWAY, "tts failed: {why}");
            if then_idle {
                phone.borrow_mut().close_after_speech = true;
            }
            let_boss_finish(phone, f64::INFINITY).await?;
            words_begin(phone, text)?.borrow_mut().give();
            return haru_says(phone, text).await;
        }
    };
    let_boss_finish(phone, f64::INFINITY).await?;
    let_haru_finish(phone).await?; // his words may be for Haru, who answers them first
    let_boss_finish(phone, f64::INFINITY).await?; // last: from here to the first sound nothing is waited for
    let said = words_begin(phone, text)?;
    haru::flush_assistant_turn(phone); // Haru's earlier words are recorded before the clip that answers the boss
    let entry = Line::new(Role::Assistant, Words::Spoken(Rc::clone(&said)));
    {
        let mut phone = phone.borrow_mut();
        phone.transcript.push(Rc::clone(&entry)); // at once: what he says into it must find it there
        // the live session stays open and muted while the clip plays (#87)
        phone.held = true;
        phone.clip_playing = true;
    }
    haru::set_state(phone, PhoneState::Speaking).await?;
    line::send_json(phone, msg("assistant_text", [("delta", Value::from(format!("{text} ")))])).await?;
    {
        let mut phone = phone.borrow_mut();
        text.clone_into(&mut phone.said);
        phone.said_at = core.clock.mono();
        phone.assistant_recent = text::slice_chars(&format!("{} {text}", phone.assistant_recent), Some(-400), None);
        phone.cut = false;
    }
    let mut played = Vec::with_capacity(pieces.len());
    let mut cut = false;
    let spoken = play_pieces(phone, synthesize, &pieces, audio, &said, &mut played, &mut cut).await;
    phone.borrow_mut().clip_playing = false;
    match spoken {
        Err(Stop::Failed(why)) => tracing::warn!(target: log::GATEWAY, "tts failed after the first words: {why}"),
        other => other?,
    }
    if played.len() < pieces.len() {
        let mut phone = phone.borrow_mut();
        phone.said = played.join(" "); // what the boss did not hear may be said again
        if phone.closed {
            phone.transcript.retain(|other| !Rc::ptr_eq(other, &entry));
            return Ok(false);
        }
    } else {
        said.borrow_mut().give();
    }
    haru::rest(phone).await?;
    if let Some(memory) = &core.deps.memory {
        let id = phone.borrow().id.clone();
        log::spared("keeping what she said", false, memory.record(Kept::Assistant, text, &id, "voice", core.clock.wall()));
    }
    if then_idle && !cut {
        spawn::wait(core.clock.sleep(2.0 * FRAME_SECONDS)).await?; // what was sent ahead is still being played
        haru::set_mode(phone, Mode::Idle, "stop_phrase", None).await?;
    }
    // Reopening (when wanted) happens in `speak` after the speech lock is released.
    Ok(true)
}

/// Plays `pieces`, the first of which is `audio`, one after the other. `played`: those he has heard to their end; `cut`:
/// whether the last one was cut short.
async fn play_pieces<'a>(
    phone: &PhoneRef,
    synthesize: &Synthesize,
    pieces: &'a [String],
    mut audio: Rc<[f32]>,
    said: &SaidRef,
    played: &mut Vec<&'a str>,
    cut: &mut bool,
) -> Result<(), Stop> {
    let core = core_of(phone);
    let mut noises = 2_u8;
    for (n, piece) in pieces.iter().enumerate() {
        let after = pieces.get(n.saturating_add(1)).filter(|after| !after.is_empty());
        let following = after.map(|after| Following::make(&core, synthesize, after.clone()));
        said.borrow_mut().piece.clone_from(piece);
        loop {
            *cut = !play_clip(phone, &audio, said).await?;
            if !(*cut && noises > 0 && was_noise(phone).await?) {
                break;
            }
            noises = noises.saturating_sub(1);
        }
        if *cut {
            break;
        }
        played.push(piece);
        {
            let mut said = said.borrow_mut();
            said.before = played.join(" ");
            said.piece.clear();
        }
        if let Some(following) = following {
            audio = following.sound().await?;
        }
    }
    Ok(())
}

/// Sends one piece of `said` at the pace it is played; false when it was cut short.
async fn play_clip(phone: &PhoneRef, audio: &[f32], said: &SaidRef) -> Result<bool, Stop> {
    let (clock, now, start, on_clip) = {
        let phone = phone.borrow();
        let clock = phone.core.clock.clone();
        let now = clock.mono();
        (clock, now, now.max(phone.speaking.plays_until), phone.on_clip.clone())
    };
    if let Some(on_clip) = &on_clip {
        on_clip(&said.borrow().piece, audio, start - now);
    }
    let mut interruptible = false;
    // She speaks into a sound that does not end, into the talk of others, or gives a lesson he follows by touch: words
    // for her cut her short, a sound does not.
    let noisy = {
        let phone = phone.borrow();
        out_of_patience(&phone.speaking) || phone.side.others_talk(clock.mono(), phone.side_mode()) || on_clip.is_some()
    };
    for (i, chunk) in audio.chunks(FRAME_SAMPLES).enumerate() {
        {
            let mut phone = phone.borrow_mut();
            interruptible = interruptible || !phone.vad.active; // noise that was there before is no interruption
            if noisy && phone.side.told_at > start {
                phone.cut = true;
            }
            if interruptible && phone.vad.active && i > 3 && !noisy || stopped(&phone) {
                return Ok(false);
            }
        }
        let mut frame = Vec::with_capacity(FRAME_SAMPLES * 2);
        pcm16(chunk, &mut frame);
        frame.resize(FRAME_SAMPLES * 2, 0);
        line::send_audio(phone, frame.into()).await?;
        let done = i.saturating_add(1);
        said.borrow_mut().share = (done.saturating_mul(FRAME_SAMPLES) as f64 / audio.len() as f64).min(1.0);
        {
            let mut phone = phone.borrow_mut();
            let now = clock.mono();
            phone.speaking.plays_until = start + done as f64 * FRAME_SECONDS;
            sounds_at(&mut phone, now);
        }
        let ahead = start + (i as f64 - 1.0) * FRAME_SECONDS - clock.mono();
        if ahead > 0.0 {
            spawn::wait(clock.sleep(ahead)).await?;
        }
    }
    Ok(true)
}

/// Whether a sound without words cut the clip (a cough, a door, Velody herself): then she goes on with what she was
/// saying, or the boss would never hear the rest.
async fn was_noise(phone: &PhoneRef) -> Result<bool, Stop> {
    let clock = phone.borrow().core.clock.clone();
    let cut_at = clock.mono();
    // his words are answered next: nothing of this holds that up
    let_boss_finish(phone, cut_at).await?;
    loop {
        {
            let phone = phone.borrow();
            let weighed = phone.transcribing || !phone.segments.is_empty() || phone.side.weighing(clock.mono());
            if !weighed || stopped(&phone) || phone.side.told_at >= cut_at {
                break;
            }
        }
        spawn::wait(clock.sleep(0.05)).await?;
    }
    let phone = phone.borrow();
    // or it goes on without a word in it
    let ended = !phone.vad.active || out_of_patience(&phone.speaking) || phone.side.others_talk(clock.mono(), phone.side_mode());
    Ok(!stopped(&phone) && ended && phone.side.told_at < cut_at)
}

/// A caption of his words, `text` under the number `seq`.
async fn caption(phone: &PhoneRef, text: &str, seq: i64) -> Result<(), Stop> {
    let fields = [("text", Value::from(text)), ("final", Value::from(true)), ("seq", Value::from(seq))];
    line::send_json(phone, msg("user_text", fields)).await?;
    Ok(())
}

/// The number of the newest caption.
fn newest(phone: &PhoneRef) -> i64 {
    i64::try_from(phone.borrow().speaking.said_seq).unwrap_or(i64::MAX)
}

fn next_caption(phone: &PhoneRef) {
    let mut phone = phone.borrow_mut();
    phone.speaking.said_seq = phone.speaking.said_seq.saturating_add(1);
}

/// Shows his words at once, then the corrected sentence when it is ready. When he goes on with a sentence, the whole of
/// it takes the place of its first half.
///
/// # Errors
/// What sending raises.
pub async fn show_said(phone: &PhoneRef, text: &str, handed: Option<Rc<Handed>>) -> Result<(), Stop> {
    let seq = match handed.as_ref().and_then(|handed| handed.rule.borrow().seq) {
        Some(seq) => seq,
        None => {
            next_caption(phone);
            let seq = newest(phone);
            if let Some(handed) = &handed {
                handed.rule.borrow_mut().seq = Some(seq);
            }
            seq
        }
    };
    caption(phone, text, seq).await?;
    if phone.borrow().core.deps.polish.is_some() {
        let text = text.to_owned();
        drop(crate::phone::spawn(phone, "polish", |phone| async move { show_polished(&phone, &text, seq).await }));
    }
    Ok(())
}

async fn show_polished(phone: &PhoneRef, text: &str, seq: i64) -> Result<(), Stop> {
    // half a sentence is not worth a call of the model
    spawn::wait(handover::sentence_over(&Cancel::new())).await??;
    let core = core_of(phone);
    let Some(polish) = &core.deps.polish else { return Ok(()) };
    let lines = {
        let phone = phone.borrow();
        let older = phone.transcript.len().saturating_sub(6);
        phone.transcript.iter().skip(older).map(|line| (line.role, line.text())).collect()
    };
    let polished = match spawn::wait(polish(text.to_owned(), lines)).await? {
        Ok(polished) => polished,
        Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        Err(Stop::Failed(why)) => {
            tracing::warn!(target: log::GATEWAY, "caption correction failed: {why}");
            return Ok(());
        }
    };
    let polished = text::strip(&polished);
    // a newer sentence may be on screen
    if !polished.is_empty() && polished != text && seq == newest(phone) {
        caption(phone, polished, seq).await?;
    }
    Ok(())
}

/// Takes the caption down again: the words were not for her. A newer one stays.
///
/// # Errors
/// What sending raises.
pub async fn unshow_said(phone: &PhoneRef, handed: Option<Rc<Handed>>) -> Result<(), Stop> {
    let seq = newest(phone);
    if handed.is_some_and(|handed| handed.rule.borrow().seq == Some(seq)) {
        caption(phone, "", seq).await?;
        next_caption(phone); // a corrected sentence that comes now is not shown
    }
    Ok(())
}
