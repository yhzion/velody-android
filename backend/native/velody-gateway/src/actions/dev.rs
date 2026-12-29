//! G17, changes of the app as he decides them (`actions.py`: the `_dev` methods and the rest of the class that no
//! other slice names; `coordinator.py`). Needs G12, `dev::loop` (G23) and `dev::merge` (G24).
//!
//! A `DevLoop` call is awaited bare: Python runs it in a thread that no cancel ends.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::future::ready;
use std::rc::{Rc, Weak};

use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use velody_logic::actions::changes::{self, Change, DEV_NEWS};
use velody_logic::actions::{offers, songs, turns as turn_rules, words};
use velody_logic::coordinator::{self, Route};
use velody_logic::dev_loop::{self, PullRequest};
use velody_logic::py::date::{Date, DateTime};
use velody_logic::py::text;
use velody_serve::{Stop, Task, Turnstile};

use crate::actions::{Actions, ActionsRef, InLine, Tell, asking, check, phones, queue, turn as turns};
use crate::answer::{Deed, Question, QuestionRef, TurnRef, mind};
use crate::deps::Later;
use crate::dev::{DevLoop, DevTask};
use crate::device::{Offer, Song};
use crate::gateway::Core;
use crate::passed::{About, JobRef, Quiet, ShowWhat};
use crate::phone::{Answer, Button, PhoneRef, Role};
use crate::shared::{APP_NEWS, APPLY, LATE_S, NO_MODEL};
use crate::spawn::{self, Tasks};
use crate::stage_link::StageLink;
use crate::{agent_jobs, log, side_talk};

const LOG: &str = "velody.actions";
/// Between two looks at the changes of the app that are under way.
const WATCH_S: f64 = 15.0;
/// Between two rounds of the coordinator.
const ROUND_S: f64 = 120.0;
const ONE_SENTENCE: &str = "한 문장만.";

// The buttons of the questions about a change (`APPLY` and the rest): label and answer.
const APPLY_BUTTON: (&str, &str) = ("바로 적용", APPLY);
const SEND_BACK: (&str, &str) = ("돌려보내기", "이 변경을 돌려보내기");
const KEEP: (&str, &str) = ("그대로 두기", "이 변경을 그대로 두기");
const RETRY: (&str, &str) = ("다시 시도", "이 변경의 적용을 다시 시도하기");
const CANCEL: (&str, &str) = ("적용 취소", "이 변경의 적용을 취소하기");
const JOIN: (&str, &str) = ("더하기", "하던 작업에 더하기");
const APART: (&str, &str) = ("따로 하기", "따로 새로 하기");
const DROP: (&str, &str) = ("하지 않기", "이 일은 하지 않기");

/// Of `Actions`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct State {
    pub watch: Option<Task>,
    /// Told, or waiting for the phone to be back.
    pub announced: HashSet<(String, String)>,
    /// He hears of these right now.
    pub telling: HashSet<String>,
    /// What he has agreed to, and the changes that are closed with it.
    pub applying: HashMap<String, Vec<String>>,
    /// One new wish at a time is sorted into the list of changes.
    pub order: Turnstile,
    /// The undecided ones that have been compared with each other.
    pub twinned: HashSet<String>,
}

fn core_of(actions: &ActionsRef) -> Rc<Core> {
    Rc::clone(&actions.borrow().core)
}

fn background(actions: &ActionsRef) -> Rc<Tasks> {
    Rc::clone(&actions.borrow().background)
}

fn stage_of(actions: &ActionsRef) -> Rc<StageLink> {
    Rc::clone(&actions.borrow().stage)
}

fn device_of(phone: &PhoneRef) -> String {
    phone.borrow().device.clone()
}

fn failed(why: impl Into<String>) -> Stop {
    Stop::Failed(why.into().into())
}

fn devloop(actions: &ActionsRef) -> Result<Rc<DevLoop>, Stop> {
    actions.borrow().devloop.clone().ok_or_else(|| failed("there is no development loop"))
}

fn save(actions: &ActionsRef) -> Result<(), Stop> {
    let held = actions.borrow();
    phones::save_state(&held, &held.state).map_err(|why| failed(format!("state.json was not written: {why}")))
}

fn now(core: &Core) -> Result<DateTime, Stop> {
    DateTime::from_timestamp(core.clock.wall()).map_err(|why| failed(format!("the time cannot be told: {why:?}")))
}

/// Whether news that comes by itself makes no sound now.
fn night(core: &Core) -> bool {
    now(core).is_ok_and(|now| words::night(now.hour()))
}

/// `text[:most]`
fn first(said: &str, most: usize) -> String {
    said.chars().take(most).collect()
}

fn spoken(core: &Core, said: &str) -> String {
    core.phrases.spoken(said)
}

/// Goes on without what failed, but not without what was cancelled.
fn spared<T>(what: &str, done: Result<T, Stop>) -> Result<Option<T>, Stop> {
    match done {
        Err(Stop::Cancelled) => Err(Stop::Cancelled),
        Ok(done) => Ok(Some(done)),
        Err(Stop::Failed(why)) => Ok(log::spared(what, false, Err(why))),
    }
}

/// Logs what failed and goes on; a cancel goes on up.
fn went_on(what: &str, done: Result<(), Stop>) -> Result<(), Stop> {
    match done {
        Err(Stop::Failed(why)) => {
            tracing::error!(target: LOG, "{what}: {why}");
            Ok(())
        }
        other => other,
    }
}

/// Whether she has told him a moment ago what stands in his mail or a calendar, or what a job has found in his files.
#[must_use]
pub fn confides(actions: &ActionsRef, phone: &PhoneRef) -> bool {
    let core = core_of(actions);
    let at = core.clock.wall();
    let (private, files) = {
        let phone = phone.borrow();
        let context = phone.context.borrow();
        (context.private_until.unwrap_or(0.0), context.files_until.unwrap_or(0.0))
    };
    turn_rules::confides_mail(at, private)
        || at < files
        || agent_jobs::recent(&core).iter().any(|job| {
            let in_view = {
                let job = job.borrow();
                turn_rules::still_in_view(&job.state, job.ended, at)
            };
            in_view && holds_his(actions, job)
        })
}

/// Whether what a job says may hold something of his.
#[must_use]
pub fn holds_his(actions: &ActionsRef, job: &JobRef) -> bool {
    turn_rules::holds_his(&agent_jobs::read(&core_of(actions), job))
}

/// Whether a job that goes on with `job` must be one that reads his mail or calendar.
#[must_use]
pub fn about_his(actions: &ActionsRef, job: &JobRef) -> bool {
    let private = job.borrow().private;
    private || turn_rules::about_his(false, &agent_jobs::wanted(&core_of(actions), job))
}

/// When that time is over, what she has said in it goes.
pub fn forget_private(actions: &ActionsRef, phone: &PhoneRef) {
    let marked = {
        let phone = phone.borrow();
        let context = phone.context.borrow();
        context.private_until.is_some() || context.files_until.is_some()
    };
    if !marked || confides(actions, phone) {
        return;
    }
    let mut phone = phone.borrow_mut();
    phone.transcript.retain(|line| line.role == Role::User);
    let mut context = phone.context.borrow_mut();
    context.private_until = None;
    context.files_until = None;
    context.research.clear();
    context.private_last = false;
}

/// From here on `turn` is the request for music that counts.
pub fn supersede(phone: &PhoneRef, turn: &TurnRef) {
    let number = {
        let phone = phone.borrow();
        let mut context = phone.context.borrow_mut();
        context.music_request = turn_rules::supersede(Some(context.music_request));
        context.music_request
    };
    turn.borrow_mut().rule.request = number;
}

/// He has left: nothing he only wanted to hear or see is worth going on with.
pub fn drop_unfinished(_actions: &ActionsRef, phone: &PhoneRef) {
    let working = phone.borrow().context.borrow().working.clone();
    for turn in &working {
        drop_turn(turn);
    }
}

