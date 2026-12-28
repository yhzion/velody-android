//! G14, the queue's news (`actions.py`): `_queue_episode`, `follow_queue`, `_queue_work`, `_queue_hush`,
//! `_save_queue_episode`, `_queue_end`, `_queue_drop`, `_queue_news`, `_queue`, `_queue_press`,
//! `_clear_queue_question`. Needs G12 and `job_queue` (G20).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use velody_logic::actions::{self as rules, pill};
use velody_logic::mac;
use velody_logic::py::value;
use velody_serve::{Cancel, Stop, Turnstile};

use crate::actions::{ActionsRef, Tell, dev, find, jobs, phones, turn};
use crate::agent_jobs;
use crate::answer::mind;
use crate::answer::voice::Voice;
use crate::deps::Later;
use crate::gateway::Core;
use crate::job_queue::JobQueue;
use crate::passed::{About, Dropped, Ended, Looked, News, QueueAnswer, QueueHands, Quiet, VoiceHow};
use crate::phone::PhoneRef;
use crate::promise::Promise;
use crate::shared::{JOB_NEWS_S, LATE_S, PODCAST_FAILED, PRIVATE_S};
use crate::spawn::{self, Tasks};

const LOG: &str = "velody.actions";
// A podcast that was made or not is told in her own fixed words, without a model.
const PODCAST_MADE: &str = "팟캐스트를 만들었어요.";
const PODCAST_READY: &str = "팟캐스트가 준비됐어요.";
/// A payload longer than this cannot be read on the screen, and is not to be approved.
const PAYLOAD_CHARS: usize = 2000;

/// Of `Actions`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct State {
    /// One save of an episode at a time.
    pub episode_save: Turnstile,
    pub episode_syncing: Option<(String, i64)>,
    /// The job whose card each device shows.
    pub cards: HashMap<String, String>,
    /// The devices that have seen the queue once.
    pub seen: HashSet<String>,
}

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct Context {
    /// The values of the buttons of the question of the queue that is up.
    pub choices: HashSet<String>,
}

fn core_of(actions: &ActionsRef) -> Rc<Core> {
    Rc::clone(&actions.borrow().core)
}

fn background(actions: &ActionsRef) -> Rc<Tasks> {
    Rc::clone(&actions.borrow().background)
}

fn client_of(actions: &ActionsRef) -> Option<Rc<JobQueue>> {
    actions.borrow().queue.clone()
}

/// The episode that is to be saved, and its order (`_queue_episode`).
fn episode(actions: &ActionsRef) -> (String, i64) {
    let actions = actions.borrow();
    if let Some(syncing) = &actions.queue_own.episode_syncing {
        return syncing.clone();
    }
    let id = actions.state.get("episode").and_then(|episode| episode.get("id")).and_then(Value::as_str).unwrap_or_default();
    (id.to_owned(), actions.state.get("episode_order").and_then(Value::as_i64).unwrap_or(0))
}

/// The order of the last episode that was saved for the device.
fn order_of(state: &Map<String, Value>, device: &str) -> i64 {
    state.get("episode_orders").and_then(|orders| orders.get(device)).and_then(Value::as_i64).unwrap_or(0)
}

/// Takes the queue's news, for as long as the gateway lives.
///
/// # Errors
/// What ends it.
pub async fn follow_queue(actions: &ActionsRef) -> Result<(), Stop> {
    let Some(client) = client_of(actions) else { return Ok(()) };
    let changed = {
        let actions = Rc::clone(actions);
        Rc::new(move |devices: HashSet<String>| queue(&actions, &devices.into_iter().collect::<Vec<_>>()))
    };
    let ended = {
        let (actions, client) = (Rc::clone(actions), Rc::clone(&client));
        Rc::new(move |job: Ended| {
            let (client, id) = (Rc::clone(&client), job.id.clone());
            let at_work = Rc::clone(&actions);
            let work: Later<Result<(), Stop>> = Box::pin(async move { end(&at_work, job).await });
            queue_work(&actions, work, Some(Box::new(move || client.look_again(&id))));
        })
    };
    let dropped = {
        let actions = Rc::clone(actions);
        Rc::new(move |order: Dropped| {
            let at_work = Rc::clone(&actions);
            queue_work(&actions, Box::pin(async move { drop_order(&at_work, order).await }), None);
        })
    };
    let current = {
        let actions = Rc::clone(actions);
        Rc::new(move || episode(&actions))
    };
    client.run(QueueHands { changed, ended, dropped, episode: current }).await
}

