//! S4, one stream and the course of an answer: `streams.py` `system_text`, `fonts`, `Stream`, and of `Answer` `__init__`,
//! `run`, `_know`, `_plan`, `_open`, `_set`, `_say_exactly`, `_chart_up`, `_charted`, `_great_parts`, `_main`, `_settle` and
//! `_words_at`; `cues.py` and `prompts.py`. The types: `answer.rs`. The rules of cues, prompts and answers: `velody-logic`.

#![allow(dead_code, reason = "S2, S3 and S11, which call these, are not all here; whoever collects the last of them takes this line away")]

use crate::answer::{Answer, Output, Stream};
use crate::between::{NewAnswer, NewStream};
use crate::models::{Line, Models, Said, Who};
use crate::painter::Fault;
use crate::state::Stage;
use crate::{direction, hands, painter};
use serde_json::Value;
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::fmt::Display;
use std::future;
use std::rc::Rc;
use velody_logic::cues::{self, CueParser, Patterns};
use velody_logic::prompts;
use velody_logic::py::date::DateTime;
use velody_logic::streams::{self as rules, AHEAD, Next, Opening, Wrong};
use velody_logic::{charts, phrases, sys};
use velody_out::model_choice;
use velody_serve::{Cancel, Clock, Queue, Stop, Task, TaskSet, WhenFull, until};

/// What orders the pictures and drawings a cue names: the cue, whether pictures may be painted, and photos changed.
pub(crate) type Paint = Rc<dyn Fn(&str, bool, bool) -> Result<String, Fault>>;

/// What `streams.py` keeps for the whole process.
pub(crate) struct Process {
    /// The `child.run()` tasks of those who read a stream.
    pub reading: TaskSet,
    /// What carries a request to a model when it is not `velody_out`'s: a script, in a test.
    pub line: Option<Line>,
    /// What orders pictures when it is not the painter: a script, in a test.
    pub paint: Option<Paint>,
    /// `system_text()`, read once.
    pub system: OnceCell<Rc<str>>,
    /// `fonts()`, read once.
    pub fonts: OnceCell<Rc<BTreeMap<String, String>>>,
    patterns: OnceCell<Rc<Patterns>>,
    phrases: OnceCell<Rc<phrases::Patterns>>,
    /// The boss's choice of models (`model_choice`).
    pub choice: OnceCell<Rc<model_choice::Models>>,
}

impl Default for Process {
    fn default() -> Self {
        Self {
            reading: TaskSet::new(&Cancel::new(), sys::report),
            line: None,
            paint: None,
            system: OnceCell::new(),
            fonts: OnceCell::new(),
            patterns: OnceCell::new(),
            phrases: OnceCell::new(),
            choice: OnceCell::new(),
        }
    }
}

/// What a rule raised, as the error a task ends with: the name of Python's exception, never his words.
pub(crate) fn raised(wrong: Wrong) -> Stop {
    Stop::Failed(wrong.py_exception().unwrap_or("a pattern failed").into())
}

/// `str(exc)[:200]`.
fn short(why: impl Display) -> String {
    why.to_string().chars().take(200).collect()
}

/// The patterns of the cues, compiled once.
pub(crate) fn patterns(stage: &Rc<RefCell<Stage>>) -> Result<Rc<Patterns>, Stop> {
    let stage = stage.borrow();
    let kept = &stage.streams.patterns;
    if let Some(patterns) = kept.get() {
        return Ok(Rc::clone(patterns));
    }
    let patterns = Rc::new(Patterns::load().map_err(|why| Stop::Failed(why.into()))?);
    Ok(Rc::clone(kept.get_or_init(|| patterns)))
}

pub(crate) fn clock(stage: &Rc<RefCell<Stage>>) -> Clock {
    stage.borrow().clock.clone()
}

