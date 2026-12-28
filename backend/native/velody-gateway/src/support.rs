//! G18, conversation support (`support.py`): the microphone stays open and Velody makes no sound at all. She writes down
//! what is said around him, knows what kind of place it is, and shows him what helps as cards above whatever is on the
//! screen (`stage/cards.py`).
//!
//! What is heard here goes a way of its own ([`listen`]): it never reaches the talk with him, the router or anything that
//! can act, so nothing that somebody says in a meeting can become an order. Silence is kept in one place,
//! `line::send_audio` and `send_json`, which ask [`Support::on`] (`Phone::silent`): nothing here sends to the phone.
//!
//! Every step is logged: a log line says how long, how many and what kind, and never a word that was said.
//!
//! What is decided stands in `velody_logic::support`. What this reaches beside its store goes through [`Hands`], as the
//! Python's constructor is handed its stage, its model and its ear for sounds.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fmt;
use std::mem;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use tokio::sync::Notify;
use velody_logic::cards::json_in;
use velody_logic::growth;
use velody_logic::py::date::strftime_system;
use velody_logic::py::raised::Raised;
use velody_logic::py::{num, text, value};
use velody_logic::scripture::{self, Bible};
use velody_logic::support::{self as rules, Gate, Line, Notes, Object, Pause, Rules, Told, View};
use velody_logic::support_store::{DAY_S, Kind, WORTH_CHARS};
use velody_logic::sys;
use velody_logic::voice_gateway::segments::VadSegmenter;
use velody_logic::voice_gateway::sound::{FRAME_SECONDS, SAMPLE_RATE, wav_bytes};
use velody_out::voice::Senses;
use velody_serve::{Cancel, Stop, Task};
use velody_store::support_store::{Card, Store};

use crate::deps::Later;
use crate::gateway::Core;
use crate::handover::Frame;
use crate::phone::{Mode, PhoneRef};
use crate::spawn::{self, Tasks};
use crate::stage_link::StageLink;
use crate::{haru, hearing};

/// The Python's logger of this module.
const LOG: &str = "velody.support";

const MENU: [(&str, &str); 6] = [
    ("worship", "Worship"),
    ("meeting", "Meeting"),
    ("lecture", "Lecture"),
    ("singing", "Singing"),
    ("driving", "Driving"),
    ("talk", "Conversation"),
];
const SITUATIONS: [(&str, &str); 6] =
    [("worship", "예배"), ("meeting", "회의"), ("lecture", "강의"), ("singing", "노래하는 자리"), ("driving", "차 안"), ("talk", "대화")];

/// An utterance ends with a pause of so many frames; a long one with the first breath, so that cards do not wait for the
/// end of a speech.
const QUIET_FRAMES: usize = 4;
const LONG_S: f64 = 7.0;
const MOST_S: f64 = 15.0;
/// So long without a word, and the next words begin a new record.
const GAP_S: f64 = 20.0 * 60.0;
/// A passage or a hymn that is named again after so long is shown again.
const ANNOUNCED_S: f64 = 120.0;
/// A record without a summary gets one as long as it is not older than this.
const SUM_LATER_S: f64 = 3.0 * 86400.0;
const CONTEXT_LINES: usize = 14;
/// Sounds in which somebody says something.
const VOICES: [&str; 7] = ["speech", "singing", "hymn", "sermon", "meeting", "chat", "crowd"];
const SURE: f64 = 0.75;
const UNSURE: f64 = 0.45;
const WITHIN_S: f64 = 7.0;
const LOOK_TOKENS: i64 = 500;
/// So long after the last line somebody talks here.
const TALKING_S: f64 = 90.0;
/// So many utterances may wait for recognition; sounds, lines and names that are remembered.
const HEARD: usize = 32;
const SOUNDS: usize = 5;
const LINES: usize = 60;
const NAMED: usize = 12;

/// What the model of a look is told, what is added for a line that was meant for her, and how minutes and the account of a
/// day are written.
const LOOK: &str = r#"You sit silently beside a Korean man, 보스, and listen to what is said around him. You never speak. You may lay one small card on his phone when it truly helps him to follow or take part.
You get the last lines as a speech recogniser wrote them (it mishears names and foreign words: read what was meant), what the place sounds like, and what has been shown already.
Answer with JSON only:
{"situation": "worship"|"meeting"|"lecture"|"singing"|"driving"|"talk"|"", "sure": 0..1, "new": ..., "found": {"question": "", "figure": "", "settled": "", "song": "", "names": [[name, "all"|"told"|"few"], ...]}, "card": null | {"kind": ..., "term": ..., "search": true|false, "query": ..., "wiki": {"ko": ..., "en": ...} | null, "ask": ..., "see": true|false, "sum": {"expr": ..., "unit": ...}, "text": ...}}

situation: what kind of occasion this is, from the words, the sound and his own hint. "" when the lines do not tell. sure: how certain you are. A sermon, prayers and hymns are worship; people who settle something about work are a meeting; one who explains to many is a lecture.

new: the lines under NEW, copied word for word, at most 200 characters.
found: what is in "new", a few words for each; "" or [] when there is nothing. What was said BEFORE has been dealt with, its questions, figures, decisions and names too: it only tells you what the new lines are about.
- question: a question of fact that nobody there has answered. Not what only the people there can know or decide.
- figure: a figure, sum, date or year that is said or wanted. Check it with what you know, and write what was said and what is right: "1초에 3만 km라고 함, 30만 km가 맞음". Of one that has to be worked out write how, in digits and without the result: "300000000*0.042/12". Read spoken numbers with care: 팔십사 is 84, 만 이천 is 12000. "" when it is right or cannot be checked.
- settled: only in a meeting: what was just decided, or who took on what. Not a proposal.
- song: which song or hymn it is, when the lines in brackets are its words; "?" when you do not know it.
- names: every technical term, abbreviation, foreign word, person, company, product, work and place in them, also one that falls in passing, each with who knows it: "all": most adults in Korea know what or who it is (삼성전자, 이순신, 유튜브, MRI); "told": the lines themselves say what it is; "few": an educated man outside that field could not say it.

card: about the one thing in found that helps most: a question before a wrong figure, that before what was settled, that before a song, that before a name that "few" know and that matters to the talk. A name that "all" know or that was "told" gets none. null when nothing is left, and when they joke or chat and the name is only part of the fun.
- "answer": somebody asks something that has an answer in the world and nobody has given it yet. "이게 뭐야?", "그 사람이 누구야?" is about what the lines before name.
- "term": a technical term, abbreviation or foreign word that an educated man outside the field does not know. Nothing he uses himself.
- "person", "thing": a public person, or a company, product, work or place, when what it is matters to the talk.
- "number": a figure, sum, date or claim that is wrong or needs to be worked out.
- "point": only in a meeting: something was just decided or somebody took on a task. term is what, text is what and until when, and who only when a name was said ("금요일까지 받아 오기로 했어요.").
- "song": the lines are the words of a song that is sung or played there, and you know or suspect which.
Lines in brackets are sung.
No card for small talk, for everyday words, for private matters, for what the lines explain themselves, for lyrics as such, or for anything in "shown". Garbled lines give no card.

term: the bare name of the thing, corrected, in Korean, at most 18 characters; of a question or a figure what it is about. It stands large on the card.
search: false only for "point" and when there is a sum. For everything else true, however sure you are: also for a year, a height or a meaning.
query: what to type into a web search to find that out, 2 to 6 words, with its field when the word has several meanings ("언더필 반도체 공정"). For "song" the heard words. Strangers read it: nothing about the people here, no names of theirs, firms, amounts or illnesses. "" when search is false, and for the weather, prices of stocks and currencies, ways, and places near him, which have sources of their own.
wiki: the exact titles of its articles in the Korean and the English Wikipedia, as far as there are any; else null.
ask: the question to look up, complete by itself, in Korean.
see: true for a person, product, company, place or thing of which a real picture helps.
sum: only for a figure that can be worked out from figures in the lines; leave it out otherwise. expr is the whole calculation in digits with + - * / ( ), unit is what it comes to (원, %, 시간 ...). Never work it out yourself, and never write a result.
text: only for "point"; leave it out otherwise. One short Korean sentence in 해요체, at most 60 characters, that says it."#;