/// An answer that is not wanted any more (`Actions.drop`); an order is never taken back this way.
pub fn drop_turn(turn: &TurnRef) {
    let dropped = {
        let mut turn = turn.borrow_mut();
        let template = |step: &TurnRef| velody_logic::answer::Turn { template: step.borrow().rule.template.clone(), ..Default::default() };
        let steps = turn.steps.iter().map(template).collect();
        turn.rule.steps = steps;
        let dropped = turn_rules::drop_turn(&mut turn.rule);
        turn.rule.steps = Vec::new();
        dropped
    };
    let turn = turn.borrow();
    for step in dropped.silence.iter().filter_map(|&at| turn.steps.get(at)) {
        let voice = step.borrow().voice.clone();
        if let Some(voice) = voice {
            voice.discard();
        }
    }
    if dropped.cancel
        && let Some(task) = &turn.task
    {
        task.cancel();
    }
}

/// The last thing found, for what he asks next.
pub fn keep(phone: &PhoneRef, turn: &TurnRef, found: &str, private: bool) {
    let at = turn.borrow().rule.at;
    let phone = phone.borrow();
    let mut context = phone.context.borrow_mut();
    if turn_rules::keeps(at, context.research_at) {
        found.clone_into(&mut context.research);
        context.research_at = at;
        context.private_last = private;
    }
}

/// Whether the mind's word on what he wants of the player is to be followed.
#[must_use]
pub fn meant(phone: &PhoneRef, turn: &TurnRef, raw: &Value) -> bool {
    let core = Rc::clone(&phone.borrow().core);
    let turn = turn.borrow();
    match songs::meant(&core.patterns.actions, &turn.rule, raw) {
        Ok(songs::Meant::Yes) => true,
        Ok(songs::Meant::NotHers) => {
            let said = if turn.rule.said.is_empty() { &turn.rule.heard } else { &turn.rule.said };
            let _noted = side_talk::judged(phone, said, "none");
            false
        }
        Ok(songs::Meant::AsTheEarSays { words, does }) => side_talk::judged(phone, words, does),
        Err(why) => {
            tracing::error!(target: LOG, "a rule of the songs failed: {why:?}");
            false // nothing is done on what cannot be read
        }
    }
}

/// The names of his tabs; it asks the observer, so it takes a while.
///
/// # Errors
/// What asking raises.
pub async fn tab_names(actions: &ActionsRef) -> Result<Vec<String>, Stop> {
    let observer = actions.borrow().observer.clone();
    let Some(observer) = observer else { return Ok(Vec::new()) };
    let lines = observer.tab_brief(200).await?;
    let core = core_of(actions);
    lines
        .iter()
        .map(|line| songs::tab_name(&core.patterns.actions, line))
        .collect::<Result<_, _>>()
        .map_err(|why| failed(format!("a rule of the songs failed: {why:?}")))
}

/// Which button of `question` his words name.
#[must_use]
pub fn picked(actions: &ActionsRef, question: &Question, words: &str) -> Option<usize> {
    let waiting = check::waiting_of(question);
    let nth = offers::choice(&core_of(actions).patterns.actions, &waiting, words)?;
    usize::try_from(nth).ok()
}

/// Takes the offers that have expired out of the phone's context; what is left in `offers` may be agreed to.
pub fn live_offers(phone: &PhoneRef) {
    let phone = phone.borrow();
    let at = phone.core.clock.wall();
    let mut context = phone.context.borrow_mut();
    let offers = &mut context.offers;
    for (kind, offer) in [("action", &mut offers.action), ("update", &mut offers.update), ("dev", &mut offers.dev)] {
        // every kind here is one the rule knows
        if offer.as_ref().is_some_and(|offer| matches!(offers::expired(kind, offer.borrow().at, at), Ok(true))) {
            *offer = None;
        }
    }
}

/// What he has booked, as the mind numbers it; notes the numbering in `turn`.
#[must_use]
pub fn booked_in_view(actions: &ActionsRef, turn: &TurnRef) -> String {
    let entries = actions
        .borrow()
        .state
        .get("booked")
        .and_then(Value::as_array)
        .map_or_else(|| Ok(Vec::new()), |entries| entries.iter().map(turn_rules::Entry::deserialize).collect::<Result<Vec<_>, _>>());
    let lines = entries.map_err(|why| failed(format!("what is booked cannot be read: {why}"))).and_then(|entries| {
        turn.borrow_mut().booked = entries.iter().map(|entry| entry.id.clone()).collect();
        let at = now(&core_of(actions))?;
        turn_rules::booked_in_view(&entries, at).map_err(|why| failed(format!("what is booked cannot be said: {why:?}")))
    });
    lines.unwrap_or_else(|why| {
        tracing::error!(target: LOG, "{why:?}");
        String::new()
    })
}

/// The song that plays or has just ended, and those that follow it.
#[must_use]
pub fn last_songs(phone: &PhoneRef) -> Vec<Song> {
    let phone = phone.borrow();
    let at = phone.core.clock.wall();
    let context = phone.context.borrow();
    let Some(playlist) = &context.playlist else { return Vec::new() };
    let playlist = playlist.borrow();
    let tracks: Vec<_> = playlist.tracks.iter().map(|track| track.borrow()).collect();
    let ids: Vec<Option<&str>> = tracks.iter().map(|track| track.get("id").and_then(Value::as_str)).collect();
    match songs::last_song(&ids, context.now_playing.as_deref(), context.played_at, at) {
        Ok(Some(playing)) => playlist.tracks.iter().skip(playing).chain(&playlist.coming).map(Rc::clone).collect(),
        Ok(None) => Vec::new(),
        Err(why) => {
            tracing::error!(target: LOG, "a song of the playlist without an id: {why:?}");
            Vec::new()
        }
    }
}

/// What "again" plays, or nothing when his words are about another one.
#[must_use]
pub fn once_more(actions: &ActionsRef, phone: &PhoneRef, turn: &TurnRef) -> Vec<Song> {
    let another = songs::another_one(&core_of(actions).patterns.actions, &turn.borrow().rule.heard);
    if another.unwrap_or(true) { Vec::new() } else { last_songs(phone) }
}

/// Where in `changes` those stand that wait for his decision, the oldest first.
fn places(actions: &Actions) -> Vec<usize> {
    let applying = &actions.dev.applying;
    let closing: HashSet<&str> = applying.values().flatten().map(String::as_str).collect();
    let changes: Vec<Change<'_>> = actions
        .changes
        .iter()
        .map(|task| Change { id: &task.id, stage: &task.stage, unsure: task.unsure(), issue: task.issue_number, twins: &task.twins })
        .collect();
    changes::heads(&changes, |id| applying.contains_key(id), |id| closing.contains(id))
}

/// The changes of the app that wait for his decision, as they are now.
fn heads(actions: &ActionsRef) -> Vec<DevTask> {
    let actions = actions.borrow();
    places(&actions).into_iter().filter_map(|at| actions.changes.get(at).cloned()).collect()
}

/// Whether the change `id` is one of them.
fn waits_for_him(actions: &ActionsRef, id: &str) -> bool {
    let actions = actions.borrow();
    places(&actions).iter().any(|&at| actions.changes.get(at).is_some_and(|task| task.id == id))
}

fn worked_on(task: &&DevTask) -> bool {
    changes::worked_on(&task.stage).is_some()
}

/// The changes that are worked on.
fn work(actions: &ActionsRef) -> Vec<DevTask> {
    actions.borrow().changes.iter().filter(worked_on).cloned().collect()
}

/// What he is to decide, the oldest first: the ids of the changes.
#[must_use]
pub fn decisions(actions: &ActionsRef) -> Vec<String> {
    let actions = actions.borrow();
    places(&actions).into_iter().filter_map(|at| actions.changes.get(at).map(|task| task.id.clone())).collect()
}

/// How many changes of the app wait for him and how many are worked on, as pills.
#[must_use]
pub fn change_pills(actions: &ActionsRef) -> Vec<Value> {
    let actions = actions.borrow();
    changes::pills(places(&actions).len(), actions.changes.iter().filter(worked_on).count())
}

/// A change as the rules of the coordinator show it.
fn shown(task: &DevTask) -> coordinator::Task {
    coordinator::Task {
        id: task.id.clone(),
        stage: task.stage.clone(),
        request: task.request.clone(),
        waiting: task.waiting.clone(),
        summary: Some(task.summary.clone()),
        after: task.after.clone(),
        left: task.left.clone(),
        unaccounted: task.unaccounted,
        unsure: task.unsure(),
        unchecked: task.unchecked,
        error: task.error.clone(),
        twins: task.twins.clone(),
        ..coordinator::Task::default()
    }
}