/// Does `work` of a callback beside everything else; `failed` when it fails (`_queue_work`).
pub fn queue_work(actions: &ActionsRef, work: Later<Result<(), Stop>>, failed: Option<Box<dyn FnOnce()>>) {
    background(actions).spawn("queue work", move |_| async move {
        match work.await {
            Err(Stop::Failed(_)) => {
                tracing::warn!(target: LOG, "queue callback failed");
                if let Some(failed) = failed {
                    failed();
                }
                Ok(())
            }
            done => done,
        }
    });
}

/// From now on for a while nothing said on this phone is kept, and nothing of it is searched for (`_queue_hush`).
fn hush(actions: &ActionsRef, phone: &PhoneRef) {
    let core = core_of(actions);
    let now = core.clock.wall();
    phone.borrow().context.borrow_mut().private_until = Some(now + PRIVATE_S);
    if let Some(memory) = &core.deps.memory {
        memory.hush(PRIVATE_S, now);
    }
}

/// Keeps the episode a job has made as the one to play again; false when a later one of this device is kept already.
/// It is on the disk when this returns.
async fn save_episode(actions: &ActionsRef, job: &Ended, track: &Map<String, Value>) -> Result<bool, Stop> {
    let turn = actions.borrow().queue_own.episode_save.enter();
    let _turn = spawn::wait(turn).await?;
    let current = episode(actions);
    let changes = {
        let actions = actions.borrow();
        if job.order_no < order_of(&actions.state, &job.device) {
            return Ok(false);
        }
        let mut orders = actions.state.get("episode_orders").and_then(Value::as_object).cloned().unwrap_or_default();
        orders.insert(job.device.clone(), job.order_no.into());
        [
            ("episode".to_owned(), Value::Object(track.clone())),
            ("episode_order".to_owned(), Value::from(job.order_no.max(current.1))),
            ("episode_orders".to_owned(), Value::Object(orders)),
        ]
    };
    actions.borrow_mut().queue_own.episode_syncing = Some(current);
    let done = write_episode(actions, changes).await;
    // `finally`
    actions.borrow_mut().queue_own.episode_syncing = None;
    done
}

async fn write_episode(actions: &ActionsRef, changes: [(String, Value); 3]) -> Result<bool, Stop> {
    let failed = |why: std::io::Error| Stop::Failed(format!("the episode was not saved: {}", why.kind()).into());
    let mut next = actions.borrow().state.clone();
    next.extend(changes.iter().cloned());
    phones::save_state(&actions.borrow(), &next).map_err(failed)?;
    actions.borrow_mut().state.extend(changes); // other saves on this loop must carry the new episode too
    let path = core_of(actions).config.state_file.clone();
    loop {
        if spawn::wait(phones::sync_state_file(&path)).await?.map_err(failed)? {
            return Ok(true);
        }
    }
}