/// `time.strftime` reads this: the wall clock in the time of the machine.
pub(crate) fn today(stage: &Rc<RefCell<Stage>>) -> Result<DateTime, Stop> {
    Ok(DateTime::from_timestamp(clock(stage).wall())?)
}

fn catalog(stage: &Rc<RefCell<Stage>>) -> Result<Vec<Value>, Stop> {
    let path = stage.borrow().config.data.join("fonts/catalog.json");
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

/// The system prompt of the screen.
fn system_text(stage: &Rc<RefCell<Stage>>) -> Result<Rc<str>, Stop> {
    if let Some(text) = stage.borrow().streams.system.get() {
        return Ok(Rc::clone(text));
    }
    let catalog = Value::Array(catalog(stage)?);
    let feelings = direction::feelings(stage)?;
    let text = Rc::<str>::from(prompts::system_prompt(&catalog, &feelings)?);
    Ok(Rc::clone(stage.borrow().streams.system.get_or_init(|| text)))
}

/// The typefaces that are there, and of which kind they are.
pub(crate) fn fonts(stage: &Rc<RefCell<Stage>>) -> Result<Rc<BTreeMap<String, String>>, Stop> {
    if let Some(fonts) = stage.borrow().streams.fonts.get() {
        return Ok(Rc::clone(fonts));
    }
    let named = |face: &Value, name: &str| face.get(name).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| raised(Wrong::Key));
    let fonts = catalog(stage)?
        .iter()
        .map(|face| Ok((named(face, "family")?, named(face, "category")?)))
        .collect::<Result<BTreeMap<_, _>, Stop>>()?;
    Ok(Rc::clone(stage.borrow().streams.fonts.get_or_init(|| Rc::new(fonts))))
}

impl Output {
    /// One cue, or the end, goes to every subscriber.
    fn send(&self, cue: Option<&str>) {
        if self.subs.is_empty() {
            return;
        }
        let cue: Option<Rc<str>> = cue.map(Rc::from);
        for sub in &self.subs {
            // it has no bound and refuses nothing
            drop(sub.put(cue.clone(), WhenFull::Refuse));
        }
    }

    /// `subscribe`: a queue of what comes, with `cues` so far if they are to be replayed.
    fn follow(&mut self, cues: &[String], replay: bool) -> Queue<Option<Rc<str>>> {
        let queue = Queue::unbounded(); // as today
        if replay {
            for cue in cues {
                drop(queue.put(Some(cue.as_str().into()), WhenFull::Refuse));
            }
            if *self.done.borrow() {
                drop(queue.put(None, WhenFull::Refuse));
            }
        }
        self.subs.push(queue.clone());
        queue
    }
}

/// It is read and told while models are called; nobody then holds the stream borrowed to change it.
impl Who for RefCell<Stream> {
    fn model(&self) -> String {
        self.borrow().model.clone()
    }

    fn system(&self) -> String {
        self.borrow().system.clone()
    }

    fn prompt(&self) -> String {
        self.borrow().rules.prompt()
    }

    fn limit(&self) -> u32 {
        u32::try_from(self.borrow().limit).unwrap_or(u32::MAX)
    }

    fn eager(&self) -> bool {
        self.borrow().eager
    }

    fn hurried(&self) -> bool {
        self.borrow().hurried
    }

    fn rank(&self) -> i64 {
        self.borrow().rules.rank
    }

    fn stop(&self) -> Cancel {
        self.borrow().out.stop.clone()
    }

    fn queued(&self, seconds: f64) {
        self.borrow_mut().queued += seconds;
    }

    fn spoken_by(&self, model: &str) {
        model.clone_into(&mut self.borrow_mut().spoken_by);
    }
}

