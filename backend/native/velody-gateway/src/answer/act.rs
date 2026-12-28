//! G7, doing and saying one answer (`answer.py`): the rest of `Answer`. Needs `mind` (G6) and `speak` (G3); calls
//! into the actions (G8 to G12), which call into it.
//!
//! The mind writes request after request: what it is, then its answer. Each is finished before the next is looked at:
//! its action is checked and run, and only then are its words said, so nothing is said to be done that was not.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Map, Value, json};
use velody_logic::actions::turns::{self as turn_rules, Talk};
use velody_logic::answer::{self as rules, claims, flow, talk};
use velody_logic::py::{num::json_dumps, text, value};
use velody_serve::{Cancel, Stop};

use crate::actions::{ActionsRef, asking, check, dev, find, phones, turn as turns};
use crate::answer::mind::{self, parts};
use crate::answer::voice::Voice;
use crate::answer::{Answer, AnswerRef, Checked, Finding, Question, QuestionRef, Ready, Refused, Turn, TurnRef, Unanswered};
use crate::gateway::Core;
use crate::haru;
use crate::phone::{Button, PhoneRef};
use crate::promise::Promise;
use crate::shared::{AGREED, DELEGATED, PREPARES};
use crate::spawn::{self, Tasks};
use crate::{handover, speak};

const LOG: &str = "velody.answer";
/// Requests in one utterance.
const STEPS: i128 = 4;
const FACTS_AT_ONCE: usize = 4;
/// An answer that needs facts and has not begun by then is bridged by a word.
const WAIT_S: f64 = 1.5;
/// When the mind has written none that can be said.
const WAIT_WORD: &str = "잠시만요.";
const NOT_STUCK: &str = "하다가 막혀서 하지 못했다";

/// What is kept or handed over is what the boss said, to the digit.
fn own_words(template: &str) -> bool {
    template == "memory" || DELEGATED.contains(&template)
}

/// What has come of an action, when its template says nothing else.
fn carried(template: &str) -> &'static str {
    match template {
        "dev" => "벨로디를 고치는 일로 맡겼다. 아직 고쳐지지 않았고, 없는 기능은 지금은 없다",
        "agent" => "에이전트에게 맡겼다. 결과는 아직 없다",
        "research" => "에이전트에게 조사를 맡겼다. 결과는 아직 없다",
        "memory" => "기억했다",
        _ => "했다",
    }
}

fn core_of(answer: &AnswerRef) -> Rc<Core> {
    Rc::clone(&answer.borrow().actions.borrow().core)
}

fn background(actions: &ActionsRef) -> Rc<Tasks> {
    Rc::clone(&actions.borrow().background)
}

/// The voice of a request; every request of an answer has one.
fn voice_of(step: &TurnRef) -> Result<Rc<Voice>, Stop> {
    step.borrow().voice.clone().ok_or_else(|| Stop::Failed("a request without a voice".into()))
}

fn wrong(why: rules::Wrong) -> Stop {
    Stop::Failed(format!("a rule of the answer failed: {why:?}").into())
}

/// Returns once what he said is known to be his whole sentence (`handover.sentence_over`).
async fn sentence_over() -> Result<(), Stop> {
    spawn::wait(handover::sentence_over(&Cancel::new())).await??;
    Ok(())
}

/// The last two sentences of `say`, as one.
fn last_two(core: &Core, say: &str) -> String {
    let sentences = core.phrases.sentences(say);
    sentences.get(sentences.len().saturating_sub(2)..).unwrap_or_default().join(" ")
}

fn read_question(core: &Core, raw: &Value, ready: Option<&Ready>) -> Result<Option<Question>, Stop> {
    let Some(asked) = claims::read_question(&core.patterns.actions.answer, raw, ready.is_some())? else { return Ok(None) };
    let buttons: Vec<Button> = asked.buttons.into_iter().map(|button| Button { label: button.label, answer: button.answer }).collect();
    let pressed = vec![None; buttons.len()];
    let mut question = Question::new(asked.text, buttons, pressed);
    if let Some(ready) = ready {
        if let Some(does) = asked.does.and_then(|at| question.pressed.get_mut(at)) {
            *does = Some(Rc::clone(&ready.run));
        }
        question.does = Some(Rc::clone(&ready.run));
    }
    Ok(Some(question))
}

/// A question from here on is one object, for whoever holds it: an offer knows it again by `is`.
fn shared(question: Question) -> QuestionRef {
    Rc::new(RefCell::new(question))
}

fn ask_later(answer: &AnswerRef, step: &TurnRef, question: QuestionRef) {
    answer.borrow_mut().questions.push((Rc::clone(step), question));
}