const ASKED: &str = r#"
The last line was said to you, or asks what something is. "벨로디" in it is your name, by which he calls you, and never what he asks about. It gets a card whatever the rules above say: kind "answer", also when it is about a figure. When it asks you to do something (send, enter, play, call, buy, change) and not to find out or show something, kind is "order", whatever it is about. "이게", "그거", "그 사람" mean the last thing or person named in BEFORE that fits, and the card is about that one. Only when none is named there the kind is "unclear" and term is "". A word that you do not know is not unclear: it is looked up. "여기" and "근처" are where he is now, which is known.
"earlier" is what was said on other days. When he asks about that, the answer from it stands whole in text, with the day; otherwise leave it aside. search is false only for such an answer and when there is a sum. For every other answer it is true, however sure you are: also for a year, a height or a meaning."#;

const NOTES: &str = r#"You write the minutes of what was said around a Korean man, from the lines of a speech recogniser, which mishears words. Write in Korean, in short complete sentences (합니다체).
Use only what the lines say. Nothing is added, guessed or judged; names that are unclear are left out. If something was left open, say that it is open. Speakers are not known: never claim who said what unless the lines name him.
Answer with JSON only: {"title": at most 24 characters, "overview": 1 to 3 sentences, "points": [the conclusions and most important statements, at most 7], "details": [{"topic": ..., "text": ...}, at most 8], "next": [what somebody is to do, with who and when if it was said, else []]}"#;

const DAY: &str = r#"You write the account of one day of a Korean man, 보스, from what was said around him while conversation support was on, so that he can see later what happened that day.
You get the occasions of the day in their order, each headed by its time: some as their minutes, others as the lines of a speech recogniser, which mishears words. Write in Korean, in short complete sentences (합니다체).
Use only what you get. Nothing is added, guessed or judged; names that are unclear are left out. Speakers are not known: never claim who said what unless the lines name him.
Answer with JSON only: {"title": at most 24 characters, "overview": 2 to 4 sentences that tell how the day went, "points": [what happened and what was talked about that matters, in the order of the day, at most 12, each one short sentence that begins with its time of day, such as "오전 9시"], "next": [what was still to be done when the day was over, such as a promise, an appointment or a task with a date, with who and when if it was said, else []]}"#;

/// What conversation support reaches beyond its store: the stage, the models, the ear for sounds and what other slices
/// do with the phone.
pub trait Hands {
    /// Conversation support begins: she breaks off, and the microphone opens for her to listen.
    fn goes_silent(&self, phone: PhoneRef) -> Later<Result<(), Stop>>;
    /// It is over: the microphone goes back to what it was.
    fn may_speak(&self, phone: PhoneRef) -> Later<Result<(), Stop>>;
    /// Words of his that did not come through the microphone, from a button he touched.
    fn unheard(&self, phone: PhoneRef, words: String) -> Later<Result<(), Stop>>;
    /// The words of the song that plays on the phone.
    fn lyrics_now(&self, phone: &PhoneRef) -> String;
    /// The mode as the screen shows it.
    fn support(&self, device: &str, state: &Map<String, Value>);
    fn card(&self, device: &str, card: &Value);
    fn cards_away(&self, device: &str);
    /// The answer of the model of `role`.
    fn ask(&self, role: &'static str, system: String, user: String, max_tokens: i64, within: f64) -> Later<Result<String, String>>;
    /// What a stretch of sound sounds like: each kind and its share.
    fn sense(&self, audio: Rc<Vec<f32>>) -> Later<Result<Vec<(String, f64)>, String>>;
}

/// The hands of the gateway as it runs.
struct Live {
    core: Rc<Core>,
    stage: Rc<StageLink>,
    senses: Rc<Senses>,
}

impl Hands for Live {
    fn goes_silent(&self, phone: PhoneRef) -> Later<Result<(), Stop>> {
        Box::pin(async move { haru::goes_silent(&phone).await })
    }

    fn may_speak(&self, phone: PhoneRef) -> Later<Result<(), Stop>> {
        Box::pin(async move { haru::may_speak(&phone).await })
    }

    fn unheard(&self, phone: PhoneRef, words: String) -> Later<Result<(), Stop>> {
        Box::pin(async move { hearing::unheard(&phone, &words, true).await })
    }

    fn lyrics_now(&self, phone: &PhoneRef) -> String {
        haru::lyrics_now(phone)
    }

    fn support(&self, device: &str, state: &Map<String, Value>) {
        self.stage.support(device, state);
    }

    fn card(&self, device: &str, card: &Value) {
        self.stage.card(device, card);
    }

    fn cards_away(&self, device: &str) {
        self.stage.card_away(device, "");
    }

    fn ask(&self, role: &'static str, system: String, user: String, max_tokens: i64, within: f64) -> Later<Result<String, String>> {
        let core = Rc::clone(&self.core);
        Box::pin(async move {
            let messages = [json!({"role": "system", "content": system}), json!({"role": "user", "content": user})];
            core.models.answer(role, &messages, max_tokens, within).await.map_err(|why| why.to_string())
        })
    }

    fn sense(&self, audio: Rc<Vec<f32>>) -> Later<Result<Vec<(String, f64)>, String>> {
        let senses = Rc::clone(&self.senses);
        Box::pin(async move { senses.sound(&audio).await.map_err(|why| why.to_string()) })
    }
}

/// How much of each thing has happened since the mode was on, for the log.
#[derive(Default)]
struct Tally {
    frames: Cell<u64>,
    lines: Cell<u64>,
    dropped: Cell<u64>,
    looks: Cell<u64>,
    failed: Cell<u64>,
    cards: Cell<u64>,
}

fn count(counter: &Cell<u64>) {
    counter.set(counter.get().saturating_add(1));
}

/// One utterance on its way to recognition: its sound, when he began it, and whether he held the screen.
struct Utterance {
    audio: Vec<f32>,
    began: f64,
    held: bool,
}

/// `_heard`, an `asyncio.Queue` with `join`.
#[derive(Default)]
struct Heard {
    items: RefCell<VecDeque<Utterance>>,
    /// Put and not done. What a full queue drops is never done, as Python's `get_nowait` without `task_done`: after
    /// that, `join` waits its whole time.
    unfinished: Cell<usize>,
    put: Notify,
    done: Notify,
}

impl Heard {
    async fn next(&self) -> Result<Utterance, Stop> {
        loop {
            let next = self.items.borrow_mut().pop_front();
            if let Some(next) = next {
                return Ok(next);
            }
            spawn::wait(self.put.notified()).await?;
        }
    }

    fn task_done(&self) {
        self.unfinished.set(self.unfinished.get().saturating_sub(1));
        if self.unfinished.get() == 0 {
            self.done.notify_waiters();
        }
    }

    async fn join(&self) {
        while self.unfinished.get() > 0 {
            self.done.notified().await;
        }
    }
}

/// What the loop keeps of the mode beside `on` and `lines`.
#[derive(Default)]
struct State {
    situation: String,
    hint: String,
    /// He has said himself what this is.
    told: bool,
    record: Option<String>,
    /// What the last utterances sounded like.
    sounds: VecDeque<Vec<(String, f64)>>,
    /// When he started the utterance that is open.
    began: f64,
    /// What nobody has looked at yet.
    fresh: Vec<String>,
    /// When the last of it came.
    spoken_at: f64,
    /// When somebody was last heard to speak.
    voice_at: f64,
    /// A line that was meant for her and waits for its card.
    asked: String,
    looked_at: f64,
    card_at: f64,
    kinds_at: Vec<(String, f64)>,
    /// What has been explained, and when, in the order in which it was first.
    shown: Vec<(String, f64)>,
    /// The last situation the model saw, and how often in a row.
    guess: (String, u32),
    habits: BTreeMap<String, String>,
    /// What the cards of this occasion were about.
    named: VecDeque<String>,
    /// Situations he was asked about in this record.
    put: HashSet<String>,
    /// Days whose account is being written, by their bits.
    days: HashSet<u64>,
    since: f64,
}

/// Puts `at` for `name`, where it stands or at the end.
fn mark(marks: &mut Vec<(String, f64)>, name: &str, at: f64) {
    if let Some((_, had)) = marks.iter_mut().find(|(had, _)| had == name) {
        *had = at;
    } else {
        marks.push((name.to_owned(), at));
    }
}

fn of(marks: &[(String, f64)], name: &str) -> Option<f64> {
    marks.iter().find(|(had, _)| had == name).map(|(_, number)| *number)
}

fn named<'a>(table: &[(&str, &'a str)], key: &str) -> Option<&'a str> {
    table.iter().find(|(had, _)| *had == key).map(|(_, name)| *name)
}

