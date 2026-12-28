//! G6, the mind's calls (`answer.py`): `Turn.draw`, `ObjectReader` (its rules are `velody_logic::answer::reader`),
//! `written`, `said_by`, `tell_about`, `told_about`, `Answer.__init__`, `run`, `_run_calls`, `_play`, `_tell`, `_open`,
//! `_served`, `_checked`, `_read`, `_as_long_as_needed`. `_raon_stream` comes with Raon.
//! Needs O3 and `side_talk` (G5); calls into `act`, `voice` and the actions, which call into it.
//!
//! One call of the mind model answers the boss: it picks the template that fits, asks for the facts it needs and writes
//! the whole answer, which is spoken while it is still being written. With facts a second call writes the answer. The
//! model only proposes an action: the table of checks checks it, and what is refused goes back to the model.

use std::cell::RefCell;
use std::fmt;
use std::pin::pin;
use std::rc::Rc;

use futures_util::future::{Either, LocalBoxFuture, select};
use futures_util::stream::{LocalBoxStream, StreamExt as _, unfold};
use serde_json::{Map, Value, json};
use velody_logic::answer::reader::{Json, ObjectReader};
use velody_logic::answer::{self as rules, claims, talk};
use velody_logic::py::{date::DateTime, num::json_dumps, value};
use velody_logic::{actions::songs, consent};
use velody_serve::{Cancel, Queue, Stop, Task, WhenFull};

use crate::actions::{ActionsRef, asking, phones, turn as turns};
use crate::answer::voice::Voice;
use crate::answer::{Answer, AnswerRef, Question, Turn, TurnRef, Unanswered, act};
use crate::gateway::Core;
use crate::passed::{About, Said, VoiceHow};
use crate::phone::PhoneRef;
use crate::shared::{DELEGATED, NO_MODEL, WAITS};
use crate::spawn::{self, Tasks};

const LOG: &str = "velody.answer";
/// Of the mind for one utterance.
const CALLS: usize = 5;
const MAX_TOKENS: u32 = 700;
pub(super) const WITH_FACTS: &str = "The facts you asked for:\n{facts}\n\nNow write the second object of the request not answered yet. If there are several, write each after its {\"template\": ...}. Do not ask for the same facts again.";
const REWORD: &str = "This has been done:\n{done}\nBut your say does not fit it. Write one second object with only say, again: one short sentence for each thing done. Of what was handed over or passed on say only that (맡겼어요, 전했어요), never as if it were finished. No numbers and no '지금'.";
const REFUSED: &str = "This has not been done:\n{why}\nWrite one second object with only say: what to tell him about it. Do not repeat what you have already said.";
const AGAIN: &str =
    "That say claims or promises something that was not done, differs from what was done, or is empty. Write only say again, as it is.";
// Said only when the mind has twice claimed what is not so.
const NOT_DONE: &str = "그건 하지 못했어요.";
const DONE: &str = "네, 말씀하신 대로 해 뒀어요.";
const HANDED_ON: &str = "네, 말씀하신 대로 맡겼어요.";
const KEPT: &str = "네, 그대로 둘게요.";

/// No model gave an answer (`RoleError`): what `written` fails with.
#[derive(Debug)]
struct Silent(String);