/// What he is told of a job that is over, and how it reads without a model: nothing when there is nothing to tell.
/// `written`: what the job says, without what is secret.
fn told_of(core: &Core, job: &Ended, written: &str) -> Option<(Map<String, Value>, String)> {
    let line = match job.state.as_str() {
        "succeeded" => Some("끝났어요."),
        "failed" => Some("끝내지 못했어요."),
        "expired" => Some("기한이 지나 끝내지 못했어요."),
        "unanswered" => Some("기한 안에 결정을 받지 못했어요."),
        "unknown" => Some("어떻게 끝났는지 확인할 수 없어요."),
        _ => None,
    };
    if job.applied.is_empty() && line.is_none() {
        return None;
    }
    let mut facts = Map::from_iter([("state".to_owned(), Value::from(job.state.as_str()))]);
    if !written.is_empty() {
        facts.insert("result".to_owned(), written.into());
    }
    if !job.applied.is_empty() {
        facts.insert("applied".to_owned(), job.applied.clone().into());
    }
    let mut plain = line.unwrap_or("더 진행하지 않았어요.").to_owned();
    if job.strict && job.result_state == "lost" {
        facts.insert("result_state".to_owned(), "완료됐지만 결과는 남아 있지 않다".into());
        plain.push_str(" 결과는 남아 있지 않아요.");
    }
    if !job.applied.is_empty() {
        plain.push_str(" 이미 적용된 내용이 있어요.");
    }
    if job.strict && !written.is_empty() {
        plain.push(' ');
        plain.push_str(&core.phrases.brief(&core.phrases.spoken(written), 160));
    }
    Some((facts, plain))
}

/// A job of the queue is over (`_queue_end`).
async fn end(actions: &ActionsRef, job: Ended) -> Result<(), Stop> {
    let Some(client) = client_of(actions) else { return Ok(()) };
    let podcast = job.kind == "podcast";
    let track = job.result.clone().filter(|result| podcast && job.state == "succeeded" && !job.strict && !result.is_empty());
    let fixed = if track.is_some() {
        PODCAST_MADE
    } else if podcast && job.state == "failed" {
        PODCAST_FAILED
    } else {
        ""
    };
    let mut mark = (String::new(), 0);
    if let Some(track) = &track {
        if !save_episode(actions, &job, track).await? {
            client.told(&job.id, "", 0);
            return Ok(());
        }
        let id = track.get("id").map(value::str).ok_or_else(|| Stop::Failed("an episode without an id".into()))?;
        mark = (id, job.order_no);
    }
    let written = jobs::without_secrets(&job.text)?;
    if let Some((facts, plain)) = told_of(&core_of(actions), &job, &written) {
        let news = News {
            device: job.device.clone(),
            title: job.title.clone(),
            facts,
            at: job.ended_at,
            strict: job.strict,
            track,
            mark: mark.clone(),
            plain,
            fixed: fixed.to_owned(),
            jid: job.id.clone(),
            still: None,
        };
        queue_news(actions, news).await?;
    }
    client.told(&job.id, &mark.0, mark.1);
    Ok(())
}

/// An order never reached the queue (`_queue_drop`).
async fn drop_order(actions: &ActionsRef, order: Dropped) -> Result<(), Stop> {
    let why = match order.code.as_str() {
        "unknown" => "부탁이 도착했는지 알 수 없어요.",
        "gave_up" => "부탁을 맡기지 못했어요.",
        _ => "대기열이 부탁을 받지 않았어요.",
    };
    let news = News {
        device: order.device,
        title: order.title,
        facts: Map::from_iter([("failed".to_owned(), Value::from(why))]),
        at: order.at,
        strict: false,
        track: None,
        mark: (String::new(), 0),
        plain: why.to_owned(),
        fixed: String::new(),
        jid: String::new(),
        still: None,
    };
    queue_news(actions, news).await?;
    if let Some(client) = client_of(actions) {
        client.forget(&order.key);
    }
    Ok(())
}

/// One piece of news on its way to his ears.
struct Telling {
    actions: ActionsRef,
    core: Rc<Core>,
    news: News,
    /// Until when (`time.time`) it is worth telling.
    until: f64,
    heard: Promise<()>,
    /// `say` itself, always the same one: of the two that wait for a phone the newer replaces the older.
    say: RefCell<Option<Tell>>,
}