/// The first `most` letters.
fn head(words: &str, most: i64) -> String {
    text::slice_chars(words, None, Some(most))
}

fn object(card: Value) -> Object {
    match card {
        Value::Object(card) => card,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => Object::new(),
    }
}

/// `asyncio.to_thread`: the work goes on when the wait for it is broken off.
async fn in_thread<T: Send + 'static, E: std::error::Error + Send + Sync + 'static>(
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, Stop> {
    Ok(spawn::wait(sys::blocking(work)).await???)
}

/// What the store does not take: Python's `IntegrityError` of a line whose record was taken away meanwhile.
#[derive(Debug)]
struct NoRecord;

impl fmt::Display for NoRecord {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("there is no record")
    }
}

impl std::error::Error for NoRecord {}

/// What a summary kept in the store lacks (Python's `KeyError`).
#[derive(Debug)]
struct Lacking(&'static str);

impl fmt::Display for Lacking {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "a kept summary lacks {}", self.0)
    }
}

impl std::error::Error for Lacking {}

/// Which of the two workers that live as long as the mode was once on.
#[derive(Clone, Copy)]
enum Worker {
    Understand,
    Watch,
}

/// Conversation support for one phone.
pub struct Support {
    /// The gate of her silence (`Phone::silent`).
    pub on: Cell<bool>,
    /// The newest last: when, what kind, what was said.
    pub lines: RefCell<VecDeque<(f64, Kind, String)>>,
    core: Rc<Core>,
    hands: Rc<dyn Hands>,
    store: Arc<Store>,
    state: RefCell<State>,
    tally: RefCell<Rc<Tally>>,
    vad: RefCell<VadSegmenter<Frame>>,
    heard: Heard,
    /// `_news`: an `asyncio.Event`.
    news: Cell<bool>,
    told_news: Notify,
    /// What ends with `close`; a new set after it, for what still comes then runs as the Python's does.
    tasks: RefCell<Rc<Tasks>>,
    working: Cell<bool>,
}

impl fmt::Debug for Support {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("Support").field("on", &self.on.get()).finish_non_exhaustive()
    }
}

impl Support {
    /// Whether somebody talks here: a new version can wait. `now` is `time.time()`.
    #[must_use]
    pub fn busy(&self, now: f64) -> bool {
        self.on.get() && self.lines.borrow().back().is_some_and(|(at, _, _)| now - at < TALKING_S)
    }

    /// Conversation support for one phone, as it was left.
    ///
    /// # Errors
    /// When what is kept of it cannot be read: then the phone is not let in as one that may be spoken to.
    pub fn new(core: &Rc<Core>, stage: &Rc<StageLink>, phone: &PhoneRef) -> Result<Rc<Self>, Stop> {
        let hands = Live { core: Rc::clone(core), stage: Rc::clone(stage), senses: Rc::new(Senses::from_env()) };
        Self::with(core, phone, Rc::new(hands))
    }

    /// The same with other hands, as the scripted course plays it.
    ///
    /// # Errors
    /// As [`Self::new`].
    pub fn with(core: &Rc<Core>, phone: &PhoneRef, hands: Rc<dyn Hands>) -> Result<Rc<Self>, Stop> {
        let store = Arc::new(Store::new(&core.config.support_db)?);
        let (device, id) = {
            let phone = phone.borrow();
            (phone.device.clone(), phone.id.clone())
        };
        let kept = store.mode(&device)?;
        let told = !kept.hint.is_empty() && core.patterns.support.situation_in(&kept.hint)?.is_some();
        let max_frames = usize::try_from(num::round_half_even(MOST_S / FRAME_SECONDS))?;
        let vad = VadSegmenter::<Frame> { end_frames: QUIET_FRAMES, max_frames, ..VadSegmenter::default() };
        let support = Rc::new(Self {
            on: Cell::new(kept.on),
            lines: RefCell::default(),
            core: Rc::clone(core),
            hands,
            store,
            state: RefCell::new(State { situation: kept.situation, hint: kept.hint, told, ..State::default() }),
            tally: RefCell::default(),
            vad: RefCell::new(vad),
            heard: Heard::default(),
            news: Cell::new(false),
            told_news: Notify::new(),
            tasks: RefCell::new(Rc::new(Tasks::new(&Cancel::new()))),
            working: Cell::new(false),
        });
        if support.on.get() {
            tracing::info!(target: LOG, "session {id} conversation support goes on (it was on before)");
            support.begin(phone);
        }
        support.spawn(phone, |support, phone| async move { support.pick_up(&phone).await });
        Ok(support)
    }

    fn rules(&self) -> &Rules {
        &self.core.patterns.support
    }

    fn now(&self) -> f64 {
        self.core.clock.wall()
    }

    fn tally(&self) -> Rc<Tally> {
        Rc::clone(&self.tally.borrow())
    }

    fn id(phone: &PhoneRef) -> String {
        phone.borrow().id.clone()
    }

    fn device(phone: &PhoneRef) -> String {
        phone.borrow().device.clone()
    }

    // ------------------------------------------------------------- tasks

    /// `_spawn`: a task of its own that ends with the line; what fails in it is logged.
    fn spawn<F>(self: &Rc<Self>, phone: &PhoneRef, work: impl FnOnce(Rc<Self>, PhoneRef) -> F) -> Task
    where
        F: Future<Output = Result<(), Stop>> + 'static,
    {
        let tasks = Rc::clone(&self.tasks.borrow());
        let id = Self::id(phone);
        let work = work(Rc::clone(self), Rc::clone(phone));
        tasks.spawn("support", |_cancel| async move {
            match work.await {
                Err(Stop::Failed(why)) => {
                    tracing::error!(target: LOG, "session {id} support failed: {why}");
                    Ok(())
                }
                done @ (Ok(()) | Err(Stop::Cancelled)) => done,
            }
        })
    }

    async fn guarded(self: Rc<Self>, phone: PhoneRef, worker: Worker) -> Result<(), Stop> {
        loop {
            let (name, ended) = match worker {
                Worker::Understand => ("_understand", self.understand(&phone).await),
                Worker::Watch => ("_watch", self.watch(&phone).await),
            };
            match ended {
                Err(Stop::Cancelled) => return Err(Stop::Cancelled),
                Err(Stop::Failed(why)) => {
                    tracing::error!(target: LOG, "session {} support: {name} crashed and begins again: {why}", Self::id(&phone));
                }
                Ok(()) => {}
            }
            spawn::wait(self.core.clock.sleep(0.5)).await?;
        }
    }

    // ------------------------------------------------------------- on and off

    async fn switch(self: &Rc<Self>, phone: &PhoneRef, on: bool, hint: &str) -> Result<(), Stop> {
        if on == self.on.get() {
            if on && !hint.is_empty() {
                self.place(phone, hint, None).await?;
            }
            self.tell_stage(phone);
            return Ok(());
        }
        self.on.set(on);
        tracing::info!(target: LOG, "session {} conversation support {}", Self::id(phone), if on { "on" } else { "off" });
        if on {
            let place = self.rules().situation_in(hint)?.unwrap_or_default();
            {
                let mut state = self.state.borrow_mut();
                state.situation = place.to_owned();
                state.hint = hint.to_owned();
                state.told = !place.is_empty();
            }
            self.keep(phone)?;
            self.begin(phone);
            self.hands.goes_silent(Rc::clone(phone)).await?;
            self.tell_stage(phone);
            return Ok(());
        }
        self.flush(phone, false);
        self.keep(phone)?;
        self.tell_stage(phone);
        self.spawn(phone, |support, phone| async move { support.wind_up(&phone).await });
        self.hands.may_speak(Rc::clone(phone)).await
    }

    /// The last words are still being recognised when he turns it off; then the record is complete.
    async fn wind_up(self: Rc<Self>, phone: &PhoneRef) -> Result<(), Stop> {
        // when they do not come in time the record is complete without them
        let _late: Result<(), _> = spawn::wait(self.core.clock.timeout(10.0, self.heard.join())).await?;
        if self.on.get() {
            return Ok(()); // he has turned it on again: it is the same occasion
        }
        self.report(phone, "off");
        let record = self.state.borrow_mut().record.take();
        self.forget_talk();
        if let Some((record, notes)) = self.finish(phone, record).await? {
            self.show_notes(phone, &record, &notes).await?;
        }
        self.tell_stage(phone);
        Ok(())
    }