/// One thing the mind wrote (`_take`); false when nothing more is needed from this call.
///
/// # Errors
/// What doing it raises.
pub async fn take(answer: &AnswerRef, key: &str, value: Value, complete: bool) -> Result<bool, Stop> {
    let turn = Rc::clone(&answer.borrow().turn);
    match key {
        "requests" => {
            turn.borrow_mut().rule.requests = i64::try_from(value::int(&value).map_or(1, |count| count.clamp(1, STEPS))).unwrap_or(1);
        }
        // `true` is the first
        "instead" => turn.borrow_mut().instead = value::int(&value).and_then(|at| usize::try_from(at).ok()).unwrap_or(0),
        "template" => {
            let mut template = value.as_str().filter(|template| claims::does(template).is_ok()).unwrap_or("chat");
            if template == "explain" && turn.borrow().steps.iter().any(|step| step.borrow().rule.found) {
                template = "research"; // there is no lesson for it: it is answered in a few words
            }
            let rested = answer.borrow().rested;
            let waiting: Vec<TurnRef> = left_open(answer).into_iter().filter(|step| step.borrow().rule.found || rested).collect();
            let same = waiting.iter().find(|step| step.borrow().rule.template == template);
            let written = i64::try_from(turn.borrow().steps.len()).unwrap_or(i64::MAX);
            let current = answer.borrow().step.clone();
            if let Some(same) = same {
                answer.borrow_mut().step = Some(Rc::clone(same));
            } else if let [only] = waiting.as_slice()
                && written >= turn.borrow().rule.requests
            {
                // its answer, under another name
                answer.borrow_mut().step = Some(Rc::clone(only));
                if template != "none" {
                    template.clone_into(&mut only.borrow_mut().rule.template);
                    begin(answer, only).await?;
                }
            } else if let Some(step) = current.filter(|step| step.borrow().rule.template.is_empty()) {
                template.clone_into(&mut step.borrow_mut().rule.template);
            } else {
                mind::open(answer, template);
            }
        }
        "" => return object_ends(answer).await,
        _ => {
            let current = answer.borrow().step.clone();
            let open = || {
                let rested = answer.borrow().rested;
                left_open(answer).into_iter().find(|step| step.borrow().rule.found || rested)
            };
            match key {
                "kept" | "anew" => {
                    let step = current.or_else(open).unwrap_or_else(|| mind::open(answer, ""));
                    answer.borrow_mut().step = Some(Rc::clone(&step));
                    let mut step = step.borrow_mut();
                    if key == "anew" {
                        step.anew = value::truthy(&value);
                    } else {
                        let kept = value::int(&value).unwrap_or(0);
                        step.kept = i64::try_from(kept).unwrap_or(if kept < 0 { i64::MIN } else { i64::MAX });
                    }
                }
                "speech" => {
                    let step = current.or_else(open).unwrap_or_else(|| mind::open(answer, "speech"));
                    answer.borrow_mut().step = Some(Rc::clone(&step));
                    step.borrow_mut().speech = value;
                }
                "ask" | "facts" | "wait" => {
                    let step = current.or_else(|| if key == "facts" { open() } else { None }).unwrap_or_else(|| mind::open(answer, ""));
                    answer.borrow_mut().step = Some(Rc::clone(&step));
                    if key == "facts" {
                        facts_written(answer, &step, value).await?;
                    } else if let Some(written) = value.as_str().filter(|written| !text::strip(written).is_empty()) {
                        word_written(answer, &step, key, written).await?;
                    }
                }
                _ => {
                    let Some(step) = current.or_else(open).filter(|step| !step.borrow().rule.template.is_empty()) else {
                        return Ok(true); // words before a template are no answer
                    };
                    answer.borrow_mut().step = Some(Rc::clone(&step));
                    if !step.borrow().rule.began {
                        begin(answer, &step).await?;
                    }
                    let (dropped, guess) = {
                        let step = step.borrow();
                        (step.rule.dropped, !step.rule.facts.is_empty() && !step.rule.found)
                    };
                    if dropped || guess {
                        return Ok(dropped && reads_on(answer, &step)); // an answer before its facts is a guess
                    }
                    if key == "say"
                        && let Value::String(say) = value
                    {
                        {
                            let mut step = step.borrow_mut();
                            step.rule.say = say;
                            step.rule.whole = complete;
                        }
                        let talks = flow::talks(&step.borrow().rule).map_err(wrong)?;
                        if talks {
                            speak_words(&core_of(answer), &step)?;
                        }
                    } else if matches!(key, "action" | "screen" | "question") {
                        // it often writes an empty action when there is nothing to do
                        let value = if value::truthy(&value) { value } else { Value::Null };
                        let mut step = step.borrow_mut();
                        match key {
                            "action" => step.rule.action = value,
                            "screen" => step.screen = value,
                            _ => step.rule.question = value,
                        }
                    }
                }
            }
        }
    }
    Ok(true)
}

