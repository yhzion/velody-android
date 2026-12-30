//! G9, a turn of his and its facts (`actions.py`): `on_user_text`, `_handle`, `corrects`, `_changes_nothing`,
//! `take_back`, `begin`, `aside`, `on_hand`, `jobs_in_view`, `place`, `speaks`, `speak_to`, `alone`, `find`,
//! `find_weather`, `reads_diary`, `find_schedule`, `sky`, `announce`. Needs G8 and `answer` (G7), which need it.
//!
//! A turn is borrowed for one stretch without an await and read anew after each, as the mind writes it meanwhile.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use serde_json::{Map, Value, json};
use velody_logic::actions::{self as rules, turns};
use velody_logic::answer::{self as answer_rules, talk};
use velody_logic::handover::{Amended, CORRECTS_S};
use velody_logic::py::date::{Date, DateTime};
use velody_logic::py::{num, text, value};
use velody_logic::weather::{self, Coordinate};
use velody_logic::{handover as said_rules, speech as speech_rules, sys};
use velody_out::places::PlacesError;
use velody_serve::{Cancel, Stop};

use crate::actions::{ActionsRef, Sky, dev, find as look_ups, phones, songs};
use crate::agent_jobs::Job;
use crate::answer::mind;
use crate::answer::{Answer, QuestionRef, Starting, Turn, TurnRef, Unanswered};
use crate::device::{Reply, Song};
use crate::gateway::Core;
use crate::handover;
use crate::passed::{JobRef, ShowWhat};
use crate::phone::{Mode, PhoneRef};
use crate::shared::{BUSY, LASTS, NO_MODEL, PRIVATE_S, SHOWN_LESSONS};
use crate::spawn;
use crate::speech::{Audience, Speech};
use crate::{agent_jobs, android_tasks, haru, log, navigation, question, side_talk, speak};

const LOG: &str = "velody.actions";
/// Said while music plays, and nothing else: it stops.
const STOPS: [&str; 9] = ["종료", "정지", "멈춰", "그만", "그만해", "조용히해", "조용히해줘", "꺼", "꺼줘"];
/// Done again when he corrects a word of it; the rest cannot be taken back.
const REDONE: [&str; 11] =
    ["recall", "research", "explain", "weather", "schedule", "time", "rex_status", "music", "screen", "agent", "navigate"];
/// Not before other people, who hear the answer and may be the ones who ask.
const PRIVATE: [&str; 11] = ["schedule", "rex_status", "agent", "job", "allow", "dev", "memory", "archive", "approve", "reject", "later"];
/// What a button may ask for by itself. The model that writes the buttons reads web pages, so whatever changes something
/// or reaches the agent has to be said aloud, unless the gateway itself put that choice on the screen.
const TOUCHABLE: [&str; 15] = [
    "none",
    "chat",
    "recall",
    "research",
    "explain",
    "weather",
    "schedule",
    "time",
    "rex_status",
    "music",
    "song",
    "screen",
    "clear",
    "unable",
    "navigate",
];
/// A company he has named in so many of the last lines may be looked up when she is to speak to its people.
const TURNS_BEFORE: usize = 6;
/// The weather is fetched again after this.
const SKY_S: f64 = 300.0;
/// So many of the changes of the app are in view.
const CHANGES_IN_VIEW: usize = 12;
const SONG_SCREEN: &str = r##"What he says about how the screen of this song looks is music, not dev, screen or chat. Do it at once, without facts or question: action {"do":"wish",...} with only those of these that he means:
"translation":true, false or "usual": the Korean under foreign lines. "letters":"larger", "smaller" or "usual". "color":"#rrggbb" or "usual", of the letters. "usual" is as it was at first; for all of it at once ("원래대로 해 줘") "usual":true.
"away":["velody"], ["letters"] or both: off the screen for this song. velody is you: when you or something stands in the way or covers the screen, you go. letters: when he wants the words gone. "back": the same, to be seen again.
"text":"...": in his words, what the next scenes are to be like: background, light, colours, things, style.
A complaint about something is a wish against it, never for more of it: "글자가 너무 커졌어" is "letters":"smaller". Praise is no wish.
Nothing else can be done with this screen, such as using half of it or moving something to another place. For that "cannot":"what he wants", and say that you cannot do it.
say is one short sentence about exactly what the action does: "네, 번역도 보여 드릴게요." "##;

/// Of `Actions`, what only this slice reads and writes.
#[derive(Default)]
pub struct State {
    /// The weather asked for, by place and name, and when.
    pub skies: HashMap<(String, String, String), (f64, Sky)>,
}

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Default)]
pub struct Context {
    /// The requests answered lately, to be done again when he corrects a word of one.
    pub answered: Vec<Rc<RefCell<Turn>>>,
    /// The place last named: the fix it was asked for, and its name.
    pub place: Option<(String, String)>,
}

fn core_of(actions: &ActionsRef) -> Rc<Core> {
    Rc::clone(&actions.borrow().core)
}

fn wrong(why: rules::Wrong) -> Stop {
    Stop::Failed(format!("a rule of the actions failed: {why:?}").into())
}

fn failed(why: &str) -> Map<String, Value> {
    Map::from_iter([("failed".to_owned(), Value::from(why))])
}

/// Returns once what he said is known to be his whole sentence; `Err` when he goes on with it.
async fn sentence_over() -> Result<(), Stop> {
    spawn::wait(handover::sentence_over(&Cancel::new())).await??;
    Ok(())
}

/// Whether these words wait under their name, which they leave then.
fn marked(words: &mut Vec<String>, said: &str) -> bool {
    words.iter().position(|one| one == said).map(|at| words.remove(at)).is_some()
}

/// The words of his that are for her, done as his request; returns when it is done with. The phone may drop meanwhile;
/// the request does not go with it.
///
/// # Errors
/// What the request raises.
pub async fn on_user_text(actions: &ActionsRef, phone: &PhoneRef, said: &str) -> Result<(), Stop> {
    let handed = spawn::current();
    let (strange, over, reply) = {
        let now = core_of(actions).clock.mono();
        let context = Rc::clone(&phone.borrow().context);
        let mut context = context.borrow_mut();
        context.words = context.words.saturating_add(1);
        context.words_at = now;
        let strange = marked(&mut context.touched, said); // words of a page
        let mut over = marked(&mut context.over_sound, said); // words a song or a video may have said
        over |= handed.is_some_and(|handed| handed.rule.borrow().over_sound);
        (strange, over, context.reply.take()) // set by `go_on` for these words
    };
    let outcome = Rc::new(RefCell::new(None));
    let task = {
        let (into, phone, said, reply) = (Rc::clone(&outcome), Rc::clone(phone), said.to_owned(), reply.clone());
        phones::spawn(actions, "request", move |actions| async move {
            let asked = reply.is_some();
            match handle(&actions, &phone, said, strange, over, reply).await {
                // nobody asks what came of it
                Err(Stop::Failed(why)) if !asked => tracing::error!(target: LOG, "a request failed: {why}"),
                meant => *into.borrow_mut() = Some(meant),
            }
            Ok(())
        })
    };
    if let Err(cancelled) = spawn::wait(task.done()).await {
        if handover::withdrawn() {
            // he goes on with his sentence: the request ends here, whatever it was doing
            task.cancel();
            task.done().await;
        }
        return Err(cancelled.into());
    }
    if let Some(reply) = reply {
        let meant = match outcome.borrow_mut().take() {
            None | Some(Err(Stop::Cancelled)) => true,
            Some(meant) => meant?,
        };
        reply.meant.set(meant);
    }
    Ok(())
}

