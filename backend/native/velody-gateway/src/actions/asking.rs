//! G12, one thing at a time with him (`actions.py`): `put`, `in_line`, `_work_line`, `_keep`, `_let_go`, `back`,
//! `offer_for`, `undecided`, `_ask`, `_take_the_floor`, `reader`, `_read_out`, `_settled`, `by_button`, `go_on`,
//! `carry_out`, `offer`, `entrust`. Needs G8 and `speak` (G3).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::rc::Rc;
use std::task::Poll;

use serde_json::{Value, json};
use velody_logic::actions::offers;
use velody_logic::actions::words::{self, Proof};
use velody_logic::consent;
use velody_serve::{Cancel, Stop, Task};

use crate::actions::{ActionsRef, InLine, Settle, dev, jobs, phones};
use crate::answer::mind;
use crate::answer::voice::Voice;
use crate::answer::{Deed, Question, QuestionRef, Refused, Starting, TurnRef};
use crate::device::{Offer, OfferRef, Reply, Song};
use crate::gateway::Core;
use crate::passed::{About, Errand, JobHow, JobRef, Quiet, VoiceHow};
use crate::phone::{Answer, Button, PhoneRef, Role, Words};
use crate::promise::Promise;
use crate::shared::{HANDED_S, LATE_S, NO_MODEL, PRESS, QUESTION_TTL_S, READING_S, TOUCH_ONLY, WAITS, YES_NO};
use crate::spawn::{self, Tasks};
use crate::{agent_jobs, haru, hearing, question};

const LOG: &str = "velody.actions";
/// So often she begins to read an order, whatever cuts her.
const READINGS: u32 = 2;
/// His words are recognised at least so long after the last of them.
const RECOGNISED_S: f64 = 0.5;
/// A touch so soon after buttons have appeared was meant for what stood there before.
const TOUCH_S: f64 = 0.7;

/// Of `Actions`, what only this slice reads and writes.
#[derive(Default)]
pub struct State {
    /// What is to be settled with him, one after the other, by device.
    pub line: HashMap<String, VecDeque<InLine>>,
    /// The task that works through the line of a device.
    pub asker: HashMap<String, Task>,
    /// The session whose turn is kept from a reply until what follows it has been said, by device.
    pub kept: HashMap<String, PhoneRef>,
}

fn core_of(actions: &ActionsRef) -> Rc<Core> {
    Rc::clone(&actions.borrow().core)
}

fn background(actions: &ActionsRef) -> Rc<Tasks> {
    Rc::clone(&actions.borrow().background)
}

fn device_of(phone: &PhoneRef) -> String {
    phone.borrow().device.clone()
}

/// The newest line of the device of `phone`, or `phone` when none is known.
fn newest(actions: &ActionsRef, phone: &PhoneRef) -> PhoneRef {
    actions.borrow().phones.get(&phone.borrow().device).map_or_else(|| Rc::clone(phone), Rc::clone)
}

/// Shows the questions one after the other. They wait beside the conversation: what led to them is done with.
///
/// # Errors
/// What asking raises.
pub async fn put(actions: &ActionsRef, phone: &PhoneRef, questions: Vec<(TurnRef, QuestionRef)>) -> Result<(), Stop> {
    let first = questions.first().is_some_and(|(turn, _)| !turn.borrow().rule.reply_to.is_empty());
    let jobs = questions
        .into_iter()
        .map(|(turn, question)| {
            turn.borrow().utterance.borrow_mut().asked.push(Rc::downgrade(&question));
            let (actions, asked) = (Rc::clone(actions), Rc::clone(&question));
            let settle: Settle =
                Box::new(move |phone, shown| Box::pin(async move { ask(&actions, &phone, &shown, Some(turn), asked, None).await }));
            (Some(question), settle)
        })
        .collect();
    in_line(actions, phone, jobs, first).await
}

/// One thing at a time is settled with him: a question never takes the place of another, and the news of a change waits,
/// too. Returns when the first of `jobs` is on the screen, or at once when something else still waits. `first`: they come
/// out of his reply to the one that waits, and go before the others.
///
/// # Errors
/// What the first of them raises.
pub async fn in_line(actions: &ActionsRef, phone: &PhoneRef, jobs: Vec<InLine>, first: bool) -> Result<(), Stop> {
    let device = device_of(phone);
    let shown = {
        let mut held = actions.borrow_mut();
        let state = &mut held.asking;
        let line = state.line.entry(device.clone()).or_default();
        if first {
            for job in jobs.into_iter().rev() {
                line.push_front(job);
            }
        } else {
            line.extend(jobs);
        }
        state.asker.get(&device).is_none_or(Task::is_done).then(Cancel::new)
    };
    let Some(shown) = shown else { return Ok(()) };
    let (tasks, at_work, on_screen, session) = (background(actions), Rc::clone(actions), shown.clone(), Rc::clone(phone));
    let task = tasks.spawn("asking him", move |_| async move { work_line(&at_work, &session, &on_screen).await });
    actions.borrow_mut().asking.asker.insert(device, task);
    spawn::wait(shown.cancelled()).await?;
    Ok(())
}