    fn begin(self: &Rc<Self>, phone: &PhoneRef) {
        self.tally.replace(Rc::default());
        let now = self.now();
        self.state.borrow_mut().since = now;
        if !self.working.replace(true) {
            for worker in [Worker::Understand, Worker::Watch] {
                self.spawn(phone, |support, phone| support.guarded(phone, worker));
            }
        }
    }

    /// One line that sums up the mode since it was turned on.
    fn report(&self, phone: &PhoneRef, what: &str) {
        let tally = self.tally();
        let after = self.now() - self.state.borrow().since;
        tracing::info!(target: LOG,
            "session {} conversation support {what} after {after:.0} s: {:.0} s of sound, {} lines written, {} not written down, {} looks ({} failed), {} cards",
            Self::id(phone), tally.frames.get() as f64 * FRAME_SECONDS, tally.lines.get(), tally.dropped.get(), tally.looks.get(), tally.failed.get(),
            tally.cards.get());
    }

    /// The record that was open when the line or the gateway went away goes on; older ones are completed.
    async fn pick_up(self: Rc<Self>, phone: &PhoneRef) -> Result<(), Stop> {
        let goes_on = if self.on.get() {
            let (store, device, since) = (Arc::clone(&self.store), Self::device(phone), self.now() - GAP_S);
            in_thread(move || store.open_record(&device, since)).await?
        } else {
            None
        };
        if let Some(record) = goes_on
            && self.state.borrow().record.is_none()
        {
            self.state.borrow_mut().record = Some(record.clone());
            let store = Arc::clone(&self.store);
            let kept = in_thread(move || store.lines(&record, 0, 20000)).await?;
            for line in kept.iter().skip(kept.len().saturating_sub(CONTEXT_LINES)) {
                self.keep_line(line.at, Kind::of(&line.kind).map_err(|why| Stop::Failed(why.into()))?, line.text.clone());
            }
        }
        let (store, device, since) = (Arc::clone(&self.store), Self::device(phone), self.now() - SUM_LATER_S);
        for old in in_thread(move || store.unfinished(&device, since)).await? {
            if self.state.borrow().record.as_ref() != Some(&old) {
                self.finish(phone, Some(old)).await?;
            }
        }
        self.tell_stage(phone);
        Ok(())
    }

    /// What he does with it on the screen.
    async fn touched(self: &Rc<Self>, phone: &PhoneRef, act: &str, value: &str) -> Result<(), Stop> {
        tracing::info!(target: LOG, "session {} support: touched {}", Self::id(phone), head(act, 12));
        match act {
            "on" => self.switch(phone, true, value).await,
            "off" => {
                self.switch(phone, false, "").await?;
                if value.is_empty() {
                    return Ok(());
                }
                self.hands.unheard(Rc::clone(phone), value.to_owned()).await
            }
            "situation" => self.place(phone, "", Some(value)).await,
            "hint" => self.place(phone, value, None).await,
            "summary" => self.sum_up(phone).await,
            "day" => self.sum_day(phone, num::float_of(value)?).await,
            "ask" if !text::strip(value).is_empty() && self.on.get() => {
                let now = self.now();
                self.hear(phone, text::strip(value), now, true, &[]).await
            }
            _ => Ok(()),
        }
    }

    /// The phone has gone. The record stays open: he may be back in a second.
    fn close(&self, phone: &PhoneRef) {
        if self.on.get() {
            self.report(phone, "still on, the phone has gone");
        }
        self.tasks.replace(Rc::new(Tasks::new(&Cancel::new()))).cancel();
        self.working.set(false);
    }

    fn keep(&self, phone: &PhoneRef) -> Result<(), Stop> {
        let state = self.state.borrow();
        Ok(self.store.set_mode(&Self::device(phone), self.on.get(), &state.situation, &state.hint, self.now())?)
    }

    fn tell_stage(&self, phone: &PhoneRef) {
        let (listening, device) = {
            let phone = phone.borrow();
            (phone.mode != Mode::Idle, phone.device.clone())
        };
        let state = {
            let state = self.state.borrow();
            let menu: Object = MENU.iter().map(|(key, name)| ((*key).to_owned(), Value::from(*name))).collect();
            object(json!({"on": self.on.get(), "listening": listening, "situation": state.situation,
                "label": named(&MENU, &state.situation).unwrap_or_default(), "hint": state.hint,
                "record": state.record.as_deref().unwrap_or_default(), "situations": menu}))
        };
        self.hands.support(&device, &state);
    }

    // ---------------------------------------------------------------- hearing

    fn listen(&self, phone: &PhoneRef, frame: &[f32], held: bool) {
        let tally = self.tally();
        if tally.frames.get() == 0 {
            tracing::info!(target: LOG, "session {} support: sound from the microphone arrives", Self::id(phone));
        }
        count(&tally.frames);
        let now = self.now();
        let done = {
            let mut vad = self.vad.borrow_mut();
            let was = vad.active;
            let done = vad.feed(Rc::from(frame));
            let mut state = self.state.borrow_mut();
            if vad.active {
                state.voice_at = now;
                if !was {
                    state.began = now;
                }
            }
            if vad.active && vad.quiet() >= 2 && now - state.began > LONG_S { vad.flush() } else { done }
        };
        if let Some(audio) = done {
            self.queue(phone, audio, held);
        }
    }

    /// Nothing more comes for now: what he was saying is complete.
    fn flush(&self, phone: &PhoneRef, held: bool) {
        let audio = self.vad.borrow_mut().flush();
        if let Some(audio) = audio {
            self.queue(phone, audio, held);
        }
    }

    fn queue(&self, phone: &PhoneRef, audio: Vec<f32>, held: bool) {
        let began = self.state.borrow().began;
        let dropped = {
            let mut items = self.heard.items.borrow_mut();
            let dropped = if items.len() >= HEARD { items.pop_front() } else { None };
            items.push_back(Utterance { audio, began, held });
            dropped
        };
        if let Some(old) = dropped {
            let seconds = old.audio.len().checked_div(SAMPLE_RATE as usize).unwrap_or_default();
            tracing::warn!(target: LOG, "session {} support: recognition is too slow, {seconds} s were not written down", Self::id(phone));
            count(&self.tally().dropped);
        }
        self.heard.unfinished.set(self.heard.unfinished.get().saturating_add(1));
        self.heard.put.notify_one();
    }

    /// What it sounds like; nothing when nobody can tell, and then the words must do.
    async fn feel(self: Rc<Self>, audio: Rc<Vec<f32>>) -> Result<Vec<(String, f64)>, Stop> {
        Ok(spawn::wait(self.hands.sense(audio)).await?.unwrap_or_else(|why| {
            tracing::info!(target: LOG, "no sense of the place: {why}");
            Vec::new()
        }))
    }

    /// What the place sounds like.
    fn sounds(&self) -> Vec<(String, f64)> {
        let state = self.state.borrow();
        let Some(last) = state.sounds.back() else { return Vec::new() };
        let mean = |name: &str| num::sum(state.sounds.iter().map(|one| of(one, name).unwrap_or(0.0))) / state.sounds.len() as f64;
        last.iter().map(|(name, _)| (name.clone(), mean(name))).collect()
    }

    async fn understand(self: &Rc<Self>, phone: &PhoneRef) -> Result<(), Stop> {
        loop {
            let next = self.heard.next().await?;
            let read = self.read(phone, next).await;
            self.heard.task_done();
            read?;
        }
    }