/// `_handle`: false when the words were not meant for Velody.
async fn handle(
    actions: &ActionsRef,
    phone: &PhoneRef,
    said: String,
    strange: bool,
    mut over: bool,
    mut reply: Option<Rc<Reply>>,
) -> Result<bool, Stop> {
    let core = core_of(actions);
    let patterns = &core.patterns.actions;
    let context = Rc::clone(&phone.borrow().context);
    let unheard = context.borrow_mut().unheard.take().is_some_and(|words| words == said); // typed or injected
    phone.borrow_mut().early_held = false; // from here on this request decides when the conversation resumes
    dev::forget_private(actions, phone);
    let touched = strange || reply.as_ref().is_some_and(|reply| reply.pressed);
    let handed = spawn::current();
    let replies = reply.as_ref().is_some_and(|reply| !reply.to.is_empty());
    let follows = handed.as_ref().and_then(|handed| handed.follows.clone()).filter(|_| !replies);
    // `words`: what the guards read; a question she has answered is no part of the order he adds to it
    let (mut text, mut words) = (said.clone(), said);
    if let Some(follows) = &follows {
        let all = follows.all_words();
        text = format!("{all} {text}");
        // what he goes on with is part of what is to be done
        if follows.rule.borrow().undone || !core.phrases.complete(&all).unwrap_or(false) {
            words.clone_from(&text);
        }
    }
    // A reply resubmitted by `asking::go_on` or assembled across turns did not come through the voice-only
    // draft path. It must not acquire either a draft or a connector by reaching this caller instead.
    if android_tasks::request(&phone.borrow(), &text).is_some() {
        return Ok(false);
    }
    // What is still being looked for and is asked again, impatiently or after a drop, is answered once.
    let asked = patterns.norm(&text)?;
    let working: Vec<TurnRef> = context.borrow().working.clone();
    for turn in &working {
        let turn = turn.borrow();
        if !turn.rule.answered && (asked == patterns.norm(&turn.rule.heard)? || asked == patterns.norm(&turn.rule.said)?) {
            return Ok(false);
        }
    }
    let (mut older, mut said_as) = (None, String::new());
    // Not before guests: a word that one of them sets right is no order of his, and is not kept for him.
    let guests = phone.borrow().has_guests();
    if follows.is_none() && !touched && !guests {
        let on = reply.as_ref().and_then(|reply| reply.on.clone());
        if let Some((turn, (mistaken, right, now_wanted))) = corrects(actions, phone, &text, on.as_ref()).await? {
            if android_tasks::request(&phone.borrow(), &now_wanted).is_some() {
                return Ok(false);
            }
            // A request of his own: that he corrects a word of it tells so, whatever could be heard meanwhile.
            older = Some((turn, mistaken, right));
            said_as = std::mem::replace(&mut text, now_wanted.clone());
            words = now_wanted;
            reply = None;
            over = false;
        }
    }
    let mut lines: Vec<(String, answer_rules::Line)> = {
        let phone = phone.borrow();
        let before = phone.transcript.get(..phone.transcript.len().saturating_sub(1)).unwrap_or_default();
        before.iter().map(|line| line.for_mind(&core.phrases)).collect()
    };
    if let Some((older, ..)) = &older
        && let Some(gone) = turns::without(patterns, &lines, &older.borrow().rule)?
    {
        lines.drain(gone);
    }
    let reply_to = reply.as_ref().map(|reply| reply.to.clone()).unwrap_or_default();
    let (no_answer, music) = {
        let phone = phone.borrow();
        // The gateway hands a reply to the one who asked. Words that come here while a question waits are no answer to it.
        (phone.question.is_some() && reply_to.is_empty(), phone.music_playing())
    };
    let heard = text::strip(&text).to_owned();
    let rule = answer_rules::Turn {
        ask: heard.clone(),
        sounded: (over || music) && reply_to.is_empty() && !touched && older.is_none(),
        reply_to,
        choices: reply.as_ref().map(|reply| reply.choices.clone()).unwrap_or_default(),
        at: core.clock.wall(),
        words: if touched { String::new() } else { words.clone() },
        turns: talk::merged(&lines),
        heard,
        touched,
        said: said_as,
        ..answer_rules::Turn::default()
    };
    let turn = Rc::new(RefCell::new(Turn {
        rule,
        strange,
        unheard,
        no_answer,
        follows,
        on: reply.as_ref().and_then(|reply| reply.on.clone()),
        task: spawn::this_task(),
        redoes: older.as_ref().map(|(older, ..)| Rc::clone(older)),
        ..Turn::default()
    }));
    if let Some((older, mistaken, right)) = older {
        tracing::info!(target: LOG, "a word of an earlier request is corrected");
        let phone = Rc::clone(phone);
        let taking =
            phones::spawn(actions, "taking back", move |actions| async move { take_back(&actions, &phone, older, mistaken, right).await });
        turn.borrow_mut().taking = Some(taking);
    }
    if phone.borrow().has_guests()
        && let Some(guests) = context.borrow().guests.clone()
    {
        guests.borrow_mut().stay(core.clock.mono());
        let lines: Vec<_> = {
            let phone = phone.borrow();
            let before = phone.transcript.get(..phone.transcript.len().saturating_sub(1)).unwrap_or_default();
            guests.borrow().heard(before).iter().map(|line| line.for_mind(&core.phrases)).collect()
        };
        turn.borrow_mut().rule.turns = talk::merged(&lines);
    }
    let device = phone.borrow().device.clone();
    let wanted = patterns.norm(&text)?;
    let prepared =
        actions.borrow().prepared.get(&device).is_some_and(|asks| asks.iter().any(|ask| patterns.norm(ask).is_ok_and(|ask| ask == wanted)));
    if prepared {
        let mut turn = turn.borrow_mut();
        "research".clone_into(&mut turn.rule.template);
        turn.rule.facts = vec![json!({"tool": "look_up", "args": {"question": text}})];
    }
    context.borrow_mut().working.push(Rc::clone(&turn));
    let speaks_to_people = {
        let turn = turn.borrow();
        !turn.rule.words.is_empty() && !turn.rule.sounded && speech_rules::likely(&core.patterns.speech, &turn.rule.words)?
    };
    if speaks_to_people {
        let speech = Speech::new(actions, phone, &words);
        turn.borrow_mut().talk = Some(speech);
        haru::hold_haru(phone).await?; // she would begin to answer him
    }
    let started = core.clock.mono();
    let answer = Answer::new(actions, phone, Rc::clone(&turn));
    let outcome = match mind::run(&answer).await {
        Ok(()) => Ok(()),
        Err(Unanswered::Mind(why)) => unanswered(actions, phone, &turn, &why).await,
        Err(Unanswered::Stop(Stop::Cancelled)) => {
            if handover::withdrawn()
                && let Some(handed) = &handed
            {
                let steps = turn.borrow().steps.clone();
                let said = |step: &&TurnRef| step.borrow().voice.as_ref().is_some_and(|voice| voice.said.get() > 0);
                let answered = i64::try_from(steps.iter().filter(said).count()).unwrap_or(i64::MAX);
                handed.rule.borrow_mut().undone = turn.borrow().rule.requests > answered;
                discard_voices(&steps);
            }
            Err(Stop::Cancelled)
        }
        Err(Unanswered::Stop(failed)) => Err(failed),
    };
    // `finally`
    context.borrow_mut().working.retain(|one| !Rc::ptr_eq(one, &turn));
    let (templates, tools) = {
        let turn = turn.borrow();
        let steps: Vec<_> = turn.steps.iter().map(|step| step.borrow()).collect();
        let templates: Vec<Value> = steps.iter().map(|step| Value::from(step.rule.template.as_str())).collect();
        let tools: Vec<Value> =
            steps.iter().flat_map(|step| step.rule.facts.iter().map(|fact| fact.get("tool").cloned().unwrap_or(Value::Null))).collect();
        (templates, tools)
    };
    // nothing of his calendar is kept, not even to do it again
    let diary = tools.iter().any(|tool| tool == "calendar");
    if !turn.borrow().rule.corrected && !handover::withdrawn() && !diary {
        let ended = core.clock.wall();
        turn.borrow_mut().ended = ended;
        let mut context = context.borrow_mut();
        context.turn.answered.retain(|old| ended - old.borrow().ended < CORRECTS_S);
        context.turn.answered.push(Rc::clone(&turn));
    }
    let (templates, tools) = (value::repr(&Value::Array(templates)), value::repr(&Value::Array(tools)));
    tracing::info!(target: LOG, "his words -> {templates} {tools} in {:.1}s", core.clock.mono() - started);
    outcome?;
    let turn = turn.borrow();
    Ok(turn.rule.template != "none" || touched)
}