/// `async with asyncio.timeout(limit)`: what `work` does is cancelled when its time is up and waited for, so that
/// nothing it does on the way out is lost. `false`: the time was up.
async fn within(tasks: &Tasks, core: &Core, limit: f64, work: Later<Result<(), Stop>>) -> Result<bool, Stop> {
    let outcome = Rc::new(RefCell::new(None));
    let put = Rc::clone(&outcome);
    let task = tasks.spawn("timed", move |_| async move {
        *put.borrow_mut() = Some(work.await);
        Ok(())
    });
    let ran = spawn::wait(core.clock.timeout(limit, task.done())).await;
    let in_time = matches!(ran, Ok(Ok(())));
    if !in_time {
        task.cancel();
        task.done().await;
    }
    let _up = ran?; // a cancel of the one who waits ends it here
    let done = outcome.borrow_mut().take();
    match done {
        Some(Err(Stop::Cancelled)) | None if !in_time => Ok(false),
        Some(done) => done.map(|()| in_time),
        None => Err(Stop::Cancelled),
    }
}

impl Telling {
    /// How long it is still worth telling.
    fn left(&self) -> f64 {
        self.until - self.core.clock.wall()
    }

    /// `self.deliver(device, say, until - time.time())`
    fn again(self: &Rc<Self>) -> Later<Result<(), Stop>> {
        let (telling, keep) = (Rc::clone(self), self.left());
        let say = self.say.borrow().clone();
        Box::pin(async move {
            let Some(say) = say else { return Ok(()) };
            phones::deliver(&telling.actions, &telling.news.device, say, keep).await
        })
    }

    /// Whether he is not alone with her, or she may not speak: from now on nothing of this is kept, else.
    fn private_now(&self, session: &PhoneRef) -> bool {
        let phone = phones::phone(&self.actions, session);
        let blocked = {
            let phone = phone.borrow();
            phone.closed || phone.has_guests() || phone.silent()
        };
        if !blocked {
            hush(&self.actions, &phone);
        }
        blocked
    }

    /// Waits until she may speak again, then tells it.
    async fn after_support(self: Rc<Self>, session: PhoneRef) -> Result<(), Stop> {
        let (tasks, core, limit) = (background(&self.actions), Rc::clone(&self.core), self.left().max(0.0));
        let work: Later<Result<(), Stop>> = Box::pin(async move {
            loop {
                let phone = phones::phone(&self.actions, &session);
                let waits = {
                    let phone = phone.borrow();
                    !phone.closed && phone.silent()
                };
                if !waits {
                    break;
                }
                spawn::wait(self.core.clock.sleep(1.0)).await?;
            }
            self.again().await
        });
        match within(&tasks, &core, limit, work).await? {
            true => Ok(()),
            false => Err(Stop::Failed("the time to tell it is over".into())),
        }
    }

    /// `say`: told when he can hear it, for as long as it is news.
    async fn say(self: Rc<Self>, session: PhoneRef) -> Result<(), Stop> {
        let (tasks, core, limit) = (background(&self.actions), Rc::clone(&self.core), self.left().max(0.0));
        let work: Later<Result<(), Stop>> = Box::pin(self.speak(session));
        match within(&tasks, &core, limit, work).await {
            Err(Stop::Failed(_)) => {
                tracing::warn!(target: LOG, "queue news failed");
                Ok(())
            }
            done => done.map(drop),
        }
    }

    fn later(self: &Rc<Self>, session: PhoneRef) {
        let work = Box::pin(Rc::clone(self).after_support(session));
        queue_work(&self.actions, work, None);
    }