/// `coordinator.line`
fn line(core: &Core, task: &DevTask) -> Result<String, Stop> {
    coordinator::line(&core.phrases, &shown(task)).map_err(|why| failed(format!("a change cannot be said: {why:?}")))
}

/// Where new words of his go: to a task that is there, or to one of their own (`coordinator.route`).
async fn route(actions: &ActionsRef, order: &str, tasks: &[DevTask]) -> Result<Route, Stop> {
    if tasks.is_empty() {
        return Ok(Route::New { after: String::new() });
    }
    let tasks: Vec<coordinator::Task> = tasks.iter().map(shown).collect();
    let found = phones::think_json(actions, &coordinator::route_prompt(order, &tasks), 200).await?;
    Ok(coordinator::routed(&found, &tasks))
}

/// The wish goes to the change it belongs to, or he is asked, or a new one is made (`_start_dev`).
///
/// # Errors
/// What the loop raises.
pub async fn start_dev(actions: &ActionsRef, phone: &PhoneRef, order: &str) -> Result<(), Stop> {
    let one_at_a_time = actions.borrow().dev.order.clone();
    let _turn = spawn::wait(one_at_a_time.enter()).await?;
    refresh_changes(actions).await?;
    let tasks: Vec<DevTask> = {
        let actions = actions.borrow();
        let open = |task: &&DevTask| !actions.dev.applying.contains_key(&task.id) && !["asked", "applying"].contains(&task.stage.as_str());
        actions.changes.iter().filter(open).cloned().collect()
    };
    let route = match route(actions, order, &tasks).await {
        Ok(route) => route,
        Err(Stop::Failed(why)) => {
            tracing::error!(target: LOG, "a wish is made a change of its own: {why}");
            Route::New { after: String::new() }
        }
        Err(Stop::Cancelled) => return Err(Stop::Cancelled),
    };
    match route {
        Route::Join(id) => join_dev(actions, phone, &id, order).await,
        Route::Ask(id) => {
            let task = tasks.iter().find(|task| task.id == id).ok_or_else(|| failed("the task to ask about is not there"))?;
            ask_join(actions, &device_of(phone), task, order).await
        }
        Route::New { after } => new_dev(actions, phone, order, &after).await,
    }
}

async fn new_dev(actions: &ActionsRef, phone: &PhoneRef, order: &str, after: &str) -> Result<(), Stop> {
    let prompt = format!("Write a concise English GitHub issue title (max 70 chars) for this Korean request. Title only.\n\n{order}");
    let thought = spared("a title of its own for the change", phones::think(actions, &prompt, 60).await)?;
    let title = thought.map_or_else(|| order.to_owned(), |thought| first(text::strip_of(&thought, "\""), 80));
    let task = devloop(actions)?.start(order, Some(&title), after).await?;
    let device = device_of(phone);
    if task.stage == "failed" {
        announce(actions, &device, task);
    } else {
        watch_dev(actions);
        if task.stage == "queued" {
            let facts = json!({"state": "같은 곳을 고치는 앞 작업이 끝나면 시작한다"});
            tell_change(actions, &device, order, facts, "앞의 작업이 끝나면 시작할게요.", None);
        }
    }
    refresh_changes(actions).await
}

async fn join_dev(actions: &ActionsRef, phone: &PhoneRef, task_id: &str, order: &str) -> Result<(), Stop> {
    let agreed = actions.borrow().dev.applying.contains_key(task_id);
    let task = if agreed { None } else { devloop(actions)?.follow_up(task_id, order).await? };
    let Some(task) = task else {
        return new_dev(actions, phone, order, task_id).await; // he has agreed to that one, or it is settled: this comes after it
    };
    forget_dev(actions, &task.id)?;
    refresh_changes(actions).await?;
    let device = device_of(phone);
    if task.stage == "failed" {
        announce(actions, &device, task);
        return Ok(());
    }
    watch_dev(actions);
    let request = first(&spoken(&core_of(actions), &task.request), 80);
    let facts = json!({"state": "하던 같은 작업에 더했다. 새 작업을 따로 만들지 않았다", "task": request});
    tell_change(actions, &device, order, facts, "하던 작업에 더했어요.", None);
    Ok(())
}

/// The news of a change that is the reply to what he has just said.
fn announce(actions: &ActionsRef, device: &str, task: DevTask) {
    let (at_work, device) = (Rc::clone(actions), device.to_owned());
    background(actions).spawn("change announced", move |_| async move { announce_dev(&at_work, &device, task, true).await });
}

fn queue_all(actions: &ActionsRef) {
    let devices: Vec<String> = actions.borrow().phones.keys().cloned().collect();
    queue::queue(actions, &devices);
}

fn button((label, answer): (&str, &str)) -> Button {
    Button { label: label.to_owned(), answer: answer.to_owned() }
}

fn deed<F, Done>(does: F) -> Deed
where
    F: Fn(PhoneRef, Option<Answer>) -> Done + 'static,
    Done: Future<Output = Result<(), Stop>> + 'static,
{
    Rc::new(move |phone, proof| {
        let done = does(phone, proof);
        Box::pin(async move {
            done.await?;
            Ok(true)
        })
    })
}

/// A question of the code's own about the change `told`.
fn asks(text: String, buttons: &[(&str, &str)], pressed: Vec<Deed>, kind: &str, told: String) -> Question {
    let buttons = buttons.iter().copied().map(button).collect();
    let mut question = Question::new(text, buttons, pressed.into_iter().map(Some).collect());
    kind.clone_into(&mut question.kind);
    question.told = told;
    question
}

fn shared(question: Question) -> QuestionRef {
    Rc::new(RefCell::new(question))
}

/// What settles a question when it is its turn.
fn put_in_line(actions: &ActionsRef, question: QuestionRef) -> InLine {
    let (actions, asked) = (Rc::clone(actions), Rc::clone(&question));
    (Some(question), Box::new(move |phone, shown| Box::pin(async move { asking::ask(&actions, &phone, &shown, None, asked, None).await })))
}

/// Asks where a wish belongs. The question is on record until it is answered: what she asks aloud also waits among his
/// decisions.
async fn ask_join(actions: &ActionsRef, device: &str, task: &DevTask, order: &str) -> Result<(), Stop> {
    let asked = devloop(actions)?.ask(order, &task.id).await?;
    refresh_changes(actions).await?;
    queue_all(actions);
    let named = first(&spoken(&core_of(actions), &task.request), 40);
    let place = |to: &'static str| {
        let (actions, asked): (_, Rc<str>) = (Rc::clone(actions), asked.id.as_str().into());
        deed(move |phone, _| {
            let (actions, asked) = (Rc::clone(&actions), Rc::clone(&asked));
            async move { place_dev(&actions, &phone, &asked, to).await }
        })
    };
    let (join, apart, leave) = (place("join"), place("apart"), place("drop"));
    let text = format!("'{named}' 작업에 더할까요?");
    let mut question = asks(text, &[JOIN, APART, DROP], vec![Rc::clone(&join), apart, leave], "build", named);
    question.does = Some(join);
    // A no in words may mean "apart" or "leave it": nothing is begun on it, and nothing lost.
    let (at_work, to, about): (_, Rc<str>, Rc<str>) = (Rc::clone(actions), device.into(), order.into());
    question.refused = Some(Rc::new(move || {
        let facts =
            json!({"state": "하던 작업에 더하지 않았고 새로 시작하지도 않았다. 따로 할지 하지 않을지 고르도록 결정할 것에 남겨 두었다"});
        tell_change(&at_work, &to, &about, facts, "결정할 것에 남겨 두었어요.", None);
        Box::pin(ready(Ok(())))
    }));
    let question = shared(question);
    let at_work = Rc::clone(actions);
    let news: Tell = Rc::new(move |phone| {
        let (actions, question) = (Rc::clone(&at_work), Rc::clone(&question));
        Box::pin(async move {
            turns::alone(&actions, &phone).await?;
            asking::in_line(&actions, &phone, vec![put_in_line(&actions, question)], false).await
        })
    });
    deliver_beside(actions, device, news);
    Ok(())
}

fn deliver_beside(actions: &ActionsRef, device: &str, news: Tell) {
    let (at_work, device) = (Rc::clone(actions), device.to_owned());
    background(actions).spawn("news of a change", move |_| async move { phones::deliver(&at_work, &device, news, LATE_S).await });
}