fn discard_voices(steps: &[TurnRef]) {
    for step in steps {
        let voice = step.borrow().voice.clone();
        if let Some(voice) = voice {
            voice.discard();
        }
    }
}

/// No model has given an answer.
async fn unanswered(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, why: &str) -> Result<(), Stop> {
    tracing::warn!(target: LOG, "no answer to: {why}");
    let steps = turn.borrow().steps.clone();
    for step in &steps {
        let voice = step.borrow().voice.clone();
        if let Some(voice) = voice {
            voice.done().await?;
        }
    }
    sentence_over().await?;
    let (began, unheard) = {
        let turn = turn.borrow();
        (turn.rule.began, turn.unheard)
    };
    // else the conversation has heard it and answers
    if began || unheard || !live(phone) {
        phones::tell(actions, phone, NO_MODEL, true).await?;
    }
    Ok(())
}

// A word of a request was misheard, and he says the right one: the request is done again with it, and the older one is
// taken back.

/// The request of which `said` corrects a word, and what that comes to (`handover.amended`). `None` when there is none,
/// or when it cannot be taken back any more: then the mind reads his words like any others. `on`: the question on the
/// screen that they answer.
async fn corrects(
    actions: &ActionsRef,
    phone: &PhoneRef,
    said: &str,
    on: Option<&QuestionRef>,
) -> Result<Option<(TurnRef, Amended)>, Stop> {
    let core = core_of(actions);
    let pair = core
        .deps
        .memory
        .as_ref()
        .and_then(|memory| log::spared("what her memory knows of corrections", false, memory.detect_correction(said)).flatten());
    let olders: Vec<TurnRef> = {
        let context = Rc::clone(&phone.borrow().context);
        let context = context.borrow();
        context.turn.answered.iter().chain(&context.working).map(Rc::clone).collect()
    };
    for older in olders.into_iter().rev() {
        let fixed = {
            let turn = older.borrow();
            let late = turn.ended != 0.0 && core.clock.wall() - turn.ended > CORRECTS_S;
            if late || turn.rule.corrected || turn.rule.touched || !turn.rule.reply_to.is_empty() {
                continue;
            }
            let pair = pair.as_ref().map(|(mistaken, right)| (mistaken.as_str(), right.as_str()));
            let Some(fixed) = core.patterns.handover.amended(&core.phrases, said, &turn.rule.heard, pair)? else { continue };
            let kinds: Vec<String> = turn.steps.iter().map(|step| step.borrow().rule.template.clone()).collect();
            if !kinds.is_empty() && kinds.iter().all(|kind| kind == "none") {
                continue;
            }
            let redone = kinds.iter().all(|kind| REDONE.contains(&kind.as_str()));
            // by his words: the mind sometimes makes two of one
            let requests = core.patterns.actions.consent.requests_in(&turn.rule.heard);
            let requests = requests.map_err(|why| Stop::Failed(format!("a rule of consent failed: {why:?}").into()))?;
            if !redone || turn.ended != 0.0 && kinds.is_empty() || requests > 1 {
                return Ok(None);
            }
            if let Some(on) = on {
                let utterance = turn.utterance.borrow();
                if on.borrow().refused.is_some() || !utterance.asked.iter().any(|asked| asked.as_ptr() == Rc::as_ptr(on)) {
                    return Ok(None); // they are about what waits for his answer
                }
            }
            fixed
        };
        return Ok(changes_nothing(actions, &older).await?.then_some((older, fixed)));
    }
    Ok(None)
}

/// The job of one that was started.
async fn started(starting: &Starting) -> Result<JobRef, Stop> {
    let never = Cancel::new();
    let job = spawn::wait(starting.wait(&never)).await??;
    job.clone().ok_or_else(|| Stop::Failed("a job that could not be started".into()))
}

/// `starting.result()` of one that must be done.
fn result_of(starting: &Starting) -> Result<JobRef, Stop> {
    starting.get().and_then(Clone::clone).ok_or_else(|| Stop::Failed("a job that is not started".into()))
}

/// Whether no job of this request has wanted to change anything yet. What waits for his button keeps it.
async fn changes_nothing(actions: &ActionsRef, turn: &TurnRef) -> Result<bool, Stop> {
    let core = core_of(actions);
    let utterance = Rc::clone(&turn.borrow().utterance);
    let mut at: usize = 0;
    loop {
        let Some(starting) = utterance.borrow().given.get(at).map(Rc::clone) else { return Ok(true) };
        at = at.saturating_add(1);
        let job = started(&starting).await?;
        agent_jobs::look(&core, &job).await?;
        let (acts, id) = {
            let job = job.borrow();
            (!job.acts.is_empty(), job.id.clone())
        };
        if acts || actions.borrow().acted.contains(&id) {
            return Ok(false);
        }
    }
}

/// He has corrected `mistaken` in `older`: as soon as his sentence is over nothing more is said, shown or done for it,
/// and the word is remembered. Until then it does not begin to speak.
async fn take_back(actions: &ActionsRef, phone: &PhoneRef, older: TurnRef, mistaken: String, right: String) -> Result<(), Stop> {
    let core = core_of(actions);
    {
        let floor = phones::floor(phone);
        let _turn = if floor.locked() { None } else { Some(spawn::wait(floor.enter()).await?) };
        sentence_over().await?;
    }
    older.borrow_mut().rule.corrected = true;
    let utterance = Rc::clone(&older.borrow().utterance);
    let ids = utterance
        .borrow()
        .given
        .iter()
        .map(|starting| result_of(starting).map(|job| job.borrow().id.clone()))
        .collect::<Result<Vec<_>, _>>()?;
    actions.borrow_mut().replaced.extend(ids);
    let (steps, ended, task, moment) = {
        let older = older.borrow();
        (older.steps.clone(), older.ended, older.task.clone(), older.moment.clone())
    };
    discard_voices(&steps);
    if ended == 0.0
        && let Some(task) = task
    {
        task.cancel();
    }
    let context = Rc::clone(&phone.borrow().context);
    context.borrow_mut().turn.answered.retain(|old| !Rc::ptr_eq(old, &older));
    let preparing: Vec<_> = {
        let utterance = utterance.borrow();
        utterance.lessons.iter().filter(|(lesson, _)| lesson.borrow().preparing).map(|(_, task)| task.clone()).collect()
    };
    for task in preparing {
        task.cancel();
    }
    dev::live_offers(phone);
    let offered_again = context.borrow().offers.action.as_ref().is_some_and(|offer| {
        let asked = &utterance.borrow().asked;
        offer.borrow().again.as_ref().is_some_and(|again| asked.iter().any(|asked| asked.as_ptr() == Rc::as_ptr(again)))
    });
    if offered_again {
        context.borrow_mut().offers.action = None; // it is put to him again, with the right word
        let session = phones::phone(actions, phone);
        let waits = session.borrow().question.is_some();
        if waits {
            question::end_question(&session, None, None).await?;
        }
    }
    let device = phone.borrow().device.clone();
    let shared_screen = {
        let held = actions.borrow();
        held.shown
            .get(&device)
            .is_some_and(|shown| !shown.is_empty() && (*shown == moment || steps.iter().any(|step| step.borrow().moment == *shown)))
            && !held.songs_due.contains_key(&device)
    };
    if shared_screen {
        // two that are asked soon after each other would share the screen
        let stage = Rc::clone(&actions.borrow().stage);
        stage.clear(&device, false, false);
    }
    let given = !utterance.borrow().given.is_empty();
    if given && changes_nothing(actions, &older).await? {
        let mut at: usize = 0;
        loop {
            let Some(starting) = utterance.borrow().given.get(at).map(Rc::clone) else { break };
            at = at.saturating_add(1);
            agent_jobs::stop(&core, &result_of(&starting)?).await?;
        }
    }
    // from now on it is heard right; "오늘 말고 내일" was no mishearing
    if let Some(memory) = core.deps.memory.clone()
        && mistaken.chars().count() > 1
        && said_rules::alike(&mistaken, &right)
    {
        let now = core.clock.wall();
        spawn::wait(sys::blocking(move || memory.learn_correction(&mistaken, &right, now))).await???;
    }
    Ok(())
}