/// The facts the mind asks for: looked up at once; what it writes after them is only the word that bridges the wait.
async fn facts_written(answer: &AnswerRef, step: &TurnRef, value: Value) -> Result<(), Stop> {
    {
        let mut step = step.borrow_mut();
        if step.rule.found {
            // what was found leads to another look-up: a chart first, then its songs
            if step.again {
                return Ok(());
            }
            step.rule.found = false;
            step.again = true;
        }
        step.rule.facts = if let Value::Array(facts) = value {
            facts.into_iter().filter(|fact| fact.is_object() && value::some(fact, "tool").is_some()).take(FACTS_AT_ONCE).collect()
        } else {
            Vec::new()
        };
    }
    let (template, began) = {
        let step = step.borrow();
        (!step.rule.template.is_empty(), step.rule.began)
    };
    if template && !began {
        begin(answer, step).await?;
    }
    if !step.borrow().rule.dropped {
        find_facts(answer, step);
    }
    Ok(())
}

/// What the mind has made of his words (`ask`), or says while the facts are looked for (`wait`).
async fn word_written(answer: &AnswerRef, step: &TurnRef, key: &str, written: &str) -> Result<(), Stop> {
    let stripped = text::strip(written);
    if key == "ask" {
        stripped.clone_into(&mut step.borrow_mut().rule.ask);
        return Ok(());
    }
    stripped.clone_into(&mut step.borrow_mut().wait);
    let lesson = {
        let step = step.borrow();
        step.rule.template == "explain" && (step.anew || step.kept == 0)
    };
    if lesson {
        // at once: the lesson itself takes a while
        if !step.borrow().rule.began {
            begin(answer, step).await?;
        }
        if !step.borrow().rule.dropped {
            let (actions, session, _) = parts(answer);
            let core = core_of(answer);
            let sentence = core.patterns.actions.answer.first_sentence(&core.phrases.spoken(written));
            turns::announce(&actions, &session, step, if sentence.is_empty() { PREPARES } else { &sentence });
        }
    }
    Ok(())
}

async fn object_ends(answer: &AnswerRef) -> Result<bool, Stop> {
    let (actions, session, turn) = parts(answer);
    let step = answer.borrow().step.clone().filter(|step| !step.borrow().rule.template.is_empty());
    let Some(step) = step else { return Ok(true) };
    if !step.borrow().rule.began {
        begin(answer, &step).await?;
    }
    if step.borrow().rule.dropped {
        answer.borrow_mut().step = None;
        return Ok(reads_on(answer, &step));
    }
    if step.borrow().rule.template == "speech" {
        step.borrow_mut().rule.answered = true;
        answer.borrow_mut().step = None;
        voice_of(&step)?.close();
        if step.borrow().talk.is_some() {
            turns::speak_to(&actions, &session, &step).await?;
        }
        let turn = turn.borrow();
        return Ok(turn.rule.requests > i64::try_from(turn.steps.len()).unwrap_or(i64::MAX));
    }
    let (guess, written) = {
        let mut step = step.borrow_mut();
        if step.rule.template == "explain" && step.rule.facts.is_empty() {
            step.rule.facts = vec![json!({"tool": "look_up", "args": {"question": step.rule.ask}})];
        }
        let rule = &step.rule;
        (!rule.facts.is_empty() && !rule.found, !rule.say.is_empty() || !rule.action.is_null() || !rule.question.is_null())
    };
    if guess {
        answer.borrow_mut().step = None;
    } else if written {
        complete(answer, &step).await?;
        answer.borrow_mut().step = None;
    }
    Ok(true)
}

/// Whether another request may follow one that needs no answer; the mind does not always count them.
fn reads_on(answer: &AnswerRef, dropped: &TurnRef) -> bool {
    let answer = answer.borrow();
    let turn = answer.turn.borrow();
    flow::reads_on(turn.rule.requests, turn.steps.len(), &dropped.borrow().rule.template)
}

/// The template is known: is this for her at all, and does the conversation wait for it? (`_begin`)
///
/// # Errors
/// What getting ready raises.
pub async fn begin(answer: &AnswerRef, step: &TurnRef) -> Result<(), Stop> {
    let (actions, session, turn) = parts(answer);
    let talk = {
        let mut turn = turn.borrow_mut();
        let mut step = step.borrow_mut();
        step.rule.began = true;
        turn.rule.began = true;
        if turn.rule.template.is_empty() {
            turn.rule.template.clone_from(&step.rule.template);
        }
        step.instead = turn.instead;
        step.rule.corrected = turn.rule.corrected;
        step.rule.part = turn.rule.requests > 1 || turn.steps.len() > 1;
        turn.talk.take()
    };
    if let Some(talk) = talk {
        // it was got ready on a guess
        if step.borrow().rule.template == "speech" {
            step.borrow_mut().talk = Some(talk);
        } else {
            background(&actions).spawn("speech dropped", move |_| async move { talk.abandon().await });
        }
    }
    let passing = ["chat", "recall", "time", "weather", "schedule", "rex_status", "job"].contains(&step.borrow().rule.template.as_str());
    voice_of(step)?.passing.set(passing);
    let (dropped, refused) = turns::begin(&actions, &session, step).await?;
    let mut step = step.borrow_mut();
    step.rule.dropped = dropped;
    if !refused.is_empty() {
        answer.borrow_mut().refusals.push(refused);
        step.rule.dropped = true;
        step.rule.answered = true;
    }
    Ok(())
}

