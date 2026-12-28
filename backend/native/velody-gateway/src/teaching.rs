//! G28, a lesson he is given (`teaching.py`). The stage has prepared and checked it; here its sentences are spoken one
//! after another, and the stage is told when each of them sounds, so that the board moves with the voice. What his
//! buttons do and where a clip's voice begins is `velody_logic::teaching`; what is around the lesson is reached through
//! [`Around`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use futures_util::future::try_join_all;
use serde_json::{Map, Value};
use velody_logic::py::value;
use velody_logic::teaching::{self as rules, Place};
use velody_serve::{Queue, Stop, WhenFull};

use crate::actions::ActionsRef;
use crate::around::Around;
use crate::phone::{Button, PhoneRef};
use crate::spawn;

/// The Python's logger of this module.
const LOG: &str = "velody.teaching";

/// Longer than this he waits for no lesson: written, read, mended and read again, with one line lost on the way.
const PREPARE_S: f64 = 360.0;
/// While it is prepared she says at most this often how far it is,
const WORD_S: f64 = 40.0;
/// and not so soon after words of his.
const CALM_S: f64 = 10.0;
/// How long the voice waits for the board.
const BEGIN_S: f64 = 3.0;
/// From the board's going up to the first word.
const SETTLES_S: f64 = 0.6;
/// From the first frame of a clip until the phone sounds it: its audio track fills up first, then its mixer and
/// loudspeaker. Not measured.
const HEARD_AFTER_S: f64 = 0.2;
/// How long she waits for his answer.
const ANSWER_S: f64 = 14.0;
/// About as long as she takes for a character, when nobody can tell.
const SAYS_S: f64 = 0.16;
const FAILED: &str = "지금은 설명을 준비할 수 없어요. 짧은 답이라도 필요하시면 말씀해 주세요.";

/// One lesson on one phone. He can stop it, go on, and go back and forth in it.
pub struct Teaching {
    pub session: PhoneRef,
    pub moment: String,
    pub ask: String,
    /// When it is ready, its title and the key it is kept by.
    pub title: String,
    pub key: String,
    pub preparing: bool,
    around: Rc<dyn Around>,
    /// How much he had said when he asked for it.
    words: u64,
    /// The page can be seen.
    watched: bool,
    /// What the stage says of it; without a bound, as in the Python: a few words of the page for each step, and it goes
    /// with the lesson.
    news: Queue<Map<String, Value>>,
    steps: Rc<[Value]>,
    /// The step that comes next.
    at: i64,
    /// He has touched a button while she was speaking.
    steered: bool,
    playing: bool,
}

impl Teaching {
    #[must_use]
    pub fn new(actions: &ActionsRef, phone: &PhoneRef) -> Rc<RefCell<Self>> {
        Self::around(Rc::new(Rc::clone(actions)), phone)
    }

    /// As [`Teaching::new`], with what is around it handed in.
    #[must_use]
    pub fn around(around: Rc<dyn Around>, session: &PhoneRef) -> Rc<RefCell<Self>> {
        let words = session.borrow().context.borrow().words;
        Rc::new(RefCell::new(Self {
            session: Rc::clone(session),
            moment: String::new(),
            ask: String::new(),
            title: String::new(),
            key: String::new(),
            preparing: false,
            around,
            words,
            watched: true,
            news: Queue::unbounded(),
            steps: Rc::from([]),
            at: 0,
            steered: false,
            playing: false,
        }))
    }
}

type Lesson = Rc<RefCell<Teaching>>;

fn around_of(lesson: &Lesson) -> (Rc<dyn Around>, PhoneRef) {
    let lesson = lesson.borrow();
    (Rc::clone(&lesson.around), Rc::clone(&lesson.session))
}

/// Whether a word of hers would interrupt nothing: no talk, no song, no question.
fn calm(around: &dyn Around, session: &PhoneRef) -> bool {
    let phone = around.phone(session);
    let context = Rc::clone(&session.borrow().context);
    let taken = {
        let phone = phone.borrow();
        phone.closed || phone.vad.active || phone.music_playing() || phone.question.is_some()
    };
    let working = !context.borrow().working.is_empty();
    !(taken || working || around.floor(&phone).locked())
}