/// Whether the Omni conversation is live and must stay uninterrupted by background work.
fn live(phone: &PhoneRef) -> bool {
    let phone = phone.borrow();
    turns::live(turns::Talk { mode: phone.mode.as_str(), haru: phone.haru_open, quiet: phone.quiet() })
}

/// This was not for Velody; when it was only a part of what he said, another part may be.
async fn aside(phone: &PhoneRef, turn: &TurnRef) -> Result<(bool, String), Stop> {
    let unread = {
        let turn = turn.borrow();
        let said = if turn.rule.said.is_empty() { &turn.rule.heard } else { &turn.rule.said };
        (!turn.rule.part).then(|| said.clone())
    };
    if let Some(said) = unread {
        side_talk::reads(phone, &said, "none").await?;
    }
    Ok((true, String::new()))
}

/// The mind has chosen the template: whether the turn ends here, and why it is refused, if it is.
///
/// # Errors
/// What getting ready for it raises.
pub async fn begin(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef) -> Result<(bool, String), Stop> {
    let core = core_of(actions);
    let patterns = &core.patterns.actions;
    let ends = |why: &str| Ok((why.is_empty(), why.to_owned()));
    if dev::confides(actions, phone) {
        let mut turn = turn.borrow_mut();
        turn.rule.ask = turn.rule.heard.clone();
    }
    let template = turn.borrow().rule.template.clone();
    let template = template.as_str();
    if matches!(template, "none" | "chat") && phone.borrow().music_playing() {
        let words = patterns.norm(&core.phrases.without_call(&turn.borrow().rule.heard))?;
        if STOPS.contains(&words.as_str()) {
            sentence_over().await?;
            songs::stop_music(actions, phone).await?; // the silence is the answer
            return ends("");
        }
    }
    if template == "none" {
        let (pressed, heard) = {
            let turn = turn.borrow();
            (!turn.rule.reply_to.is_empty() && turn.rule.touched, turn.rule.heard.clone())
        };
        if pressed {
            return Ok((false, format!("보스가 \"{heard}\" 버튼을 눌러 대답했는데 답하지 않았다. 그 대답에 답한다")));
        }
        // Words the mind took for somebody else's that are a request to Velody all the same.
        let (alive, addressed, music) = (live(phone), haru::addressed(phone), phone.borrow().music_playing());
        if turns::asks_her(patterns, alive, &turn.borrow().rule, addressed, music).map_err(wrong)? {
            return Ok((false, format!("보스가 \"{heard}\"라고 부탁했는데 대답하지 않았다. 무엇을 하면 되는지 한 문장으로 묻는다")));
        }
        return aside(phone, turn).await;
    }
    // Lyrics do not switch the music off: words with such an order in them are his.
    let sounded = turn.borrow().rule.sounded;
    let overheard = sounded && !haru::addressed(phone) && !patterns.switches_off(&turn.borrow().rule.heard)?;
    turn.borrow_mut().rule.overheard = overheard;
    if overheard && matches!(template, "chat" | "recall" | "memory") {
        return aside(phone, turn).await; // the microphone hears lyrics too
    }
    let said = {
        let turn = turn.borrow();
        if turn.rule.said.is_empty() { turn.rule.heard.clone() } else { turn.rule.said.clone() }
    };
    if !side_talk::reads(phone, &said, template).await? {
        "none".clone_into(&mut turn.borrow_mut().rule.template);
        return ends("");
    }
    let undecided = {
        let turn = turn.borrow();
        // a no counts over a song, too: she says so, and what was not done can be asked for again
        let no = template == "reject"
            && turn.rule.sounded
            && !patterns
                .consent
                .agrees(&turn.rule.words, false)
                .map_err(|why| Stop::Failed(format!("a rule of consent failed: {why:?}").into()))?;
        (turn.no_answer && matches!(template, "approve" | "reject") && !no).then_some(turn.rule.overheard)
    };
    match undecided {
        Some(true) => return ends(""),
        Some(false) => {
            return ends(
                "질문이 화면에 떠 있는데, 이 말은 소리에 섞였거나 질문보다 먼저 시작돼서 대답으로 치지 않았다. 버튼을 눌러 달라고 한다",
            );
        }
        None => {}
    }
    let working: Vec<TurnRef> = phone.borrow().context.borrow().working.clone();
    let (task, ask) = {
        let turn = turn.borrow();
        (turn.task.clone(), patterns.norm(&turn.rule.ask)?)
    };
    for other in &working {
        let other = other.borrow();
        if other.task == task {
            continue;
        }
        for step in &other.steps {
            let step = step.borrow();
            if !step.rule.answered && step.rule.template == template && patterns.norm(&step.rule.ask)? == ask {
                return ends("");
            }
        }
    }
    let replaces = {
        let turn = turn.borrow();
        if turn.rule.corrected && !turns::ORDERS.contains(&template) {
            return ends("");
        }
        turn.instead > 0 && turn.instead <= turn.others.len() && turns::replaces(patterns, &turn.rule)
    };
    if replaces {
        sentence_over().await?;
        let older = {
            let turn = turn.borrow();
            turn.instead.checked_sub(1).and_then(|at| turn.others.get(at)).map(Rc::clone)
        };
        if let Some(older) = older {
            dev::drop_turn(&older);
        }
    }
    if PRIVATE.contains(&template) && phone.borrow().has_guests() {
        return ends(
            "여기 다른 사람들이 있고 그중 누가 한 말일 수 있다. 휴대폰 주인의 일과 부탁은 둘이 있을 때 하겠다고 공손하고 재치 있게 말한다",
        );
    }
    if turn.borrow().strange && !TOUCHABLE.contains(&template) {
        return ends("화면의 버튼만으로는 할 수 없는 일이다. 보스가 직접 말해야 한다.");
    }
    if template == "speech" {
        haru::hold_haru(phone).await?; // she would answer him, and it is they who are to hear her
        let talk = turn.borrow().talk.clone();
        let talk = talk.unwrap_or_else(|| {
            let turn = turn.borrow();
            let words = if turn.rule.words.is_empty() { &turn.rule.heard } else { &turn.rule.words };
            Speech::new(actions, phone, words)
        });
        turn.borrow_mut().talk = Some(talk);
        haru::close_haru(phone).await?; // she serves two talks at a time
        let talk = turn.borrow().talk.clone();
        if let Some(talk) = talk {
            phones::spawn(actions, "speaking to people", move |_| speaks(talk));
        }
    } else if !live(phone) && (template != "chat" || core.phrases.needs_checking(&turn.borrow().rule.heard)) {
        haru::hold_haru(phone).await?;
    }
    if template != "chat" {
        return Ok((false, String::new()));
    }
    let unheard = turn.borrow().unheard;
    let waits = || !phone.borrow().held && !unheard;
    let tapped = waits() && phone.borrow().mode == Mode::Tap;
    if tapped && !speak::haru_answers(phone).await? {
        haru::hold_haru(phone).await?; // he has tapped and said something: he is not left without a reply
    } else if waits() && !phone.borrow().haru_open {
        haru::hold_haru(phone).await?; // no conversation is running to answer it: the mind answers instead of silence
    } else if waits() {
        sentence_over().await?;
        let ask = turn.borrow().rule.ask.clone();
        phones::show(actions, phone, &ask, ShowWhat { optional: true, ..ShowWhat::default() });
        return ends(""); // small talk stays with the conversation, which has heard it and answers
    }
    Ok((false, String::new()))
}