/// The answer to one request is written: do what it says, then say it.
async fn complete(answer: &AnswerRef, step: &TurnRef) -> Result<(), Stop> {
    let (actions, session, _) = parts(answer);
    let core = core_of(answer);
    let patterns = &core.patterns.actions.answer;
    let look_first = |step: &mut Turn, tool: &str, args: Value| {
        step.rule.facts = vec![json!({"tool": tool, "args": args})];
        step.rule.say.clear();
        step.rule.question = Value::Null;
    };
    let (play, once_more) = {
        let mut step = step.borrow_mut();
        let template = step.rule.template.clone();
        let template = template.as_str();
        let found = step.rule.found;
        if matches!(template, "research" | "explain") && step.rule.action.is_null() && !found {
            // what nobody has looked up is not told as a fact
            let ask = json!({"question": step.rule.ask});
            look_first(&mut step, "look_up", ask);
            return Ok(());
        }
        if template == "schedule" && !found {
            let day = claims::named_day(patterns, &step.rule.heard)?.unwrap_or("오늘");
            let day = json!({"when": day});
            look_first(&mut step, "calendar", day);
            return Ok(());
        }
        let shows = step.rule.action.get("do").and_then(Value::as_str) == Some("show");
        if template == "archive" && (step.rule.action.is_null() || shows) {
            if !found {
                // what is kept has to be looked at first
                let args = std::mem::take(&mut step.rule.action);
                let args = if value::truthy(&args) { args } else { Value::Object(Map::new()) };
                look_first(&mut step, "archive", args);
                return Ok(());
            }
            step.rule.action = Value::Null; // it is on the screen already
        }
        let verb = step.rule.action.get("do").and_then(Value::as_str).filter(|_| template == "music");
        (!found && verb == Some("play"), !found && verb == Some("again"))
    };
    let search = play && {
        dev::live_offers(&session);
        let session = session.borrow();
        let context = session.context.borrow();
        context.offers.action.as_ref().is_none_or(|offer| offer.borrow().tracks.is_empty())
    } || once_more && dev::once_more(&actions, &session, step).is_empty();
    if search {
        // it chose among songs that nobody has looked for yet, or nothing is known to have played
        let mut step = step.borrow_mut();
        let query = json!({"query": step.rule.ask});
        step.rule.action = Value::Null;
        look_first(&mut step, "songs", query);
        return Ok(());
    }
    let choose = {
        let step = step.borrow();
        step.rule.template == "music"
            && step.rule.action.is_null()
            && value::truthy(&step.rule.songs)
            && (!step.either.is_empty() || read_question(&core, &step.rule.question, None)?.is_some())
    };
    if choose {
        step.borrow_mut().rule.action = json!({"do": "play"}); // what else could he be asked about them
    }
    let (acts, talks, asks) = {
        let step = step.borrow();
        let rule = &step.rule;
        let does = claims::does(&rule.template).map_err(wrong)?;
        let asks = !rule.facts.is_empty() && !value::truthy(&rule.songs);
        (!rule.action.is_null() && does, flow::talks(rule).map_err(wrong)?, asks)
    };
    if acts {
        return act(answer, step).await;
    }
    if talks || asks || read_question(&core, &step.borrow().rule.question, None)?.is_some() {
        return words(answer, step).await;
    }
    refuse(answer, step, "action이 없어서 아무 일도 하지 않았다");
    Ok(())
}

/// Nothing is done for this request, for `why` (`_refuse`).
pub fn refuse(answer: &AnswerRef, step: &TurnRef, why: &str) {
    let voice = {
        let mut step = step.borrow_mut();
        flow::refuse(&mut answer.borrow_mut().refusals, &mut step.rule, why);
        step.voice.clone()
    };
    if let Some(voice) = voice {
        voice.close();
    }
}