async fn work_line(actions: &ActionsRef, session: &PhoneRef, shown: &Cancel) -> Result<(), Stop> {
    let device = device_of(session);
    let done = through_line(actions, session, &device, shown).await;
    // `finally`
    shown.cancel();
    if let Some(phone) = let_go(actions, session) {
        haru::release_haru(&phone, true).await?;
    }
    done
}

async fn through_line(actions: &ActionsRef, session: &PhoneRef, device: &str, shown: &Cancel) -> Result<(), Stop> {
    loop {
        let next = actions.borrow_mut().asking.line.get_mut(device).and_then(VecDeque::pop_front);
        let Some((question, job)) = next else { return Ok(()) };
        let Some(phone) = back(actions, session, QUESTION_TTL_S).await? else {
            let mut waiting = actions.borrow_mut().asking.line.get_mut(device).map(std::mem::take).unwrap_or_default();
            waiting.push_front((question, job));
            for (_, told) in waiting.into_iter().filter(|(asked, _)| asked.is_none()) {
                // news keeps; a question does not
                let told = Rc::new(RefCell::new(Some(told)));
                let at_back = Rc::clone(actions);
                phones::deliver(
                    actions,
                    device,
                    Rc::new(move |phone| {
                        let (actions, told) = (Rc::clone(&at_back), told.borrow_mut().take());
                        Box::pin(async move {
                            let jobs = told.into_iter().map(|told| (None, told)).collect();
                            in_line(&actions, &phone, jobs, false).await
                        })
                    }),
                    LATE_S,
                )
                .await?;
            }
            if let Some(line) = actions.borrow_mut().asking.line.get_mut(device) {
                line.clear();
            }
            return Ok(());
        };
        match job(phone, shown.clone()).await {
            Ok(false) => {}
            // he has stopped or left: he is not asked the rest
            Ok(true) => {
                if let Some(line) = actions.borrow_mut().asking.line.get_mut(device) {
                    line.retain(|(asked, _)| asked.is_none());
                }
            }
            Err(Stop::Failed(why)) => tracing::error!(target: LOG, "asking him failed: {why}"),
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        }
    }
}

/// His turn goes on from here until what follows has been said, or asked.
fn keep_turn(actions: &ActionsRef, phone: &PhoneRef) {
    let_go(actions, phone);
    actions.borrow_mut().asking.kept.insert(device_of(phone), Rc::clone(phone));
    let mut phone = phone.borrow_mut();
    phone.busy_actions = phone.busy_actions.saturating_add(1);
}

fn let_go(actions: &ActionsRef, session: &PhoneRef) -> Option<PhoneRef> {
    let phone = actions.borrow_mut().asking.kept.remove(&device_of(session));
    if let Some(phone) = &phone {
        let mut phone = phone.borrow_mut();
        phone.busy_actions = phone.busy_actions.saturating_sub(1);
    }
    phone
}

/// The phone's newest session, waited for when the line is down; nothing when it does not come back in time.
async fn back(actions: &ActionsRef, session: &PhoneRef, limit: f64) -> Result<Option<PhoneRef>, Stop> {
    let phone = newest(actions, session);
    if !phone.borrow().closed {
        return Ok(Some(phone));
    }
    let arrived: Rc<Promise<PhoneRef>> = Rc::new(Promise::default());
    let here = Rc::clone(&arrived);
    let device = device_of(session);
    phones::deliver(
        actions,
        &device,
        Rc::new(move |newest| {
            here.set(newest);
            Box::pin(std::future::ready(Ok(())))
        }),
        limit,
    )
    .await?;
    let clock = core_of(actions).clock.clone();
    let never = Cancel::new();
    let waited = spawn::wait(clock.timeout(limit, arrived.wait(&never))).await?;
    Ok(waited.ok().and_then(Result::ok).cloned())
}