impl fmt::Display for Silent {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for Silent {}

impl Answer {
    /// The answer to one utterance, before anything is asked of the mind.
    #[must_use]
    pub fn new(actions: &ActionsRef, phone: &PhoneRef, turn: TurnRef) -> AnswerRef {
        let careful = !turn.borrow().rule.reply_to.is_empty(); // from here on the mind takes its time
        Rc::new(RefCell::new(Self {
            actions: Rc::clone(actions),
            session: Rc::clone(phone),
            turn,
            step: None,
            refusals: Vec::new(),
            questions: Vec::new(),
            messages: Vec::new(),
            reworded: Vec::new(),
            careful,
            unsure: false,
            rested: false,
            raw: String::new(),
            word: None,
            bridge: String::new(),
        }))
    }
}

impl Turn {
    /// Puts what was found on the screen, once.
    pub fn draw(turn: &TurnRef) {
        let draws = std::mem::take(&mut turn.borrow_mut().draws);
        for show in draws {
            let moment = show();
            turn.borrow_mut().moment = moment;
        }
    }
}

/// Carries the utterance to the end of its answer.
///
/// # Errors
/// When no model gives an answer, or he goes on with his sentence.
pub async fn run(answer: &AnswerRef) -> Result<(), Unanswered> {
    let done = match run_calls(answer).await.map_err(silent) {
        Err(Unanswered::Mind(why)) if !answer.borrow().questions.is_empty() => {
            tracing::warn!(target: LOG, "the rest of his words is unanswered: {why}");
            rest_unanswered(answer).await.map_err(Unanswered::Stop)
        }
        done => done,
    };
    clean_up(answer).await?;
    done
}

fn silent(why: Unanswered) -> Unanswered {
    if let Unanswered::Stop(Stop::Failed(error)) = why {
        return match error.downcast::<Silent>() {
            Ok(silent) => Unanswered::Mind(silent.0),
            Err(error) => Unanswered::Stop(Stop::Failed(error)),
        };
    }
    why
}

async fn rest_unanswered(answer: &AnswerRef) -> Result<(), Stop> {
    let (actions, session, turn) = parts(answer);
    let steps = turn.borrow().steps.clone();
    for step in steps {
        let voice = step.borrow().voice.clone();
        if let Some(voice) = voice {
            voice.done().await?;
        }
    }
    phones::tell(&actions, &session, NO_MODEL, true).await?;
    asking::put(&actions, &session, take_questions(answer)).await
}

/// What `run` leaves behind, on every way out.
async fn clean_up(answer: &AnswerRef) -> Result<(), Stop> {
    let (word, turn) = {
        let answer = answer.borrow();
        (answer.word.clone(), Rc::clone(&answer.turn))
    };
    let mut steps = turn.borrow().steps.clone();
    if let Some(word) = word {
        word.cancel();
    }
    for step in &steps {
        for finding in &step.borrow().finding {
            finding.task.cancel();
        }
    }
    steps.insert(0, turn);
    for step in steps {
        let talk = step.borrow().talk.clone();
        if let Some(talk) = talk.filter(|talk| !talk.began.is_cancelled()) {
            talk.abandon().await?; // he went on with his sentence, or it came to nothing
        }
    }
    Ok(())
}

/// What the answer puts to him when everything is written, as `put` takes it.
pub(super) fn take_questions(answer: &AnswerRef) -> Vec<(TurnRef, Question)> {
    let questions = std::mem::take(&mut answer.borrow_mut().questions);
    questions
        .into_iter()
        .map(|(turn, question)| (turn, Rc::try_unwrap(question).map_or_else(|shared| shared.borrow().clone(), RefCell::into_inner)))
        .collect()
}

pub(super) fn parts(answer: &AnswerRef) -> (ActionsRef, PhoneRef, TurnRef) {
    let answer = answer.borrow();
    (Rc::clone(&answer.actions), Rc::clone(&answer.session), Rc::clone(&answer.turn))
}

fn core_of(answer: &AnswerRef) -> Rc<Core> {
    Rc::clone(&answer.borrow().actions.borrow().core)
}

pub(super) fn said_of(core: &Core, phone: &PhoneRef) -> Said {
    phone.borrow().transcript.iter().map(|line| line.for_mind(&core.phrases)).collect()
}

fn now(core: &Core) -> Result<DateTime, Stop> {
    DateTime::from_timestamp(core.clock.wall()).map_err(|why| Stop::Failed(format!("the time cannot be told: {why:?}").into()))
}

fn message(role: &str, content: &str) -> Value {
    json!({"role": role, "content": content})
}

fn system_prompt(calendar: bool) -> Result<Value, Stop> {
    let system = rules::system(calendar).ok_or_else(|| Stop::Failed("what the mind is told cannot be read".into()))?;
    Ok(message("system", &system))
}

async fn run_calls(answer: &AnswerRef) -> Result<(), Unanswered> {
    let (actions, session, turn) = parts(answer);
    let core = core_of(answer);
    let system = system_prompt(turns::reads_diary(&actions))?;
    let on_hand = turns::on_hand(&actions, &session, &turn).await?;
    let told = {
        let mut turn = turn.borrow_mut();
        let follows = turn.follows.as_ref().map(|handed| rules::Follows {
            answers: handed
                .answers()
                .iter()
                .map(|said| {
                    let said = said.borrow();
                    rules::Line { text: said.text.clone(), heard: Some(said.heard(&core.phrases)), told: None, given: said.given() }
                })
                .collect(),
            all_words: handed.all_words(),
        });
        turn.rule.follows = follows;
        let on_hand: Vec<(&str, &str)> = on_hand.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
        talk::situation(&core.patterns.actions.answer, &turn.rule, &on_hand, now(&core)?)
    };
    answer.borrow_mut().messages = vec![system, message("user", &told)];
    let (template, facts) = {
        let turn = turn.borrow();
        (turn.rule.template.clone(), turn.rule.facts.clone())
    };
    if facts.is_empty() {
        read(answer).await?;
    } else {
        // the stage has prepared this very question: what it needs is known
        let step = open(answer, &template);
        step.borrow_mut().rule.facts = facts;
        act::begin(answer, &step).await?;
    }
    for _ in 1..CALLS {
        let steps = turn.borrow().steps.clone();
        let waiting: Vec<TurnRef> = steps
            .iter()
            .filter(|step| {
                let step = step.borrow();
                !step.rule.facts.is_empty() && !step.rule.found && !step.rule.dropped
            })
            .cloned()
            .collect();
        if let Some(first) = waiting.first() {
            act::look_up(answer, &waiting).await?;
            let nothing_new = !turn.borrow().steps.iter().any(|step| {
                let step = step.borrow();
                step.rule.found && !step.rule.answered
            });
            if nothing_new {
                continue; // a newer request took over: what was found is stale
            }
            let named = {
                let turn = turn.borrow();
                let first = first.borrow();
                turn.steps.len() == 1 && turn.rule.requests == 1 && first.rule.facts.len() == 1 && !first.clear.is_empty()
            };
            if named {
                play(answer, first).await?;
                continue;
            }
        } else {
            let requests = turn.borrow().rule.requests;
            let written = i64::try_from(steps.len()).unwrap_or(i64::MAX);
            let rested = answer.borrow().rested;
            let open = act::left_open(answer).len();
            if !(open > 0 || written > 0 && written < requests) || rested || act::ends(answer) {
                break;
            }
            answer.borrow_mut().rested = true;
            let count = requests.max(written);
            let done = count.saturating_sub(i64::try_from(open.max(1)).unwrap_or(i64::MAX));
            act::say_to_mind(
                answer,
                &format!("He asked for {count} things and you have answered {done}. Go on with the rest in the same way."),
            );
        }
        read(answer).await?;
    }
    for step in act::left_open(answer) {
        act::refuse(answer, &step, "답을 쓰지 않아서 아무 일도 하지 않았다");
    }
    reword(answer, &core).await?;
    let refusals = answer.borrow().refusals.clone();
    if !refusals.is_empty() {
        tracing::info!(target: LOG, "{} of his requests refused", refusals.len());
        let why: Vec<String> = refusals.iter().map(|why| format!("- {why}")).collect();
        let patterns = &core.patterns.actions.answer;
        let fits =
            |sentence: &str| -> Result<bool, Stop> { Ok(!claims::promises(patterns, sentence)? && !claims::deed(patterns, sentence)?) };
        tell(answer, &core, &REFUSED.replace("{why}", &why.join("\n")), &fits, NOT_DONE).await?;
    }
    act::finish(answer).await
}

/// What was done, but said in words that do not fit it, is worded again.
async fn reword(answer: &AnswerRef, core: &Rc<Core>) -> Result<(), Stop> {
    let reworded = std::mem::take(&mut answer.borrow_mut().reworded);
    if reworded.is_empty() {
        return Ok(());
    }
    tracing::info!(target: LOG, "{} answers said otherwise than done", reworded.len());
    let any = |of: fn(&Turn) -> bool| reworded.iter().any(|(step, _)| of(&step.borrow()));
    let plain = if any(|step| !step.later.is_empty()) {
        WAITS
    } else if any(|step| !step.rule.done.is_empty()) {
        KEPT
    } else if any(|step| DELEGATED.contains(&step.rule.template.as_str())) {
        HANDED_ON
    } else {
        DONE
    };
    let done: Vec<String> = reworded.iter().map(|(_, done)| format!("- {done}")).collect();
    let patterns = &core.patterns.actions.answer;
    let fits = |sentence: &str| -> Result<bool, Stop> {
        for (step, _) in &reworded {
            if claims::misstates(patterns, &step.borrow().rule, sentence, "")? {
                return Ok(false);
            }
        }
        Ok(true)
    };
    tell(answer, core, &REWORD.replace("{done}", &done.join("\n")), &fits, plain).await
}

/// Plays the song he has named. The mind could only say so once more; every guard of an action of its own stands before
/// this one, too.
async fn play(answer: &AnswerRef, step: &TurnRef) -> Result<(), Stop> {
    let core = core_of(answer);
    let (bridge, word) = {
        let answer = answer.borrow();
        (answer.bridge.clone(), answer.word.clone())
    };
    if let Some(word) = word {
        if bridge.is_empty() {
            word.cancel();
        } else {
            spawn::wait(word.done()).await?; // the song does not begin under her words
        }
    }
    let (number, title) = {
        let step = step.borrow();
        let first = step.rule.songs.as_object().and_then(|songs| songs.iter().next());
        let (number, track) = first.ok_or_else(|| Stop::Failed("a clear song that was not found".into()))?;
        let number = number.parse::<i64>().map_or_else(|_word| Value::from(number.as_str()), Value::from);
        (number, track.get("title").and_then(Value::as_str).unwrap_or_default().to_owned())
    };
    let named = songs::names(&core.patterns.actions, &bridge, &title)?;
    let raw = {
        let mut step = step.borrow_mut();
        step.rule.say = if named { String::new() } else { format!("{} 틀어 드릴게요.", step.clear) };
        step.rule.whole = true;
        step.rule.action = json!({"do": "play", "songs": [number]});
        json_dumps(&json!({"action": step.rule.action, "say": step.rule.say}), false, false, false)
    };
    answer.borrow_mut().raw = raw;
    act::act(answer, step).await
}

/// What the mind says about something that is settled already. A sentence that is not so is left out.
async fn tell(
    answer: &AnswerRef,
    core: &Rc<Core>,
    prompt: &str,
    fits: &dyn Fn(&str) -> Result<bool, Stop>,
    plain: &str,
) -> Result<(), Stop> {
    let (actions, session, turn) = parts(answer);
    let mut said = Vec::new();
    for text in [prompt, AGAIN] {
        act::say_to_mind(answer, text);
        let messages = answer.borrow().messages.clone();
        let words = said_by(core, messages, true, false).await?;
        answer.borrow_mut().raw = json_dumps(&json!({"say": words}), false, false, false);
        for sentence in core.phrases.sentences(&words) {
            if !sentence.contains("{\"") && fits(&sentence)? {
                said.push(sentence);
            }
        }
        if !said.is_empty() {
            break;
        }
    }
    let voice = Voice::new(&actions, &session, VoiceHow { passing: true, keep: true, waits: false, quiet: None });
    if said.is_empty() {
        voice.add(plain);
    }
    for sentence in &said {
        voice.add(sentence);
    }
    if answer.borrow().questions.is_empty() {
        let last = voice.last.borrow().clone();
        if let Some(own) = act::asked_aloud(answer, &turn, &last, &said.join(" ")).await? {
            answer.borrow_mut().questions.push((turn, Rc::new(RefCell::new(own))));
        }
    }
    voice.done().await?;
    Ok(())
}

/// A new request of the utterance (`_open`), which is the one being written from here on.
pub fn open(answer: &AnswerRef, template: &str) -> TurnRef {
    let (actions, session, turn) = parts(answer);
    let voice = Voice::new(&actions, &session, VoiceHow { passing: true, keep: true, waits: false, quiet: None });
    let step = {
        let turn = turn.borrow();
        let mut rule = turn.rule.clone();
        template.clone_into(&mut rule.template);
        if !turn.steps.is_empty() {
            rule.ask.clone_from(&rule.heard);
        }
        rule.facts.clear();
        rule.songs = Value::Object(Map::new());
        rule.began = false;
        Turn {
            rule,
            strange: turn.strange,
            unheard: turn.unheard,
            no_answer: turn.no_answer,
            instead: turn.instead,
            redoes: turn.redoes.clone(),
            taking: turn.taking.clone(),
            on: turn.on.clone(),
            utterance: Rc::clone(&turn.utterance),
            ended: turn.ended,
            jobs: turn.jobs.clone(),
            queued: turn.queued.clone(),
            booked: turn.booked.clone(),
            later: turn.later.clone(),
            quiet: turn.quiet,
            follows: turn.follows.clone(),
            others: turn.others.clone(),
            steps: Vec::new(),
            wait: turn.wait.clone(),
            either: turn.either.clone(),
            clear: turn.clear.clone(),
            dance: turn.dance,
            moment: turn.moment.clone(),
            task: turn.task.clone(),
            voice: Some(voice),
            told: turn.told.clone(),
            speech: turn.speech.clone(),
            talk: None,
            kept: turn.kept,
            anew: turn.anew,
            announced: turn.announced,
            again: turn.again,
            finding: Vec::new(),
            draws: Vec::new(),
            screen: turn.screen.clone(),
        }
    };
    let step = Rc::new(RefCell::new(step));
    answer.borrow_mut().step = Some(Rc::clone(&step));
    turn.borrow_mut().steps.push(Rc::clone(&step));
    step
}

/// News of something he asked for earlier, worded by the model: whether all of it was said, and the last sentence.
/// `plain` is said when no model answers. `asks`: it may end in a question. `false` when the phone went away before all
/// of it was said (with `keep` the rest is told when it is back) or `quiet` has stopped it.
///
/// # Errors
/// What speaking raises.
pub async fn told_about(actions: &ActionsRef, phone: &PhoneRef, about: About) -> Result<(bool, String), Stop> {
    let About { about, facts, note, plain, keep, asks, quiet, private_log } = about;
    let core = Rc::clone(&actions.borrow().core);
    let voice = Voice::new(actions, phone, VoiceHow { passing: false, keep, waits: false, quiet });
    let patterns = &core.patterns.actions.answer;
    let turn = rules::Turn { turns: talk::merged(&said_of(&core, phone)), ..rules::Turn::default() };
    let known = talk::situation(patterns, &turn, &[], now(&core)?);
    let known = known.rsplit_once('\n').map_or(known.as_str(), |(known, _)| known);
    let event = format!(
        "{known}\n\nThis is not said by him: it is news of work he handed over.\nThe work: {about}\nThe news:\n{}\n\nWrite a second object with only say: you tell him first. {note}",
        talk::as_facts(&facts, 7000)
    );
    let said = said_by(&core, vec![system_prompt(false)?, message("user", &event)], false, private_log).await?;
    let mut sentences = core.phrases.sentences(if said.is_empty() { &plain } else { &said });
    sentences.retain(|sentence| asks || !sentence.ends_with('?'));
    if sentences.is_empty() {
        sentences = core.phrases.sentences(&plain);
    }
    let mut kept = Vec::with_capacity(sentences.len());
    for sentence in &sentences {
        if !claims::promises(patterns, sentence)? {
            kept.push(sentence);
        }
    }
    if kept.is_empty() {
        kept = sentences.iter().collect();
    }
    for sentence in kept {
        voice.add(sentence);
    }
    let all = voice.done().await?;
    let last = voice.last.borrow().clone();
    Ok((all, last))
}

/// The same, where the last sentence is not asked for.
///
/// # Errors
/// What speaking raises.
pub async fn tell_about(actions: &ActionsRef, phone: &PhoneRef, about: About) -> Result<bool, Stop> {
    Ok(told_about(actions, phone, about).await?.0)
}

/// What one call of the mind says; "" when it breaks off or says nothing.
async fn said_by(core: &Rc<Core>, messages: Vec<Value>, thinks: bool, private_log: bool) -> Result<String, Stop> {
    let mut words = String::new();
    let mut reader = ObjectReader::default();
    let mut pieces = written(core, "mind", messages, MAX_TOKENS, thinks);
    while let Some(piece) = pieces.next().await {
        let read = match piece {
            Ok(piece) => reader.feed(&core.patterns.actions.answer, &piece).map_err(Stop::from),
            Err(why) => Err(why),
        };
        match read {
            Ok(read) => {
                for (key, value, complete) in read {
                    if key == "say"
                        && complete
                        && let Json::Text(said) = value
                    {
                        words = said;
                    }
                }
            }
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
            Err(Stop::Failed(why)) => {
                let why = if private_log { "the model gave no answer".to_owned() } else { why.to_string() };
                tracing::warn!(target: LOG, "nothing could be worded: {why}");
                return Ok(String::new());
            }
        }
    }
    Ok(words)
}

/// What the model of `role` writes, piece by piece; `thinks`: it may take its time. Dropping the stream ends the call.
pub fn written(
    core: &Rc<Core>,
    role: &str,
    messages: Vec<Value>,
    max_tokens: u32,
    thinks: bool,
) -> LocalBoxStream<'static, Result<String, Stop>> {
    stream(core, role, messages, max_tokens, thinks, None)
}