/// Its action is checked and run, and its words are said (`_act`).
///
/// # Errors
/// What doing it raises.
pub async fn act(answer: &AnswerRef, step: &TurnRef) -> Result<(), Stop> {
    sentence_over().await?; // he may still change what is to be done
    Turn::draw(step);
    let (actions, session, _) = parts(answer);
    let core = core_of(answer);
    let patterns = &core.patterns.actions.answer;
    let unsure = answer.borrow().unsure;
    step.borrow_mut().rule.unsure = unsure;
    let action = step.borrow().rule.action.clone();
    if !dev::meant(&session, step, &action) {
        let mut step = step.borrow_mut();
        step.rule.dropped = true;
        step.rule.answered = true;
        if let Some(voice) = &step.voice {
            voice.close();
        }
        return Ok(());
    }
    let checked = match find::check(&actions, &session, step, &action).await {
        Ok(checked) => checked,
        Err(Refused::No(why)) => {
            refuse(answer, step, &why);
            return Ok(());
        }
        Err(Refused::Stop(stop)) => return Err(stop),
    };
    let asked = {
        let ready = match &checked {
            Checked::Ready(ready) => Some(ready),
            Checked::Ask(_) => None,
        };
        let step = step.borrow();
        let settled = matches!(step.rule.template.as_str(), "approve" | "reject") || ready.is_some_and(|ready| ready.settled);
        if settled { None } else { read_question(&core, &step.rule.question, ready.filter(|ready| ready.told.is_empty()))? }
    };
    let (checked, asked) = match (checked, asked) {
        (Checked::Ready(ready), Some(asked)) if !ready.told.is_empty() => {
            let mut agree = 0_usize;
            for button in &asked.buttons {
                if !claims::declines(patterns, &format!("{} {}", button.label, button.answer))? {
                    agree = agree.saturating_add(1);
                }
            }
            if agree != 1 {
                return words(answer, step).await; // he has to choose first
            }
            // what he says yes to is the order, to the letter
            let remake = ready.remake.as_ref().ok_or_else(|| Stop::Failed("an order that cannot be asked about".into()))?;
            (Checked::Ask(shared(remake(&ready.told))), Some(asked))
        }
        both => both,
    };
    match checked {
        Checked::Ask(question) => {
            {
                let mut question = question.borrow_mut();
                let step = step.borrow();
                question.say = patterns.first_sentence(&step.rule.say);
                if !question.kind.is_empty()
                    && (question.say.is_empty()
                        || question.say.ends_with('?')
                        || claims::misstates(patterns, &step.rule, &question.say, &format!("{} {}", step.rule.heard, question.text))?)
                {
                    AGREED.clone_into(&mut question.say);
                }
            }
            ask_later(answer, step, question);
        }
        Checked::Ready(mut ready) => {
            let proposed = asked.is_none();
            if let Some(question) = asked.map(shared).or_else(|| ready.propose.take()) {
                speak_words(&core, step)?;
                let voice = voice_of(step)?;
                if proposed && !voice.last.borrow().ends_with('?') || voice.said.get() == 0 {
                    voice.add(&question.borrow().text);
                }
                let last = voice.last.borrow().clone();
                question.borrow_mut().heard = if last.ends_with('?') { last } else { String::new() };
                ask_later(answer, step, question);
            } else if ready.after_words {
                say_first(&core, &session, step, &ready)?;
                voice_of(step)?.done().await?;
                if !run_ready(answer, step, &ready).await? {
                    return Ok(());
                }
            } else {
                if !run_ready(answer, step, &ready).await? {
                    return Ok(());
                }
                settle(answer, &core, step, &ready)?;
            }
        }
    }
    done(answer, step).await
}

/// What is said before an action that is heard itself.
fn say_first(core: &Core, session: &PhoneRef, step: &TurnRef, ready: &Ready) -> Result<(), Stop> {
    let patterns = &core.patterns.actions.answer;
    let voice = voice_of(step)?;
    let say = step.borrow().rule.say.clone();
    for sentence in core.phrases.sentences(&say).into_iter().take(if ready.aloud { 2 } else { 1 }) {
        if claims::misstates(patterns, &step.borrow().rule, &sentence, "")? || claims::deed(patterns, &sentence)? {
            continue; // it has not begun yet, and may fail; the song itself is the answer
        }
        let live = {
            let phone = session.borrow();
            turn_rules::live(Talk { mode: phone.mode.as_str(), haru: phone.haru_open, quiet: phone.quiet() })
        };
        if live && !ready.aloud {
            haru::steer(session, text::strip(&say)); // the talk is not cut for announcing it
        } else {
            voice.add(&sentence);
        }
    }
    Ok(())
}

/// The action is done: what she says of it.
fn settle(answer: &AnswerRef, core: &Core, step: &TurnRef, ready: &Ready) -> Result<(), Stop> {
    let patterns = &core.patterns.actions.answer;
    let voice = voice_of(step)?;
    let reworded = {
        let mut step = step.borrow_mut();
        step.rule.backed = true;
        step.told.clone_from(&ready.told);
        let said = patterns.first_sentence(&step.rule.say);
        step.rule.done.clone_from(&ready.done);
        if step.quiet {
            return Ok(());
        }
        if claims::misstates(patterns, &step.rule, &said, "")? || ready.settled && said.ends_with('?') || !step.later.is_empty() {
            let done = if !step.later.is_empty() {
                step.later.clone()
            } else if !ready.done.is_empty() {
                ready.done.clone()
            } else {
                let what = if ready.told.is_empty() { &step.rule.ask } else { &ready.told };
                format!("{}: {what}", carried(&step.rule.template))
            };
            Ok(done)
        } else {
            Err(said)
        }
    };
    match reworded {
        Ok(done) => answer.borrow_mut().reworded.push((Rc::clone(step), done)),
        Err(said) => voice.add(&said),
    }
    Ok(())
}