/// Keeps what waits for his yes, so that he may also give it in words.
fn offer_for(actions: &ActionsRef, phone: &PhoneRef, turn: Option<&TurnRef>, asked: &QuestionRef) -> Option<OfferRef> {
    let offered = {
        let question = asked.borrow();
        if question.waits != "action" || question.does.is_none() && !question.button {
            return None;
        }
        let tracks: Vec<Song> = turn.map_or_else(Vec::new, |turn| {
            let turn = turn.borrow();
            if turn.rule.template == "music" { turn.songs.values().cloned().collect() } else { Vec::new() }
        });
        let heard = if question.heard.is_empty() { &question.text } else { &question.heard };
        Offer {
            at: 0.0,
            question: Some(heard.clone()),
            buttons: question.buttons.clone(),
            run: question.does.clone(),
            again: Some(Rc::clone(asked)),
            tracks,
            task_id: String::new(),
            version: String::new(),
            request: String::new(),
            old: false,
        }
    };
    let tracks = offered.tracks.clone();
    let offered = offer(actions, phone, "action", offered);
    if !tracks.is_empty() {
        let tracks: Vec<Value> = tracks.iter().map(|track| Value::Object(track.borrow().clone())).collect();
        let payload =
            velody_logic::protocol::msg("music", [("action", json!("offer")), ("track", Value::Null), ("tracks", Value::Array(tracks))]);
        let (at_work, phone) = (Rc::clone(actions), Rc::clone(phone));
        background(actions).spawn("offer shown", move |_| async move { phones::send(&at_work, &phone, payload, HANDED_S).await });
    }
    Some(offered)
}

/// Keeps `offer` as what he may agree to of its kind ("action", "update" or "dev"), from now on; returns it.
pub fn offer(actions: &ActionsRef, phone: &PhoneRef, kind: &str, mut offer: Offer) -> OfferRef {
    offer.at = core_of(actions).clock.wall();
    let offer = Rc::new(RefCell::new(offer));
    let phone = phone.borrow();
    let mut context = phone.context.borrow_mut();
    let place = match kind {
        "update" => &mut context.offers.update,
        "dev" => &mut context.offers.dev,
        _ => &mut context.offers.action,
    };
    *place = Some(Rc::clone(&offer));
    offer
}

/// Whether `offer` of an action is still the one that waits.
fn still_offered(phone: &PhoneRef, offer: &OfferRef) -> bool {
    phone.borrow().context.borrow().offers.action.as_ref().is_some_and(|one| Rc::ptr_eq(one, offer))
}

fn drop_offer(phone: &PhoneRef) {
    phone.borrow().context.borrow_mut().offers.action = None;
}

/// Whether there is still something to settle: he may have decided in words, or on another line.
fn undecided(phone: &PhoneRef, question: &QuestionRef, offer: Option<&OfferRef>) -> bool {
    dev::live_offers(phone);
    let waits = question.borrow().waits.clone();
    if waits == "action" {
        return offer.is_none_or(|offer| still_offered(phone, offer));
    }
    let phone = phone.borrow();
    let context = phone.context.borrow();
    let offer = match waits.as_str() {
        "update" => context.offers.update.as_ref(),
        "dev" => context.offers.dev.as_ref(),
        _ => None,
    };
    offer.is_some_and(|offer| offer.borrow().again.as_ref().is_some_and(|again| Rc::ptr_eq(again, question)))
}

/// Whether "승인" said aloud presses its first button.
fn by_word(question: &Question) -> Result<bool, Stop> {
    let answers: Vec<&str> = question.buttons.iter().map(|button| button.answer.as_str()).collect();
    words::by_word(question.button || !question.kind.is_empty(), &answers)
        .map_err(|why| Stop::Failed(format!("a question without buttons: {why:?}").into()))
}

/// Puts one question and carries its answer out (`_ask`); sets `shown` once it is on the screen. An order is on the
/// screen when she begins to read it aloud, which is when nobody else has her voice; a press silences her, and words
/// count once he has heard it. `true`: he has stopped it or left. `quiet`: looked at whenever it would be put or read;
/// then it is `hushed`.
///
/// # Errors
/// What asking or carrying out raises.
pub async fn ask(
    actions: &ActionsRef,
    phone: &PhoneRef,
    shown: &Cancel,
    turn: Option<TurnRef>,
    question: QuestionRef,
    quiet: Option<Quiet>,
) -> Result<bool, Stop> {
    let mut reading = None;
    let done = put_one(actions, phone, shown, turn, &question, quiet, &mut reading).await;
    // `finally`
    stop(reading.as_ref());
    let voice = question.borrow().voice.clone();
    if let Some(voice) = voice {
        voice.hush();
    }
    done
}

fn stop(reading: Option<&Task>) {
    if let Some(reading) = reading {
        reading.cancel();
    }
}