pub(crate) fn new_stream(stage: &Rc<RefCell<Stage>>, new: NewStream) -> Result<Rc<RefCell<Stream>>, Stop> {
    let system = match new.system.filter(|system| !system.is_empty()) {
        Some(system) => system,
        None => system_text(stage)?.as_ref().to_owned(),
    };
    let started = clock(stage).mono();
    Ok(Rc::new(RefCell::new(Stream {
        id: new.id,
        spoken_by: new.model.clone(),
        model: new.model,
        system,
        situation: new.situation,
        limit: new.limit,
        eager: false,
        hurried: false,
        may: Rc::new(|| Ok((true, true))),
        rules: rules::Stream { user: new.user, started, rank: new.rank, ..rules::Stream::default() },
        nexts: Vec::new(),
        queued: 0.0,
        first_word: None,
        chars: 0,
        out: Output::default(),
    })))
}

pub(crate) fn new_answer(stage: &Rc<RefCell<Stage>>, new: NewAnswer) -> Result<Rc<RefCell<Answer>>, Stop> {
    system_text(stage)?; // Python reads it when the first is made, and fails there
    let phrases = {
        let stage = stage.borrow();
        let kept = &stage.streams.phrases;
        match kept.get() {
            Some(phrases) => Rc::clone(phrases),
            None => {
                let phrases = Rc::new(phrases::Patterns::load().map_err(|why| Stop::Failed(why.into()))?);
                Rc::clone(kept.get_or_init(|| phrases))
            }
        }
    };
    let now = clock(stage).mono();
    let rules = rules::Answer {
        stream: rules::Stream { started: now, rank: new.rank, ..rules::Stream::default() },
        id: new.id,
        in_3d: phrases.in_3d(&new.ask),
        ask: new.ask,
        data: Value::Object(new.data),
        hello: Value::Object(new.hello),
        choices: new.choices,
        optional: new.optional,
        asked: now,
        ..rules::Answer::default()
    };
    Ok(Rc::new(RefCell::new(Answer {
        rules,
        model: new.model,
        situation: new.situation,
        facts: new.facts,
        before: new.before,
        past: new.past,
        ..Answer::default()
    })))
}

/// Every cue from the first (`replay`) or from now, and `None` at the end (`subscribe`).
pub(crate) fn subscribe(answer: &Rc<RefCell<Answer>>, replay: bool) -> Queue<Option<Rc<str>>> {
    let mut answer = answer.borrow_mut();
    let Answer { rules, out, .. } = &mut *answer;
    out.follow(&rules.stream.cues, replay)
}

pub(crate) fn subscribe_stream(stream: &Rc<RefCell<Stream>>, replay: bool) -> Queue<Option<Rc<str>>> {
    let mut stream = stream.borrow_mut();
    let Stream { rules, out, .. } = &mut *stream;
    out.follow(&rules.cues, replay)
}

/// The cues that a rule of `velody_logic::streams::Answer` has added since the last one go to whoever follows, and what it
/// says has happened is told to those who wait for it.
pub(crate) fn publish(answer: &Rc<RefCell<Answer>>) {
    let mut answer = answer.borrow_mut();
    let Answer { rules, out, published, lit, worded, told, .. } = &mut *answer;
    if rules.lit {
        lit.cancel();
    }
    if rules.worded {
        worded.cancel();
    }
    if rules.told {
        told.cancel();
    }
    for cue in rules.stream.cues.iter().skip(*published) {
        out.send(Some(cue));
    }
    *published = rules.stream.cues.len();
}

/// One rule of the answer, and what it showed goes out before anything else can happen, also when it failed halfway.
pub(crate) fn ruled<T>(answer: &Rc<RefCell<Answer>>, rule: impl FnOnce(&mut rules::Answer) -> Result<T, Wrong>) -> Result<T, Stop> {
    let out = rule(&mut answer.borrow_mut().rules);
    publish(answer);
    out.map_err(raised)
}

/// The light it stands in, its own or its host's.
pub(crate) fn light_here(answer: &Rc<RefCell<Answer>>) -> String {
    let answer = answer.borrow();
    let host = answer.host.as_ref().map(|host| host.borrow().rules.scene.clone());
    answer.rules.light_here(host.as_deref()).to_owned()
}