    async fn speak(self: Rc<Self>, session: PhoneRef) -> Result<(), Stop> {
        let news = &self.news;
        let (actions, device) = (&self.actions, news.device.as_str());
        if news.strict && phones::phone(actions, &session).borrow().silent() {
            self.later(session);
            return Ok(());
        }
        turn::alone(actions, &session).await?;
        let phone = phones::phone(actions, &session);
        if phone.borrow().closed {
            return self.again().await;
        }
        if self.left() <= 0.0 {
            return Ok(());
        }
        if news.strict && self.private_now(&phone) {
            self.later(phone);
            return Ok(());
        }
        // What he asks of the sound while she speaks wins, also when no mark is kept of the phone.
        let generation = actions.borrow().generation.get(device).copied().unwrap_or(0);
        if news.still.as_ref().is_some_and(|still| !still()) {
            self.heard.set(());
            return Ok(());
        }
        let said = if news.fixed.is_empty() {
            let quiet: Option<Quiet> = news.strict.then(|| {
                let (telling, phone) = (Rc::clone(&self), Rc::clone(&phone));
                let quiet: Quiet = Rc::new(move || telling.private_now(&phone));
                quiet
            });
            let mut about = About::new(news.title.clone(), Value::Object(news.facts.clone()));
            about.plain = format!("{}: {}", news.title, news.plain);
            (about.keep, about.asks, about.quiet, about.private_log) = (false, false, quiet, true);
            mind::tell_about(actions, &phone, about).await?
        } else {
            let voice = Voice::new(actions, &phone, VoiceHow { passing: false, keep: false, waits: false, quiet: None });
            let late = news.track.is_some() && self.core.clock.wall() - news.at > LATE_S;
            voice.add(if late { PODCAST_READY } else { &news.fixed });
            voice.done().await?
        };
        if !said {
            queue_work(actions, self.again(), None);
            return Ok(());
        }
        let phone = phones::phone(actions, &phone);
        if let Some(track) = &news.track
            && self.may_begin(&phone, generation)
        {
            find::air(actions, &phone, track.clone()).await?;
        }
        self.heard.set(());
        Ok(())
    }

    /// Whether the episode he asked for may begin by itself after the news of it (#79).
    fn may_begin(&self, phone: &PhoneRef, generation: u64) -> bool {
        let news = &self.news;
        if phone.borrow().silent() {
            return false;
        }
        let actions = self.actions.borrow();
        let device = news.device.as_str();
        let asked = actions.state.get("podcasts_asked").and_then(|asked| asked.get(device)).is_none_or(value::truthy);
        generation == actions.generation.get(device).copied().unwrap_or(0)
            && news.mark.1 >= order_of(&actions.state, device)
            && self.core.clock.wall() - news.at <= LATE_S
            && asked
            // also when he took it back while the news waited
            && actions.queue.as_ref().is_some_and(|client| !client.taken_back(&news.jid))
    }
}

/// Tells him news of the queue when he can hear it (`_queue_news`), and returns when he has, or when it is news no
/// more.
///
/// # Errors
/// What telling raises.
pub async fn queue_news(actions: &ActionsRef, news: News) -> Result<(), Stop> {
    let core = core_of(actions);
    let until = news.at + JOB_NEWS_S;
    if until <= core.clock.wall() {
        return Ok(());
    }
    let telling = Rc::new(Telling { actions: Rc::clone(actions), core, news, until, heard: Promise::default(), say: RefCell::default() });
    let held = Rc::clone(&telling);
    let say: Tell = Rc::new(move |phone| Box::pin(Rc::clone(&held).say(phone)));
    *telling.say.borrow_mut() = Some(Rc::clone(&say));
    let told = async {
        phones::deliver(actions, &telling.news.device, say, telling.left()).await?;
        let never = Cancel::new();
        let _heard = spawn::wait(telling.core.clock.timeout(telling.left().max(0.0), telling.heard.wait(&never))).await?;
        Ok(())
    }
    .await;
    // `say` holds what holds it: nothing is delivered again from here on
    telling.say.borrow_mut().take();
    told
}