fn song_name(track: &Song) -> Result<String, Stop> {
    let track = track.borrow();
    let title = track.get("title").and_then(Value::as_str).ok_or_else(|| Stop::Failed("a track without title".into()))?;
    Ok(rules::songs::song_name(title, track.get("artist").and_then(Value::as_str)))
}

/// What is known without looking anything up: name and value, in the order the mind reads them.
///
/// # Errors
/// When it cannot be gathered.
pub async fn on_hand(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef) -> Result<Vec<(String, String)>, Stop> {
    let context = Rc::clone(&phone.borrow().context);
    let named = |name: &str, value: String| (name.to_owned(), value);
    if phone.borrow().has_guests() {
        let guests = context.borrow().guests.clone();
        let who = guests.map(|guests| guests.borrow().for_mind()).unwrap_or_default();
        return Ok(vec![named("People are here", who), named("Waiting for him", "nothing".to_owned())]);
    }
    let core = core_of(actions);
    let mut about = String::new();
    if let Some(memory) = core.deps.memory.clone() {
        let card = spawn::wait(sys::blocking(move || memory.card_context(500, true))).await?;
        let card = card.map_err(|why| why.to_string()).and_then(|card| card.map_err(|why| why.to_string()));
        about = log::spared("her memory of him", false, card).unwrap_or_default();
    }
    if let Some(place) = phones::location(actions, phone) {
        // he often asks for it, and it takes up to a second
        log::spared("the weather, looked at ahead", false, sky(actions, &place, "").map_err(phones::why));
    }
    let diary = actions.borrow().diary.clone();
    if reads_diary(actions)
        && let Some(diary) = diary
    {
        phones::spawn(actions, "diary warmed", move |_| async move {
            diary.warm().await;
            Ok(())
        });
    }
    let redoes = turn.borrow().redoes.clone();
    let read = {
        let context = context.borrow();
        // what was found under the misheard name
        let mistaken = redoes.as_ref().is_some_and(|older| context.research_at == older.borrow().rule.at);
        if mistaken { String::new() } else { context.research.chars().take(1200).collect() }
    };
    let others: Vec<TurnRef> = {
        let context = context.borrow();
        let other = |one: &&TurnRef| {
            !Rc::ptr_eq(one, turn) && !redoes.as_ref().is_some_and(|older| Rc::ptr_eq(one, older)) && !one.borrow().rule.answered
        };
        context.working.iter().filter(other).map(Rc::clone).collect()
    };
    {
        let mut turn = turn.borrow_mut();
        turn.rule.read = read;
        turn.others = others;
    }
    let (now_playing, playlist) = {
        let context = context.borrow();
        (context.now_playing.clone(), context.playlist.clone())
    };
    let mut playing = String::new();
    if let (Some(now), Some(playlist)) = (&now_playing, &playlist) {
        let playlist = playlist.borrow();
        let is_now = |track: &&Song| track.borrow().get("id").and_then(Value::as_str) == Some(now);
        if let Some(track) = playlist.tracks.iter().find(is_now) {
            playing = song_name(track)?;
        }
    }
    if playing.is_empty()
        && let Some(now) = &now_playing
    {
        let held = actions.borrow();
        let episode = held.state.get("episode").filter(|episode| value::truthy(episode));
        if let Some(episode) = episode.filter(|episode| episode.get("id").and_then(Value::as_str) == Some(now)) {
            playing = format!("팟캐스트 {}", value::str(episode.get("title").unwrap_or(&Value::Null)));
        }
    }
    dev::live_offers(phone);
    let mut waiting = waiting_offers(phone, redoes.as_ref())?;
    spawn::wait(core.clock.sleep(0.0)).await?; // `to_thread`: the others run first
    let device = phone.borrow().device.clone();
    let jobs = jobs_in_view(actions, turn, &device)?;
    for job in &turn.borrow().queued {
        if job.get("s").is_some_and(|state| state == "ask") {
            let title = value::str(job.get("title").unwrap_or(&Value::Null));
            waiting.push(format!("{title}: use the screen buttons; words do not approve this job."));
        }
    }
    let place = place(actions, phone)?;
    let music = if phone.borrow().music_playing() {
        format!("playing {playing}. Its lyrics may be heard among his words. What is no request is none. {SONG_SCREEN}")
    } else {
        match dev::last_songs(phone).first() {
            Some(last) => format!("{} was playing until just now.", song_name(last)?),
            None => String::new(),
        }
    };
    let booked = dev::booked_in_view(actions, turn);
    let (changes, lessons, had) = {
        let held = actions.borrow();
        let changes: String = held
            .changes
            .iter()
            .take(CHANGES_IN_VIEW)
            .map(|task| {
                let request: String = task.request.chars().take(100).collect();
                format!("\n- \"{request}\" {}", change_state(&task.stage))
            })
            .collect();
        let preparing = held.lessons.iter().map(|lesson| lesson.borrow()).filter(|lesson| lesson.preparing);
        let lessons = preparing.map(|lesson| lesson.ask.clone()).collect::<Vec<_>>().join(", ");
        (changes, lessons, lessons_had(&held.state)?)
    };
    let way = navigation::about(actions, &device);
    let (read, requests) = {
        let turn = turn.borrow();
        let requests = turn.others.iter().enumerate().map(|(at, other)| format!("{}. {}", at.saturating_add(1), other.borrow().rule.ask));
        (turn.rule.read.clone(), requests.collect::<Vec<_>>().join(" "))
    };
    let waiting = if waiting.is_empty() { "nothing".to_owned() } else { waiting.join("\n") };
    let mut known = vec![
        named("Where he is", place),
        named("Music", music),
        named("Handed over", jobs),
        named("Booked for later", booked),
        named("Changes of 벨로디", changes),
        named("What you know about him", about),
        named("Last facts found", read),
        named("Lessons being prepared", lessons),
    ];
    if !way.is_empty() {
        known.push(named("On the way (live navigation)", way));
    }
    known.extend([named("Lessons he has had", had), named("Requests in progress", requests), named("Waiting for him", waiting)]);
    Ok(known)
}