/// His answer to where a wish belongs: to "join" the change it was asked about, "apart" from it, or to "drop" it.
async fn place_dev(actions: &ActionsRef, phone: &PhoneRef, asked_id: &str, to: &str) -> Result<(), Stop> {
    let asked = devloop(actions)?.take(asked_id).await?;
    if let Some(asked) = asked.filter(|_| to != "drop") {
        let (at_work, phone, join) = (Rc::clone(actions), Rc::clone(phone), to == "join");
        background(actions).spawn("wish placed", move |_| async move {
            if join {
                join_dev(&at_work, &phone, &asked.after, &asked.request).await
            } else {
                new_dev(&at_work, &phone, &asked.request, "").await
            }
        });
    }
    refresh_changes(actions).await?;
    queue_all(actions);
    Ok(())
}

/// News that can be handed on again: `deliver` knows what it holds by its identity, so what `tell` gets to hand on is
/// the news itself.
fn retold(tell: impl Fn(Tell, PhoneRef) -> Later<Result<(), Stop>> + 'static) -> Tell {
    type News = dyn Fn(PhoneRef) -> Later<Result<(), Stop>>;
    let own: Rc<OnceCell<Weak<News>>> = Rc::default();
    let me = Rc::clone(&own);
    let news: Tell = Rc::new(move |phone| match me.get().and_then(Weak::upgrade) {
        Some(news) => tell(news, phone),
        None => Box::pin(ready(Ok(()))), // whoever calls it holds it
    });
    own.get_or_init(|| Rc::downgrade(&news));
    news
}

/// A change of which he is told in passing.
struct Told {
    about: String,
    facts: Value,
    plain: &'static str,
    /// The change, when this is no reply to him: by night only its card is laid.
    by_itself: Option<DevTask>,
}

/// Said when he is alone, which may take an hour: nobody waits for it.
fn tell_change(actions: &ActionsRef, device: &str, about: &str, facts: Value, plain: &'static str, by_itself: Option<DevTask>) {
    let change = Rc::new(Told { about: about.to_owned(), facts, plain, by_itself });
    let (at_work, to): (_, Rc<str>) = (Rc::clone(actions), device.into());
    let news = retold(move |news, phone| {
        let (actions, to, change) = (Rc::clone(&at_work), Rc::clone(&to), Rc::clone(&change));
        Box::pin(async move {
            let at_work = Rc::clone(&actions);
            let settle: InLine =
                (None, Box::new(move |phone, _| Box::pin(async move { told_change(&at_work, &phone, &to, &change, news).await })));
            asking::in_line(&actions, &phone, vec![settle], false).await
        })
    });
    deliver_beside(actions, device, news);
}

async fn told_change(actions: &ActionsRef, phone: &PhoneRef, device: &str, change: &Told, news: Tell) -> Result<bool, Stop> {
    turns::alone(actions, phone).await?;
    let core = core_of(actions);
    let by_itself = change.by_itself.is_some();
    let quiet: Quiet = {
        let core = Rc::clone(&core);
        Rc::new(move || by_itself && night(&core))
    };
    let mut told = false;
    if !quiet() {
        let mut about = About::new(change.about.clone(), change.facts.clone());
        "한 문장만. 묻지 않는다.".clone_into(&mut about.note);
        change.plain.clone_into(&mut about.plain);
        about.keep = false;
        about.quiet = Some(Rc::clone(&quiet));
        told = mind::tell_about(actions, phone, about).await?;
    }
    if !told {
        match &change.by_itself {
            Some(task) if quiet() => lay_news(actions, phone, task, None).await?,
            _ => phones::deliver(actions, device, news, LATE_S).await?,
        }
    }
    Ok(false)
}

/// A change that is worked on again is news again when it is done, and nothing asked about it stands.
fn forget_dev(actions: &ActionsRef, task_id: &str) -> Result<(), Stop> {
    let changed = {
        let mut actions = actions.borrow_mut();
        actions.dev.announced.retain(|(told, _)| told != task_id);
        changes::forget_told(&mut actions.state, task_id)
    };
    if changed {
        save(actions)?;
    }
    let phones: Vec<PhoneRef> = actions.borrow().phones.values().map(Rc::clone).collect();
    for phone in phones {
        live_offers(&phone);
        let phone = phone.borrow();
        let mut context = phone.context.borrow_mut();
        if context.offers.dev.as_ref().is_some_and(|offer| offer.borrow().task_id == task_id) {
            context.offers.dev = None;
        }
    }
    Ok(())
}

/// Looks anew which changes are not over.
///
/// # Errors
/// What the loop raises.
pub async fn refresh_changes(actions: &ActionsRef) -> Result<(), Stop> {
    let loops = devloop(actions)?;
    let prs = actions.borrow().prs.clone();
    let open = loops.open_tasks(&prs).await?;
    actions.borrow_mut().changes = open;
    Ok(())
}

/// The card of what is worked on (`_show_work`).
pub fn show_work(actions: &ActionsRef, device: &str) {
    let work = work(actions);
    let stage = stage_of(actions);
    if work.is_empty() {
        actions.borrow_mut().work_open.remove(device);
        stage.card_away(device, "dev-work");
        return;
    }
    let there = actions.borrow().phones.get(device).is_some_and(|phone| !phone.borrow().closed);
    if !there {
        return;
    }
    let core = core_of(actions);
    let lines: Result<Vec<String>, Stop> = work
        .iter()
        .map(|task| {
            let state = changes::worked_on(&task.stage).unwrap_or_default();
            Ok(format!("{state} · {}", text::split(&line(&core, task)?).join(" ")))
        })
        .collect();
    match lines {
        Ok(lines) => stage.card(
            device,
            &json!({"id": "dev-work", "at": core.clock.wall(), "kind": "repair", "title": format!("App tasks: {}", work.len()), "text": lines.join("\n"), "asked": true}),
        ),
        Err(why) => tracing::error!(target: LOG, "the card of the work: {why:?}"),
    }
}

/// The card of all that he has to decide, a line each: a touch goes on to that one. What is the only one stands there
/// whole at once.
pub fn show_decisions(actions: &ActionsRef, device: &str) {
    let heads = heads(actions);
    if heads.len() < 2 {
        for task in &heads {
            show_decision(actions, device, task);
        }
        return;
    }
    let core = core_of(actions);
    let rows: Result<Vec<Value>, Stop> = heads
        .iter()
        .map(|task| {
            let does = if task.stage == "asked" { "dev_next" } else { "dev_ask" };
            Ok(json!({"label": line(&core, task)?, "do": does, "value": task.id}))
        })
        .collect();
    match rows {
        Ok(rows) => stage_of(actions).card(
            device,
            &json!({"id": "dev-inbox", "at": core.clock.wall(), "kind": "repair", "title": format!("Decisions: {}", heads.len()), "text": "", "asked": true, "rows": true, "buttons": rows}),
        ),
        Err(why) => tracing::error!(target: LOG, "the card of the decisions: {why:?}"),
    }
}

/// Why its pull request cannot be applied as it is, or nothing (`devloop.broken`); `ignoring` whether it can be merged.
fn broken(actions: &ActionsRef, task: &DevTask, ignoring: bool) -> Result<String, Stop> {
    let actions = actions.borrow();
    let Some(pr) = task.pr_number.and_then(|number| actions.prs.get(&number)) else { return Ok(String::new()) };
    let mut pr = PullRequest::deserialize(pr).map_err(|why| failed(format!("a pull request cannot be read: {why}")))?;
    if ignoring {
        pr.mergeable = Value::Null;
    }
    Ok(dev_loop::broken(&pr))
}

/// One of the decisions, whole.
fn show_decision(actions: &ActionsRef, device: &str, task: &DevTask) {
    let many = places(&actions.borrow()).len() > 1;
    let why = if task.unsure() { Ok(String::new()) } else { broken(actions, task, false) };
    let why = why.unwrap_or_else(|stop| {
        tracing::error!(target: LOG, "the card of a decision: {stop:?}");
        String::new()
    });
    let to = |(label, _): (&str, &str), does: &str| json!({"label": label, "do": does, "value": task.id});
    let mut buttons = if task.stage == "asked" {
        vec![to(JOIN, "dev_join"), to(APART, "dev_apart"), to(DROP, "dev_drop")]
    } else {
        vec![json!({"label": "결정하기", "do": "dev_ask", "value": task.id})]
    };
    if many {
        buttons.push(json!({"label": "전체 보기", "do": "dev_list", "value": "0"}));
    }
    let all: Vec<coordinator::Task> = actions.borrow().changes.iter().map(shown).collect();
    let text = coordinator::card_text(&shown(task), &all, &why);
    let at = core_of(actions).clock.wall();
    stage_of(actions).card(
        device,
        &json!({"id": "dev-inbox", "at": at, "kind": "repair", "title": "Decisions", "text": text, "asked": true, "buttons": buttons}),
    );
}