/// `ask` but for its `finally`; `reading`: what reads the question aloud, when something does.
async fn put_one(
    actions: &ActionsRef,
    phone: &PhoneRef,
    shown: &Cancel,
    turn: Option<TurnRef>,
    asked: &QuestionRef,
    quiet: Option<Quiet>,
    reading: &mut Option<Task>,
) -> Result<bool, Stop> {
    let question = Rc::clone(asked);
    let core = core_of(actions);
    {
        let mut question = question.borrow_mut();
        question.quiet.clone_from(&quiet);
        question.hushed = false;
        question.read = question.kind.is_empty() || !question.heard.is_empty();
    }
    let mut phone = Rc::clone(phone);
    let mut appeared = None;
    let mut pointed = false;
    if to_read(&question) {
        let Some(now) = take_the_floor(actions, &phone, &question).await? else { return Ok(false) };
        phone = now;
    }
    let offer = offer_for(actions, &phone, turn.as_ref(), &question);
    {
        let mut question = question.borrow_mut();
        if question.until == 0.0 {
            question.until = core.clock.mono() + QUESTION_TTL_S + if question.read { 0.0 } else { READING_S };
        }
    }
    loop {
        let left = question.borrow().until - core.clock.mono();
        if left <= 0.0 || !undecided(&phone, &question, offer.as_ref()) {
            break;
        }
        let kept = let_go(actions, &phone);
        let voice = question.borrow().voice.clone();
        if let Some(voice) = voice
            && phone.borrow().mode.as_str() == "idle"
        {
            // nothing can be asked before her voice has opened the conversation
            voice.begin().await?;
            if phone.borrow().mode.as_str() == "idle" {
                voice_now(&question)?.done().await?;
                phone = phones::phone(actions, &phone);
            }
        }
        if quiet.as_ref().is_some_and(|quiet| quiet()) {
            question.borrow_mut().hushed = true;
            if let Some(kept) = kept {
                haru::release_haru(&kept, true).await?;
            }
            return Ok(false);
        }
        let asking = Asking::begin(actions, &phone, &question, left).await?;
        shown.cancel();
        {
            let mut question = question.borrow_mut();
            question.shown = phone.borrow().question.clone();
            question.shown_as = question.shown.as_ref().map(|asked| asked.id.clone());
        }
        appeared.get_or_insert_with(|| core.clock.mono());
        if to_read(&question) && reading.as_ref().is_none_or(Task::is_done) {
            *reading = Some(read_out_beside(actions, &phone, &question, offer.clone()));
        }
        if let Some(read) = reading.as_ref().filter(|task| !task.is_done()) {
            let answered = pin!(asking.answered());
            let over = pin!(read.done());
            spawn::wait(futures_util::future::select(answered, over)).await?;
        }
        let remaining = (question.borrow().until - core.clock.mono()).max(0.0);
        let in_time = spawn::wait(core.clock.timeout(remaining, asking.answered())).await?;
        if in_time.is_err() {
            question::end_question(&phone, None, None).await?;
        }
        let reply = asking.reply().await?;
        let newest = newest(actions, &phone);
        if reply.is_none() && (phone.borrow().closed || !Rc::ptr_eq(&newest, &phone)) {
            // The line is down, or was given up for a new one: on the screen again, without a word if he has heard it,
            // when he is back in time.
            stop(reading.as_ref());
            let left = {
                let mut question = question.borrow_mut();
                question.until = question.until.min(core.clock.mono() + QUESTION_TTL_S);
                (question.until - core.clock.mono()).max(0.0)
            };
            let Some(now) = back(actions, &phone, left).await? else {
                return Ok(false); // its time is over; he may be back for the ones behind it
            };
            phone = now;
            if to_read(&question) {
                let Some(now) = take_the_floor(actions, &phone, &question).await? else { return Ok(false) };
                phone = now;
            }
            continue;
        }
        phone = phones::phone(actions, &phone);
        if reply.is_none() && phone.borrow().question.is_some() {
            // a lesson has asked something of its own: this one is back when that is over
            let since = core.clock.mono();
            let waited = {
                let _floor = spawn::wait(phones::floor(&phone).enter()).await?;
                core.clock.mono() - since
            };
            question.borrow_mut().until += waited;
            if let Some(offer) = &offer {
                offer.borrow_mut().at += waited;
            }
            continue;
        }
        let Some(reply) = reply else {
            if offer.is_some() && undecided(&phone, &question, offer.as_ref()) {
                drop_offer(&phone);
            }
            let until = question.borrow().until;
            return Ok(phone.borrow().mode.as_str() == "idle" || until - core.clock.mono() > 0.05);
        };
        keep_turn(actions, &phone);
        if reply.pressed.is_some() && appeared.is_some_and(|appeared| core.clock.mono() - appeared < TOUCH_S) {
            // meant for what stood there before
            let mut phone = phone.borrow_mut();
            let last = phone
                .transcript
                .last()
                .is_some_and(|line| line.role == Role::User && matches!(&line.words, Words::Plain(words) if *words == reply.words));
            if last {
                phone.transcript.pop();
            }
            continue;
        }
        let whole = {
            let question = question.borrow();
            !question.read && question.voice.as_ref().is_some_and(|voice| voice.whole())
        };
        if whole {
            question.borrow_mut().read = true;
        }
        if reply.pressed.is_none() && !question.borrow().kind.is_empty() {
            let echo = {
                let question = question.borrow();
                offers::echoes(&core.patterns.actions, &reply.words, &question.text, &question.hint).map_err(wrong)?
                    && !(question.read && dev::picked(actions, &question, &reply.words).is_some())
            };
            let heard_her = echo && {
                let mut phone = phone.borrow_mut();
                let (began, words) = (phone.voiced_since, phone.words_at);
                phone.velody_spoke_around(began) || phone.velody_spoke_around(words - RECOGNISED_S)
            };
            if heard_her {
                question.borrow_mut().shown = None; // taken: what she reads goes on
                continue; // it is her own voice
            }
            let read = question.borrow().read;
            let yes = !read
                && core
                    .patterns
                    .actions
                    .consent
                    .agrees(&reply.words, false)
                    .map_err(|why| Stop::Failed(format!("a rule of consent failed: {why:?}").into()))?;
            if yes {
                // a yes to something else: she reads on, and his yes after it counts; she does not read it a third time,
                // and what he has not heard he can only press
                if question.borrow().readings >= READINGS && !phone.borrow().clip_playing && !pointed {
                    pointed = true;
                    let words = if by_word(&question.borrow())? { PRESS } else { TOUCH_ONLY };
                    let (at_work, phone) = (Rc::clone(actions), Rc::clone(&phone));
                    background(actions)
                        .spawn("how to decide", move |_| async move { phones::tell(&at_work, &phone, words, true).await.map(drop) });
                }
                question.borrow_mut().shown = None;
                continue;
            }
        }
        stop(reading.as_ref());
        phone.borrow_mut().early_held = false; // as with any request: from here on the answer decides when the conversation resumes
        haru::hold_haru(&phone).await?;
        if settled(actions, &phone, &question, offer.as_ref(), reply).await? {
            break;
        }
    }
    Ok(false)
}