/// Each of these devices' screens is told anew what sub-tasks wait or run on it (`_queue`).
pub fn queue(actions: &ActionsRef, devices: &[String]) {
    let core = core_of(actions);
    let working: Vec<(String, rules::Job)> = agent_jobs::recent(&core)
        .iter()
        .filter_map(|job| {
            let job = job.borrow();
            (job.state == "working").then(|| {
                let shown = rules::Job {
                    id: job.id.clone(),
                    state: job.state.clone(),
                    order: job.order.clone(),
                    waits: job.waits.clone(),
                    launched: job.launched,
                    private: job.private,
                    ..rules::Job::default()
                };
                (job.device.clone(), shown)
            })
        })
        .collect();
    let changes = dev::change_pills(actions);
    let (stage, client) = {
        let actions = actions.borrow();
        (Rc::clone(&actions.stage), actions.queue.clone())
    };
    let mut done = HashSet::new();
    for device in devices.iter().filter(|device| !device.is_empty() && done.insert(device.as_str())) {
        let more: Vec<pill::Pill> = client
            .as_ref()
            .map(|client| client.pills(device).into_iter().filter_map(|row| pill::Pill::deserialize(Value::Object(row)).ok()).collect())
            .unwrap_or_default();
        let (opened, first) = {
            let mut actions = actions.borrow_mut();
            let first = client.is_some() && actions.queue_own.seen.insert(device.clone());
            (actions.queue_own.cards.get(device).cloned(), first)
        };
        let gone = opened.is_some_and(|opened| !more.iter().any(|one| one.id == opened && one.does.as_deref() == Some("job_ask")));
        if first || gone {
            clear_queue_question(actions, device);
            stage.card_away(device, "job-ask");
        }
        let jobs: Vec<rules::Job> = working.iter().filter(|(of, _)| of == device).map(|(_, job)| job.clone()).collect();
        match pill::queue_of(&core.patterns.actions, &jobs, &more) {
            Ok(pills) => {
                let shown: Vec<Value> = changes.iter().cloned().chain(pills.into_iter().map(|one| json!(one))).collect();
                stage.queue(device, &shown);
            }
            Err(why) => tracing::error!(target: LOG, "the pills of the queue could not be made: {why}"),
        }
        if actions.borrow().work_open.contains(device) {
            dev::show_work(actions, device);
        }
    }
}

/// Takes the question of the queue off the device (`_clear_queue_question`).
pub fn clear_queue_question(actions: &ActionsRef, device: &str) {
    actions.borrow_mut().queue_own.cards.remove(device);
    if let Some(phone) = actions.borrow().phones.get(device) {
        phone.borrow().context.borrow_mut().queue.choices.clear();
    }
}

/// The card of a question of the queue, or of why there is none.
fn card(actions: &ActionsRef, device: &str, title: &str, words: &str, buttons: Vec<Value>, rows: bool) {
    let at = core_of(actions).clock.wall();
    let mut card = json!({"id": "job-ask", "kind": "repair", "at": at, "title": title, "text": words, "asked": true, "buttons": buttons});
    if rows && let Some(card) = card.as_object_mut() {
        card.insert("rows".to_owned(), true.into());
    }
    let stage = Rc::clone(&actions.borrow().stage);
    stage.card(device, &card);
}

fn button(label: &str, value: &str, does: &str) -> Value {
    json!({"label": label, "do": does, "value": value})
}

fn not_taken(actions: &ActionsRef, device: &str) {
    clear_queue_question(actions, device);
    let why = "휴대폰이 연결되고 보스와 단둘이 있을 때 다시 눌러 주세요.";
    card(actions, device, "결정을 받지 않았어요", why, Vec::new(), false);
}