/// Why the pull request of `task` cannot be applied, after what needs no implementer has been done about it; empty when it
/// is fit.
async fn unfit(actions: &ActionsRef, task: &DevTask) -> Result<String, Stop> {
    let mut why = broken(actions, task, false)?;
    if why.is_empty() {
        return Ok(why);
    }
    let (outcome, _) = devloop(actions)?.refresh(task).await?;
    if outcome == "current" {
        // main is in it, so GitHub was asked before that; what its checks say still holds
        why = broken(actions, task, true)?;
    }
    if outcome == "done" || why.is_empty() {
        // known again after the next look; its checks have only begun, and applying it waits for them
        if let Some(number) = task.pr_number {
            actions.borrow_mut().prs.insert(number, Map::new());
        }
        return Ok(String::new());
    }
    Ok(why)
}

/// A button of the card of what waits. It only brings the question with its own buttons: nothing is applied by this.
///
/// # Errors
/// What asking raises.
pub async fn decide_waiting(actions: &ActionsRef, phone: &PhoneRef, what: &str, value: &str) -> Result<bool, Stop> {
    if let "dev_join" | "dev_apart" | "dev_drop" = what {
        place_dev(actions, phone, value, what.strip_prefix("dev_").unwrap_or_default()).await?;
        return Ok(true);
    }
    refresh_changes(actions).await?;
    let device = device_of(phone);
    let task = heads(actions).into_iter().find(|task| task.id == value);
    let mut task = match task {
        Some(task) if !["dev_list", "dev_next"].contains(&what) => task,
        // what has been settled meanwhile brings what is left
        task => {
            match task {
                Some(task) if what == "dev_next" => show_decision(actions, &device, &task),
                _ => show_decisions(actions, &device),
            }
            queue::queue(actions, std::slice::from_ref(&device));
            return Ok(true);
        }
    };
    let (core, stage) = (core_of(actions), stage_of(actions));
    // Bringing main into it takes seconds, and so does waiting for her turn to speak: he sees meanwhile that his press
    // has been taken.
    let asking = json!({"id": "dev-asking", "at": core.clock.wall(), "kind": "note", "title": "적용할지 여쭐 준비를 하고 있어요", "text": line(&core, &task)?, "asked": true});
    stage.card(&device, &asking);
    let unsure = task.unsure(); // nothing is done with it that would touch its pull request
    let why = if unsure { String::new() } else { unfit(actions, &task).await? };
    if !why.is_empty() {
        if let Some(sent) = devloop(actions)?.repair(&task, &why).await? {
            forget_dev(actions, &task.id)?;
            watch_dev(actions);
            if sent.stage == "failed" {
                announce_dev(actions, &device, sent, true).await?;
            } else {
                let facts = json!({"state": format!("{why}. 다시 손보고 있고 끝나면 적용할지 묻는다")});
                tell_change(actions, &device, &task.request, facts, "다시 손보고 나서 여쭐게요.", None);
            }
            stage.card_away(&device, "dev-asking");
            return Ok(true);
        }
    } else if task.stage == "failed" && !unsure {
        let Some(reopened) = devloop(actions)?.reopen(&task.id).await? else {
            stage.card_away(&device, "dev-asking");
            return Ok(true);
        };
        task = reopened;
        forget_dev(actions, &task.id)?;
    }
    actions.borrow_mut().dev.announced.insert((task.id.clone(), task.stage.clone()));
    record_told(actions, &device, &task, false)?; // the question below tells him
    let question = if unsure {
        unsure_question(actions, &task)
    } else if !why.is_empty() {
        unfit_question(actions, &task)
    } else {
        dev_question(actions, &task)
    };
    let offered = why.is_empty() && !unsure;
    let task = Rc::new(task);
    let at_work = Rc::clone(actions);
    let news: Tell = Rc::new(move |phone| {
        let (actions, task, question) = (Rc::clone(&at_work), Rc::clone(&task), Rc::clone(&question));
        Box::pin(async move {
            turns::alone(&actions, &phone).await?;
            let (at_work, asked) = (Rc::clone(&actions), Rc::clone(&question));
            let settle: InLine = (
                Some(question),
                Box::new(move |phone, shown| {
                    Box::pin(async move {
                        stage_of(&at_work).card_away(&device_of(&phone), "dev-asking");
                        refresh_changes(&at_work).await?;
                        if !waits_for_him(&at_work, &task.id) {
                            return Ok(false); // he has decided it in the meantime
                        }
                        if offered {
                            let text = asked.borrow().text.clone();
                            asking::offer(&at_work, &phone, "dev", offer_about(&task, Some(text), Rc::clone(&asked)));
                        }
                        asking::ask(&at_work, &phone, &shown, None, asked, None).await
                    })
                }),
            );
            asking::in_line(&actions, &phone, vec![settle], false).await
        })
    });
    phones::deliver(actions, &device, news, LATE_S).await?;
    Ok(true)
}

/// What waits for his yes to the question `again` about `task`.
fn offer_about(task: &DevTask, question: Option<String>, again: QuestionRef) -> Offer {
    Offer {
        at: 0.0,
        question,
        buttons: Vec::new(),
        run: None,
        again: Some(again),
        tracks: Vec::new(),
        task_id: task.id.clone(),
        version: task.version.clone(),
        request: task.request.clone(),
        old: false,
    }
}

/// One round of the coordinator: what GitHub says of the open pull requests, the tabs that are done with, and the first
/// decision made ready.
async fn look_over(actions: &ActionsRef) -> Result<(), Stop> {
    let loops = devloop(actions)?;
    let prs = loops.open_prs().await?;
    loops.reconcile(prs.as_ref()).await?;
    loops.tidy().await?;
    let known = prs.is_some();
    if let Some(prs) = prs {
        actions.borrow_mut().prs = prs;
    }
    refresh_changes(actions).await?;
    let undecided = |task: &&DevTask| ["awaiting_approval", "failed"].contains(&task.stage.as_str());
    let waiting: HashSet<String> = actions.borrow().changes.iter().filter(undecided).map(|task| task.id.clone()).collect();
    if waiting != actions.borrow().dev.twinned {
        let compared = compare(actions, &waiting).await;
        match compared {
            Ok(()) => actions.borrow_mut().dev.twinned = waiting,
            // the next round tries again; the rest goes on
            Err(why) => went_on("the changes that wait were not compared", Err(why))?,
        }
        refresh_changes(actions).await?;
    }
    let busy = actions.borrow().changes.iter().any(|task| worked_on(&task));
    // only the first one is made ready: every other is stale again once it is applied
    let first = if known { heads(actions) } else { Vec::new() };
    for task in first.iter().filter(|task| task.stage != "asked" && !task.unsure()) {
        let why = unfit(actions, task).await?;
        if why.is_empty() {
            break;
        }
        if !busy && loops.repair(task, &why).await?.is_some() {
            forget_dev(actions, &task.id)?;
            refresh_changes(actions).await?;
            break;
        }
    }
    if !loops.active().await?.is_empty() {
        watch_dev(actions);
    }
    queue_all(actions);
    Ok(())
}

/// Finds those among the changes `waiting` that want the very same thing (`coordinator.twins`).
async fn compare(actions: &ActionsRef, waiting: &HashSet<String>) -> Result<(), Stop> {
    let tasks: Vec<coordinator::Task> = actions.borrow().changes.iter().filter(|task| waiting.contains(&task.id)).map(shown).collect();
    let twins: IndexMap<String, Vec<String>> = if tasks.len() < 2 {
        IndexMap::new()
    } else {
        let found = phones::think_json(actions, &coordinator::twins_prompt(&tasks), 300).await?;
        let twins = coordinator::twins(&found, &tasks).ok_or_else(|| failed("groups that cannot be gone through"))?;
        twins.into_iter().collect()
    };
    devloop(actions)?.set_twins(twins).await
}