    async fn read(self: &Rc<Self>, phone: &PhoneRef, heard: Utterance) -> Result<(), Stop> {
        let Utterance { audio, began, held } = heard;
        let audio = Rc::new(audio);
        let felt = Rc::new(RefCell::new(Vec::new()));
        let feeling = self.spawn(phone, |support, _phone| {
            let (audio, felt) = (Rc::clone(&audio), Rc::clone(&felt));
            async move {
                felt.replace(support.feel(audio).await?);
                Ok(())
            }
        });
        let seconds = audio.len() as f64 / f64::from(SAMPLE_RATE);
        let started = self.core.clock.mono();
        let words = self.likely();
        let written = match self.recognise(&audio, &words).await {
            Ok(written) => written,
            Err(Stop::Failed(why)) => {
                count(&self.tally().dropped);
                tracing::warn!(target: LOG, "session {} support: not understood: {why}", Self::id(phone));
                return Ok(());
            }
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        };
        let text = self.core.phrases.without_fillers(text::strip(&written));
        spawn::join(&feeling).await?;
        let sounds = felt.take();
        let dropped = if text.is_empty() {
            Some("the recogniser found no words")
        } else if self.core.phrases.is_hallucination(&text) {
            Some("a phrase the recogniser makes up")
        } else if self.rules().recited(&text, &words) {
            Some("only the words the recogniser was given")
        } else if !sounds.is_empty() && VOICES.iter().all(|voice| of(&sounds, voice).unwrap_or(0.0) < 0.1) {
            Some("nobody's voice in the sound") // to a piano alone the recogniser says "아멘"
        } else {
            None
        };
        if let Some(why) = dropped {
            count(&self.tally().dropped);
            tracing::info!(target: LOG, "session {} support: {seconds:.1} s of sound not written down ({why})", Self::id(phone));
            return Ok(());
        }
        tracing::info!(target: LOG, "session {} support: {seconds:.1} s of sound understood in {:.1} s: {} characters",
            Self::id(phone), self.core.clock.mono() - started, text::len_chars(&text));
        {
            let mut state = self.state.borrow_mut();
            state.sounds.push_back(sounds.clone());
            if state.sounds.len() > SOUNDS {
                state.sounds.pop_front();
            }
        }
        let text = match self.core.deps.memory.clone() {
            Some(memory) => in_thread(move || memory.apply_corrections(&text)).await?,
            None => text,
        };
        self.hear(phone, &text, began, held, &sounds).await
    }

    /// The words of a stretch of sound, by the ear that keeps them private.
    async fn recognise(&self, audio: &[f32], words: &str) -> Result<String, Stop> {
        let wav = wav_bytes(audio, SAMPLE_RATE).map_err(|why| Stop::Failed(why.text().into()))?;
        if let Some(overhear) = &self.core.deps.overhear {
            return spawn::wait(overhear(wav, words.to_owned())).await?;
        }
        let Some(transcribe) = &self.core.deps.transcribe else { return Err(Stop::Failed("there is no ear".into())) };
        spawn::wait(transcribe(wav)).await?
    }

    /// Names and terms of this occasion, which are said again: those of the last cards and of his own hint. A recogniser
    /// that does not know them hears others.
    fn likely(&self) -> String {
        let state = self.state.borrow();
        let mut words: Vec<&str> = Vec::new();
        for word in state.named.iter().chain(Some(&state.hint).filter(|hint| !hint.is_empty())) {
            if !words.contains(&word.as_str()) {
                words.push(word);
            }
        }
        head(&words.join(", "), 200)
    }

    /// Words were said near him at `at`. `sounds`: what they sounded like.
    async fn hear(self: &Rc<Self>, phone: &PhoneRef, words: &str, at: f64, held: bool, sounds: &[(String, f64)]) -> Result<(), Stop> {
        if !self.on.get() {
            return self.write(phone, words, at, Kind::Said).await; // the last ones before he turned it off
        }
        let called = held || self.core.phrases.called(words);
        let wish = self.rules().wish(words)?;
        if wish == Some(false) && (called || text::len_chars(&self.core.phrases.normalize(words)) < 24) {
            return self.switch(phone, false, "").await;
        }
        let own = !called && self.rules().from_song(words, &self.hands.lyrics_now(phone));
        let singing = of(sounds, "singing").unwrap_or(0.0);
        let sung = own || !called && singing > 0.45 && singing > of(sounds, "speech").unwrap_or(0.0);
        let kind = if sung {
            Kind::Song
        } else if called {
            Kind::Asked
        } else {
            Kind::Said
        };
        self.write(phone, words, at, kind).await?;
        if own || wish == Some(true) || sung && phone.borrow().music_playing() {
            return Ok(());
        }
        if called && self.told_to(phone, text::strip(&self.core.phrases.without_call(words))).await? {
            return Ok(());
        }
        let announced = words.to_owned();
        self.spawn(phone, |support, phone| async move { support.announced(&phone, &announced).await });
        let asks = called || self.rules().asks(words)?;
        {
            let now = self.now();
            let mut state = self.state.borrow_mut();
            if asks {
                state.asked = words.to_owned();
            }
            state.fresh.push(if sung { format!("({words})") } else { words.to_owned() });
            state.spoken_at = now;
        }
        self.news.set(true);
        self.told_news.notify_one();
        Ok(())
    }

    fn keep_line(&self, at: f64, kind: Kind, words: String) {
        let mut lines = self.lines.borrow_mut();
        lines.push_back((at, kind, words));
        if lines.len() > LINES {
            lines.pop_front();
        }
    }

    async fn write(self: &Rc<Self>, phone: &PhoneRef, words: &str, at: f64, kind: Kind) -> Result<(), Stop> {
        let stale = self.state.borrow().record.is_some() && self.lines.borrow().back().is_some_and(|(last, _, _)| at - last > GAP_S);
        if stale {
            self.new_record(phone);
        }
        if self.state.borrow().record.is_none() {
            let record = self.core.ids.hex(12)?;
            let (store, device, new) = (Arc::clone(&self.store), Self::device(phone), record.clone());
            in_thread(move || store.begin(&new, &device, at)).await?;
            self.state.borrow_mut().record = Some(record);
            self.place_record().await?;
            self.tell_stage(phone);
        }
        self.keep_line(at, kind, words.to_owned());
        let record = self.state.borrow().record.clone().ok_or(NoRecord)?;
        let (store, line) = (Arc::clone(&self.store), words.to_owned());
        in_thread(move || store.line(&record, at, &line, kind)).await?;
        count(&self.tally().lines);
        tracing::info!(target: LOG, "session {} support: line written ({}, {} characters) in record {}",
            Self::id(phone), kind.word(), text::len_chars(words), self.state.borrow().record.as_deref().unwrap_or("None"));
        Ok(())
    }

    /// Writes into the record that goes on where he is.
    async fn place_record(&self) -> Result<(), Stop> {
        let (record, situation, hint) = {
            let state = self.state.borrow();
            let Some(record) = state.record.clone() else { return Ok(()) };
            (record, state.situation.clone(), state.hint.clone())
        };
        let store = Arc::clone(&self.store);
        in_thread(move || store.place(&record, &situation, &hint)).await
    }

    /// What is said now has nothing to do with what was said long ago.
    fn new_record(self: &Rc<Self>, phone: &PhoneRef) {
        let record = self.state.borrow_mut().record.take();
        self.forget_talk();
        {
            let mut state = self.state.borrow_mut();
            if !state.told {
                state.situation.clear();
            }
        }
        self.spawn(phone, |support, phone| async move { support.finish(&phone, record).await.map(drop) });
    }

    fn forget_talk(&self) {
        self.lines.borrow_mut().clear();
        let mut state = self.state.borrow_mut();
        state.named.clear();
        state.put.clear();
        state.fresh = Vec::new();
        state.guess = (String::new(), 0);
    }

    /// What he says to her by name that needs no model. Returns whether that was all.
    async fn told_to(self: &Rc<Self>, phone: &PhoneRef, order: &str) -> Result<bool, Stop> {
        match self.rules().told_to(order)? {
            Some(Told::SumUp) => {
                self.spawn(phone, |support, phone| async move { support.sum_up(&phone).await });
            }
            Some(Told::CardsAway) => self.hands.cards_away(&Self::device(phone)),
            Some(Told::Place) => self.place(phone, order, None).await?,
            None => return Ok(false),
        }
        Ok(true)
    }

    // -------------------------------------------------------------- situation

    /// He says himself where he is, in his own words or by a button (`key`; "" is "no, it is not that").
    async fn place(&self, phone: &PhoneRef, words: &str, key: Option<&str>) -> Result<(), Stop> {
        let hint = head(text::strip(words), 200);
        let place = match key {
            Some(key) => key,
            None => self.rules().situation_in(words)?.unwrap_or_default(),
        };
        {
            let mut state = self.state.borrow_mut();
            if !hint.is_empty() {
                state.hint = hint;
            }
            if !place.is_empty() || key.is_some() {
                state.situation = place.to_owned();
                state.told = !place.is_empty();
            }
            state.guess = (String::new(), 0);
        }
        self.placed(phone, "he said so").await
    }