/// What the reading task hands over.
enum Piece {
    Text(String),
    End,
    Failed(String),
}

/// `written`; `served` is told whether whoever writes it was given time to think.
fn stream(
    core: &Rc<Core>,
    role: &str,
    messages: Vec<Value>,
    max_tokens: u32,
    thinks: bool,
    served: Option<Box<dyn FnMut(bool)>>,
) -> LocalBoxStream<'static, Result<String, Stop>> {
    // Python reads in a thread of its own, also while the reader of the pieces is busy, into a queue without a bound.
    let pieces = Queue::unbounded();
    let tasks = Tasks::new(&Cancel::new()); // dropped with the stream, which ends the call
    let (core, role, put) = (Rc::clone(core), role.to_owned(), pieces.clone());
    let mut served = served;
    tasks.spawn("model stream", move |cancel| async move {
        let done = core
            .roles
            .stream(&role, &messages, i64::from(max_tokens), thinks, &cancel, |said| match said {
                velody_out::roles::Said::Served { thought, .. } => {
                    if let Some(served) = served.as_mut() {
                        served(thought);
                    }
                }
                velody_out::roles::Said::Piece(text) => {
                    if !text.is_empty() {
                        drop(put.put(Piece::Text(text.to_owned()), WhenFull::Refuse));
                    }
                }
            })
            .await;
        let end = done.map_or_else(|why| Piece::Failed(why.message), |()| Piece::End);
        drop(put.put(end, WhenFull::Refuse));
        Ok(())
    });
    unfold((pieces, tasks, false), |(pieces, tasks, over)| async move {
        if over {
            return None;
        }
        let (piece, over) = match spawn::wait(pieces.get()).await {
            Ok(Piece::Text(text)) => (Ok(text), false),
            Ok(Piece::End) => return None,
            Ok(Piece::Failed(why)) => (Err(Stop::Failed(Box::new(Silent(why)))), true),
            Err(cancelled) => (Err(cancelled.into()), true),
        };
        Some((piece, (pieces, tasks, over)))
    })
    .fuse()
    .boxed_local()
}