/// Looks after the changes, for as long as the gateway lives.
///
/// # Errors
/// What ends it.
pub async fn coordinate(actions: &ActionsRef) -> Result<(), Stop> {
    let clock = core_of(actions).clock.clone();
    while actions.borrow().devloop.is_some() {
        went_on("the coordinator's round failed", look_over(actions).await)?;
        spawn::wait(clock.sleep(ROUND_S)).await?;
    }
    Ok(())
}

/// Watches the changes that are worked on, if nobody does.
pub fn watch_dev(actions: &ActionsRef) {
    if actions.borrow().dev.watch.as_ref().is_some_and(|watch| !watch.is_done()) {
        return;
    }
    let at_work = Rc::clone(actions);
    let watch = background(actions).spawn("dev loop", move |_| async move { dev_loop(&at_work).await });
    actions.borrow_mut().dev.watch = Some(watch);
}

/// The phone he used last of those that are connected; "" when there is none.
fn his_phone(actions: &ActionsRef) -> String {
    let actions = actions.borrow();
    let mut last: Option<(f64, &String)> = None;
    for (device, phone) in &actions.phones {
        let phone = phone.borrow();
        if !phone.closed && last.is_none_or(|(at, _)| phone.last_active > at) {
            last = Some((phone.last_active, device));
        }
    }
    last.map_or_else(String::new, |(_, device)| device.clone())
}

/// The changes go on whether a phone is connected or not, and whether he can be told now or not.
async fn dev_loop(actions: &ActionsRef) -> Result<(), Stop> {
    let loops = devloop(actions)?;
    let clock = core_of(actions).clock.clone();
    loop {
        let tasks = loops.active().await?;
        if tasks.is_empty() {
            return Ok(());
        }
        owe(actions, tasks.iter().map(|task| task.id.as_str()))?;
        for task in tasks {
            if actions.borrow().dev.applying.contains_key(&task.id) {
                continue;
            }
            if task.stage == "applying" {
                // he has agreed to it, and then this gateway was restarted
                // what comes of it is news, though he may have heard before that it was not known
                forget_dev(actions, &task.id)?;
                let closes = task.closes.clone();
                begin_apply(actions, his_phone(actions), task, Some(closes));
                continue;
            }
            let id = task.id.clone();
            let watched = watch(actions, &loops, task).await;
            if let Err(Stop::Failed(why)) = watched {
                tracing::error!(target: LOG, "watching {id} failed: {why}");
            } else {
                watched?;
            }
        }
        refresh_changes(actions).await?;
        queue_all(actions);
        spawn::wait(clock.sleep(WATCH_S)).await?;
    }
}

/// One step of a change that is worked on, and the news of it.
async fn watch(actions: &ActionsRef, loops: &DevLoop, task: DevTask) -> Result<(), Stop> {
    let task = if task.stage == "merged" { loops.release_status(task, true).await? } else { Box::pin(loops.poll(task)).await? };
    if task.stage == "implementing" {
        forget_dev(actions, &task.id)?;
    }
    if changes::untold(&actions.borrow().state, &task.id, &task.stage) {
        let (at_work, device) = (Rc::clone(actions), his_phone(actions));
        background(actions).spawn("change announced", move |_| async move { announce_dev(&at_work, &device, task, false).await });
    } else if task.stage == "awaiting_approval" {
        reoffer_dev(actions, &his_phone(actions), &task)?;
    }
    Ok(())
}

/// The day of a time, here.
fn day(at: f64) -> Result<Date, Stop> {
    Ok(DateTime::from_timestamp(at).map_err(|why| failed(format!("the day cannot be told: {why:?}")))?.date())
}

/// A decision outlives a restart of this gateway, though it was announced before it.
fn reoffer_dev(actions: &ActionsRef, device: &str, task: &DevTask) -> Result<(), Stop> {
    let Some(phone) = actions.borrow().phones.get(device).map(Rc::clone) else { return Ok(()) };
    live_offers(&phone);
    if phone.borrow().context.borrow().offers.dev.is_some() {
        return Ok(());
    }
    // he can ask for it, but a yes to something else never means it
    let old = day(task.updated_ts)? != day(core_of(actions).clock.wall())?;
    let mut offer = offer_about(task, None, dev_question(actions, task));
    offer.version.clear();
    offer.old = old;
    asking::offer(actions, &phone, "dev", offer);
    Ok(())
}

/// The question to apply a change or send it back. It names whatever his yes does: the change that is applied, and those
/// of the same wish that are closed with it.
#[must_use]
pub fn dev_question(actions: &ActionsRef, task: &DevTask) -> QuestionRef {
    let core = core_of(actions);
    let this = shown(task);
    let (names, closes): (Vec<String>, IndexMap<String, Vec<Value>>) = {
        let actions = actions.borrow();
        let all: Vec<coordinator::Task> = actions.changes.iter().map(shown).collect();
        coordinator::twins_of(&this, &all)
            .into_iter()
            .filter_map(|at| actions.changes.get(at))
            .map(|twin| (format!("'{}'", first(&spoken(&core, &twin.request), 30)), (twin.id.clone(), proposal(twin))))
            .unzip()
    };
    let does = if names.is_empty() {
        "적용할까요?".to_owned()
    } else {
        format!("적용하고, 같은 일을 한 {} 변경은 닫을까요?", names.join(", "))
    };
    let unchecked = if task.unchecked { "검토하지 못한 변경이에요. " } else { "" };
    let name = first(&spoken(&core, &task.request), 40);
    let text = format!("{unchecked}{}'{name}' 바꾼 것을 {does}", coordinator::what_is_left(&this));
    let settle = Rc::new(Settle {
        actions: Rc::clone(actions),
        task_id: task.id.clone(),
        request: task.request.clone(),
        proposal: proposal(task),
        closes,
    });
    let decides = |approved: bool| {
        let settle = Rc::clone(&settle);
        deed(move |phone, proof| {
            let settle = Rc::clone(&settle);
            async move { settle.settle(&phone, approved, proof.as_ref()).await }
        })
    };
    let mut question = asks(text, &[APPLY_BUTTON, SEND_BACK], vec![decides(true), decides(false)], "change", name);
    "dev".clone_into(&mut question.waits);
    question.button = true;
    shared(question)
}

/// The change as the question about it has named it.
struct Settle {
    actions: ActionsRef,
    task_id: String,
    request: String,
    proposal: Vec<Value>,
    closes: IndexMap<String, Vec<Value>>,
}

impl Settle {
    /// A button of the question decided.
    async fn settle(&self, phone: &PhoneRef, approved: bool, proof: Option<&Answer>) -> Result<(), Stop> {
        let actions = &self.actions;
        let state = match waiting_change(actions, &self.task_id).await? {
            None => "이미 정리된 변경이라 바뀐 것이 없다",
            Some(waiting) if proposal(&waiting) != self.proposal => {
                "질문 뒤에 변경 내용이 달라져서 적용하거나 돌려보내지 않았다. 새 내용을 확인하고 다시 결정해야 한다"
            }
            Some(waiting) => decide_dev(actions, phone, waiting, approved, Some(self.closes.clone()), proof).await?,
        };
        report(actions, phone, &self.request, state, "").await
    }
}

/// Tells him in one sentence what has come of a button; `plain`: said when no model does.
async fn report(actions: &ActionsRef, phone: &PhoneRef, request: &str, state: &str, plain: &str) -> Result<(), Stop> {
    let mut about = About::new(request.to_owned(), json!({"state": state}));
    ONE_SENTENCE.clone_into(&mut about.note);
    plain.clone_into(&mut about.plain);
    mind::tell_about(actions, phone, about).await?;
    Ok(())
}

/// For a change that nothing has made fit to be applied: that is not offered to him, only to be rid of it.
fn unfit_question(actions: &ActionsRef, task: &DevTask) -> QuestionRef {
    let name = first(&spoken(&core_of(actions), &task.request), 40);
    let task = Rc::new(task.clone());
    let send_back = {
        let (actions, task) = (Rc::clone(actions), Rc::clone(&task));
        deed(move |phone, proof| {
            let (actions, task) = (Rc::clone(&actions), Rc::clone(&task));
            async move {
                let state = decide_dev(&actions, &phone, DevTask::clone(&task), false, None, proof.as_ref()).await?;
                report(&actions, &phone, &task.request, state, "").await
            }
        })
    };
    let keep = {
        let actions = Rc::clone(actions);
        deed(move |phone, _| {
            let (actions, task) = (Rc::clone(&actions), Rc::clone(&task));
            async move { report(&actions, &phone, &task.request, "그대로 두었다. 결정할 것에 남아 있다", "").await }
        })
    };
    let text = format!("'{name}' 바꾼 것은 지금은 적용할 수 없어요. 돌려보낼까요?");
    let mut question = asks(text, &[SEND_BACK, KEEP], vec![send_back, keep], "change", name);
    question.button = true;
    shared(question)
}