/// A question of a job of the queue as his screen has it.
#[derive(Debug)]
struct Offered {
    jid: String,
    title: String,
    strict: bool,
    words: String,
    /// What each button reads and says.
    buttons: Vec<(&'static str, String)>,
}

/// What the queue knows of a job as he can decide it on this device, or why he cannot.
fn offered(job: &Map<String, Value>, device: &str) -> Result<Result<Offered, &'static str>, Stop> {
    const NONE: &str = "지금 확인할 수 있는 질문이 없어요.";
    let missing = |name: &str| Stop::Failed(format!("a job of the queue without its {name}").into());
    let word = |name: &str| job.get(name).and_then(Value::as_str).ok_or_else(|| missing(name));
    if job.is_empty() || word("device")? != device || !matches!(word("state")?, "awaiting_user" | "uncertain") {
        return Ok(Err(NONE));
    }
    let jid = word("id")?.to_owned();
    let (words, buttons) = if word("state")? == "uncertain" {
        let n = job.get("resolve_effect").map(value::str).ok_or_else(|| missing("resolve_effect"))?;
        let choices = [("했어요", "applied"), ("하지 않았어요", "not_applied"), ("그만 묻기", "dismiss")];
        let buttons = choices.map(|(label, verb)| (label, format!("{verb}:{jid}:{n}")));
        ("이미 했는지 알 수 없어요. 어떻게 할까요?".to_owned(), buttons.into())
    } else {
        let effects = job.get("effects").and_then(Value::as_array).ok_or_else(|| missing("effects"))?;
        let number = |effect: &Value| effect.get("n").and_then(Value::as_i64);
        let mut proposed = None;
        for effect in effects {
            let state = effect.get("state").and_then(Value::as_str).ok_or_else(|| missing("effect state"))?;
            if state != "proposed" {
                continue;
            }
            let n = number(effect).ok_or_else(|| missing("effect number"))?;
            if proposed.is_none_or(|(lowest, _)| n < lowest) {
                proposed = Some((n, effect));
            }
        }
        let Some((n, effect)) = proposed else { return Ok(Err("결정할 내용이 없어요.")) };
        let mut buttons = vec![("하지 않기", format!("no:{jid}:{n}"))];
        let words = match effect.get("payload_text").and_then(Value::as_str) {
            None => "결정할 내용을 읽을 수 없어서 승인할 수 없어요.".to_owned(),
            Some(payload) if payload.chars().count() > PAYLOAD_CHARS => "결정할 내용이 너무 길어서 승인할 수 없어요.".to_owned(),
            Some(payload) => {
                buttons.insert(0, ("하기", format!("yes:{jid}:{n}:{}", mac::sha256_hex(payload.as_bytes()))));
                payload.to_owned()
            }
        };
        (words, buttons)
    };
    let strict = job.get("strict").map(value::truthy).ok_or_else(|| missing("strict"))?;
    Ok(Ok(Offered { jid, title: word("title")?.to_owned(), strict, words, buttons }))
}

/// Sends what he has decided with the button `value` of the card that is up.
async fn decide(client: &JobQueue, value: &str) -> Result<QueueAnswer, Stop> {
    let wrong = || Stop::Failed("a button the queue does not have".into());
    let mut parts = value.split(':');
    let (Some(verb), Some(jid), Some(number)) = (parts.next(), parts.next(), parts.next()) else { return Err(wrong()) };
    let n: i64 = number.parse().map_err(|_bad| wrong())?;
    match verb {
        "yes" => client.approve(jid, n, parts.next().ok_or_else(wrong)?).await,
        "no" => client.decline(jid, n).await,
        _ => client.resolve(jid, n, verb).await,
    }
}