/// Why the reading of a call ended early.
enum Broke {
    /// The quick answer of the mind is not to be relied on.
    Doubt(String),
    Stop(Stop),
}

impl From<Stop> for Broke {
    fn from(stop: Stop) -> Self {
        Self::Stop(stop)
    }
}

/// The quick answer, let through as soon as nothing speaks against it (`_checked`): a doubt comes before anything of it is
/// said or done, when it orders, changes, removes or refuses something, counts fewer requests than he made, or answers
/// from nothing about his work.
struct Gate {
    heard: String,
    first: bool,
    several: bool,
    work: bool,
    peek: ObjectReader,
    held: String,
    free: bool,
    templates: Vec<Option<String>>,
    count: i128,
    looks: bool,
}

impl Gate {
    fn new(core: &Core, turn: &Turn) -> Result<Self, Stop> {
        let heard = said_words(turn).to_owned();
        let first = turn.steps.is_empty();
        let consent = &core.patterns.actions.consent;
        let several = first && consent.requests_in(&heard).map_err(consent_failed)? > 1;
        let work =
            first && claims::speaks_of_work(&core.patterns.actions.answer, &heard)? && consent.wonders(&heard).map_err(consent_failed)?;
        Ok(Self {
            heard,
            first,
            several,
            work,
            peek: ObjectReader::default(),
            held: String::new(),
            free: false,
            templates: Vec::new(),
            count: 1, // what she is to say to people is one request, however much of it there is
            looks: false,
        })
    }