fn wrong(why: velody_logic::actions::Wrong) -> Stop {
    Stop::Failed(format!("a rule of the actions failed: {why:?}").into())
}

fn to_read(question: &QuestionRef) -> bool {
    let question = question.borrow();
    offers::to_read(question.read, i64::from(question.readings))
}

/// Where the task of a question puts what came of it.
type Answered = Rc<RefCell<Option<Result<Option<Answer>, Stop>>>>;

/// `phone.ask` beside what reads the question aloud: it has run up to its first wait when this returns.
struct Asking {
    task: Task,
    result: Answered,
}

impl Asking {
    async fn begin(actions: &ActionsRef, phone: &PhoneRef, question: &QuestionRef, left: f64) -> Result<Self, Stop> {
        let (text, buttons, spoken): (String, Vec<Button>, bool) = {
            let question = question.borrow();
            (question.text.clone(), question.buttons.clone(), by_word(&question)?)
        };
        let result = Rc::new(RefCell::new(None));
        let under_way = Cancel::new();
        let (told, begun, phone) = (Rc::clone(&result), under_way.clone(), Rc::clone(phone));
        let task = background(actions).spawn("question", move |_| {
            let begun_too = begun.clone().drop_guard();
            async move {
                let _begun = begun_too;
                let mut call = pin!(question::ask(&phone, &text, buttons, left, spoken));
                let first = poll_fn(|context| Poll::Ready(call.as_mut().poll(context))).await;
                begun.cancel();
                let reply = match first {
                    Poll::Ready(reply) => reply,
                    Poll::Pending => call.await,
                };
                *told.borrow_mut() = Some(reply);
                Ok(())
            }
        });
        spawn::wait(under_way.cancelled()).await?;
        Ok(Self { task, result })
    }

    /// Returns once it is over.
    async fn answered(&self) {
        self.task.done().await;
    }

    /// Its answer; a cancel of the one who waits goes on to it.
    async fn reply(&self) -> Result<Option<Answer>, Stop> {
        spawn::join(&self.task).await?;
        self.result.borrow_mut().take().unwrap_or(Err(Stop::Cancelled))
    }
}

/// `question.voice`, as it stands now; a reading that has ended meanwhile has taken it (Python's `AttributeError`).
fn voice_now(question: &QuestionRef) -> Result<Rc<Voice>, Stop> {
    question.borrow().voice.clone().ok_or_else(|| Stop::Failed("the question has lost its voice".into()))
}

/// Returns the phone when her voice is about to read `question`: nobody else is speaking now, nor asking. Nothing when
/// he does not come back in time.
async fn take_the_floor(actions: &ActionsRef, phone: &PhoneRef, question: &QuestionRef) -> Result<Option<PhoneRef>, Stop> {
    let mut phone = Rc::clone(phone);
    loop {
        let Some(now) = back(actions, &phone, QUESTION_TTL_S).await? else { return Ok(None) };
        phone = now;
        let voice = reader(actions, &phone, question);
        question.borrow_mut().voice = Some(Rc::clone(&voice));
        spawn::wait(voice.at_hand.cancelled()).await?;
        let newest = newest(actions, &phone);
        if !newest.borrow().closed {
            return Ok(Some(newest));
        }
        voice_now(question)?.hush();
    }
}