/// Whether he has done nothing but wait for it.
fn expected(lesson: &Lesson) -> bool {
    let (around, session) = around_of(lesson);
    let (watched, words) = {
        let lesson = lesson.borrow();
        (lesson.watched, lesson.words)
    };
    watched && calm(&*around, &session) && session.borrow().context.borrow().words == words
}

/// What `item[key]` is as `str()` says it; "" when there is none.
fn said(item: &Map<String, Value>, key: &str) -> String {
    item.get(key).map(value::str).unwrap_or_default()
}

/// Has the lesson made, or fetched when it is `kept`: "" when it is ready, what she says instead when there is none,
/// `None` when nobody could make it.
///
/// # Errors
/// When the wait cannot go on.
pub async fn prepare(lesson: &Lesson, ask: &str, wait: &str, kept: &str, before: &str) -> Result<Option<String>, Stop> {
    let (around, session) = around_of(lesson);
    let core = around.core();
    let began = core.clock.mono();
    {
        let mut lesson = lesson.borrow_mut();
        ask.clone_into(&mut lesson.ask);
        lesson.preparing = true;
    }
    let device = session.borrow().device.clone();
    let location = around.location(&session);
    let moment = around.stage_teach(&device, ask, wait, location, kept, before);
    lesson.borrow_mut().moment = moment;
    let ready = spawn::wait(core.clock.timeout(PREPARE_S, comes(lesson, began))).await;
    let steps = {
        let mut lesson = lesson.borrow_mut();
        lesson.preparing = false;
        lesson.steps.len()
    };
    tracing::info!(target: LOG, "a lesson: {steps} steps after {:.1} s", core.clock.mono() - began);
    Ok(ready?.unwrap_or_else(|_late| {
        tracing::warn!(target: LOG, "no lesson after {PREPARE_S:.0} s");
        None
    }))
}

/// Waits for what the stage makes of the lesson, saying now and then how far it is.
async fn comes(lesson: &Lesson, began: f64) -> Option<String> {
    let (around, session) = around_of(lesson);
    let core = around.core();
    let news = lesson.borrow().news.clone();
    let mut told = began;
    let mut stage = String::new();
    let mut spoken = vec![String::new()];
    loop {
        let Ok(item) = core.clock.timeout(1.0, news.get()).await else {
            if !around.stage_connected() {
                return None; // it has gone, and the lesson with it
            }
            let words_at = session.borrow().context.borrow().words_at;
            let now = core.clock.mono();
            if !spoken.contains(&stage) && now - told.max(words_at + CALM_S - WORD_S) > WORD_S && calm(&*around, &session) {
                told = now;
                spoken.push(stage.clone());
                let around_then = Rc::clone(&around);
                let session = Rc::clone(&session);
                let stage = stage.clone();
                around.background().spawn("lesson: how far it is", |_| async move {
                    let phone = around_then.phone(&session);
                    around_then.report(&phone, &stage, false, false).await?;
                    Ok(())
                });
            }
            continue;
        };
        if item.contains_key("say") {
            stage = said(&item, "say");
        }
        if let Some(steps) = item.get("steps") {
            let mut lesson = lesson.borrow_mut();
            lesson.steps = steps.as_array().map_or_else(|| Rc::from([]), |steps| Rc::from(steps.as_slice()));
            lesson.key = said(&item, "key");
            lesson.title = said(&item, "title");
            lesson.watched = item.get("watched").is_none_or(value::truthy);
            return Some(String::new());
        }
        if item.contains_key("cannot") {
            return Some(said(&item, "cannot"));
        }
        if item.contains_key("failed") || item.contains_key("gone") {
            return None;
        }
    }
}