/// Draws what there is to draw; run again, it goes on with what has been asked of it since (`Answer.run`).
pub(crate) async fn run(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, cancel: &Cancel) -> Result<(), Stop> {
    {
        let mut answer = answer.borrow_mut();
        answer.rules.running = true;
        answer.out.done.send_replace(false);
    }
    let end = course(stage, answer, cancel).await;
    if let Err(Stop::Failed(why)) = &end {
        let mut answer = answer.borrow_mut();
        answer.out.error = Some(short(why));
        sys::report(format_args!("streams: answer {} failed: {why}", answer.rules.id));
    }
    let clock = clock(stage);
    answer.borrow_mut().rules.leave(clock.mono());
    publish(answer);
    {
        let mut answer = answer.borrow_mut();
        answer.rules.running = false;
        answer.out.send(None);
        answer.out.done.send_replace(true);
    }
    if matches!(end, Err(Stop::Cancelled)) {
        return Err(Stop::Cancelled);
    }
    let answer = answer.borrow();
    let served = answer.served.iter().map(String::as_str).collect::<Vec<_>>().join("+");
    sys::report(format_args!(
        "streams: answer {} by {} done in {:.1}s, first cue {:.1}s: {}",
        answer.rules.id,
        if served.is_empty() { "nobody" } else { &served },
        clock.mono() - answer.rules.stream.started,
        answer.rules.stream.first_cue.filter(|after| *after != 0.0).unwrap_or(-1.0),
        if answer.private { "" } else { &answer.rules.idea },
    ));
    Ok(())
}

async fn course(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, cancel: &Cancel) -> Result<(), Stop> {
    if answer.borrow().rules.opened {
        hands::lay_ground(stage, answer)?;
        hands::put_up(stage, answer)?;
    }
    hands::grouped(answer, cancel, async |cancel: &Cancel| {
        let (opened, kid) = {
            let answer = answer.borrow();
            (answer.rules.opened, answer.rules.kid)
        };
        if !opened {
            if kid {
                let p = patterns(stage)?;
                let now = clock(stage).mono();
                let cue = r#"<cue op="velody" id="velody" place="0.3 0.25 0.4 0.5" mood="think"></cue>"#;
                ruled(answer, |rules| rules.show(&p, cue.to_owned(), now))?;
            }
            if know(stage, answer, cancel).await? {
                answer.borrow_mut().rules.opened = true;
                open(stage, answer, cancel).await?;
            }
        }
        Ok(())
    })
    .await?;
    // what was prepared in its first form and is wanted now
    hands::grouped(answer, cancel, async |_: &Cancel| {
        let rest: Vec<String> = {
            let answer = answer.borrow();
            let named = answer.rules.hands.0.iter().map(|(name, _)| name);
            named.filter(|name| !answer.rules.refined.contains(*name)).cloned().collect()
        };
        for name in rest {
            hands::make_richer(stage, answer, &name)?;
        }
        Ok(())
    })
    .await?;
    loop {
        let why = answer.borrow_mut().rules.changes.pop();
        let Some(why) = why else { return Ok(()) };
        hands::revise(stage, answer, &why, "", cancel).await?;
    }
}