/// He has pressed a button about a job of the queue (`_queue_press`).
///
/// # Errors
/// What the queue raises.
pub async fn queue_press(actions: &ActionsRef, device: &str, does: &str, value: &str) -> Result<(), Stop> {
    let Some(client) = client_of(actions) else { return Ok(()) };
    let session = actions.borrow().phones.get(device).map(Rc::clone);
    let not_alone = |phone: &PhoneRef| {
        let phone = phone.borrow();
        phone.closed || phone.has_guests()
    };
    let Some(session) = session.filter(|session| !not_alone(session)) else {
        not_taken(actions, device);
        return Ok(());
    };
    if does == "job_answer" && session.borrow().context.borrow().queue.choices.contains(value) {
        clear_queue_question(actions, device); // one decision per card
        let reply = decide(&client, value).await?;
        if !reply.code.is_empty() {
            let words = match reply.code.as_str() {
                "unknown" => "결정이 대기열에 도착했는지 알 수 없어요.",
                "unavailable" => "지금은 대기열에 닿지 않아요.",
                _ => "대기열이 이 결정을 받지 않았어요.",
            };
            card(actions, device, "결정 결과", words, Vec::new(), false);
        }
        return Ok(());
    }
    clear_queue_question(actions, device);
    let mut value = if does == "job_answer" {
        let mut parts = value.splitn(3, ':');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(_), Some(jid), Some(_)) => jid.to_owned(),
            _ => String::new(),
        }
    } else {
        value.to_owned()
    };
    if value == "0" {
        let asking: Vec<(String, String)> = client
            .pills(device)
            .iter()
            .filter(|pill| pill.get("do").and_then(Value::as_str) == Some("job_ask"))
            .map(|pill| (pill.get("t").map(value::str).unwrap_or_default(), pill.get("id").map(value::str).unwrap_or_default()))
            .collect();
        if asking.len() > 1 {
            let buttons = asking.iter().map(|(title, id)| button(title, id, "job_ask")).collect();
            card(actions, device, "결정해야 할 일", "", buttons, true);
            return Ok(());
        }
        if let Some((_, id)) = asking.into_iter().next() {
            value = id;
        }
    }
    let looked = client.inspect(&value).await?;
    let newest = phones::phone(actions, &session);
    if !Rc::ptr_eq(&newest, &session) || not_alone(&session) {
        not_taken(actions, device);
        return Ok(());
    }
    let job = match looked {
        // the question may well stand: the pill stays, and a later press opens it
        Looked::Away => {
            card(actions, device, "결정을 열지 못했어요", "지금은 대기열에 닿지 않아요.", Vec::new(), false);
            return Ok(());
        }
        Looked::None => Map::new(),
        Looked::Job(job) => job,
    };
    let question = match offered(&job, device)? {
        Ok(question) => question,
        Err(why) => {
            card(actions, device, "결정을 열지 못했어요", why, Vec::new(), false);
            return Ok(());
        }
    };
    if question.strict {
        hush(actions, &session);
    }
    session.borrow().context.borrow_mut().queue.choices = question.buttons.iter().map(|(_, value)| value.clone()).collect();
    actions.borrow_mut().queue_own.cards.insert(device.to_owned(), question.jid);
    let buttons = question.buttons.iter().map(|(label, value)| button(label, value, "job_answer")).collect();
    card(actions, device, &question.title, &question.words, buttons, false);
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, Value, json};
    use velody_logic::mac;

    use super::{Offered, offered};

    fn job(state: &str, effects: Value) -> Map<String, Value> {
        let job = json!({"id": "q-1", "device": "fold", "strict": false, "title": "Garden", "state": state, "effects": effects});
        job.as_object().cloned().unwrap_or_default()
    }

    fn shown(job: &Map<String, Value>) -> Offered {
        match offered(job, "fold") {
            Ok(Ok(question)) => question,
            other => panic!("no question: {other:?}"),
        }
    }

    #[test]
    fn the_yes_button_holds_the_hash_of_what_he_reads_and_the_first_proposal_counts() {
        let effects = json!([{"n": 3, "state": "proposed", "payload_text": "later"}, {"n": 2, "state": "proposed", "payload_text": "send it"},
                             {"n": 1, "state": "applied", "payload_text": "done"}]);
        let question = shown(&job("awaiting_user", effects));
        assert_eq!(question.words, "send it");
        let hash = mac::sha256_hex(b"send it");
        assert_eq!(question.buttons, [("하기", format!("yes:q-1:2:{hash}")), ("하지 않기", "no:q-1:2".to_owned())]);
    }

    #[test]
    fn what_cannot_be_read_whole_cannot_be_approved() {
        let long = "가".repeat(2001);
        for effects in [json!([{"n": 1, "state": "proposed", "payload_text": long}]), json!([{"n": 1, "state": "proposed"}])] {
            assert_eq!(shown(&job("awaiting_user", effects)).buttons, [("하지 않기", "no:q-1:1".to_owned())]);
        }
    }

    #[test]
    fn no_question_of_another_device_or_of_a_job_that_asks_nothing() {
        let effects = json!([{"n": 1, "state": "proposed", "payload_text": "x"}]);
        for (job, device) in [(job("awaiting_user", effects.clone()), "tablet"), (job("running", effects), "fold")] {
            assert!(matches!(offered(&job, device), Ok(Err("지금 확인할 수 있는 질문이 없어요."))), "{device}");
        }
        assert!(matches!(offered(&job("awaiting_user", json!([])), "fold"), Ok(Err("결정할 내용이 없어요."))));
    }
}