/// Prepares it beside the talk. It begins by itself when he has only waited; otherwise it waits for his word or a touch.
///
/// # Errors
/// What preparing raises.
pub async fn run(lesson: &Lesson, ask: &str, wait: &str, before: &str) -> Result<(), Stop> {
    let instead = prepare(lesson, ask, wait, "", before).await?;
    let (around, session) = around_of(lesson);
    match instead {
        Some(instead) if instead.is_empty() => {}
        instead => return around.tell(&session, instead.as_deref().unwrap_or(FAILED)).await,
    }
    around.keep_lesson(lesson);
    if expected(lesson) {
        begin(lesson).await
    } else {
        let ready = {
            let lesson = lesson.borrow();
            let title = if lesson.title.is_empty() { &lesson.ask } else { &lesson.title };
            format!("{title}, 설명이 준비됐어요. 지금 시작할까요?")
        };
        around.offer_lesson(lesson, &ready).await
    }
}

/// Gives it, from where it is; the conversation listens to it meanwhile without a word.
///
/// # Errors
/// What giving it raises.
pub async fn begin(lesson: &Lesson) -> Result<(), Stop> {
    let (around, session) = around_of(lesson);
    let phone = around.phone(&session);
    {
        let mut phone = phone.borrow_mut();
        phone.busy_actions = phone.busy_actions.saturating_add(1);
    }
    let given = async {
        around.hold_haru(&phone).await?;
        play(lesson).await
    }
    .await;
    {
        let mut phone = phone.borrow_mut();
        phone.busy_actions = phone.busy_actions.saturating_sub(1);
    }
    let released = around.release_haru(&phone).await;
    given?;
    released
}

/// What the stage sends about this lesson.
pub fn hears(lesson: &Lesson, message: &Map<String, Value>) {
    let playing = lesson.borrow().playing;
    if message.get("type").is_some_and(|kind| kind == "steer") {
        steer(lesson, &message.get("do").map_or_else(|| "None".to_owned(), value::str));
    } else if message.contains_key("dropped") && playing {
        // something else has taken the screen: as `pause` while she gives it
        steer(lesson, "pause");
    } else {
        lesson.borrow().news.put(message.clone(), WhenFull::Refuse);
    }
}

/// He has touched one of the buttons below the board.
fn steer(lesson: &Lesson, button: &str) {
    let (around, session) = around_of(lesson);
    let then = {
        let mut lesson = lesson.borrow_mut();
        let steps = i64::try_from(lesson.steps.len()).unwrap_or(i64::MAX);
        let mut place = Place { at: lesson.at, steps, playing: lesson.playing, steered: lesson.steered };
        let then = place.steer(button);
        lesson.at = place.at;
        lesson.steered = place.steered;
        then
    };
    if then.cut {
        let phone = around.phone(&session);
        if phone.borrow().question.is_some() {
            let around_then = Rc::clone(&around);
            let phone = Rc::clone(&phone);
            around.background().spawn("lesson: its question ends", |_| async move { around_then.end_question(&phone).await });
        }
        phone.borrow_mut().stop_clip();
    }
    if let Some(at) = then.stopped_at {
        let lesson = Rc::clone(lesson);
        let core = around.core();
        around.background().spawn("lesson: stopped", |_| async move {
            while lesson.borrow().playing {
                spawn::wait(core.clock.sleep(0.05)).await?;
            }
            lesson.borrow_mut().at = at;
            Ok(())
        });
    }
    if then.begin {
        let lesson = Rc::clone(lesson);
        around.background().spawn("lesson: given", |_| async move { begin(&lesson).await });
    }
}

/// Goes on with it until it is over, he stops it or speaks into it.
async fn play(lesson: &Lesson) -> Result<(), Stop> {
    {
        let mut lesson = lesson.borrow_mut();
        if lesson.playing {
            return Ok(());
        }
        lesson.playing = true;
    }
    let (around, session) = around_of(lesson);
    let phone = around.phone(&session);
    let given = steps(lesson, &*around, &phone).await;
    let moment = {
        let mut lesson = lesson.borrow_mut();
        lesson.playing = false;
        lesson.moment.clone()
    };
    around.stage_said(&moment);
    given
}