/// Waits for the facts; meanwhile it is settled in which light and with which pictures they will be shown.
async fn know(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, cancel: &Cancel) -> Result<bool, Stop> {
    let plans = !answer.borrow().rules.optional && answer.borrow().pop.is_none();
    if plans {
        begin_plan(stage, answer)?;
    }
    let facts = answer.borrow_mut().facts.take();
    let Some(mut facts) = facts else {
        // a wait that was broken off cancelled Python's future: a second wait raises at once
        return if answer.borrow().facts_lost { Err(Stop::Cancelled) } else { Ok(true) };
    };
    let found = match until(cancel, &mut facts).await {
        Ok(Ok(found)) => found,
        // nobody will ever say: Python waits until it is told to stop
        Ok(Err(_)) => return until(cancel, future::pending()).await.map_err(Stop::from),
        Err(cancelled) => {
            let mut answer = answer.borrow_mut();
            match facts.try_recv() {
                // they came in the same moment: Python's future keeps them for whoever asks again
                Ok(found) => {
                    let (tell, told) = tokio::sync::oneshot::channel();
                    drop(tell.send(found));
                    answer.facts = Some(told);
                }
                Err(_) => answer.facts_lost = true,
            }
            return Err(cancelled.into());
        }
    };
    let mut answer = answer.borrow_mut();
    let Some(found) = found else {
        // it became something else, a song for instance; asked again it says so again
        let (tell, told) = tokio::sync::oneshot::channel();
        drop(tell.send(None));
        answer.facts = Some(told);
        if let Some(plan) = &answer.plan {
            plan.cancel();
        }
        return Ok(false);
    };
    let Value::Object(found) = found else { return Err(raised(Wrong::Type)) };
    answer.rules.know(found).map_err(raised)?;
    Ok(true)
}

/// Starts `_plan` in the group of the answer.
fn begin_plan(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>) -> Result<(), Stop> {
    let (s, a) = (Rc::clone(stage), Rc::clone(answer));
    let task = hands::work(answer)?.spawn("plan", |cancel| async move { plan(&s, &a, &cancel).await })?;
    answer.borrow_mut().plan = Some(task);
    Ok(())
}

/// The light, the place of everything, and the names of the two great parts; without a light if it stands in another one's.
async fn plan(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, cancel: &Cancel) -> Result<(), Stop> {
    let p = patterns(stage)?;
    let now = today(stage)?;
    let shares = {
        let answer = answer.borrow();
        answer.host.is_some() || !answer.rules.scene.is_empty()
    };
    let (name, prompt) = if shares {
        let answer = answer.borrow();
        let space = answer.rules.space().map_err(raised)?;
        ("names", prompts::names_prompt(&answer.rules.ask, &space)?)
    } else {
        let answer = answer.borrow();
        let rules = &answer.rules;
        ("light", prompts::light_prompt(&rules.ask, &rules.hello, answer.before.as_deref(), &answer.past, now)?)
    };
    let child = hands::child(stage, answer, name, prompt, None)?;
    let mut reading = hands::read(stage, answer, child);
    while let Some(cue) = reading.next(cancel).await? {
        let now = clock(stage).mono();
        ruled(answer, |rules| rules.planned_cue(&p, cue.as_ref().to_owned(), now))?;
    }
    Ok(())
}