    fn has(&self, template: &str) -> bool {
        self.templates.iter().any(|one| one.as_deref() == Some(template))
    }

    /// What of the answer may be read now.
    fn feed(&mut self, core: &Core, piece: &str) -> Result<Option<String>, Broke> {
        self.held.push_str(piece);
        for (key, value, _) in self.peek.feed(&core.patterns.actions.answer, piece).map_err(Stop::from)? {
            let value = json_value(value);
            match key.as_str() {
                "template" => {
                    let template = value.as_str();
                    self.templates.push(template.map(str::to_owned));
                    if let Some(template) = template.filter(|template| claims::weighty(template, &self.heard)) {
                        return Err(Broke::Doubt(template.to_owned()));
                    }
                }
                "requests" => self.count = value::int(&value).unwrap_or(self.count),
                "action" => {
                    let order = value::some(&value, "order");
                    let delegated =
                        matches!(self.templates.last(), Some(Some(last)) if ["agent", "research", "later"].contains(&last.as_str()));
                    if order.is_some_and(|order| !delegated || consent::about_tabs(&value::str(order))) {
                        return Err(Broke::Doubt("an order".to_owned()));
                    }
                }
                "facts" => self.looks = self.looks || value::truthy(&value),
                _ => {}
            }
        }
        self.several = self.several && !self.has("speech");
        self.looks = self.looks || self.has("agent") || self.has("job"); // somebody looks, or has looked
        self.free =
            self.free || !self.several && (!self.first || !self.templates.is_empty()) && self.count == 1 && (!self.work || self.looks);
        Ok(self.free.then(|| std::mem::take(&mut self.held)))
    }