    async fn placed(&self, phone: &PhoneRef, why: &str) -> Result<(), Stop> {
        let (situation, hint) = {
            let state = self.state.borrow();
            (state.situation.clone(), state.hint.clone())
        };
        tracing::info!(target: LOG, "session {} situation {} ({why})",
            Self::id(phone), if situation.is_empty() { "unknown" } else { &situation });
        let (store, device, on, now) = (Arc::clone(&self.store), Self::device(phone), self.on.get(), self.now());
        in_thread(move || store.set_mode(&device, on, &situation, &hint, now)).await?;
        // The switch was touched meanwhile, and what it wrote may have been written over. She would speak in a meeting.
        if on != self.on.get() {
            self.keep(phone)?;
        }
        self.place_record().await?;
        self.tell_stage(phone);
        Ok(())
    }

    /// The model takes this for `key`. One look can be wrong: only the same answer twice changes anything, and when it
    /// stays unsure he is asked, once.
    async fn guessed(&self, phone: &PhoneRef, key: &str, sure: f64) -> Result<(), Stop> {
        let name = {
            let mut state = self.state.borrow_mut();
            let Some(name) = named(&SITUATIONS, key).filter(|_| !state.told && key != state.situation) else {
                state.guess = (String::new(), 0);
                return Ok(());
            };
            let times = if state.guess.0 == key { state.guess.1.saturating_add(1) } else { 1 };
            state.guess = (key.to_owned(), times);
            if times < 2 {
                return Ok(());
            }
            name
        };
        if sure >= SURE {
            self.state.borrow_mut().situation = key.to_owned();
            return self.placed(phone, &format!("heard, {sure:.2}")).await;
        }
        {
            let mut state = self.state.borrow_mut();
            if !(sure >= UNSURE && !state.put.contains(key) && state.situation.is_empty()) {
                return Ok(());
            }
            state.put.insert(key.to_owned());
        }
        let card = json!({"kind": "situation", "title": format!("지금 {name}인가요?"), "text": "맞으면 그 자리에 맞는 카드를 보여 드릴게요.",
            "buttons": [{"label": "맞아요", "do": "situation", "value": key}, {"label": "아니에요", "do": "situation", "value": ""}]});
        self.show(phone, card, false).await
    }

    // ------------------------------------------------------------------ cards

    /// Looks at what has been said as soon as there is enough of it or nobody goes on, and at once at what was asked.
    /// Closes a record in which nobody speaks any more.
    async fn watch(self: &Rc<Self>, phone: &PhoneRef) -> Result<(), Stop> {
        loop {
            let wait_s = if self.state.borrow().fresh.is_empty() { 30.0 } else { self.due().max(0.01) };
            if !self.news.get() {
                let news = async {
                    while !self.news.get() {
                        self.told_news.notified().await;
                    }
                };
                // the time may run out: then it is looked whether something is due
                let _late: Result<(), _> = spawn::wait(self.core.clock.timeout(wait_s, news)).await?;
            }
            self.news.set(false);
            let due = !self.state.borrow().fresh.is_empty() && (!self.state.borrow().asked.is_empty() || self.due() <= 0.0);
            if due {
                let (new, asked) = {
                    let now = self.now();
                    let mut state = self.state.borrow_mut();
                    state.looked_at = now;
                    (mem::take(&mut state.fresh), mem::take(&mut state.asked))
                };
                self.look(phone, &new, &asked).await?;
            } else if self.state.borrow().record.is_some() && self.lines.borrow().back().is_some_and(|(at, _, _)| self.now() - at > GAP_S) {
                self.new_record(phone);
                self.tell_stage(phone);
            }
        }
    }

    /// In how many seconds what was said is worth a look.
    fn due(&self) -> f64 {
        let now = self.now();
        let state = self.state.borrow();
        rules::due(&Pause { now, fresh: &state.fresh, looked_at: state.looked_at, spoken_at: state.spoken_at, voice_at: state.voice_at })
    }

    /// What the model answers to the new lines, and what it took.
    async fn answered(&self, phone: &PhoneRef, new: &[String], asked: &str) -> Result<(Object, f64), Stop> {
        let mut view = self.view(phone, new).await?;
        if !asked.is_empty()
            && let Some(recall) = &self.core.deps.recall
        {
            let before = recall(asked.to_owned(), 4).await?;
            if !before.is_empty() {
                let before = Value::Array(before.into_iter().map(Value::Object).collect());
                view = format!("earlier: {}\n{view}", head(&num::json_dumps(&before, false, false, false), 3000));
            }
        }
        let began = self.core.clock.mono();
        let system = if asked.is_empty() { LOOK.to_owned() } else { format!("{LOOK}{ASKED}") };
        let said = spawn::wait(self.hands.ask("support", system, view, LOOK_TOKENS, WITHIN_S)).await?;
        Ok((json_in(&said.map_err(|why| Stop::Failed(why.into()))?), self.core.clock.mono() - began))
    }

    async fn look(self: &Rc<Self>, phone: &PhoneRef, new: &[String], asked: &str) -> Result<(), Stop> {
        let tally = self.tally(); // of the time in which this look began
        count(&tally.looks);
        let (answer, took) = match self.answered(phone, new, asked).await {
            Ok(answered) => answered,
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
            Err(Stop::Failed(why)) => {
                count(&tally.failed);
                tracing::warn!(target: LOG, "session {} support: nobody could look: {why}", Self::id(phone));
                if asked.is_empty() {
                    return Ok(());
                }
                let note =
                    json!({"kind": "note", "title": "답하지 못했어요", "text": "지금은 언어 모델에 닿지 않아요. 말씀은 기록해 두었어요."});
                return self.show(phone, note, false).await;
            }
        };
        let sure = match answer.get("sure") {
            Some(Value::Number(sure)) => sure.as_f64().unwrap_or(0.0),
            Some(Value::Bool(sure)) => f64::from(u8::from(*sure)),
            _ => 0.0,
        };
        let situation = value::str_or(answer.get("situation"), "");
        let card = answer.get("card").and_then(Value::as_object);
        let found = match card {
            _ if answer.is_empty() => "an answer that cannot be read".to_owned(),
            Some(card) => format!("card of kind {}", rules::kind_named(card)),
            None => "no card".to_owned(),
        };
        tracing::info!(target: LOG, "session {} support: looked at {} new line(s){} in {took:.1} s: {found} (situation {} {sure:.2}){}",
            Self::id(phone), new.len(), if asked.is_empty() { "" } else { ", one of them for her" },
            if named(&SITUATIONS, &situation).is_some() { &situation } else { "unknown" },
            if self.on.get() { "" } else { "; nothing comes of it, the mode is off" });
        if !self.on.get() {
            return Ok(());
        }
        self.guessed(phone, &situation, sure).await?;
        if !asked.is_empty() {
            let unclear = object(json!({"kind": "unclear"}));
            return self.show(phone, self.rules().shaped(card.unwrap_or(&unclear), asked), true).await;
        }
        let Some(card) = card else { return Ok(()) };
        if let Some(why) = self.held_back(phone, card) {
            tracing::info!(target: LOG, "session {} support: card of kind {} held back: {why}", Self::id(phone), rules::kind_named(card));
            return Ok(());
        }
        self.show(phone, self.rules().shaped(card, ""), false).await
    }

    /// What the model gets to see.
    async fn view(&self, phone: &PhoneRef, new: &[String]) -> Result<String, Stop> {
        let lines: Vec<Line> = {
            let lines = self.lines.borrow();
            let skipped = lines.len().saturating_sub(CONTEXT_LINES.saturating_add(new.len()));
            lines.iter().skip(skipped).map(|(_, kind, words)| Line { text: words.clone(), sung: *kind == Kind::Song }).collect()
        };
        let sounds = self.sounds();
        let now = self.now();
        let (shown, hint, situation) = {
            let state = self.state.borrow();
            (state.shown.clone(), state.hint.clone(), state.situation.clone())
        };
        let music_playing = phone.borrow().music_playing();
        let (memory, store) = (self.core.deps.memory.clone(), Arc::clone(&self.store));
        let (about, outcomes) = in_thread(move || {
            let about = memory.map(|memory| memory.card_context(500, false)).transpose()?.unwrap_or_default();
            Ok::<_, velody_store::db::Error>((about, store.outcomes(now - growth::LOOK_BACK_S)?))
        })
        .await?;
        let outcomes: Vec<(String, Vec<(String, i64)>)> =
            outcomes.into_iter().map(|(kind, how)| (kind, how.into_iter().collect())).collect();
        let habits: BTreeMap<String, String> =
            growth::habits(&outcomes).into_iter().map(|(kind, liked)| (kind.to_owned(), liked.word().to_owned())).collect();
        let habits_told = growth::told(habits.iter().map(|(kind, how)| (kind.as_str(), how.as_str())));
        self.state.borrow_mut().habits = habits;
        let view = View {
            now,
            lines: &lines,
            sounds: &sounds,
            shown: &shown,
            about: &about,
            hint: &hint,
            situation: &situation,
            music_playing,
            habits_told: &habits_told,
        };
        Ok(rules::view(&view, new))
    }