fn reader(actions: &ActionsRef, phone: &PhoneRef, question: &QuestionRef) -> Rc<Voice> {
    let core = core_of(actions);
    let asked = Rc::downgrade(question);
    let question = question.borrow();
    let how = VoiceHow { passing: true, keep: false, waits: true, quiet: question.quiet.clone() };
    let voice = Voice::new(actions, phone, how);
    // Once it is on the screen she does not read it into what may answer it; what he began to say before that cannot.
    let (at_work, from) = (Rc::clone(actions), Rc::clone(phone));
    *voice.holds.borrow_mut() = Some(Rc::new(move || {
        let Some(question) = asked.upgrade() else { return false };
        let question = question.borrow();
        let phone = phones::phone(&at_work, &from);
        question.shown.is_some() && (phone.borrow().words_on_their_way(spawn::current().as_ref()) || question.unread())
    }));
    let read = if question.hint.is_empty() { &question.text } else { &question.hint };
    for sentence in core.phrases.sentences(read) {
        voice.add(&sentence);
    }
    voice.close();
    voice
}

fn read_out_beside(actions: &ActionsRef, phone: &PhoneRef, question: &QuestionRef, offer: Option<OfferRef>) -> Task {
    let (at_work, phone, question) = (Rc::clone(actions), Rc::clone(phone), Rc::clone(question));
    background(actions).spawn("reading it out", move |_| async move { read_out(&at_work, &phone, &question, offer).await })
}

/// Reads the question aloud until he has heard it. What cuts her may be talk in the room, and is no answer then: she
/// begins it again, once. After that it only stands on the screen.
async fn read_out(actions: &ActionsRef, phone: &PhoneRef, question: &QuestionRef, offer: Option<OfferRef>) -> Result<(), Stop> {
    let mut done = Ok(());
    while done.is_ok() && {
        let question = question.borrow();
        question.readings < READINGS && !question.read
    } {
        let voice = question.borrow().voice.clone();
        let voice = voice.unwrap_or_else(|| reader(actions, phone, question));
        question.borrow_mut().voice = Some(Rc::clone(&voice));
        voice.go.cancel();
        match voice.done().await {
            Ok(_) => question.borrow_mut().read = voice.whole(),
            Err(why) => done = Err(why),
        }
        // when nobody waits for its end any more
        voice.hush();
        let mut question = question.borrow_mut();
        question.readings = question.readings.saturating_add(u32::from(voice.begun()));
        question.voice = None;
    }
    let core = core_of(actions);
    let over = {
        let question = question.borrow();
        question.read || question.readings >= READINGS
    };
    if over {
        // from now on he has all the time there is
        question.borrow_mut().until = core.clock.mono() + QUESTION_TTL_S;
        if let Some(offer) = &offer {
            offer.borrow_mut().at = core.clock.wall();
        }
    }
    done
}

/// Does what he answered. `false` when the question still waits.
async fn settled(
    actions: &ActionsRef,
    phone: &PhoneRef,
    question: &QuestionRef,
    offer: Option<&OfferRef>,
    reply: Answer,
) -> Result<bool, Stop> {
    let answers: Vec<String> = question.borrow().buttons.iter().map(|button| button.answer.clone()).collect();
    let pressed = reply.pressed.is_some() || question.borrow().kind.is_empty() && answers.contains(&reply.words);
    let nth = if pressed {
        let at = answers.iter().position(|answer| *answer == reply.words);
        Some(at.ok_or_else(|| Stop::Failed("a button that the question does not have".into()))?)
    } else {
        dev::picked(actions, &question.borrow(), &reply.words) // a number in his reply to an order belongs to the order
    };
    let device = device_of(phone);
    let behind = |device: &str| actions.borrow().asking.line.get(device).map_or(0, VecDeque::len);
    let Some(nth) = nth.filter(|&nth| nth < answers.len()) else {
        let before = behind(&device);
        if !go_on(phone, &reply.words, question, false).await? {
            return Ok(false); // somebody else's words, or noise
        }
        // He has said something else and not decided: it stays, unless that has brought up another question.
        let coded = !question.borrow().kind.is_empty();
        return Ok(!(coded && undecided(phone, question, offer) && behind(&device) <= before));
    };
    let (run, button, no) = {
        let question = question.borrow();
        // the `NO` of the code's own questions; the mind's own have no kind
        let no = !question.kind.is_empty()
            && question.buttons.get(nth).is_some_and(|button| (button.label.as_str(), button.answer.as_str()) == YES_NO[1]);
        (question.pressed.get(nth).cloned().flatten(), question.button, no)
    };
    let Some(run) = run else {
        if no {
            if offer.is_some() && undecided(phone, question, offer) {
                drop_offer(phone);
            }
        } else if let Some(answer) = answers.get(nth) {
            go_on(phone, answer, question, true).await?;
        }
        return Ok(true);
    };
    let run = if button && pressed { by_button(question, nth, reply) } else { run };
    let id = phone.borrow().id.clone();
    actions.borrow_mut().handed.insert(id.clone(), Vec::new());
    let done = carry_out_answer(actions, phone, question, offer, run, no, &id).await;
    actions.borrow_mut().handed.remove(&id);
    done?;
    Ok(true)
}