async fn steps(lesson: &Lesson, around: &dyn Around, phone: &PhoneRef) -> Result<(), Stop> {
    let floor = around.floor(phone);
    let _turn = spawn::wait(floor.enter()).await?;
    warm(lesson);
    board(lesson).await?;
    loop {
        let step = {
            let mut lesson = lesson.borrow_mut();
            let Some(step) = usize::try_from(lesson.at).ok().and_then(|at| lesson.steps.get(at)).cloned() else { break };
            lesson.at = lesson.at.saturating_add(1);
            step
        };
        warm(lesson);
        lesson.borrow_mut().steered = false;
        if !say(lesson, &step).await? {
            let mut lesson = lesson.borrow_mut();
            if lesson.steered {
                continue;
            }
            lesson.at = lesson.at.saturating_sub(1); // he spoke into it: the step is told from its beginning when he comes back to it
            break;
        }
        if step.get("ask").is_some_and(value::truthy) && !question(lesson, &step).await? {
            break;
        }
    }
    Ok(())
}

/// Has the board put up. Without the stage the voice goes on alone.
async fn board(lesson: &Lesson) -> Result<(), Stop> {
    let (around, _) = around_of(lesson);
    let (moment, news) = {
        let lesson = lesson.borrow();
        (lesson.moment.clone(), lesson.news.clone())
    };
    around.stage_begin(&moment);
    if around.stage_connected() {
        let core = around.core();
        let up = async {
            while !news.get().await.contains_key("began") {}
            core.clock.sleep(SETTLES_S).await;
        };
        if spawn::wait(core.clock.timeout(BEGIN_S, up)).await?.is_ok() {
            return Ok(());
        }
    } else {
        // no time to wait: only what is there already is looked through
        while news.try_get().is_some_and(|item| !item.contains_key("began")) {}
    }
    tracing::warn!(target: LOG, "no board for the lesson");
    Ok(())
}

/// The sentence after this one is synthesized meanwhile.
fn warm(lesson: &Lesson) {
    let (around, _) = around_of(lesson);
    let core = around.core();
    let next = {
        let lesson = lesson.borrow();
        usize::try_from(lesson.at).ok().and_then(|at| lesson.steps.get(at)).map(|step| step.get("say").map(value::str).unwrap_or_default())
    };
    let Some(next) = next else { return };
    for piece in core.phrases.breaths(&next).into_iter().take(2) {
        let core = Rc::clone(&core);
        around.background().spawn("lesson: a sound ahead", |_| async move {
            if let Some(synthesize) = core.deps.synthesize.as_ref() {
                spawn::wait(synthesize(piece)).await??;
            }
            Ok(())
        });
    }
}

fn number(step: &Value) -> i64 {
    step.get("n").and_then(Value::as_i64).unwrap_or_default()
}