async fn run_ready(answer: &AnswerRef, step: &TurnRef, ready: &Ready) -> Result<bool, Stop> {
    let session = Rc::clone(&answer.borrow().session);
    match (ready.run)(session, None).await {
        Ok(_) => Ok(true),
        Err(Refused::No(why)) => {
            refuse(answer, step, &why); // it is known only now
            Ok(false)
        }
        Err(Refused::Stop(Stop::Cancelled)) => Err(Stop::Cancelled),
        Err(Refused::Stop(Stop::Failed(why))) => {
            tracing::error!(target: LOG, "{} failed: {why}", step.borrow().rule.template);
            refuse(answer, step, NOT_STUCK);
            Ok(false)
        }
    }
}

/// An answer that does nothing: its words, and the question it asks with them.
async fn words(answer: &AnswerRef, step: &TurnRef) -> Result<(), Stop> {
    let core = core_of(answer);
    speak_words(&core, step)?;
    let voice = voice_of(step)?;
    let question = read_question(&core, &step.borrow().rule.question, None)?;
    if let Some(mut question) = question {
        sentence_over().await?; // from here on it waits for him
        let last = voice.last.borrow().clone();
        question.heard = if last.ends_with('?') { last } else { String::new() };
        let (actions, session, _) = parts(answer);
        let about = last_two(&core, &step.borrow().rule.say);
        let own = check::own_question(&actions, &session, step, &question, &about).await?;
        let question = own.unwrap_or_else(|| shared(question));
        // an order is put to him in its own words anyway
        let text = {
            let question = question.borrow();
            (voice.said.get() == 0 && question.kind.is_empty()).then(|| question.text.clone())
        };
        ask_later(answer, step, question);
        if let Some(text) = text {
            voice.add(&text);
        }
    } else {
        let last = voice.last.borrow().clone();
        let say = step.borrow().rule.say.clone();
        if let Some(own) = asked_aloud(answer, step, &last, &say).await? {
            ask_later(answer, step, own);
        } else if voice.said.get() == 0 {
            let why = if step.borrow().rule.promised {
                let say: String = text::strip(&step.borrow().rule.say).chars().take(120).collect();
                format!("\"{say}\"라고 했지만 action이 없어서 한 일도 할 일도 없다. 했다거나 하겠다고 하지 말고 답한다")
            } else {
                "할 말을 쓰지 않았다. 지금 답한다".to_owned()
            };
            refuse(answer, step, &why);
            return Ok(());
        }
    }
    done(answer, step).await
}

/// The buttons for a decision that she has asked for without any (`_asked_aloud`).
///
/// # Errors
/// What looking at what waits raises.
pub async fn asked_aloud(answer: &AnswerRef, step: &TurnRef, sentence: &str, say: &str) -> Result<Option<QuestionRef>, Stop> {
    if !claims::asks_leave(sentence) {
        return Ok(None);
    }
    sentence_over().await?;
    let (actions, session, _) = parts(answer);
    let core = core_of(answer);
    let mut question = Question::new(sentence.to_owned(), Vec::new(), Vec::new());
    sentence.clone_into(&mut question.heard);
    check::own_question(&actions, &session, step, &question, &last_two(&core, say)).await
}

async fn done(answer: &AnswerRef, step: &TurnRef) -> Result<(), Stop> {
    voice_of(step)?.close();
    sentence_over().await?; // the screen and a question wait for his whole sentence; the words do not
    Turn::draw(step);
    let core = core_of(answer);
    let (screen, say) = {
        let mut step = step.borrow_mut();
        step.rule.answered = true;
        if own_words(&step.rule.template) && core.phrases.misquotes(&step.rule.ask, &step.rule.heard, true) {
            step.rule.ask = step.rule.heard.clone();
        }
        (step.screen.clone(), text::strip(&step.rule.say).to_owned())
    };
    let (actions, session, _) = parts(answer);
    phones::present(&actions, &session, step, &screen, &say);
    Ok(())
}

/// Hands every finished sentence over (`_speak`).
fn speak_words(core: &Core, step: &TurnRef) -> Result<(), Stop> {
    let voice = voice_of(step)?;
    let sentences = flow::speak(&core.patterns.actions.answer, &mut step.borrow_mut().rule).map_err(wrong)?;
    for sentence in sentences {
        voice.add(&sentence);
    }
    Ok(())
}

/// Looks the facts of a request up, one task each (`_find`).
fn find_facts(answer: &AnswerRef, step: &TurnRef) {
    let (actions, session, _) = parts(answer);
    let facts = {
        let step = step.borrow();
        if step.rule.template == "explain" {
            return; // the stage looks it up, for the lesson
        }
        for finding in &step.finding {
            finding.task.cancel();
        }
        step.rule.facts.clone()
    };
    let tasks = background(&actions);
    let finding = facts
        .into_iter()
        .filter_map(|fact| if let Value::Object(fact) = fact { Some(fact) } else { None })
        .map(|fact| {
            let (actions, session, step) = (Rc::clone(&actions), Rc::clone(&session), Rc::clone(step));
            let found = Rc::new(Promise::default());
            let told = Rc::clone(&found);
            let task = tasks.spawn("find", move |_| async move {
                match turns::find(&actions, &session, &step, &fact).await {
                    Ok(data) => {
                        told.set(Ok(data));
                        Ok(())
                    }
                    Err(Stop::Failed(why)) => {
                        told.set(Err(why.to_string()));
                        Err(Stop::Failed(why))
                    }
                    Err(Stop::Cancelled) => Err(Stop::Cancelled),
                }
            });
            Finding { task, found }
        })
        .collect();
    step.borrow_mut().finding = finding;
}