/// Carries what he agreed to out, and says what comes of it.
async fn carry_out_answer(
    actions: &ActionsRef,
    phone: &PhoneRef,
    question: &QuestionRef,
    offer: Option<&OfferRef>,
    run: Deed,
    no: bool,
    id: &str,
) -> Result<(), Stop> {
    match offer {
        None => {
            run(Rc::clone(phone), None).await.map_err(failed)?;
        }
        Some(offer) => match carry_out(actions, phone, offer, run).await {
            Ok(done) => {
                // read only now: what was done may have written it (`allow`, `choose`)
                let say = question.borrow().say.clone();
                if done && !say.is_empty() && !no {
                    phones::tell(actions, phone, &say, false).await?;
                }
            }
            Err(Refused::Stop(Stop::Cancelled)) => return Err(Stop::Cancelled),
            Err(why) => {
                let why = match why {
                    Refused::Stop(Stop::Failed(why)) => why.to_string(),
                    Refused::No(_) | Refused::Stop(Stop::Cancelled) => "refused".to_owned(), // the reason may hold his words
                };
                tracing::error!(target: LOG, "what he agreed to failed: {why}");
                let text = question.borrow().text.clone();
                let mut about = About::new(text, json!({"failed": "하다가 막혀서 하지 못했다"}));
                NO_MODEL.clone_into(&mut about.plain);
                mind::tell_about(actions, phone, about).await?;
                return Ok(());
            }
        },
    }
    let waits = actions.borrow().handed.get(id).is_some_and(|handed| handed.iter().any(|job| !job.borrow().launched));
    if waits {
        // what he agreed to cannot begin at once: he hears it, as after an order of his own
        phones::tell(actions, phone, WAITS, false).await?;
    }
    Ok(())
}

fn failed(why: Refused) -> Stop {
    match why {
        Refused::Stop(stop) => stop,
        Refused::No(why) => Stop::Failed(why.into()),
    }
}

/// The only way to what cannot be undone: a change of the app applied or sent back, a new version, an order not known to
/// be harmless. `pressed` is the proof: a button of the question that was shown for this very action. It is good for once.
/// What the button does gives nothing back: it counts as done.
fn by_button(question: &QuestionRef, nth: usize, pressed: Answer) -> Deed {
    let question = Rc::clone(question);
    Rc::new(move |phone, _| {
        let (question, pressed) = (Rc::clone(&question), pressed.clone());
        Box::pin(async move {
            let proof = if pressed.pressed.is_some() { Proof::Pressed } else { Proof::Words };
            words::pressed_for(&proof).map_err(|why| Refused::Stop(Stop::Failed(format!("{why:?}").into())))?;
            let run = {
                let mut question = question.borrow_mut();
                let shown = pressed.pressed.is_some() && pressed.pressed == question.shown_as;
                let same = question.buttons.get(nth).is_some_and(|button| button.answer == pressed.words);
                if !shown || !same {
                    let why = "that button belongs to another question";
                    return Err(Refused::Stop(Stop::Failed(why.into())));
                }
                question.shown_as = None;
                question.pressed.get(nth).cloned().flatten()
            };
            if let Some(run) = run {
                run(phone, Some(pressed)).await?;
            }
            Ok(true)
        })
    })
}

/// The boss's reply to a question. The conversation was muted while it waited and has not heard the reply, so it is
/// answered here whatever the mind calls it. `false` when the words were not meant for Velody.
async fn go_on(phone: &PhoneRef, text: &str, asked: &QuestionRef, pressed: bool) -> Result<bool, Stop> {
    let reply = {
        let question = asked.borrow();
        let choices = if question.kind.is_empty() {
            let choice = |(at, button): (usize, &Button)| format!("{}. {}", at.saturating_add(1), button.label);
            question.buttons.iter().enumerate().map(choice).collect::<Vec<_>>().join(", ")
        } else {
            String::new()
        };
        let heard = if question.heard.is_empty() { &question.text } else { &question.heard };
        Rc::new(Reply { to: heard.clone(), pressed, meant: Cell::new(true), on: Some(Rc::clone(asked)), choices })
    };
    {
        let mut phone = phone.borrow_mut();
        {
            let mut context = phone.context.borrow_mut();
            context.unheard = Some(text.to_owned());
            context.reply = Some(Rc::clone(&reply));
        }
        phone.busy_actions = phone.busy_actions.saturating_add(1); // `act` takes it back
    }
    hearing::act(phone, text).await?;
    Ok(reply.meant.get())
}