/// What waits for his word, as the mind reads it.
fn waiting_offers(phone: &PhoneRef, redoes: Option<&TurnRef>) -> Result<Vec<String>, Stop> {
    let context = Rc::clone(&phone.borrow().context);
    let context = context.borrow();
    let mut waiting = Vec::new();
    if let Some(offer) = &context.offers.action {
        let offer = offer.borrow();
        let offered_again = redoes.is_some_and(|older| {
            let asked = &older.borrow().utterance;
            offer.again.as_ref().is_some_and(|again| asked.borrow().asked.iter().any(|asked| asked.as_ptr() == Rc::as_ptr(again)))
        });
        if !offered_again {
            let question = offer.question.as_deref().ok_or_else(|| Stop::Failed("an offer without its question".into()))?;
            let buttons = offer.buttons.iter().map(|button| button.label.as_str()).collect::<Vec<_>>().join(", ");
            waiting.push(format!("pending: \"{question}\" buttons: {buttons}"));
            for (at, track) in offer.tracks.iter().enumerate() {
                waiting.push(format!("  {}. {}", at.saturating_add(1), song_name(track)?));
            }
        }
    }
    if let Some(offer) = &context.offers.dev {
        let offer = offer.borrow();
        let request: String = offer.request.chars().take(120).collect();
        let old = if offer.old { " (waiting since an earlier day)" } else { "" };
        waiting.push(format!("dev: whether to apply a change made to 벨로디 or send it back. His request: {request}{old}"));
    }
    if context.offers.update.is_some() {
        waiting.push("update: whether to install the new version of the app".to_owned());
    }
    Ok(waiting)
}

/// `CHANGE_STATES.get(stage, stage)`
fn change_state(stage: &str) -> &str {
    match stage {
        "asked" => "어디에 넣을지 물어 둔 말",
        "queued" => "앞 작업을 기다리는 중",
        "implementing" => "만드는 중",
        "reviewing" => "검토하는 중",
        "applying" => "적용하는 중",
        "awaiting_approval" => "보스의 결정을 기다림",
        "failed" => "막혔고 보스가 정할 일",
        other => other,
    }
}

fn lessons_had(state: &Map<String, Value>) -> Result<String, Stop> {
    let lessons = state.get("lessons").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let latest = lessons.get(lessons.len().saturating_sub(SHOWN_LESSONS)..).unwrap_or_default();
    let mut had = String::new();
    for (at, old) in latest.iter().enumerate() {
        let field = |name: &str| old.get(name).map(value::str).ok_or_else(|| Stop::Failed("a lesson that is not whole".into()));
        let (title, ask, day) = (field("title")?, field("ask")?, field("day")?);
        had.push_str(&format!("\n{}. {title}: {ask} ({day})", at.saturating_add(1)));
    }
    Ok(had)
}

/// What the agent is at and what it has done lately, so that he is told at once when he asks.
fn jobs_in_view(actions: &ActionsRef, turn: &TurnRef, device: &str) -> Result<String, Stop> {
    let core = core_of(actions);
    let mut gone = actions.borrow().replaced.clone();
    let redoes = turn.borrow().redoes.clone();
    if let Some(older) = redoes {
        let utterance = Rc::clone(&older.borrow().utterance);
        for starting in &utterance.borrow().given {
            gone.insert(result_of(starting)?.borrow().id.clone());
        }
    }
    let gone: BTreeSet<&str> = gone.iter().map(String::as_str).collect();
    let recent = agent_jobs::recent(&core);
    let now = core.clock.wall();
    let jobs: Vec<rules::Job> = recent.iter().map(|job| seen(&core, job, now)).collect();
    let doing = |wanted: &rules::Job| {
        let job = recent.iter().find(|job| job.borrow().id == wanted.id);
        job.map(|job| agent_jobs::doing(&core, job)).unwrap_or_default()
    };
    let (mut lines, shown) = turns::jobs_in_view(&core.patterns.actions, &jobs, &gone, now, doing).map_err(wrong)?;
    let queue = actions.borrow().queue.clone();
    let mut queued: Vec<Map<String, Value>> = Vec::new();
    if let Some(queue) = queue {
        queued = queue.jobs();
        if !device.is_empty() {
            queued.retain(|job| job.get("device").is_some_and(|of| of == device));
            // an order just admitted is one row, not two
            let kinds: Vec<Option<Value>> = queued.iter().map(|job| job.get("kind").cloned()).collect();
            queued.extend(queue.pending(device).into_iter().filter(|row| !kinds.contains(&row.get("kind").cloned())));
            queued.extend(queue.unseen(device));
        }
    }
    for (at, job) in queued.iter().enumerate() {
        let field = |name: &str| job.get(name).map(value::str).ok_or_else(|| Stop::Failed("a row of the queue that is not whole".into()));
        let n = shown.len().saturating_add(at).saturating_add(1);
        lines.push_str(&format!("\n{n}. \"{}\" {}", field("title")?, field("state")?));
    }
    let mut turn = turn.borrow_mut();
    turn.jobs = shown.iter().filter_map(|&at| recent.get(at).map(Rc::clone)).collect();
    turn.queued = queued;
    Ok(lines)
}

/// A job as the rules of the view read it. What it has read is asked only where they look at it.
fn seen(core: &Rc<Core>, job: &JobRef, now: f64) -> rules::Job {
    let old = {
        let job: &Job = &job.borrow();
        job.state != "working" && now - job.ended >= PRIVATE_S
    };
    let read = if old { agent_jobs::read(core, job) } else { Vec::new() };
    let job = job.borrow();
    rules::Job {
        id: job.id.clone(),
        state: job.state.clone(),
        order: job.order.clone(),
        waits: job.waits.clone(),
        launched: job.launched,
        private: job.private,
        at: job.at,
        ended: job.ended,
        read,
        result: job.result.clone(),
    }
}

/// `where[name]`, which `round` wants a number: Python raises on anything else.
fn number(place: &Map<String, Value>, name: &str) -> Result<Coordinate, Stop> {
    match place.get(name) {
        Some(Value::Number(at)) => {
            Ok(at.as_i64().map_or_else(|| Coordinate::Float(at.as_f64().unwrap_or_default()), |whole| Coordinate::Integer(whole.into())))
        }
        _ => Err(Stop::Failed(format!("a place without {name}").into())),
    }
}

/// `round(at, digits)` as a key.
fn rounded(at: Coordinate, digits: i64) -> String {
    let at = match at {
        Coordinate::Float(at) => at,
        Coordinate::Integer(at) => num::float_of(&at.to_string()).unwrap_or_default(),
    };
    // adding zero makes -0.0 the same key as 0.0, as in a Python dict
    num::float_str(num::round_to(at, digits).unwrap_or(at) + 0.0)
}

/// The name of the boss's place; looked up beside the talk, so the first question may come before it.
fn place(actions: &ActionsRef, phone: &PhoneRef) -> Result<String, Stop> {
    let Some(fix) = phones::location(actions, phone) else { return Ok(String::new()) };
    let (lat, lon) = (number(&fix, "lat")?, number(&fix, "lon")?);
    let key = format!("{},{}", rounded(lat, 3), rounded(lon, 3));
    let context = Rc::clone(&phone.borrow().context);
    if let Some((known, name)) = &context.borrow().turn.place
        && *known == key
    {
        return Ok(name.clone());
    }
    context.borrow_mut().turn.place = Some((key.clone(), String::new()));
    let (core, phone) = (core_of(actions), Rc::clone(phone));
    phones::spawn(actions, "place named", move |_| async move {
        let name = core.places.place_name(lat, lon).await?.unwrap_or_default();
        let context = Rc::clone(&phone.borrow().context);
        context.borrow_mut().turn.place = Some((key, name));
        Ok(())
    });
    Ok(String::new())
}