    /// Why a card that nobody has asked for may not come now.
    fn held_back(&self, phone: &PhoneRef, card: &Object) -> Option<&'static str> {
        let music_playing = phone.borrow().music_playing();
        let lyrics_now = music_playing && !self.hands.lyrics_now(phone).is_empty();
        let sounds = self.sounds();
        let now = self.now();
        let state = self.state.borrow();
        let gate = Gate {
            now,
            shown: &state.shown,
            music_playing,
            lyrics_now,
            sounds: &sounds,
            situation: &state.situation,
            card_at: state.card_at,
            kinds_at: &state.kinds_at,
            habits: &state.habits,
        };
        self.rules().held_back(&gate, card)
    }

    /// Lays a card on his screen and keeps it in the record. What it still lacks (facts, pictures, its form) the stage
    /// finds.
    async fn show(&self, phone: &PhoneRef, card: Value, asked: bool) -> Result<(), Stop> {
        let now = self.now();
        let id = self.core.ids.hex(12)?;
        let mut full = object(json!({"id": id, "at": now, "asked": asked, "situation": self.state.borrow().situation}));
        full.extend(object(card));
        let kind = value::str_or(full.get("kind"), "");
        if !matches!(kind.as_str(), "situation" | "note" | "order" | "summary") {
            let about = value::str_or(full.get("term").filter(|term| value::truthy(term)).or_else(|| full.get("title")), "");
            let record = {
                let mut state = self.state.borrow_mut();
                mark(&mut state.shown, &self.core.phrases.normalize(&about), now);
                if !matches!(kind.as_str(), "point" | "scripture" | "hymn") {
                    state.named.push_back(about);
                    if state.named.len() > NAMED {
                        state.named.pop_front();
                    }
                }
                if !asked {
                    state.card_at = now;
                    mark(&mut state.kinds_at, &kind, now);
                }
                state.record.clone()
            };
            if let Some(record) = record {
                let text = |key| value::str_or(full.get(key), "");
                let kept = Card { id: id.clone(), at: Some(now), kind: kind.clone(), title: text("title"), text: text("text") };
                let store = Arc::clone(&self.store);
                in_thread(move || store.card(&record, &kept, now)).await?;
            }
        }
        let said: Vec<String> = {
            let lines = self.lines.borrow();
            let last = lines.iter().skip(lines.len().saturating_sub(6));
            last.filter(|(_, kind, _)| *kind != Kind::Song).map(|(_, _, words)| words.clone()).collect()
        };
        full.insert("said".to_owned(), Value::from(said));
        let (device, location) = {
            let phone = phone.borrow();
            (phone.device.clone(), phone.location.clone())
        };
        full.insert("location".to_owned(), location.map_or(Value::Null, Value::Object));
        self.hands.card(&device, &Value::Object(full));
        count(&self.tally().cards);
        tracing::info!(target: LOG, "session {} card {kind} {id}{}", Self::id(phone), if asked { " (asked for)" } else { "" });
        Ok(())
    }

    /// What she would have said aloud.
    async fn tell(&self, phone: &PhoneRef, words: &str) -> Result<(), Stop> {
        let spoken = head(&text::split(&self.core.phrases.spoken(words)).join(" "), 600);
        self.show(phone, json!({"kind": "note", "title": "벨로디", "text": spoken}), false).await
    }

    fn bible(&self) -> Arc<Bible> {
        let read = || {
            let path = &self.core.config.bible_file;
            let bible = std::fs::read_to_string(path)
                .map_err(|why| why.to_string())
                .and_then(|all| serde_json::from_str(&all).map_err(|why| why.to_string()));
            Arc::new(bible.unwrap_or_else(|why| {
                tracing::warn!(target: "velody.scripture", "no Bible at {}: {why}", path.display());
                Bible::new()
            }))
        };
        Arc::clone(self.core.bible.get_or_init(read))
    }

    /// Whether `name` has not been shown for so long that it may be again.
    fn anew(&self, name: &str) -> bool {
        let name = self.core.phrases.normalize(name);
        self.now() - of(&self.state.borrow().shown, &name).unwrap_or(-ANNOUNCED_S) > ANNOUNCED_S
    }

    /// A passage or a hymn that is announced is there before the page is turned.
    async fn announced(&self, phone: &PhoneRef, words: &str) -> Result<(), Stop> {
        let bible = self.bible();
        for passage in scripture::passages(words, &bible).map_err(raised)?.into_iter().take(2) {
            let name = passage.name().map_err(raised)?;
            if self.anew(&name) {
                // the Python takes them in a thread: the others run once before the card is laid
                spawn::wait(tokio::task::yield_now()).await?;
                let lines = scripture::verses(&passage, &bible).into_iter().map(|(n, words)| format!("{n} {words}"));
                let text = lines.collect::<Vec<_>>().join("\n");
                let card = json!({"kind": "scripture", "term": name, "title": name, "text": text, "source": scripture::FROM});
                self.show(phone, card, true).await?;
            }
        }
        let worship = self.state.borrow().situation == "worship";
        if let Some(n) = scripture::hymn(words, worship).map_err(raised)? {
            let name = format!("찬송가 {n}장");
            if self.anew(&name) {
                self.show(phone, json!({"kind": "hymn", "term": name, "title": name, "text": "", "hymn": n}), true).await?;
            }
        }
        Ok(())
    }

    // -------------------------------------------------------------- the notes

    async fn finish(&self, phone: &PhoneRef, record: Option<String>) -> Result<Option<(String, Notes)>, Stop> {
        let Some(record) = record.filter(|record| !record.is_empty()) else { return Ok(None) };
        let (store, ended) = (Arc::clone(&self.store), record.clone());
        if !in_thread(move || store.end(&ended)).await? {
            return Ok(None);
        }
        Ok(self.sum(phone, &record).await?.map(|notes| (record, notes)))
    }

    async fn show_notes(&self, phone: &PhoneRef, record: &str, notes: &Notes) -> Result<(), Stop> {
        let points = notes.points.iter().take(5).map(|point| format!("· {point}"));
        let text = std::iter::once(notes.overview.clone()).chain(points).collect::<Vec<_>>().join("\n");
        let card = json!({"kind": "summary", "title": notes.title, "text": text, "record": record,
            "buttons": [{"label": "기록 보기", "do": "open", "value": record}]});
        self.show(phone, card, true).await
    }

    /// He wants to know what has been said so far.
    async fn sum_up(&self, phone: &PhoneRef) -> Result<(), Stop> {
        let record = self.state.borrow().record.clone();
        if let Some(record) = record
            && let Some(notes) = self.sum(phone, &record).await?
        {
            return self.show_notes(phone, &record, &notes).await;
        }
        self.show(phone, json!({"kind": "note", "title": "아직 요약할 말이 없어요", "text": ""}), false).await
    }

    async fn sum(&self, phone: &PhoneRef, record: &str) -> Result<Option<Notes>, Stop> {
        let (store, of_record) = (Arc::clone(&self.store), record.to_owned());
        let mut lines = in_thread(move || store.lines(&of_record, 0, 20000)).await?;
        lines.retain(|line| line.kind != Kind::Song.word());
        let said: usize = lines.iter().map(|line| text::len_chars(&line.text)).sum();
        let Some(last) = lines.last().filter(|_| i64::try_from(said).is_ok_and(|said| said >= WORTH_CHARS)) else {
            tracing::info!(target: LOG, "session {} support: no summary of record {record}: too little was said", Self::id(phone));
            return Ok(None);
        };
        let (store, of_record) = (Arc::clone(&self.store), record.to_owned());
        let kept = in_thread(move || store.record(&of_record, 0)).await?.ok_or(NoRecord)?;
        let occasion = named(&SITUATIONS, &kept.head.situation).unwrap_or("unknown");
        let about = format!("Occasion: {occasion}. {}\n\n", kept.head.hint);
        let written: Result<Notes, Stop> = async {
            let said =
                lines.iter().map(|line| Ok(format!("[{}] {}", rules::clock(line.at)?, line.text))).collect::<Result<Vec<_>, Stop>>()?;
            self.minutes(&about, &said, NOTES, 7).await
        }
        .await;
        let notes = match written {
            Ok(notes) => notes,
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
            // the words are there all the same, and he may ask again
            Err(Stop::Failed(why)) => {
                tracing::warn!(target: LOG, "session {} support: no summary of {record}: {why}", Self::id(phone));
                return Ok(None);
            }
        };
        let (store, of_record, upto) = (Arc::clone(&self.store), record.to_owned(), last.id);
        let (title, summary) = (notes.title.clone(), serde_json::to_value(&notes)?);
        in_thread(move || store.summarise(&of_record, &title, &summary, upto)).await?;
        tracing::info!(target: LOG, "session {} support: summary of record {record} written ({} points)", Self::id(phone), notes.points.len());
        self.tell_stage(phone);
        Ok(Some(notes))
    }

    /// The minutes of `lines`, in parts when they are too long for one reading.
    async fn minutes(&self, about: &str, lines: &[String], system: &str, points: usize) -> Result<Notes, Stop> {
        const ROOM: usize = 40000;
        let mut parts: Vec<Vec<&str>> = vec![Vec::new()];
        let mut size = 0_usize;
        for line in lines {
            let long = text::len_chars(line);
            if size.saturating_add(long) > ROOM {
                parts.push(Vec::new());
                size = 0;
            }
            if let Some(part) = parts.last_mut() {
                part.push(line);
            }
            size = size.saturating_add(long).saturating_add(1);
        }
        let mut said = Vec::with_capacity(parts.len());
        for part in parts {
            said.push(self.written(system.to_owned(), format!("{about}{}", part.join("\n")), points).await?);
        }
        if said.len() == 1
            && let Some(notes) = said.pop()
        {
            return Ok(notes);
        }
        let mut whole = Vec::with_capacity(said.len());
        for (n, part) in said.iter().enumerate() {
            let part = num::json_dumps(&serde_json::to_value(part)?, false, false, false);
            whole.push(format!("Part {}:\n{part}", n.saturating_add(1)));
        }
        let system = format!("{system}\nWhat you get now are the minutes of the parts, in their order. Make one out of them.");
        self.written(system, format!("{about}{}", whole.join("\n\n")), points).await
    }

    async fn written(&self, system: String, user: String, points: usize) -> Result<Notes, Stop> {
        let said = spawn::wait(self.hands.ask("notes", system, user, 2400, 90.0)).await?;
        let said = said.map_err(|why| Stop::Failed(why.into()))?;
        rules::notes_of(&json_in(&said), points).ok_or_else(|| Stop::Failed("no minutes in the answer".into()))
    }

    // ---------------------------------------------------------------- the day

    /// He wants to know what happened on the day that begins at `since`: written from the minutes of its records, and
    /// from the words of those that have none that holds all of them. It is kept, and written again only when more has
    /// been said.
    async fn sum_day(&self, phone: &PhoneRef, since: f64) -> Result<(), Stop> {
        if !self.state.borrow_mut().days.insert(since.to_bits()) {
            return Ok(()); // it is being written
        }
        let written = self.write_day(phone, since).await;
        self.state.borrow_mut().days.remove(&since.to_bits());
        written
    }

    async fn write_day(&self, phone: &PhoneRef, since: f64) -> Result<(), Stop> {
        let (store, device) = (Arc::clone(&self.store), Self::device(phone));
        let day = in_thread(move || store.day(&device, since)).await?;
        if !day.stale {
            return Ok(());
        }
        let (mut said, mut records, mut upto) = (Vec::new(), Vec::new(), 0);
        for found in day.records {
            let head = found.head;
            let (store, record) = (Arc::clone(&self.store), head.id.clone());
            let mut lines = in_thread(move || store.lines(&record, 0, 20000)).await?;
            lines.retain(|line| line.kind != Kind::Song.word());
            let Some(last) = lines.last().map(|line| line.id) else { continue };
            records.push(head.id);
            upto = upto.max(last);
            let occasion = named(&SITUATIONS, &head.situation).unwrap_or_default();
            let heading = format!("[{}~{}] {occasion}", rules::clock(head.began)?, rules::clock(head.last)?);
            said.push(text::rstrip(&heading).to_owned());
            if let Some(notes) = head.summary.filter(|notes| value::truthy(notes) && head.summed == last) {
                let overview = notes.get("overview").and_then(Value::as_str).ok_or(Lacking("overview"))?;
                said.push(overview.to_owned());
                for (key, label) in [("points", "- "), ("next", "- 할 일: ")] {
                    let items = notes.get(key).and_then(Value::as_array).ok_or(Lacking(key))?;
                    said.extend(items.iter().map(|item| format!("{label}{}", value::str(item))));
                }
            } else {
                for line in lines {
                    said.push(format!("[{}] {}", rules::clock(line.at)?, line.text));
                }
            }
        }
        let written: Result<Notes, Stop> = async {
            let date = strftime_system("%Y-%m-%d", since + DAY_S / 2.0)?;
            self.minutes(&format!("The day: {date}\n\n"), &said, DAY, 12).await
        }
        .await;
        let notes = match written {
            Ok(notes) => notes,
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
            // the words are there all the same, and he may ask again
            Err(Stop::Failed(why)) => {
                tracing::warn!(target: LOG, "session {} support: no account of a day: {why}", Self::id(phone));
                return Ok(());
            }
        };
        let (store, device, now) = (Arc::clone(&self.store), Self::device(phone), self.now());
        let (summary, count, points) = (serde_json::to_value(&notes)?, records.len(), notes.points.len());
        if in_thread(move || store.keep_day(&device, since, upto, &summary, &records, now)).await? {
            tracing::info!(target: LOG, "session {} support: account of a day written ({count} records, {points} points)", Self::id(phone));
        }
        Ok(())
    }
}