/// The words of the answer, begun with the facts and put up in their light.
async fn open(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, cancel: &Cancel) -> Result<(), Stop> {
    let p = patterns(stage)?;
    let (optional, waits) = {
        let answer = answer.borrow();
        (answer.rules.optional, !answer.rules.optional && answer.pop.is_none())
    };
    if !optional {
        let rules = &mut answer.borrow_mut().rules;
        let facts = rules.data.as_object().ok_or_else(|| raised(Wrong::Attribute))?;
        // what is sold is to be seen, not measured
        rules.chart = if facts.contains_key("goods") { None } else { charts::of(&rules.ask, facts).map_err(|why| raised(why.into()))? };
    }
    let settled = if waits {
        let (s, a) = (Rc::clone(stage), Rc::clone(answer));
        Some(hands::work(answer)?.spawn("settle", |cancel| async move { settle(&s, &a, &cancel).await })?)
    } else {
        None
    };
    let known = {
        let answer = answer.borrow();
        let rules = &answer.rules;
        if rules.optional || !rules.choices.is_empty() {
            false
        } else {
            let facts = rules.data.as_object().ok_or_else(|| raised(Wrong::Attribute))?;
            // what is known needs nobody to say it
            charts::words(&rules.ask, facts).map_err(|why| raised(why.into()))?.is_some_and(|said| !said.is_empty())
        }
    };
    if known {
        if let Some(settled) = &settled {
            wait_for(settled, cancel).await?;
        }
        let (fonts, now) = (fonts(stage)?, clock(stage).mono());
        ruled(answer, |rules| rules.say_exactly(&p, &fonts, now))?;
        return Ok(());
    }
    let prompt = {
        let light = prompts::unify(&light_here(answer))?;
        let now = today(stage)?;
        let answer = answer.borrow();
        let rules = &answer.rules;
        let space = rules.space().map_err(raised)?;
        prompts::opening_prompt(&rules.ask, &rules.data, &space, &light, &rules.choices, rules.optional, now)?
    };
    let child = hands::child(stage, answer, "open", prompt, None)?;
    let mut reading = hands::read(stage, answer, child);
    while let Some(cue) = reading.next(cancel).await? {
        if let Some(settled) = &settled {
            {
                let mut answer = answer.borrow_mut();
                if answer.rules.stream.rank != AHEAD {
                    answer.rules.worded = true;
                    answer.worded.cancel();
                }
            }
            wait_for(settled, cancel).await?;
        }
        let fonts = fonts(stage)?;
        let opening = answer.borrow().rules.opening(&p, cue.as_ref().to_owned(), &fonts).map_err(raised)?;
        let now = clock(stage).mono();
        match opening {
            Opening::Light(cue) => {
                ruled(answer, |rules| rules.show(&p, cue, now))?;
                begin_plan(stage, answer)?;
                settle(stage, answer, cancel).await?;
            }
            Opening::Show(cue) => ruled(answer, |rules| rules.show(&p, cue, now))?,
            Opening::Nothing => {}
        }
    }
    Ok(())
}

/// `await task` of one of the group: when it has failed, so does whoever waited.
async fn wait_for(task: &Task, cancel: &Cancel) -> Result<(), Stop> {
    until(cancel, task.done()).await?;
    if cancel.is_cancelled() { Err(Stop::Cancelled) } else { Ok(()) }
}

/// As soon as the light is up, the place of everything is known.
async fn settle(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, cancel: &Cancel) -> Result<(), Stop> {
    let p = patterns(stage)?;
    if !ruled(answer, rules::Answer::charted)? {
        let (lit, worded) = {
            let answer = answer.borrow();
            let lit = answer.host.as_ref().map_or_else(|| answer.lit.clone(), |host| host.borrow().lit.clone());
            (lit, answer.worded.clone())
        };
        let clock = clock(stage);
        until(cancel, async {
            tokio::task::yield_now().await; // as `asyncio.wait`, also when one is set already
            let first = async {
                tokio::select! {
                    () = lit.cancelled() => {}
                    () = worded.cancelled() => {}
                }
            };
            // late is as good as either
            drop(clock.timeout(rules::LIGHT_S, first).await);
        })
        .await?;
    }
    let lead = answer.borrow().rules.words_at(&p).map_err(raised)?;
    hands::compose(stage, answer, lead)
}

/// The hands of the great picture and of Velody begin as soon as both have a name (`_great_parts`).
pub(crate) async fn great_parts(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, cancel: &Cancel) -> Result<(), Stop> {
    let plan = answer.borrow().plan.clone().ok_or_else(|| raised(Wrong::Type))?;
    let clock = clock(stage);
    until(cancel, async {
        tokio::task::yield_now().await;
        drop(clock.timeout(rules::NAMES_S, plan.done()).await);
    })
    .await?;
    let parts = answer.borrow().rules.great_parts().map_err(raised)?;
    for (part, place, brief) in parts {
        hands::name(stage, answer, part, &place, &brief)?;
    }
    Ok(())
}