/// For a change that GitHub was asked to merge and nobody knows whether it has: only he has it tried again or gives it up.
fn unsure_question(actions: &ActionsRef, task: &DevTask) -> QuestionRef {
    let name = first(&spoken(&core_of(actions), &task.request), 40);
    let task = Rc::new(task.clone());
    let settle = |again: bool| {
        let (actions, task) = (Rc::clone(actions), Rc::clone(&task));
        deed(move |phone, proof| {
            let (actions, task) = (Rc::clone(&actions), Rc::clone(&task));
            async move { settle_unsure(&actions, &phone, &task, again, proof.as_ref()).await }
        })
    };
    let text = format!("'{name}' 바꾼 것이 적용됐는지 확인하지 못했어요. 다시 시도할까요, 취소할까요?");
    let mut question = asks(text, &[RETRY, CANCEL], vec![settle(true), settle(false)], "change", name);
    question.button = true;
    shared(question)
}

/// A button of that question decided.
async fn settle_unsure(actions: &ActionsRef, phone: &PhoneRef, task: &DevTask, again: bool, proof: Option<&Answer>) -> Result<(), Stop> {
    check::pressed_for(proof)?;
    let loops = devloop(actions)?;
    let mut left = None;
    let free = !actions.borrow().dev.applying.contains_key(&task.id);
    if free {
        actions.borrow_mut().dev.applying.insert(task.id.clone(), Vec::new()); // the watcher keeps off meanwhile
        let done = if again { loops.retry(task.clone()).await } else { loops.cancel(task.clone()).await };
        actions.borrow_mut().dev.applying.remove(&task.id);
        left = done?;
    }
    let unsure_left = left.as_ref().map(|left| changes::Left {
        merged: !left.merged_sha.is_empty(),
        stage: &left.stage,
        unsure: left.unsure(),
        error: &left.error,
    });
    let (state, plain) = changes::settled_unsure(unsure_left, again);
    let (state, plain) = (state.to_owned(), plain.to_owned());
    if let Some(left) = left.filter(|left| left.stage == "applying") {
        forget_dev(actions, &left.id)?;
        let closes = left.closes.clone();
        begin_apply(actions, device_of(phone), left, Some(closes));
    }
    refresh_changes(actions).await?;
    queue_all(actions);
    report(actions, phone, &task.request, &state, &plain).await
}

/// He is to hear what comes of these changes. It is on record before their next step is taken, so that no restart loses
/// the news.
fn owe<'a>(actions: &ActionsRef, ids: impl IntoIterator<Item = &'a str>) -> Result<(), Stop> {
    let changed = changes::owe(&mut actions.borrow_mut().state, ids);
    if changed {
        save(actions)?;
    }
    Ok(())
}

/// A phone is there: he hears now what came while there was none (`_tell_owed`).
///
/// # Errors
/// What telling raises.
pub async fn tell_owed(actions: &ActionsRef) -> Result<(), Stop> {
    let mut tasks = devloop(actions)?.all().await?;
    tasks.retain(|task| task.stage != "closed");
    let (owed, changed) = changes::owed_still(&mut actions.borrow_mut().state, |id| tasks.iter().any(|task| task.id == id));
    if changed {
        save(actions)?;
    }
    for id in owed {
        let Some(task) = tasks.iter().find(|task| task.id == id) else { continue };
        if changes::untold(&actions.borrow().state, &task.id, &task.stage) {
            actions.borrow_mut().dev.announced.remove(&(task.id.clone(), task.stage.clone()));
            let device = his_phone(actions);
            announce_dev(actions, &device, task.clone(), false).await?;
        }
    }
    Ok(())
}

/// He has been told of this stage, aloud or by night with a card. `card`: one that no pill stands for, kept until he has
/// put it away, as the stage forgets its cards when it is started anew.
fn record_told(actions: &ActionsRef, device: &str, task: &DevTask, card: bool) -> Result<(), Stop> {
    let away = changes::record_told(&mut actions.borrow_mut().state, &task.id, &task.stage, card);
    if away {
        stage_of(actions).card_away(device, &format!("dev-{}", task.id));
    }
    save(actions)
}

/// A change that he has nothing to decide about.
fn own_card(actions: &ActionsRef, device: &str, task: &DevTask) {
    let Some((title, words)) = changes::own_card(&task.stage, &task.version, &task.error) else {
        tracing::error!(target: LOG, "no card for a change at the stage {}", task.stage);
        return;
    };
    let at = core_of(actions).clock.wall();
    let text = format!("'{}'\n{words}", first(&task.request, 80));
    stage_of(actions)
        .card(device, &json!({"id": format!("dev-{}", task.id), "at": at, "kind": "repair", "title": title, "text": text, "asked": false}));
}

/// News of a change by night: its card and no sound. `question`: what he would be asked by day; it is only offered.
async fn lay_news(actions: &ActionsRef, phone: &PhoneRef, task: &DevTask, question: Option<QuestionRef>) -> Result<(), Stop> {
    refresh_changes(actions).await?;
    let decides = task.stage == "awaiting_approval" || waits_for_him(actions, &task.id);
    let device = device_of(phone);
    record_told(actions, &device, task, !decides)?; // before the card goes out: one lost on its way is laid again
    if let Some(question) = question {
        let waits = question.borrow().waits.clone();
        let newest = phones::phone(actions, phone);
        asking::offer(actions, &newest, &waits, offer_about(task, None, question));
    }
    if decides {
        show_decision(actions, &device, task);
    } else {
        own_card(actions, &device, task);
    }
    Ok(())
}

/// The cards of the night that he has not put away lie there again (`_lay_kept`).
///
/// # Errors
/// What the loop raises.
pub async fn lay_kept(actions: &ActionsRef, device: &str) -> Result<(), Stop> {
    let phone = actions.borrow().phones.get(device).map(Rc::clone).ok_or_else(|| failed("no phone of this device"))?;
    turns::alone(actions, &phone).await?;
    let tasks = devloop(actions)?.all().await?;
    let at = |id: &str, stage: &str| tasks.iter().any(|task| task.id == id && task.stage == stage);
    let (still, changed) = changes::kept_still(&mut actions.borrow_mut().state, at);
    if changed {
        save(actions)?;
    }
    for task in still.iter().filter_map(|id| tasks.iter().find(|task| task.id == *id)) {
        own_card(actions, device, task);
    }
    Ok(())
}

/// What the boss sees and hears when his request reaches a stage that matters to him. By night he only sees it, unless it
/// is the `reply` to what he has just said or pressed.
async fn announce_dev(actions: &ActionsRef, device: &str, task: DevTask, reply: bool) -> Result<(), Stop> {
    let new = actions.borrow_mut().dev.announced.insert((task.id.clone(), task.stage.clone()));
    if !new || !DEV_NEWS.contains(&task.stage.as_str()) {
        return Ok(());
    }
    owe(actions, [task.id.as_str()])?;
    if device.is_empty() {
        return Ok(()); // `tell_owed` brings it when a phone arrives
    }
    let core = core_of(actions);
    // looked at again whenever she would begin to speak or ask: news may wait for hours before that
    let quiet: Quiet = Rc::new(move || !reply && night(&core));
    let (at_work, task) = (Rc::clone(actions), Rc::new(task));
    let news = retold(move |news, phone| {
        let (actions, task, quiet) = (Rc::clone(&at_work), Rc::clone(&task), Rc::clone(&quiet));
        Box::pin(async move {
            let at_work = Rc::clone(&actions);
            let settle: InLine = (
                None,
                Box::new(move |phone, shown| {
                    Box::pin(async move {
                        turns::alone(&at_work, &phone).await?;
                        let task = devloop(&at_work)?.load(&task.id).await?.unwrap_or_else(|| DevTask::clone(&task));
                        let due = changes::untold(&at_work.borrow().state, &task.id, &task.stage);
                        if !due || !at_work.borrow_mut().dev.telling.insert(task.id.clone()) {
                            return Ok(false); // only once, however many ways the news took
                        }
                        let news = News { task: &task, again: news, quiet };
                        let stopped = news.tell(&at_work, &phone, &shown).await;
                        at_work.borrow_mut().dev.telling.remove(&task.id); // `finally`
                        stopped
                    })
                }),
            );
            asking::in_line(&actions, &phone, vec![settle], false).await
        })
    });
    phones::deliver(actions, device, news, LATE_S).await
}