    /// The answer has ended: what is still held, if nothing speaks against it.
    fn close(self) -> Result<Option<String>, Broke> {
        let written = i128::try_from(self.templates.len()).unwrap_or(i128::MAX);
        if self.several && self.count.max(written) < 2 {
            return Err(Broke::Doubt("one request".to_owned()));
        }
        if self.work && !self.looks && !self.has("none") {
            return Err(Broke::Doubt("nothing looked up".to_owned()));
        }
        Ok((!self.held.is_empty()).then_some(self.held))
    }
}

fn consent_failed(why: consent::Wrong) -> Stop {
    Stop::Failed(format!("a rule of consent failed: {why:?}").into())
}

/// `turn.words or turn.heard`
fn said_words(turn: &Turn) -> &str {
    if turn.rule.words.is_empty() { &turn.rule.heard } else { &turn.rule.words }
}

/// The pieces of one call, held back where a gate stands in front of them.
struct Source {
    pieces: LocalBoxStream<'static, Result<String, Stop>>,
    gate: Option<Gate>,
}

impl Source {
    fn next<'a>(&'a mut self, core: &'a Core) -> LocalBoxFuture<'a, Result<Option<String>, Broke>> {
        Box::pin(async move {
            while let Some(piece) = self.pieces.next().await {
                let piece = piece?;
                let Some(gate) = self.gate.as_mut() else { return Ok(Some(piece)) };
                if let Some(out) = gate.feed(core, &piece)? {
                    return Ok(Some(out));
                }
            }
            self.gate.take().map_or(Ok(None), Gate::close)
        })
    }
}