/// The mind has written who is there. Returns when she speaks: from then on it counts as work, and the talk is not
/// given back in between.
///
/// # Errors
/// What beginning to speak raises.
pub async fn speak_to(_actions: &ActionsRef, _phone: &PhoneRef, turn: &TurnRef) -> Result<(), Stop> {
    let (talk, audience) = {
        let turn = turn.borrow();
        let talk = turn.talk.clone().ok_or_else(|| Stop::Failed("no speech to give".into()))?;
        let recent = turn.rule.turns.get(turn.rule.turns.len().saturating_sub(TURNS_BEFORE)..).unwrap_or_default();
        let before = recent.iter().filter(|(who, _)| who == "user").map(|(_, line)| line.text.as_str()).collect::<Vec<_>>().join(" ");
        let words = if turn.rule.words.is_empty() { &turn.rule.heard } else { &turn.rule.words };
        (talk, Audience::of(&turn.speech, words, &before))
    };
    talk.to(audience);
    spawn::wait(talk.began.cancelled()).await?;
    turn.borrow_mut().talk = None;
    Ok(())
}

/// She speaks to the people who are with him, as soon as his sentence is over; the mind may still be writing who they
/// are.
async fn speaks(talk: Rc<Speech>) -> Result<(), Stop> {
    let ready = async {
        talk.ready().await?;
        sentence_over().await
    }
    .await;
    if matches!(ready, Err(Stop::Cancelled)) {
        talk.abandon().await?; // he goes on with it
    }
    ready?;
    talk.run().await
}

/// Returns when nobody but the boss hears her: news of his work waits for that.
///
/// # Errors
/// When the wait cannot go on.
pub async fn alone(actions: &ActionsRef, phone: &PhoneRef) -> Result<(), Stop> {
    let clock = core_of(actions).clock.clone();
    while phones::phone(actions, phone).borrow().has_guests() {
        spawn::wait(clock.sleep(1.0)).await?;
    }
    Ok(())
}

/// One of the facts the mind asked for. Whatever goes wrong is a fact too: she says so instead of guessing. He may not
/// have finished his sentence: what a tool changes or draws waits for that (`sentence_over`, `Turn::draws`).
///
/// # Errors
/// When he goes on with his sentence.
pub async fn find(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, fact: &Map<String, Value>) -> Result<Map<String, Value>, Stop> {
    let tool = fact.get("tool");
    let none = Map::new();
    let args = fact.get("args").and_then(Value::as_object).unwrap_or(&none);
    let guests = phone.borrow().has_guests();
    if guests && matches!(tool.and_then(Value::as_str), Some("tabs" | "memory" | "archive" | "calendar")) {
        return Ok(failed("다른 사람들이 있는 데서는 보스의 일을 말하지 않는다"));
    }
    let name = value::str(tool.unwrap_or(&Value::Null));
    // boxed: what a tool waits for is large, and every answer would carry it
    let found = match name.as_str() {
        "weather" => Box::pin(find_weather(actions, phone, turn, args)).await,
        "calendar" => Box::pin(find_schedule(actions, phone, turn, args)).await,
        "look_up" => Box::pin(look_ups::find_out(actions, phone, turn, args)).await,
        "tabs" => Box::pin(look_ups::find_tabs(actions, phone, turn, args)).await,
        "songs" => Box::pin(look_ups::find_songs(actions, phone, turn, args)).await,
        "memory" => Box::pin(look_ups::find_memories(actions, phone, turn, args)).await,
        "archive" => Box::pin(look_ups::find_archive(actions, phone, turn, args)).await,
        _ => return Ok(failed("그런 자료는 없다")),
    };
    match found {
        Err(Stop::Failed(why)) => {
            tracing::error!(target: LOG, "{name} failed: {why}");
            Ok(failed("지금은 알아내지 못했다"))
        }
        found => found,
    }
}

/// A forecast as the mind and the screen read it.
type Facts = Map<String, Value>;

/// What of the forecast answers `when`: the facts for the voice, and those for the screen.
fn forecast(facts: &Map<String, Value>, when: Option<&Value>, today: Date) -> Result<(Facts, Facts), Stop> {
    let when = match when.filter(|when| value::truthy(when)) {
        None => None,
        Some(Value::String(when)) => Some(when.as_str()),
        Some(_) => return Err(Stop::Failed("a time that is no text".into())),
    };
    let days = facts.get("days").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let mut asked: Vec<usize> =
        weather::day_offsets(when, today).into_iter().filter_map(|day| usize::try_from(day).ok()).filter(|&day| day < days.len()).collect();
    if asked.is_empty() {
        asked.push(0);
    }
    let chosen = asked.iter().map(|&day| days.get(day).cloned()).collect::<Option<Vec<_>>>();
    let chosen = chosen.ok_or_else(|| Stop::Failed("a forecast without days".into()))?;
    // the voice has no use for the rows by the hour
    let rows = facts.get("by_hour").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let hours: Vec<Value> = if asked.contains(&0) {
        rows.iter().take(25).cloned().collect()
    } else {
        let of_a_day = |hour: &&Value| {
            let date = hour.get("time").and_then(Value::as_str).map(|time| text::slice_chars(time, None, Some(10)));
            chosen.iter().any(|day| day.get("date").and_then(Value::as_str) == date.as_deref())
        };
        rows.iter().filter(of_a_day).cloned().collect()
    };
    let names: Vec<Value> = chosen.iter().map(|day| day.get("day").cloned().unwrap_or(Value::Null)).collect();
    let mut drawn = facts.clone();
    drawn.insert("by_hour".to_owned(), Value::Array(hours));
    drawn.insert("asked_days".to_owned(), Value::Array(names));
    let mut told = facts.clone();
    told.shift_remove("by_hour");
    told.insert("days".to_owned(), Value::Array(chosen));
    Ok((told, drawn))
}

/// What is to be drawn of a fact once his sentence is over: `data` beside the request, as it reads then.
fn draw_later(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, of: fn(&Turn) -> &str, data: Map<String, Value>, private: bool) {
    let (actions, phone, asked) = (Rc::clone(actions), Rc::clone(phone), Rc::downgrade(turn));
    turn.borrow_mut().draws.push(Box::new(move || {
        let ask = asked.upgrade().map(|turn| of(&turn.borrow()).to_owned()).unwrap_or_default();
        phones::show(&actions, &phone, &ask, ShowWhat { data: Some(data), private, ..ShowWhat::default() })
    }));
}

async fn find_weather(
    actions: &ActionsRef,
    phone: &PhoneRef,
    turn: &TurnRef,
    args: &Map<String, Value>,
) -> Result<Map<String, Value>, Stop> {
    let mut named = value::str_or(args.get("place"), "");
    if !named.is_empty() && dev::confides(actions, phone) {
        let turn = turn.borrow();
        let lines = turn.rule.turns.iter().filter(|(who, _)| who == "user").map(|(_, line)| line.text.as_str());
        let his = std::iter::once(turn.rule.heard.as_str()).chain(lines).collect::<Vec<_>>().join(" ");
        if !his.contains(&named) {
            named.clear();
        }
    }
    let core = core_of(actions);
    let town = if named.is_empty() { None } else { spawn::wait(Box::pin(core.places.find_place(&named))).await?? };
    let place = match town {
        Some(town) => Some(Map::from_iter([("lat".to_owned(), json!(town.lat)), ("lon".to_owned(), json!(town.lon))])),
        None if named.is_empty() => phones::location(actions, phone),
        None => None,
    };
    let looked_up = |turn: &TurnRef| Map::from_iter([("question".to_owned(), Value::from(turn.borrow().rule.ask.as_str()))]);
    let Some(place) = place else { return look_ups::find_out(actions, phone, turn, &looked_up(turn)).await };
    let sky = sky(actions, &place, &named)?;
    let never = Cancel::new();
    let facts = match spawn::wait(sky.wait(&never)).await?? {
        Ok(facts) => facts,
        Err(why) if why.is_weather() => {
            tracing::warn!(target: LOG, "weather failed: {why}");
            return look_ups::find_out(actions, phone, turn, &looked_up(turn)).await;
        }
        Err(why) => return Err(Stop::Failed(why.to_string().into())),
    };
    let today =
        DateTime::from_timestamp(core.clock.wall()).map_err(|why| Stop::Failed(format!("the time cannot be told: {why:?}").into()))?.date();
    let (told, drawn) = forecast(facts, args.get("when"), today)?;
    let data = Map::from_iter([("weather".to_owned(), Value::Object(drawn))]);
    draw_later(actions, phone, turn, |turn| &turn.rule.ask, data, false);
    Ok(told)
}