/// News of a change as it is by now (`_tell_dev`).
struct News<'t> {
    task: &'t DevTask,
    /// The news itself, to be delivered again.
    again: Tell,
    quiet: Quiet,
}

impl News<'_> {
    async fn tell(self, actions: &ActionsRef, phone: &PhoneRef, shown: &velody_serve::Cancel) -> Result<bool, Stop> {
        let Self { task, again, quiet } = self;
        let core = core_of(actions);
        let (done, problem) = (spoken(&core, &task.summary), spoken(&core, &task.error));
        let mut facts = json!({"request": task.request, "done": done, "problem": problem});
        let mut state = None;
        let (question, note) = match task.stage.as_str() {
            "failed" => {
                let (word, note) = if task.unsure() {
                    ("적용됐는지 모름", "무엇을 확인하지 못했고 무엇을 정해야 하는지 쉬운 말로 한 문장.")
                } else {
                    ("끝내지 못함", "왜 안 됐는지 쉬운 말로 한 문장.")
                };
                state = Some(word);
                (None, note)
            }
            "awaiting_approval" => {
                (Some(dev_question(actions, task)), "무엇이 달라졌는지만 한 문장으로 말한다. 묻지 않는다. 적용할지는 이어서 따로 묻는다.")
            }
            _ => (
                Some(check::update_question(actions, phone, &task.version, "")),
                "부탁한 변경이 든 새 버전이 나왔다고만 한 문장으로 말한다. 묻지 않는다. 지금 받을지는 이어서 따로 묻는다.",
            ),
        };
        if let (Some(word), Some(facts)) = (state, facts.as_object_mut()) {
            facts.insert("state".to_owned(), word.into());
        }
        let screen = match task.stage.as_str() {
            "failed" => state.unwrap_or_default(),
            "awaiting_approval" => "적용할지 보스의 결정을 기다림",
            _ => "새 버전이 나옴",
        };
        let data = Map::from_iter([("state".to_owned(), screen.into())]);
        let optional = phone.borrow().music_playing();
        phones::show(actions, phone, APP_NEWS, ShowWhat { data: Some(data), optional, ..ShowWhat::default() });
        let mut plain = core.phrases.brief(if task.stage == "failed" { &problem } else { &done }, 160);
        if plain.is_empty() {
            let fixed = if question.is_some() { "부탁하신 일이 다 됐어요." } else { NO_MODEL };
            fixed.clone_into(&mut plain);
        }
        let mut told = false;
        if !quiet() {
            let mut about = About::new(task.request.clone(), facts);
            note.clone_into(&mut about.note);
            about.plain = plain;
            about.keep = false;
            about.asks = question.is_none();
            about.quiet = Some(Rc::clone(&quiet));
            told = mind::tell_about(actions, phone, about).await?;
        }
        if !told {
            if quiet() {
                lay_news(actions, phone, task, question).await?;
            } else {
                phones::deliver(actions, &device_of(phone), again, LATE_S).await?;
            }
            return Ok(false);
        }
        record_told(actions, &device_of(phone), task, false)?;
        let Some(question) = question else { return Ok(false) };
        // Asked in the code's own words: they name the change, so a yes to anything else is never taken for a yes to it.
        let (waits, text) = {
            let question = question.borrow();
            (question.waits.clone(), question.text.clone())
        };
        asking::offer(actions, phone, &waits, offer_about(task, Some(text), Rc::clone(&question)));
        let stopped = asking::ask(actions, phone, shown, None, Rc::clone(&question), Some(quiet)).await?;
        if question.borrow().hushed {
            lay_news(actions, phone, task, Some(question)).await?;
        }
        Ok(stopped)
    }
}

/// The change with this id, as long as it waits for his decision.
///
/// # Errors
/// What the loop raises.
pub async fn waiting_change(actions: &ActionsRef, task_id: &str) -> Result<Option<DevTask>, Stop> {
    let task = devloop(actions)?.active().await?.into_iter().find(|task| task.id == task_id);
    // looked at after the wait: he may have agreed to it meanwhile
    let applying = &actions.borrow().dev.applying;
    Ok(task.filter(|task| task.stage == "awaiting_approval" && !applying.contains_key(&task.id)))
}

/// Does what he has decided about `task` as he was shown it. Returns what came of it, for him.
async fn decide_dev(
    actions: &ActionsRef,
    phone: &PhoneRef,
    task: DevTask,
    approved: bool,
    closes: Option<IndexMap<String, Vec<Value>>>,
    proof: Option<&Answer>,
) -> Result<&'static str, Stop> {
    check::pressed_for(proof)?;
    live_offers(phone);
    phone.borrow().context.borrow_mut().offers.dev = None;
    if !approved {
        let number = task.pr_number;
        let left = devloop(actions)?.reject(task, "보스가 반려").await?;
        let closed = left.is_some_and(|left| left.stage == "closed");
        if closed && let Some(number) = number {
            actions.borrow_mut().prs.remove(&number);
        }
        refresh_changes(actions).await?;
        queue_all(actions);
        return Ok(if closed {
            "보스가 돌려보내서 적용하지 않는다"
        } else {
            "돌려보내지 못했다. 그사이 정리됐거나 내용이 달라졌거나 PR이 닫히지 않았다. 지금 상태를 확인해야 한다"
        });
    }
    forget_dev(actions, &task.id)?; // when it cannot be applied he hears so, also the second time
    begin_apply(actions, device_of(phone), task, closes);
    queue_all(actions);
    Ok("보스가 적용하기로 했다. 마지막 확인이 끝나는 대로 적용되고 새 버전이 나온다")
}

/// Marks a change as agreed to and applies it beside whatever goes on: it takes minutes, and a second approval meanwhile
/// would fail on the merged change.
fn begin_apply(actions: &ActionsRef, device: String, task: DevTask, closes: Option<IndexMap<String, Vec<Value>>>) {
    let closed_with_it = closes.iter().flat_map(IndexMap::keys).cloned().collect();
    actions.borrow_mut().dev.applying.insert(task.id.clone(), closed_with_it);
    let at_work = Rc::clone(actions);
    background(actions).spawn("change applied", move |_| async move { apply_dev(&at_work, device, task, closes).await });
}

async fn apply_dev(
    actions: &ActionsRef,
    mut device: String,
    task: DevTask,
    closes: Option<IndexMap<String, Vec<Value>>>,
) -> Result<(), Stop> {
    let id = task.id.clone();
    let done = match devloop(actions) {
        Ok(loops) => loops.approve(task, closes).await,
        Err(why) => Err(why),
    };
    actions.borrow_mut().dev.applying.remove(&id); // `finally`
    let task = done?;
    let gone = actions.borrow().phones.get(&device).is_none_or(|phone| phone.borrow().closed);
    if gone {
        device = his_phone(actions); // that took minutes
    }
    if task.stage == "failed" {
        announce_dev(actions, &device, task, false).await?;
    } else if task.stage == "implementing" {
        // it could not be applied as it was: the implementer is back at it
        forget_dev(actions, &task.id)?;
        if device.is_empty() {
            record_told(actions, &device, &task, true)?; // it lies there when he comes
        } else {
            let facts = json!({"state": "적용하려니 걸리는 것이 있어서 다시 손보고 있다. 끝나면 다시 묻는다"});
            let request = task.request.clone();
            tell_change(actions, &device, &request, facts, "다시 손보고 나서 여쭐게요.", Some(task));
        }
    }
    watch_dev(actions);
    Ok(())
}

/// What he decides about (`coordinator.proposal`): a change that differs in any of it is another one.
#[must_use]
pub fn proposal(task: &DevTask) -> Vec<Value> {
    vec![json!(task.repo), json!(task.pr_number), json!(task.branch), json!(task.round), json!(task.approval_head), json!(task.said)]
}