/// What he agreed to, once: `offer` of an action and no other. `false` when it was not done; a song that could not be
/// fetched may be approved again.
///
/// # Errors
/// What doing it raises.
pub async fn carry_out(_actions: &ActionsRef, phone: &PhoneRef, offer: &OfferRef, run: Deed) -> Result<bool, Refused> {
    if !still_offered(phone, offer) {
        return Ok(false);
    }
    drop_offer(phone);
    let context = Rc::clone(&phone.borrow().context);
    if !run(Rc::clone(phone), None).await? {
        context.borrow_mut().offers.action.get_or_insert_with(|| Rc::clone(offer));
        return Ok(false);
    }
    Ok(true)
}

/// The one door to a job of the agent: the job, begun or waiting for its turn. `kind`: "order", what goes to a tab,
/// passes only when it is known to be harmless or with the button he pressed (`proof`); "task" can do nothing outside its
/// box by itself. `given`: the request whose jobs it is one of; the job is noted there before it can be taken back.
///
/// # Errors
/// When there is no job.
pub async fn entrust(actions: &ActionsRef, phone: &PhoneRef, errand: Errand, given: Option<&TurnRef>) -> Result<JobRef, Stop> {
    let core = core_of(actions);
    let Errand { order, kind, mut turns, moment, proof, after, private } = errand;
    let rule = |why: consent::Wrong| Stop::Failed(format!("a rule of consent failed: {why:?}").into());
    if kind != "task" && !consent::harmless(&kind, &order).map_err(rule)? {
        let pressed = if proof.as_ref().is_some_and(|proof| proof.pressed.is_some()) { Proof::Pressed } else { Proof::Words };
        words::pressed_for(&pressed).map_err(|why| Stop::Failed(format!("{why:?}").into()))?;
    }
    dev::forget_private(actions, phone);
    if !private && dev::confides(actions, phone) {
        turns.retain(|(who, _)| who == "user"); // she may have told what stands in his mail
    }
    // what was seen then may be wrong or have changed
    let asked_again = match &after {
        Some(after) => {
            let patterns = &core.patterns.actions;
            patterns.norm(&order)? == patterns.norm(&after.borrow().order)?
        }
        None => false,
    };
    // What an earlier job has read in his files goes along only when he speaks of it, and then this one has read them, too.
    let read = agent_jobs::recent(&core).iter().any(|job| !agent_jobs::read(&core, job).is_empty())
        && (after.is_some() || consent::points(&order).map_err(rule)? || turns.iter().any(|(who, _)| who != "user"));
    let found =
        if private && (after.is_some() || !turns.is_empty()) { phone.borrow().context.borrow().research.clone() } else { String::new() };
    let prompt = jobs::agent_prompt(actions, phone, &order, &turns, "", &found, read);
    let how = JobHow {
        device: device_of(phone),
        tabs: kind == "order",
        agreed: proof.is_some(),
        private,
        read,
        chore: false,
        after: if asked_again { None } else { after },
    };
    let starting: Starting = Rc::new(Promise::default());
    let error = Rc::new(RefCell::new(None));
    let (at_work, started, failed, job_of) = (Rc::clone(actions), Rc::clone(&starting), Rc::clone(&error), Rc::clone(&core));
    // a request that is taken back in this moment must know its job
    background(actions).spawn("job started", move |_| async move {
        match agent_jobs::start(&job_of, &order, &prompt, how).await {
            Ok(job) => {
                let (actions, followed) = (Rc::clone(&at_work), Rc::clone(&job));
                background(&at_work).spawn("job followed", move |_| async move { jobs::follow(&actions, followed, &moment).await });
                started.set(Some(job));
            }
            Err(why) => {
                *failed.borrow_mut() = Some(why);
                started.set(None);
            }
        }
        Ok(())
    });
    if let Some(turn) = given {
        turn.borrow().utterance.borrow_mut().given.push(Rc::clone(&starting));
    }
    let never = Cancel::new();
    if let Ok(Some(job)) = spawn::wait(starting.wait(&never)).await? {
        return Ok(Rc::clone(job));
    }
    if let Some(turn) = given {
        turn.borrow().utterance.borrow_mut().given.retain(|one| !Rc::ptr_eq(one, &starting)); // there is no job
    }
    Err(error.borrow_mut().take().unwrap_or(Stop::Cancelled))
}
