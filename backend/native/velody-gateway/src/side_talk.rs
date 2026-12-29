//! G5, who the boss is talking to while the conversation is open (`side_talk.py`). What is decided is
//! `velody_logic::side_talk`, and `Phone::side` holds it. Here are the calls that stand around it: the question to the
//! ear and to the judge of singing, the waits, and what the rules order to be done. A rule is called with the phone as it
//! is now (`design.md` section 5) inside one borrow; its orders are performed when the borrow is over. The requests'
//! course is `handover` (there already). Haru speaks never here until Haru: `haru_speaks` is false.

use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use serde_json::{Value, json};
use velody_logic::py::text;
use velody_logic::side_talk::{self as rules, Before, EAR_ASIDE_S, Now, Order, SideTalk, Sing, Sings, Why};
use velody_out::model_choice::ModelError;
use velody_serve::{Cancel, Stop, Task};

use crate::gateway::Core;
use crate::passed::Shows;
use crate::phone::{Line, Mode, Phone, PhoneRef, Role};
use crate::{handover, haru, spawn};

/// The Python's logger of this module.
const LOG: &str = "velody.side_talk";

/// What the ear is asked, as `side_talk.EAR`.
const EAR: &str = "너는 음성 비서 벨로디의 귀다. 마이크가 늘 켜져 있어서 보스가 벨로디에게 하는 말뿐 아니라 옆 사람과 나누는 대화, 방송, 노랫말도 들린다. 음성 인식은 자주 틀리니 비슷한 소리로 바로잡아 읽는다.
마지막 말이 벨로디에게 한 말이면 1, 아니면 0이다.
벨로디가 하는 일: 노래 찾고 틀고 끄기, 날씨와 시각, 세상일 찾아보기, 화면과 지도 보여 주기, 길 안내, 작업 탭과 세션 살피고 지시하기, 앱 고치기, 말동무.
1: 그런 일을 부탁하거나 묻는 말, 벨로디가 한 말이나 한 일에 대한 대답과 불만과 고침, 벨로디에게 건넨 인사나 기분 이야기. 말이 끊겼어도 그런 일에 관한 말이면 1이다.
0: 옆 사람과 먹을 것, 물건, 집안일, 아는 사람 이야기를 주고받는 말, 방송, 노랫말, 뜻이 통하지 않는 조각
예: \"그 노래 말고 다른 거\" 1, \"내일 우산 챙겨야 하나\" 1, \"나 오늘 좀 힘들었어\" 1, \"화면이 안 바뀌는데\" 1, \"그건 형이 먹었잖아\" 0, \"양말은?\" 0, \"이제 들어가죠\" 0, \"그 사람이 그랬다니까\" 0
숫자 하나만 쓴다.";

/// ... and the judge of singing (`side_talk.SINGS`).
const SINGS: &str = "노래 끝 무렵에 가수 벨로디가 보스에게 마이크를 내밀고 따라 부르게 했다. 그때 마이크에 들린 말이다. 음성 인식은 노래를 자주 잘못 적는다. 영어 노랫말이 한글로 적히기도 한다.
1: 부르라고 한 줄이나 그 일부를 소리 나는 대로 적은 것, 신나서 외친 소리, 노래나 가수를 두고 하는 환호
0: 나머지 모두. 노래를 끄거나 멈추거나 넘기거나 소리를 바꾸라는 말, 무엇을 묻는 말, 날씨나 시간처럼 노래와 상관없는 말. 동사 없이 짧아도 노래 줄과 소리가 닮지 않았으면 0이다.
예: 줄이 \"Let it go\"일 때 \"레리꼬\" 1, \"렛 잇 고 예\" 1, \"신난다\" 1, \"내일 일정\" 0, \"이거 누구 노래\" 0, \"소리 크게\" 0
숫자 하나만 쓴다.";

/// Of `Phone`, what only this slice reads and writes: beside `Phone::side`.
#[derive(Default)]
pub struct State {
    /// What shows, keeps and takes down the words that were handed over, by their id.
    shows: HashMap<u64, Due>,
    /// The questions to the ear, by the id of the words.
    asks: HashMap<u64, Task>,
}

impl fmt::Debug for State {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("State")
    }
}