/// One call of the mind, read while it is written.
async fn read(answer: &AnswerRef) -> Result<(), Stop> {
    let core = core_of(answer);
    let turn = Rc::clone(&answer.borrow().turn);
    loop {
        {
            let mut answer = answer.borrow_mut();
            answer.step = None;
            answer.raw.clear();
        }
        let thinks = act::thinks(answer);
        let before = turn.borrow().steps.clone();
        let settled = before.iter().filter(|step| settled(step)).count();
        let messages = answer.borrow().messages.clone();
        let told = Rc::clone(answer);
        let served: Box<dyn FnMut(bool)> = Box::new(move |thought| told.borrow_mut().unsure = !thought);
        let pieces = stream(&core, "mind", messages, MAX_TOKENS, thinks, Some(served));
        let gate = if thinks { None } else { Some(Gate::new(&core, &turn.borrow())?) };
        let mut source = Source { pieces, gate };
        let mut reader = ObjectReader::default();
        match take_all(answer, &core, &mut source, &mut reader).await {
            Ok(()) => return Ok(()),
            Err(Broke::Doubt(doubt)) => {
                tracing::info!(target: LOG, "a second look: {doubt}");
                answer.borrow_mut().careful = true;
                let now: Vec<TurnRef> = turn.borrow().steps.iter().filter(|step| self::settled(step)).cloned().collect();
                if now.len() == settled {
                    turn.borrow_mut().steps = before;
                    continue; // the same call once more: nothing of it has been said or done
                }
                // What came before the doubt has been: the rest is asked for once that is settled.
                {
                    let mut turn = turn.borrow_mut();
                    let asked = i64::try_from(now.len()).unwrap_or(i64::MAX).saturating_add(1);
                    turn.rule.requests = turn.rule.requests.max(asked);
                    turn.steps = now;
                }
                let mut answer = answer.borrow_mut();
                answer.rested = false;
                let end = answer.raw.rfind('}').map_or(0, |at| at.saturating_add(1));
                answer.raw.truncate(end);
                return Ok(());
            }
            Err(Broke::Stop(Stop::Failed(why))) if why.is::<Silent>() && !reader.inside() && !turn.borrow().steps.is_empty() => {
                tracing::warn!(target: LOG, "the mind's answer ended early: {why}");
                return Ok(());
            }
            Err(Broke::Stop(stop)) => return Err(stop), // it broke off in the middle of an answer
        }
    }
}

fn settled(step: &TurnRef) -> bool {
    let step = step.borrow();
    step.rule.answered || !step.rule.facts.is_empty()
}