/// Runs what a stream says into its cues until it ends; the error is kept in it.
async fn draw(stage: &Rc<RefCell<Stage>>, stream: &Rc<RefCell<Stream>>, cancel: &Cancel) -> Result<(), Stop> {
    let p = patterns(stage)?;
    let models = {
        let stage = stage.borrow();
        let mut models = Models::new(stage.models.clone(), stage.clock.clone(), &stage.config.chat_url);
        if let Some(line) = &stage.streams.line {
            models.line = Rc::clone(line);
        }
        models
    };
    let clock = clock(stage);
    let who: Rc<RefCell<Stream>> = Rc::clone(stream);
    let mut speech = models.speak(who);
    let mut parser = CueParser::new();
    loop {
        match until(cancel, speech.next()).await?? {
            None => return Ok(()),
            Some(Said::Anew) => parser = CueParser::new(),
            Some(Said::Text(text)) => {
                {
                    let mut stream = stream.borrow_mut();
                    let after = clock.mono() - stream.rules.started;
                    stream.first_word.get_or_insert(after);
                    stream.chars = stream.chars.saturating_add(text.chars().count());
                }
                for raw in parser.feed(&p, &text).map_err(|why| raised(why.into()))? {
                    take(stage, &p, stream, &raw)?;
                }
            }
        }
    }
}

/// One cue of a model, cleaned, with its pictures ordered, goes to those who follow the stream.
fn take(stage: &Rc<RefCell<Stage>>, p: &Patterns, stream: &Rc<RefCell<Stream>>, raw: &str) -> Result<(), Stop> {
    let may = Rc::clone(&stream.borrow().may);
    let (paint, change) = may().map_err(raised)?;
    let Some(cue) = cues::scrub(p, raw).map_err(|why| raised(why.into()))? else { return Ok(()) };
    let hook = stage.borrow().streams.paint.clone();
    let cue = match hook {
        Some(hook) => hook(&cue, paint, change)?,
        None => {
            let studio = painter::studio(stage);
            let cue = studio.order_pictures(&cue, paint, change)?;
            studio.order_drawings(&cue)?
        }
    };
    let attr = |name| cues::attr(p, &cue, name).map_err(|why| raised(why.into()));
    let next = if attr("op")?.as_deref() == Some("next") { Some(Next { key: attr("key")?, ask: attr("ask")? }) } else { None };
    let now = clock(stage).mono();
    let mut stream = stream.borrow_mut();
    stream.nexts.extend(next);
    stream.out.send(Some(&cue));
    stream.rules.emit(cue, now);
    Ok(())
}

/// One model call to its end (`Stream.run`).
pub(crate) async fn run_stream(stage: &Rc<RefCell<Stage>>, stream: &Rc<RefCell<Stream>>, cancel: &Cancel) -> Result<(), Stop> {
    let end = draw(stage, stream, cancel).await;
    let mut stream = stream.borrow_mut();
    let cancelled = match end {
        Ok(()) => false,
        Err(Stop::Cancelled) => true,
        // the rest of the screen goes on
        Err(Stop::Failed(why)) => {
            let why = short(why);
            sys::report(format_args!("streams: stream {} failed: {why}", stream.id));
            stream.out.error = Some(why);
            false
        }
    };
    stream.out.send(None);
    stream.out.done.send_replace(true);
    if cancelled {
        return Err(Stop::Cancelled);
    }
    let seconds = |after: Option<f64>| after.filter(|after| *after != 0.0).unwrap_or(-1.0);
    sys::report(format_args!(
        "streams: stream {} {} done: {} cues, {} chars, in line {:.1}s, first word {:.1}s, first cue {:.1}s, total {:.1}s",
        stream.id,
        stream.spoken_by,
        stream.rules.cues.len(),
        stream.chars,
        stream.queued,
        seconds(stream.first_word),
        seconds(stream.rules.first_cue),
        clock(stage).mono() - stream.rules.started,
    ));
    Ok(())
}