/// [`Shows`] with each of its three done once.
struct Due {
    show: Option<Box<dyn FnOnce()>>,
    keep: Option<Box<dyn FnOnce()>>,
    unshow: Option<Box<dyn FnOnce()>>,
}

/// The ear or the judge said neither yes nor no.
#[derive(Debug)]
struct NeitherYesNorNo(String);

impl fmt::Display for NeitherYesNorNo {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "neither yes nor no: {}", text::repr_str(&self.0))
    }
}

impl std::error::Error for NeitherYesNorNo {}

/// How much of the conversation the rules need for one call.
#[derive(Clone, Copy)]
enum Lines {
    None,
    All,
}

fn mode_of(mode: Mode) -> rules::Mode {
    match mode {
        Mode::Tap => rules::Mode::Tap,
        Mode::Continuous => rules::Mode::Continuous,
        Mode::Idle => rules::Mode::Other,
    }
}

/// The phone as the rules read it, without what only some calls need: her words, the conversation and the song.
fn mirror(phone: &Phone) -> rules::Phone {
    rules::Phone {
        mode: mode_of(phone.mode),
        question: phone.question.is_some(),
        question_waits: phone.question_waits(),
        has_guests: phone.has_guests(),
        haru_speaks: false,
        music_playing: phone.music_playing(),
        boss_goes_on: phone.boss_goes_on(),
        voice_begins: phone.vad.begins(),
        voice_active: phone.vad.active,
        has_ear: phone.core.deps.for_her.is_some(),
        said: String::new(),
        said_at: phone.said_at,
        assistant_last_voice: phone.assistant_last_voice,
        words_at: phone.words_at,
        utterance_began: phone.voiced_since,
        invited_at: phone.invited_at,
        transcript: Vec::new(),
        assistant_text: String::new(),
        said_aside: phone.said_aside,
        turn: phone.turn.clone(),
        sing: None,
        orders: Vec::new(),
    }
}

fn line_of(line: &Rc<Line>) -> rules::Line {
    rules::Line { id: line.id, role: line.role.as_str().to_owned(), text: line.text() }
}