/// Whether there is a company calendar of his that she reads herself. Every other calendar is the agent's (`means`).
#[must_use]
pub fn reads_diary(actions: &ActionsRef) -> bool {
    let (diary, core) = {
        let actions = actions.borrow();
        (actions.diary.clone(), Rc::clone(&actions.core))
    };
    diary.is_some_and(|diary| {
        log::spared("whether his calendar is there", false, diary.there()).unwrap_or(false) && phones::reads_company(&core)
    })
}

/// What stands in his company calendar. He has allowed all of it to be told and drawn. It goes no further than what
/// stands in his files: from here on only his own words go to the web, and nothing of it is kept or recorded.
async fn find_schedule(
    actions: &ActionsRef,
    phone: &PhoneRef,
    turn: &TurnRef,
    args: &Map<String, Value>,
) -> Result<Map<String, Value>, Stop> {
    let diary = actions.borrow().diary.clone();
    let Some(diary) = diary.filter(|_| reads_diary(actions)) else { return Ok(failed("회사 일정을 읽을 수 없다")) };
    let core = core_of(actions);
    if core.patterns.actions.of_google(&turn.borrow().rule.heard)? {
        return Ok(failed(
            "이것은 회사 일정이다. 구글 일정은 여기 없고 에이전트가 허락을 받아 읽는다. '구글 일정 찾아봐'라고 다시 말해 달라고 한다",
        ));
    }
    let when = value::str_or(args.get("when"), "");
    let found = match spawn::wait(diary.look(Some(&when))).await? {
        Ok(found) => found,
        Err(why) => return why.unread().map(|why| failed(&why)).ok_or_else(|| Stop::Failed(why.into())),
    };
    if found.days.iter().any(|day| !day.events.is_empty()) {
        // what it shuts stays shut for an hour, so it is not done for half a sentence, and it is done before the mind
        // sees any of it
        sentence_over().await?;
        let now = core.clock.wall();
        phone.borrow().context.borrow_mut().files_until = Some(now + PRIVATE_S);
        if let Some(memory) = &core.deps.memory {
            memory.hush(PRIVATE_S, now);
        }
    }
    let Value::Object(found) = serde_json::to_value(&found)? else {
        return Err(Stop::Failed("a calendar that cannot be written".into()));
    };
    // The mind may have his mail before its eyes: what is drawn are his words and the calendar's.
    let data = Map::from_iter([("schedule".to_owned(), Value::Object(found.clone()))]);
    draw_later(actions, phone, turn, |turn| &turn.rule.heard, data, true);
    Ok(found)
}

/// The weather there, as it was at most [`SKY_S`] ago.
fn sky(actions: &ActionsRef, place: &Map<String, Value>, named: &str) -> Result<Sky, Stop> {
    let (lat, lon) = (number(place, "lat")?, number(place, "lon")?);
    let key = (rounded(lat, 2), rounded(lon, 2), named.to_owned());
    let core = core_of(actions);
    let now = core.clock.mono();
    let sky = {
        let mut held = actions.borrow_mut();
        held.turn.skies.retain(|_, (at, sky)| now - *at < SKY_S && !matches!(sky.get(), Some(Err(_))));
        if let Some((_, sky)) = held.turn.skies.get(&key) {
            return Ok(Rc::clone(sky));
        }
        let sky = Sky::default();
        held.turn.skies.insert(key, (now, Rc::clone(&sky)));
        sky
    };
    let into = Rc::clone(&sky);
    let named = (!named.is_empty()).then(|| named.to_owned());
    phones::spawn(actions, "weather asked", move |_| async move {
        let looked = core.places.look(lat, lon, named.as_deref()).await;
        into.set(looked.and_then(|facts| match serde_json::to_value(&facts) {
            Ok(Value::Object(facts)) => Ok(facts),
            _ => Err(PlacesError::Unreadable),
        }));
        Ok(())
    });
    Ok(sky)
}

/// Says once that she prepares an explanation, and how long that takes, if there is a stage to prepare it on, as soon
/// as his sentence is over.
pub fn announce(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef, sentence: &str) {
    let stage = Rc::clone(&actions.borrow().stage);
    if !stage.connected() || turn.borrow().announced {
        return;
    }
    turn.borrow_mut().announced = true;
    let (phone, words) = (Rc::clone(phone), format!("{sentence} {LASTS} {BUSY}"));
    phones::spawn(actions, "announced", move |actions| async move {
        sentence_over().await?;
        phones::tell(&actions, &phone, &words, true).await?;
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Map<String, Value> {
        let day = |day: &str, date: &str| json!({"day": day, "date": date});
        let hours = |date: &str| (0..24).map(|at| json!({"time": format!("{date}T{at:02}:00")})).collect::<Vec<_>>();
        let rows: Vec<Value> = [hours("2026-12-29"), hours("2026-12-30")].concat();
        let facts = json!({
            "place": "서초",
            "days": [day("오늘", "2026-12-29"), day("내일", "2026-12-30")],
            "by_hour": rows,
            "source": "Open-Meteo",
        });
        facts.as_object().cloned().expect("an object")
    }

    #[test]
    fn the_days_he_asks_for_are_told_and_their_hours_drawn() {
        let today = Date::fromisoformat("2026-12-29").expect("a date");
        let (told, drawn) = forecast(&facts(), Some(&json!("내일")), today).expect("a forecast");
        assert_eq!(told.keys().collect::<Vec<_>>(), ["place", "days", "source"]);
        assert_eq!(told["days"], json!([{"day": "내일", "date": "2026-12-30"}]));
        assert_eq!(drawn.keys().collect::<Vec<_>>(), ["place", "days", "by_hour", "source", "asked_days"]);
        assert_eq!(drawn["asked_days"], json!(["내일"]));
        let hours = drawn["by_hour"].as_array().expect("rows");
        assert_eq!((hours.len(), &hours[0]["time"]), (24, &json!("2026-12-30T00:00")));
        // beyond the forecast: today, and the hours from now on
        let (told, drawn) = forecast(&facts(), Some(&json!("모레")), today).expect("a forecast");
        assert_eq!(told["days"], json!([{"day": "오늘", "date": "2026-12-29"}]));
        assert_eq!(drawn["by_hour"].as_array().map(Vec::len), Some(25));
        assert!(forecast(&facts(), Some(&json!(3)), today).is_err());
    }

    #[test]
    fn words_that_wait_under_a_name_are_taken_once() {
        let mut touched = vec!["켜".to_owned(), "켜".to_owned()];
        assert!(marked(&mut touched, "켜"));
        assert_eq!(touched.len(), 1);
        assert!(!marked(&mut touched, "꺼"));
    }

    #[test]
    fn places_that_python_would_hold_as_one_have_one_key() {
        assert_eq!(rounded(Coordinate::Integer(37), 2), rounded(Coordinate::Float(37.001), 2));
        assert_eq!(rounded(Coordinate::Float(-0.001), 2), rounded(Coordinate::Float(0.0), 2));
        assert_ne!(rounded(Coordinate::Float(37.0), 3), rounded(Coordinate::Float(37.001), 3));
    }
}