/// What a rule raised, by the name Python gives it: its words may be his.
fn raised(why: Raised) -> Stop {
    let name = match why {
        Raised::Python(name) | Raised::Ours(name, _) => name,
        Raised::Pattern(why) => return why.into(),
    };
    Stop::Failed(name.into())
}

// What follows is the support of `phone` (`Phone::support`), which is there: a phone that has none has said nothing yet.

fn support_of(phone: &PhoneRef) -> Option<Rc<Support>> {
    phone.borrow().support.clone()
}

/// # Errors
/// What telling the phone raises.
pub async fn switch(phone: &PhoneRef, on: bool, hint: &str) -> Result<(), Stop> {
    let Some(support) = support_of(phone) else { return Ok(()) };
    support.switch(phone, on, hint).await
}

/// What he does with it on the screen.
///
/// # Errors
/// What that raises.
pub async fn touched(phone: &PhoneRef, act: &str, value: &str) -> Result<(), Stop> {
    let Some(support) = support_of(phone) else { return Ok(()) };
    support.touched(phone, act, value).await
}

/// The phone has gone.
pub fn close(phone: &PhoneRef) {
    if let Some(support) = support_of(phone) {
        support.close(phone);
    }
}

/// Tells the screen how it stands.
pub fn tell_stage(phone: &PhoneRef) {
    if let Some(support) = support_of(phone) {
        support.tell_stage(phone);
    }
}

/// One frame of the microphone. `held`: he holds the screen of a muted phone.
pub fn listen(phone: &PhoneRef, frame: &[f32], held: bool) {
    if let Some(support) = support_of(phone) {
        support.listen(phone, frame, held);
    }
}

/// Nothing more comes for now: what he was saying is complete.
pub fn flush(phone: &PhoneRef, held: bool) {
    if let Some(support) = support_of(phone) {
        support.flush(phone, held);
    }
}

/// Words were said near him at `at`.
///
/// # Errors
/// What writing them down raises.
pub async fn heard(phone: &PhoneRef, words: &str, at: f64, held: bool) -> Result<(), Stop> {
    let Some(support) = support_of(phone) else { return Ok(()) };
    support.hear(phone, words, at, held, &[]).await
}

/// What she would have said aloud.
///
/// # Errors
/// What showing it raises.
pub async fn tell(phone: &PhoneRef, words: &str) -> Result<(), Stop> {
    let Some(support) = support_of(phone) else { return Ok(()) };
    support.tell(phone, words).await
}