/// Runs one rule on the phone as it is now; what it has changed is written back, what it orders is returned.
fn rule<T>(shared: &PhoneRef, lines: Lines, run: impl FnOnce(&mut SideTalk, &mut Now<'_>) -> T) -> (T, Vec<Order>) {
    let mut borrowed = shared.borrow_mut();
    let phone = &mut *borrowed;
    let core = Rc::clone(&phone.core);
    let mut seen = mirror(phone);
    // no rule reads it: what stands in it after one is the rule's own invitation
    seen.invited_at = f64::NAN;
    seen.said = std::mem::take(&mut phone.said);
    seen.assistant_text = std::mem::take(&mut phone.assistant_text);
    if matches!(lines, Lines::All) {
        seen.transcript = phone.transcript.iter().map(line_of).collect();
    }
    let mut now = Now { at: core.clock.mono(), rules: &core.patterns.side_talk, phone: &mut seen };
    let out = run(&mut phone.side, &mut now);
    phone.said = std::mem::take(&mut seen.said);
    phone.assistant_text = std::mem::take(&mut seen.assistant_text);
    phone.said_aside = seen.said_aside;
    phone.turn = seen.turn;
    // a rule only takes lines of side talk out of the conversation
    if matches!(lines, Lines::All) && seen.transcript.len() < phone.transcript.len() {
        phone.transcript.retain(|line| seen.transcript.iter().any(|kept| kept.id == line.id));
    }
    drop(borrowed);
    // the Python withholds before it invites anew, within one call
    for _ in seen.orders.iter().filter(|order| **order == Order::WithholdHaru) {
        haru::withhold_haru(shared);
    }
    if !seen.invited_at.is_nan() {
        shared.borrow_mut().invited_at = seen.invited_at;
    }
    (out, seen.orders)
}

/// What the rules have ordered, in their order. No borrow of the phone is held: what shows and keeps words may take one.
fn perform(phone: &PhoneRef, orders: Vec<Order>) {
    for order in orders {
        match order {
            Order::WithholdHaru => {} // done with the rule, before what it invites
            Order::Ask(id) => ask(phone, id),
            Order::StopAsking(id) => {
                if let Some(task) = phone.borrow_mut().asides.asks.remove(&id) {
                    task.cancel();
                }
            }
            Order::Show(id) => call(phone, id, |due| due.show.take()),
            Order::Unshow(id) => call(phone, id, |due| due.unshow.take()),
            Order::Keep(id) => call(phone, id, |due| due.keep.take()),
            Order::HersWhenOver(id) => once_over(phone, move |phone| settled(phone, id)),
            Order::JudgeWhenOver { text, kind } => once_over(phone, move |phone| {
                if !judged(phone, &text, &kind) {
                    // nobody waits for this verdict: the conversation and the log have it
                }
            }),
        }
    }
    let mut phone = phone.borrow_mut();
    let Phone { side, asides, .. } = &mut *phone;
    let known = |id: &u64| side.speaking.iter().chain(&side.waiting).chain(&side.unsettled).any(|words| words.id == *id);
    asides.shows.retain(|id, _| known(id));
    asides.asks.retain(|id, task| !task.is_done() && known(id));
}

fn call(phone: &PhoneRef, id: u64, which: impl FnOnce(&mut Due) -> Option<Box<dyn FnOnce()>>) {
    let due = phone.borrow_mut().asides.shows.get_mut(&id).and_then(which);
    if let Some(due) = due {
        due();
    }
}

/// `_once_over`: `then` when his sentence is over, and not at all when he goes on with it.
fn once_over(phone: &PhoneRef, then: impl FnOnce(&PhoneRef) + 'static) {
    let tasks = Rc::clone(&phone.borrow().tasks);
    let phone = Rc::clone(phone);
    tasks.spawn("side talk, once over", |_| async move {
        spawn::wait(handover::sentence_over(&Cancel::new())).await??;
        then(&phone);
        Ok(())
    });
}

/// `_ask`, as a task of the phone: whether the words `id` are for her.
fn ask(phone: &PhoneRef, id: u64) {
    let (tasks, words) = {
        let phone = phone.borrow();
        let words = phone.side.speaking.as_ref().filter(|words| words.id == id).map(|words| words.asked_about.clone());
        (Rc::clone(&phone.tasks), words)
    };
    let Some(words) = words else { return };
    let task = tasks.spawn("the ear", {
        let phone = Rc::clone(phone);
        |_| async move {
            let (core, started, turns, music) = {
                let phone = phone.borrow();
                let core = Rc::clone(&phone.core);
                let started = core.clock.mono();
                let skipped = phone.transcript.len().saturating_sub(4);
                let mut seen = mirror(&phone);
                seen.transcript = phone.transcript.iter().skip(skipped).map(line_of).collect();
                let asked_with = phone.side.ear_turns(started, &seen).len();
                let recent = phone.transcript.len().saturating_sub(asked_with);
                let turns: Vec<(Role, String)> = phone.transcript.iter().skip(recent).map(|line| (line.role, line.text())).collect();
                (core, started, turns, phone.music_playing())
            };
            let Some(for_her) = core.deps.for_her.as_ref() else { return Ok(()) };
            let asked = for_her(Rc::clone(&core), words, turns, music);
            let answer = match spawn::wait(core.clock.timeout(EAR_ASIDE_S, asked)).await? {
                Ok(Ok(answer)) => Ok(answer),
                Ok(Err(Stop::Cancelled)) => return Err(Stop::Cancelled),
                Ok(Err(Stop::Failed(why))) => Err(kind_of(&*why)),
                Err(_late) => Err("TimeoutError"),
            };
            let ((), orders) = rule(&phone, Lines::None, |talk, now| talk.ear_says(now, id, answer, started));
            perform(&phone, orders);
            Ok(())
        }
    });
    phone.borrow_mut().asides.asks.insert(id, task);
}

/// What the log says went wrong with a question to a model, in the names Python's errors have.
fn kind_of(why: &(dyn std::error::Error + 'static)) -> &'static str {
    if why.is::<NeitherYesNorNo>() {
        "ValueError"
    } else if why.is::<ModelError>() {
        "OSError"
    } else {
        "Exception"
    }
}

/// `_tell`, without his words: what became of some of them, and why.
fn tell(phone: &PhoneRef, what: &str, why: &Why, ear: &str, kind: &str) {
    let reason = match (why.is_empty(), what) {
        (false, _) => why.as_str(),
        (true, "for her") => "the router",
        (true, _) => "nothing speaks for her",
    };
    let said = if kind.is_empty() { String::new() } else { format!("; the router says {kind}") };
    let between = if ear.is_empty() { "" } else { "; " };
    tracing::info!(target: LOG, "session {} words are {what}: {reason}{between}{ear}{said}", phone.borrow().id);
}

/// A conversation begins, for `reason`.
pub fn begins(phone: &PhoneRef, reason: &str) {
    let ((), orders) = rule(phone, Lines::None, |talk, now| talk.begins(now, reason));
    perform(phone, orders);
}

/// Whether what he began to say at `began` may be for her at all.
#[must_use]
pub fn counts(phone: &PhoneRef, began: f64) -> bool {
    let phone = phone.borrow();
    phone.side.counts(phone.core.clock.mono(), &mirror(&phone), began)
}

/// Whether words of his still keep the turn open beyond `until`.
#[must_use]
pub fn holds(phone: &PhoneRef, until: f64) -> bool {
    let phone = phone.borrow();
    phone.side.holds(phone.core.clock.mono(), &mirror(&phone), until)
}

/// Whether `text` is what she has asked him to sing, or his joy about it. When nobody can tell it is taken for a
/// request, as at any other time.
///
/// # Errors
/// When the wait cannot go on.
pub async fn sings(phone: &PhoneRef, text: &str, began: f64) -> Result<bool, Stop> {
    let (core, told, sing, id) = {
        let phone = phone.borrow();
        let core = Rc::clone(&phone.core);
        let mut seen = mirror(&phone);
        seen.sing = phone.context.borrow().sing.clone();
        let told = phone.side.sings(&core.patterns.side_talk, &seen, text, began, core.deps.singing.is_some());
        (core, told, seen.sing, phone.id.clone())
    };
    let song = match (told, sing, core.deps.singing.as_ref()) {
        (Sings::Song, ..) => true,
        (Sings::Ask, Some(sing), Some(singing)) => {
            let asked = singing(Rc::clone(&core), text.to_owned(), sing);
            let why = match spawn::wait(core.clock.timeout(EAR_ASIDE_S, asked)).await? {
                Ok(Ok(song)) => Ok(song),
                Ok(Err(Stop::Cancelled)) => return Err(Stop::Cancelled),
                Ok(Err(Stop::Failed(why))) => Err(kind_of(&*why)),
                Err(_late) => Err("TimeoutError"),
            };
            why.unwrap_or_else(|why| {
                tracing::warn!(target: LOG, "session {id} nobody told whether he sings: {why}");
                false
            })
        }
        (Sings::Request | Sings::Ask, ..) => false,
    };
    if song {
        tracing::info!(target: LOG, "session {id} he sings along");
    }
    Ok(song)
}

/// `text` is what has been recognised so far of what he is saying.
pub fn hears(phone: &PhoneRef, text: &str, began: f64) {
    let ((), orders) = rule(phone, Lines::None, |talk, now| talk.hears(now, text, began));
    perform(phone, orders);
}

/// Whether the router is to read the words that `handed_over` gave the id `words`.
///
/// # Errors
/// When the wait for the ear cannot go on.
pub async fn lets_in(phone: &PhoneRef, words: u64) -> Result<bool, Stop> {
    let (before, text, asked, clock) = {
        let phone = phone.borrow();
        let side = &phone.side;
        let text = side.waiting.iter().chain(&side.unsettled).find(|one| one.id == words).map(|one| one.text.clone());
        let before = side.lets_in_before(mode_of(phone.mode), words);
        (before, text.unwrap_or_default(), phone.asides.asks.get(&words).cloned(), phone.core.clock.clone())
    };
    match before {
        Before::Read => return Ok(true),
        Before::Wait(limit) => {
            if let Some(asked) = asked {
                match limit {
                    // later than this the router does not wait for it
                    Some(limit) => spawn::wait(clock.timeout(limit, asked.done())).await?.unwrap_or_default(),
                    None => spawn::wait(asked.done()).await?,
                }
            }
        }
        Before::Decide => {}
    }
    let was = standing(phone, |one| one.text == text);
    let (let_in, orders) = rule(phone, Lines::All, |talk, now| talk.lets_in(now, words, &text));
    perform(phone, orders);
    if !let_in && let Some((id, why, ear)) = was.first() {
        verdict(phone, *id, why, ear, "none");
    }
    Ok(let_in)
}

/// What the router makes of `text`, once his sentence is over. When something tells already that the words are for her,
/// the answer need not wait.
///
/// # Errors
/// When he goes on with it.
pub async fn reads(phone: &PhoneRef, text: &str, kind: &str) -> Result<bool, Stop> {
    let asked = {
        let phone = phone.borrow();
        phone.side.awaits_ear(text).and_then(|id| phone.asides.asks.get(&id).cloned())
    };
    if let Some(asked) = asked {
        spawn::wait(asked.done()).await?; // the ear is seldom slower than the router
    }
    let over = handover::is_over();
    let (read, orders) = rule(phone, Lines::All, |talk, now| talk.reads(now, text, kind, over));
    perform(phone, orders);
    if let Some(read) = read {
        return Ok(read);
    }
    spawn::wait(handover::sentence_over(&Cancel::new())).await??;
    Ok(judged(phone, text, kind))
}

/// `text` goes to the router; returns the id of the words. `typed`: they did not come through the microphone.
pub fn handed_over(phone: &PhoneRef, text: &str, line: &Rc<Line>, shows: Shows, typed: bool) -> u64 {
    let over = handover::is_over();
    let unshow = shows.unshow.is_some();
    let ((id, done), orders) = rule(phone, Lines::None, |talk, now| talk.handed_over(now, text, line.id, typed, unshow, over));
    let due = Due { show: Some(shows.show), keep: Some(shows.keep), unshow: shows.unshow };
    phone.borrow_mut().asides.shows.insert(id, due);
    perform(phone, orders);
    // done with already when nothing was left to wait for
    if let Some(words) = done {
        tell(phone, "for her", &words.why, &words.ear, "");
    }
    id
}

/// Why and by whose word the words that are still to be judged stand where they stand, for the log.
fn standing(phone: &PhoneRef, pick: impl Fn(&rules::Words) -> bool) -> Vec<(u64, Why, String)> {
    let phone = phone.borrow();
    let side = &phone.side;
    side.waiting
        .iter()
        .chain(&side.unsettled)
        .filter(|words| pick(words))
        .map(|words| (words.id, words.why.clone(), words.ear.clone()))
        .collect()
}

/// His sentence is over: words that were for her without doubt are written down.
fn settled(phone: &PhoneRef, id: u64) {
    let was = standing(phone, |words| words.id == id);
    let ((), orders) = rule(phone, Lines::None, |talk, now| talk.settled(now, id));
    perform(phone, orders);
    for (_, why, ear) in was {
        tell(phone, "for her", &why, &ear, "");
    }
}

/// He goes on with the words of `line`, which are taken back; `answered`: she had begun to answer.
pub fn taken_back(phone: &PhoneRef, line: u64, answered: bool) {
    let was = if answered { standing(phone, |words| words.line == Some(line)) } else { Vec::new() };
    let ((), orders) = rule(phone, Lines::None, |talk, now| talk.taken_back(now, line, answered));
    perform(phone, orders);
    for (_, why, ear) in was {
        tell(phone, "for her", &why, &ear, "answered");
    }
}

/// The request made of `text` has ended.
pub fn done_with(phone: &PhoneRef, text: &str) {
    let over = handover::is_over();
    let was = standing(phone, |words| words.text == text);
    let ((), orders) = rule(phone, Lines::All, |talk, now| talk.done_with(now, text, over));
    perform(phone, orders);
    if over && let Some((id, why, ear)) = was.first() {
        verdict(phone, *id, why, ear, "done");
    }
}

/// The router's word on `text`: `none` is side talk, `wish` changes how the song's screen looks, `play` starts another
/// one. Words whose request ends without that were for her. Returns whether they are.
#[must_use]
pub fn judged(phone: &PhoneRef, text: &str, kind: &str) -> bool {
    let was = standing(phone, |words| words.text == text);
    let (hers, orders) = rule(phone, Lines::All, |talk, now| talk.judged(now, text, kind));
    perform(phone, orders);
    if let Some((id, why, ear)) = was.first() {
        verdict(phone, *id, why, ear, kind);
    }
    hers
}

/// Says in the log what the router's word made of the words `id`, unless they still wait.
fn verdict(phone: &PhoneRef, id: u64, why: &Why, ear: &str, kind: &str) {
    let hers = {
        let side = &phone.borrow().side;
        if side.waiting.iter().any(|words| words.id == id) {
            return;
        }
        // side talk is remembered nowhere, words of hers move the time of his last words to her
        side.aside_at.is_none()
    };
    tell(phone, if hers { "for her" } else { "side talk" }, why, ear, kind);
}

/// The question to the ear: `turns` are the last lines of the conversation.
fn ear_messages(text: &str, turns: &[(Role, String)], music: bool) -> [Value; 2] {
    let talk = turns
        .iter()
        .map(|(role, line)| {
            let who = if *role == Role::User { "보스" } else { "벨로디" };
            let line = text::split(line).join(" ");
            format!("{who}: {}", text::slice_chars(&line, None, Some(120)))
        })
        .collect::<Vec<_>>()
        .join("\n");
    let talk = if talk.is_empty() { "(없음)" } else { &talk };
    let song = if music { "지금 노래가 나오고 있다." } else { "" };
    let asked = format!("최근 대화:\n{talk}\n{song}\n마지막 말: {text}");
    [json!({"role": "system", "content": EAR}), json!({"role": "user", "content": asked})]
}

/// The question whether `text` is what he sings at `moment`.
fn singing_messages(text: &str, moment: &Sing) -> [Value; 2] {
    let asked = format!("따라 부르라고 한 줄: {}\n들린 말: {text}", moment.lines.join(" / "));
    [json!({"role": "system", "content": SINGS}), json!({"role": "user", "content": asked})]
}

/// What a model that was asked for 1 or 0 has said.
fn yes_or_no(reply: &str) -> Result<bool, Stop> {
    match reply.chars().next() {
        Some('1') => Ok(true),
        Some('0') => Ok(false),
        _ => Err(NeitherYesNorNo(text::slice_chars(reply, None, Some(20))).into()),
    }
}

async fn asked_of_a_model(core: &Core, messages: &[Value]) -> Result<bool, Stop> {
    let reply = spawn::wait(Box::pin(core.models.answer("fast", messages, 2, EAR_ASIDE_S))).await??;
    yes_or_no(&reply)
}

/// Whether `text`, said after `turns`, is meant for her. `music`: a song plays, and may be what was heard.
///
/// # Errors
/// When no model says yes or no.
pub async fn ask_ear(core: &Rc<Core>, text: &str, turns: &[(Role, String)], music: bool) -> Result<bool, Stop> {
    asked_of_a_model(core, &ear_messages(text, turns, music)).await
}

/// The same of a song that was heard as other words.
///
/// # Errors
/// When no model says yes or no.
pub async fn ask_singing(core: &Rc<Core>, text: &str, moment: &Sing) -> Result<bool, Stop> {
    asked_of_a_model(core, &singing_messages(text, moment)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    // What is sent to the model and what is made of its reply, held against the Python's as recorded.
    #[test]
    fn the_ear_and_the_judge_of_singing_ask_as_the_python_does() {
        let script: Value = serde_json::from_str(include_str!("../tests/scripts/side_talk.json")).unwrap();
        let trace: Value = serde_json::from_str(include_str!("../tests/scripts/side_talk.trace.json")).unwrap();
        for (case, python) in script["asked"].as_array().unwrap().iter().zip(trace["(asked)"].as_array().unwrap()) {
            let words = case[1].as_str().unwrap();
            let messages = if case[0] == "ear" {
                let turn =
                    |line: &Value| (if line[0] == "user" { Role::User } else { Role::Assistant }, line[1].as_str().unwrap().to_owned());
                let turns: Vec<(Role, String)> = case[2].as_array().unwrap().iter().map(turn).collect();
                ear_messages(words, &turns, case[3] == true)
            } else {
                singing_messages(words, &serde_json::from_value(case[2].clone()).unwrap())
            };
            let reply = case.as_array().unwrap().last().unwrap().as_str().unwrap();
            let told = match yes_or_no(reply) {
                Ok(told) => json!(told),
                Err(Stop::Failed(why)) => json!(why.to_string()),
                Err(Stop::Cancelled) => json!("cancelled"),
            };
            assert_eq!(json!([messages, told]), *python);
        }
    }
}