/// The answer, until it ends, until nothing more of it is needed, or until the facts for the only request are there:
/// what is still written then is the word that bridges the wait (`_as_long_as_needed`).
async fn take_all(answer: &AnswerRef, core: &Core, source: &mut Source, reader: &mut ObjectReader) -> Result<(), Broke> {
    let turn = Rc::clone(&answer.borrow().turn);
    let several = {
        let turn = turn.borrow();
        core.patterns.actions.consent.requests_in(said_words(&turn)).map_err(consent_failed)? > 1
    };
    loop {
        // the only request, whose facts are on their way
        let only = {
            let turn = turn.borrow();
            match turn.steps.as_slice() {
                [step] if !several && turn.rule.requests == 1 => {
                    let one = step.borrow();
                    (!one.finding.is_empty() && !one.rule.found)
                        .then(|| (Rc::clone(step), one.finding.iter().map(|finding| finding.task.clone()).collect::<Vec<_>>()))
                }
                _ => None,
            }
        };
        let piece = match only {
            Some((step, finding)) => {
                let found = pin!(all_done(&finding));
                match select(source.next(core), found).await {
                    Either::Left((piece, _)) => piece?,
                    Either::Right(((), _)) => {
                        let raw = {
                            let step = step.borrow();
                            json_dumps(&json!({"template": step.rule.template, "facts": step.rule.facts}), false, false, false)
                        };
                        answer.borrow_mut().raw = raw;
                        return Ok(());
                    }
                }
            }
            None => source.next(core).await?,
        };
        let Some(piece) = piece else { return Ok(()) };
        answer.borrow_mut().raw.push_str(&piece);
        for (key, value, complete) in reader.feed(&core.patterns.actions.answer, &piece).map_err(Stop::from)? {
            if !act::take(answer, &key, json_value(value), complete).await? {
                return Ok(());
            }
        }
    }
}

async fn all_done(tasks: &[Task]) {
    for task in tasks {
        task.done().await;
    }
}

/// A value the reader has read, as the gateway holds it. A whole number beyond 64 bits stays a whole number; what is no
/// number (NaN) is nothing.
fn json_value(of: Json) -> Value {
    match of {
        Json::Null => Value::Null,
        Json::Bool(is) => is.into(),
        Json::Int(number) => number.into(),
        Json::Big(number) => {
            if number.starts_with('-') {
                i64::MIN.into()
            } else {
                u64::MAX.into()
            }
        }
        Json::Float(number) => serde_json::Number::from_f64(number).map_or(Value::Null, Value::Number),
        Json::Text(text) => text.into(),
        Json::List(items) => items.into_iter().map(json_value).collect(),
        Json::Object(fields) => Value::Object(fields.into_iter().map(|(key, value)| (key, json_value(value))).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Broke, Gate};
    use crate::answer::Turn;
    use crate::config::Config;
    use crate::deps::Deps;
    use crate::gateway::Core;
    use std::error::Error;
    use std::rc::Rc;
    use velody_serve::{Chance, Clock, Ids};

    /// What of a quick answer to `heard` is let through piece by piece, then what is left at its end; or why not.
    fn quick(core: &Rc<Core>, heard: &str, pieces: &[&str]) -> Result<(Vec<String>, Option<String>), String> {
        let mut turn = Turn::default();
        heard.clone_into(&mut turn.rule.heard);
        let mut gate = Gate::new(core, &turn).map_err(|why| format!("{why:?}"))?;
        let mut through = Vec::new();
        for piece in pieces {
            match gate.feed(core, piece) {
                Ok(out) => through.extend(out),
                Err(Broke::Doubt(why)) => return Err(why),
                Err(Broke::Stop(why)) => return Err(format!("{why:?}")),
            }
        }
        match gate.close() {
            Ok(rest) => Ok((through, rest)),
            Err(Broke::Doubt(why)) => Err(why),
            Err(Broke::Stop(why)) => Err(format!("{why:?}")),
        }
    }

    // A model that does not think must not order, answer for two requests or speak of his servers from nothing:
    // nothing of such an answer may be heard or done before the second look.
    #[test]
    fn a_quick_answer_passes_only_when_nothing_speaks_against_it() -> Result<(), Box<dyn Error>> {
        let core = Core::new(Config::read()?, Clock::system(), Ids::Random, Chance::Random, Deps::default())?;
        let chat = ["{\"template\":\"chat\"}", "{\"say\":\"네.\"}"];
        assert_eq!(quick(&core, "오늘 좀 피곤하네", &chat), Ok((chat.map(str::to_owned).to_vec(), None)));
        let agent = ["{\"template\":\"agent\"}{\"action\":{\"order\":\"테스트\"}}"];
        assert_eq!(quick(&core, "배포 탭에 테스트 돌리라고 해", &agent), Err("agent".to_owned()));
        assert_eq!(quick(&core, "음악 끄고 화면도 치워 줘", &["{\"template\":\"music\"}"]), Err("one request".to_owned()));
        assert_eq!(quick(&core, "서버 괜찮아?", &chat), Err("nothing looked up".to_owned()));
        // an order for another template than those that hand something over
        let stray = ["{\"template\":\"chat\"}", "{\"action\":{\"order\":\"x\"}}"];
        assert_eq!(quick(&core, "오늘 좀 피곤하네", &stray), Err("an order".to_owned()));
        Ok(())
    }
}