/// Speaks one line; false when it was cut short. Where it cannot be synthesized the board moves all the same, and nobody
/// else says it: Haru would put it in words that nobody has checked.
async fn say(lesson: &Lesson, step: &Value) -> Result<bool, Stop> {
    let (around, session) = around_of(lesson);
    let core = around.core();
    let text: Rc<str> = step.get("say").map(value::str).unwrap_or_default().into();
    let phone = around.phone(&session);
    if phone.borrow().closed {
        return Ok(false);
    }
    let moment = lesson.borrow().moment.clone();
    let n = number(step);
    let made = match core.deps.synthesize.as_ref() {
        Some(synthesize) => {
            // as `gather`, which lets what was started before it, the sound ahead, ask first
            spawn::wait(tokio::task::yield_now()).await?;
            spawn::wait(try_join_all(core.phrases.breaths(&text).into_iter().map(|piece| synthesize(piece)))).await?
        }
        None => Err(Stop::Failed("she has no voice of her own".into())),
    };
    match made {
        Ok(_) => {}
        Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        Err(Stop::Failed(why)) => {
            tracing::warn!(target: LOG, "a step without voice: {why}");
            let characters = text.chars().count();
            let lasts = seconds(characters) * SAYS_S;
            around.stage_saying(&moment, n, 0, characters, 0.0, lasts);
            let until = core.clock.mono() + lasts;
            while core.clock.mono() < until && !lesson.borrow().steered {
                spawn::wait(core.clock.sleep(0.05)).await?;
            }
            return Ok(!lesson.borrow().steered);
        }
    }
    phone.borrow_mut().on_clip = Some({
        let around = Rc::clone(&around);
        let text = Rc::clone(&text);
        let heard = Cell::new(0); // characters
        Rc::new(move |piece: &str, audio: &[f32], wait: f64| {
            let (start, end) = placed(&text, piece, heard.get());
            heard.set(end);
            let (begins, ends) = rules::onset(audio);
            around.stage_saying(&moment, n, start, end, wait + HEARD_AFTER_S + begins, ends - begins);
        })
    });
    let told = around.report(&phone, &text, true, false).await;
    phone.borrow_mut().on_clip = None;
    let told = told?;
    let as_written = core.phrases.normalize(&phone.borrow().said) == core.phrases.normalize(&text);
    Ok(told && as_written)
}

/// A count of characters as a number to reckon with.
fn seconds(characters: usize) -> f64 {
    u32::try_from(characters).map_or(f64::from(u32::MAX), f64::from)
}

/// Where `piece` stands in `text`, looked for from the character `heard`, as characters: its first one and the one after
/// its last. What is not found stands at the beginning.
fn placed(text: &str, piece: &str, heard: usize) -> (usize, usize) {
    let from = text.char_indices().map(|(at, _)| at).chain([text.len()]).nth(heard);
    let found = from.and_then(|from| Some(from.saturating_add(text.get(from..)?.find(piece)?)));
    let start = found.and_then(|at| text.get(..at)).map_or(0, |before| before.chars().count());
    (start, start.saturating_add(piece.chars().count()))
}

/// Waits for his answer and takes it up. A wrong one gets a second try. False when he has done something else instead.
async fn question(lesson: &Lesson, step: &Value) -> Result<bool, Stop> {
    let (around, session) = around_of(lesson);
    let core = around.core();
    for _try in 0..2 {
        let phone = around.phone(&session);
        let text = core.phrases.sentences(&step.get("say").map(value::str).unwrap_or_default()).pop().unwrap_or_default();
        let asked = core.clock.mono();
        let choices = step.get("ask").and_then(Value::as_array).into_iter().flatten().map(value::str);
        let buttons = choices.map(|choice| Button { label: choice.clone(), answer: choice }).collect();
        let answer = around.ask(&phone, &text, buttons, ANSWER_S).await?;
        if lesson.borrow().steered {
            return Ok(true);
        }
        if answer.is_none() && core.clock.mono() - asked < ANSWER_S - 0.5 {
            return Ok(false); // he has stopped it, or left
        }
        if phone.borrow().closed {
            return Ok(false);
        }
        let words = answer.map(|answer| answer.words).unwrap_or_default();
        let (moment, news) = {
            let lesson = lesson.borrow();
            (lesson.moment.clone(), lesson.news.clone())
        };
        around.stage_answered(&moment, number(step), &words);
        let heard = async {
            loop {
                let item = news.get().await;
                if item.contains_key("heard") {
                    break item;
                }
            }
        };
        let Ok(news) = spawn::wait(core.clock.timeout(2.0, heard)).await? else {
            return Ok(true); // the stage is away: she goes on
        };
        for line in news.get("steps").and_then(Value::as_array).into_iter().flatten() {
            if !say(lesson, line).await? {
                return Ok(lesson.borrow().steered);
            }
        }
        if news.get("verdict").is_some_and(|verdict| verdict == "right") || words.is_empty() {
            return Ok(true);
        }
    }
    Ok(true)
}