/// Gives the lesson he needs to understand it. False when none could be made: then he gets a plain answer.
async fn teach(answer: &AnswerRef, step: &TurnRef) -> Result<bool, Stop> {
    sentence_over().await?;
    let core = core_of(answer);
    let (order, wait) = {
        let step = step.borrow();
        let order = step.rule.facts.iter().find_map(|fact| {
            let args = fact.get("args").filter(|args| args.is_object())?;
            value::some(args, "question").map(value::str)
        });
        let wait = core.patterns.actions.answer.first_sentence(&core.phrases.spoken(&step.wait));
        (order.unwrap_or_else(|| step.rule.ask.clone()), wait)
    };
    let (actions, session, _) = parts(answer);
    let wait = if wait.is_empty() { PREPARES } else { &wait };
    if !find::teach(&actions, &session, step, &order, wait).await? {
        let mut step = step.borrow_mut();
        "research".clone_into(&mut step.rule.template);
        step.wait.clear();
        return Ok(false);
    }
    {
        let mut step = step.borrow_mut();
        step.rule.found = true;
        step.rule.answered = true;
    }
    voice_of(step)?.close();
    Ok(true)
}

/// The facts these requests ask for, side by side (`_look_up`). What only reads is looked up while he may still go on;
/// whatever a look-up changes waits for the end of his sentence (`Actions.find`).
///
/// # Errors
/// When he goes on with his sentence.
pub async fn look_up(answer: &AnswerRef, waiting: &[TurnRef]) -> Result<(), Stop> {
    let mut kept = Vec::with_capacity(waiting.len());
    for step in waiting {
        if step.borrow().rule.template != "explain" || !teach(answer, step).await? {
            kept.push(Rc::clone(step));
        }
    }
    if kept.is_empty() {
        return Ok(());
    }
    let (actions, session, turn) = parts(answer);
    for step in &kept {
        let stale = {
            let step = step.borrow();
            step.finding.len() != step.rule.facts.len()
        };
        if stale {
            find_facts(answer, step);
        }
    }
    let asked: Vec<String> = kept
        .iter()
        .flat_map(|step| {
            step.borrow().rule.facts.iter().map(|fact| value::str(fact.get("tool").unwrap_or(&Value::Null))).collect::<Vec<_>>()
        })
        .collect();
    if answer.borrow().word.is_none() {
        let word = kept.iter().map(|step| step.borrow().wait.clone()).collect::<Vec<_>>().join(" ");
        let told = Rc::clone(answer);
        let task = background(&actions).spawn("wait word", move |_| async move { wait_word(&told, &word).await });
        answer.borrow_mut().word = Some(task);
    }
    let found = gather(&kept).await?;
    let facts: Map<String, Value> = asked
        .iter()
        .zip(found)
        .enumerate()
        .map(|(at, (tool, data))| (format!("{}. {tool}", at.saturating_add(1)), Value::Object(data)))
        .collect();
    let facts = talk::as_facts(&Value::Object(facts), 7000);
    if kept.iter().any(|step| !step.borrow().draws.is_empty()) {
        let steps = kept.clone();
        background(&actions).spawn("draws", move |_| async move {
            sentence_over().await?;
            for step in &steps {
                Turn::draw(step);
            }
            Ok(())
        });
    }
    for step in &kept {
        let wanted = {
            let request = step.borrow().rule.request;
            let session = session.borrow();
            let counting = session.context.borrow().music_request;
            turn_rules::wanted(request, Some(counting))
        };
        let mut step = step.borrow_mut();
        step.rule.found = true;
        step.finding.clear();
        step.rule.read.push('\n');
        step.rule.read.push_str(&facts);
        if !wanted || claims::turn_over(&turn.borrow().rule, &step.rule) {
            step.rule.dropped = true;
            step.rule.answered = true;
            if let Some(voice) = &step.voice {
                voice.discard();
            }
        }
    }
    if answer.borrow().raw.is_empty()
        && let Some(first) = kept.first()
    {
        let raw = {
            let first = first.borrow();
            json_dumps(&json!({"template": first.rule.template, "facts": first.rule.facts}), false, false, false)
        };
        answer.borrow_mut().raw = raw;
    }
    say_to_mind(answer, &mind::WITH_FACTS.replace("{facts}", &facts));
    Ok(())
}

/// `asyncio.gather` of the look-ups: a cancel reaches all of them.
async fn gather(steps: &[TurnRef]) -> Result<Vec<Map<String, Value>>, Stop> {
    let finding: Vec<_> = steps
        .iter()
        .flat_map(|step| step.borrow().finding.iter().map(|one| (one.task.clone(), Rc::clone(&one.found))).collect::<Vec<_>>())
        .collect();
    let mut found = Vec::with_capacity(finding.len());
    for (task, data) in &finding {
        if let Err(cancelled) = spawn::join(task).await {
            for (task, _) in &finding {
                task.cancel();
            }
            for (task, _) in &finding {
                task.done().await;
            }
            return Err(cancelled.into());
        }
        match data.get() {
            Some(Ok(data)) => found.push(data.clone()),
            Some(Err(why)) => return Err(Stop::Failed(why.clone().into())),
            None => return Err(Stop::Cancelled),
        }
    }
    Ok(found)
}

/// One short word when the first sentence is late. It says that she is looking, never what comes of it.
async fn wait_word(answer: &AnswerRef, word: &str) -> Result<(), Stop> {
    let (actions, session, turn) = parts(answer);
    let core = core_of(answer);
    sentence_over().await?;
    spawn::wait(core.clock.sleep(WAIT_S)).await?;
    let steps = || turn.borrow().steps.clone();
    if steps().iter().all(|step| {
        let step = step.borrow();
        step.rule.found || step.rule.facts.is_empty()
    }) {
        spawn::wait(core.clock.sleep(WAIT_S)).await?; // the answer is being written: a word now would only keep it waiting
    }
    let steps = steps();
    let begun = steps.iter().any(|step| {
        let step = step.borrow();
        step.voice.as_ref().is_some_and(|voice| voice.said.get() > 0) || step.announced
    });
    let wanted = steps.iter().any(|step| {
        let step = step.borrow();
        !step.rule.facts.is_empty() && !step.rule.answered
    });
    if begun || !wanted {
        return Ok(()); // the answer has begun, or is not wanted any more
    }
    let patterns = &core.patterns.actions.answer;
    let mut word = patterns.first_sentence(&core.phrases.spoken(word));
    if word.is_empty() || claims::claims_done(patterns, &word)? || word.chars().any(|c| text::decimal_digit(c).is_some()) {
        WAIT_WORD.clone_into(&mut word);
    }
    if session.borrow().held {
        answer.borrow_mut().bridge.clone_from(&word);
        let phone = phones::phone(&actions, &session);
        let word: String = word.chars().take(40).collect();
        let ack = background(&actions).spawn("ack", move |_| async move { speak::ack(&phone, &word).await });
        spawn::wait(ack.done()).await?; // shielded: she finishes the word
    }
    Ok(())
}

/// Everything is written: what he has to settle comes last, so that it is the last thing he hears (`_finish`).
///
/// # Errors
/// When the mind wrote no answer.
pub async fn finish(answer: &AnswerRef) -> Result<(), Unanswered> {
    let (actions, session, turn) = parts(answer);
    let steps = turn.borrow().steps.clone();
    if steps.is_empty() {
        return Err(Unanswered::Mind("the mind wrote no answer".to_owned()));
    }
    turn.borrow_mut().rule.answered = true;
    for step in &steps {
        voice_of(step)?.done().await?;
    }
    let questions = std::mem::take(&mut answer.borrow_mut().questions);
    if !questions.is_empty() {
        asking::put(&actions, &session, questions).await?;
    }
    Ok(())
}

/// The requests whose answer the mind has not written, though it has all it needs (`_left_open`).
#[must_use]
pub fn left_open(answer: &AnswerRef) -> Vec<TurnRef> {
    let answer = answer.borrow();
    let turn = answer.turn.borrow();
    let steps: Vec<_> = turn.steps.iter().map(|step| step.borrow()).collect();
    flow::left_open(steps.iter().map(|step| &step.rule)).into_iter().filter_map(|at| turn.steps.get(at).cloned()).collect()
}

/// Whether the only request read is none for her (`_ends`).
#[must_use]
pub fn ends(answer: &AnswerRef) -> bool {
    let answer = answer.borrow();
    let turn = answer.turn.borrow();
    let steps: Vec<_> = turn.steps.iter().map(|step| step.borrow()).collect();
    flow::ends(steps.iter().map(|step| &step.rule))
}

/// Whether this call takes its time (`_thinks`).
#[must_use]
pub fn thinks(answer: &AnswerRef) -> bool {
    let answer = answer.borrow();
    let turn = answer.turn.borrow();
    let steps: Vec<_> = turn.steps.iter().map(|step| step.borrow()).collect();
    flow::thinks(answer.careful, steps.iter().map(|step| &step.rule))
}

/// Puts `text` to the mind for its next call (`_say_to_mind`).
pub fn say_to_mind(answer: &AnswerRef, text: &str) {
    let mut answer = answer.borrow_mut();
    let Answer { raw, messages, .. } = &mut *answer;
    messages.extend(flow::say_to_mind(raw, text).map(|(role, content)| json!({"role": role, "content": content})));
}
