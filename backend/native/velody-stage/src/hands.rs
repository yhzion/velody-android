//! S5, composing the screen and the hands: the rest of `streams.py` `Answer`. What only reckons is a method of
//! `velody_logic::streams::Answer`; here is what starts, ends or follows a task around it.

#![allow(dead_code, reason = "S2, S3 and S11, which call these, are not all here; whoever collects the last of them takes this line away")]

use crate::answer::{Answer, Stream};
use crate::between::NewStream;
use crate::state::Stage;
use crate::streams::{self, clock, light_here, patterns, raised, ruled, today};
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use velody_logic::cues::{self, FULL};
use velody_logic::prompts::{self, Hand};
use velody_logic::streams::{self as rules, HANDS, RICHER, Start, Wrong};
use velody_logic::{charts, sys};
use velody_out::model_choice;
use velody_serve::{Cancel, Queue, Stop, Task, TaskSet, until};

/// The `asyncio.TaskGroup` of an answer that is drawn (`work`): what runs for it ends with it, and one that fails ends
/// the others and whoever waits in the group.
pub(crate) struct Work {
    tasks: TaskSet,
    /// Cancelled with the run, and when one of the group has failed.
    abort: Cancel,
    fault: Rc<RefCell<Option<Stop>>>,
    over: Cell<bool>,
}

impl Work {
    /// `create_task`, which raises when the group has ended.
    pub(crate) fn spawn<F>(&self, name: &'static str, body: impl FnOnce(Cancel) -> F) -> Result<Task, Stop>
    where
        F: Future<Output = Result<(), Stop>> + 'static,
    {
        if self.over.get() {
            return Err(Stop::Failed("the TaskGroup is finished".into()));
        }
        let (fault, abort) = (Rc::clone(&self.fault), self.abort.clone());
        Ok(self.tasks.spawn(name, |stop| {
            let work = body(stop);
            async move {
                if let Err(why @ Stop::Failed(_)) = work.await {
                    fault.borrow_mut().get_or_insert(why);
                    abort.cancel();
                }
                Ok(())
            }
        }))
    }
}

/// The group an answer's tasks are started in.
pub(crate) fn work(answer: &Rc<RefCell<Answer>>) -> Result<Rc<Work>, Stop> {
    answer.borrow().work.clone().ok_or_else(|| raised(Wrong::Attribute))
}

/// `async with asyncio.TaskGroup() as self.work`: `body` and what it starts, to the end of all of it. The error is that
/// of the first task that failed, or else of the body.
pub(crate) async fn grouped(
    answer: &Rc<RefCell<Answer>>,
    cancel: &Cancel,
    body: impl AsyncFnOnce(&Cancel) -> Result<(), Stop>,
) -> Result<(), Stop> {
    let abort = cancel.child_token();
    let group =
        Rc::new(Work { tasks: TaskSet::new(&abort, sys::report), abort: abort.clone(), fault: Rc::default(), over: Cell::new(false) });
    answer.borrow_mut().work = Some(Rc::clone(&group));
    let out = body(&abort).await;
    if out.is_err() {
        abort.cancel();
    }
    group.tasks.join().await;
    group.over.set(true);
    if cancel.is_cancelled() {
        return Err(Stop::Cancelled);
    }
    let fault = group.fault.borrow_mut().take();
    fault.map_or(out, Err)
}

/// A stream that draws for this answer (`_child`); `rank`: another than the answer's.
pub(crate) fn child(
    stage: &Rc<RefCell<Stage>>,
    answer: &Rc<RefCell<Answer>>,
    name: &str,
    user: String,
    rank: Option<i64>,
) -> Result<Rc<RefCell<Stream>>, Stop> {
    let (new, stop) = {
        let answer = answer.borrow();
        let new = NewStream {
            id: format!("{}-{name}", answer.rules.id),
            model: answer.model.clone(),
            user,
            situation: answer.situation.clone(),
            system: None,
            rank: rank.unwrap_or(answer.rules.stream.rank),
            limit: 6000,
        };
        (new, answer.out.stop.clone())
    };
    let stream = streams::new_stream(stage, new)?;
    {
        let mut stream = stream.borrow_mut();
        stream.out.stop = stop;
        stream.eager = rules::eager(name, stream.rules.rank);
        stream.hurried = stream.eager;
        // the answer holds the stream while it is read, so it is there whenever it is asked
        let answer = Rc::downgrade(answer);
        stream.may = Rc::new(move || answer.upgrade().map_or(Ok((false, false)), |answer| answer.borrow().rules.may()));
    }
    Ok(stream)
}

/// A stream that runs, and its cues (`_read`): it ends with whoever reads it.
pub(crate) struct Reading {
    answer: Rc<RefCell<Answer>>,
    child: Rc<RefCell<Stream>>,
    cues: Queue<Option<Rc<str>>>,
    task: Task,
}

/// Runs a stream and yields its cues (`_read`).
pub(crate) fn read(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, child: Rc<RefCell<Stream>>) -> Reading {
    answer.borrow_mut().children.push(Rc::clone(&child));
    let cues = streams::subscribe_stream(&child, true);
    let (s, c) = (Rc::clone(stage), Rc::clone(&child));
    let task = stage.borrow().streams.reading.spawn("stream", |cancel| async move { streams::run_stream(&s, &c, &cancel).await });
    Reading { answer: Rc::clone(answer), child, cues, task }
}

impl Reading {
    /// The next cue that may be shown; none when the stream has ended.
    pub(crate) async fn next(&mut self, cancel: &Cancel) -> Result<Option<Rc<str>>, Stop> {
        loop {
            let cue = until(cancel, self.cues.get()).await?;
            let child = self.child.borrow();
            let mut answer = self.answer.borrow_mut();
            let Some(cue) = cue else {
                // not even the answer itself came
                if let Some(why) = child.out.error.as_ref().filter(|why| !why.is_empty() && answer.rules.now.0.is_empty()) {
                    answer.out.error = Some(why.clone());
                }
                return Ok(None);
            };
            if !answer.served.contains(&child.spoken_by) {
                answer.served.insert(child.spoken_by.clone());
            }
            if charts::fake(&cue).map_err(|why| raised(why.into()))? {
                let shown = if answer.private { "" } else { cue.get(..cue.floor_char_boundary(300)).unwrap_or_default() };
                sys::report(format_args!("streams: {} drew a chart of its own, which nobody sees: {shown}", child.id));
                continue;
            }
            return Ok(Some(cue));
        }
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.task.cancel();
        self.answer.borrow_mut().children.retain(|child| !Rc::ptr_eq(child, &self.child));
    }
}

/// The place of the answer is known, and with it the room for everything else: the hands begin (`_compose`).
pub(crate) fn compose(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, lead: cues::Box) -> Result<(), Stop> {
    let p = patterns(stage)?;
    let now = clock(stage).mono();
    ruled(answer, |rules| rules.compose(&p, lead, now))?;
    let group = work(answer)?;
    let (s, a) = (Rc::clone(stage), Rc::clone(answer));
    group.spawn("great parts", |cancel| async move { streams::great_parts(&s, &a, &cancel).await })?;
    let (s, a) = (Rc::clone(stage), Rc::clone(answer));
    group.spawn("more", |cancel| async move { more(&s, &a, &cancel).await })?;
    Ok(())
}

/// One more small part, and what he may say next (`_more`).
async fn more(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, cancel: &Cancel) -> Result<(), Stop> {
    let p = patterns(stage)?;
    let told = answer.borrow().told.clone();
    let clock = clock(stage);
    // `wait_for` of an event that is set goes on without letting anything else run; the words may still come
    drop(until(cancel, clock.timeout(rules::WORDS_S, told.cancelled())).await?);
    // where it stands is settled now, also when a second light moves the rest
    let aside = answer.borrow().rules.taken.get(&"aside".to_owned()).copied();
    let prompt = {
        let now = today(stage)?;
        let host = light_here(answer);
        let answer = answer.borrow();
        let rules = &answer.rules;
        let (world, area) = rules.seen_by_more(Some(&host));
        prompts::more_prompt(&rules.ask, &rules.data, &rules.space().map_err(raised)?, &world, &area, now)?
    };
    let namer = child(stage, answer, "more", prompt, None)?;
    let model = fast_model(stage)?;
    {
        let mut namer = namer.borrow_mut();
        namer.model = model;
        prompts::NAMER.clone_into(&mut namer.system);
    }
    let mut reading = read(stage, answer, namer);
    while let Some(cue) = reading.next(cancel).await? {
        let now = clock.mono();
        if let Some((place, words)) = ruled(answer, |rules| rules.more_cue(&p, &cue, aside, now))? {
            name(stage, answer, "aside", &place, &words)?;
        }
    }
    Ok(())
}

/// `model_choice.chosen("fast")`.
fn fast_model(stage: &Rc<RefCell<Stage>>) -> Result<String, Stop> {
    let stage = stage.borrow();
    let choice = &stage.streams.choice;
    let models = choice.get_or_init(|| Rc::new(model_choice::Models::new(model_choice::BASE_URL, stage.config.models_file.clone())));
    Ok(models.chosen("fast")?)
}

/// A part has a name: its hand begins, unless the stage or the facts draw it (`_name`).
pub(crate) fn name(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, part: &str, place: &str, brief: &str) -> Result<(), Stop> {
    let now = clock(stage).mono();
    if charts::asks_for_one(brief).map_err(|why| raised(why.into()))? {
        let answer = answer.borrow();
        let shown = if answer.private { "" } else { brief };
        sys::report(format_args!("streams: {}: no hand draws a chart: {shown}", answer.rules.id));
    }
    match ruled(answer, |rules| rules.name(part, place, brief, now))? {
        Start::Nothing => {}
        Start::Richer => richer(stage, answer, part)?,
        Start::Hand => {
            let (s, a, part) = (Rc::clone(stage), Rc::clone(answer), part.to_owned());
            work(answer)?.spawn("hand", |cancel| async move { hand(&s, &a, &part, &cancel).await })?;
        }
    }
    Ok(())
}

/// The standing of the others, as a hand is told where they are.
fn places(rules: &rules::Answer, but: &str) -> Map<String, Value> {
    rules.places(but).map(|(name, place)| (name.to_owned(), Value::String(place))).collect()
}

/// The hand of one part (`_hand`).
async fn hand(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, part: &str, cancel: &Cancel) -> Result<(), Stop> {
    let prompt = {
        let now = today(stage)?;
        let light = light_here(answer);
        let answer = answer.borrow();
        let rules = &answer.rules;
        let (place, brief) = rules.hands.get(&part.to_owned()).ok_or_else(|| raised(Wrong::Key))?;
        let lead = rules.now.get(&Some("lead".to_owned()));
        let world: Vec<String> = [Some(&light), lead].into_iter().flatten().filter(|cue| !cue.is_empty()).cloned().collect();
        let space = rules.space().map_err(raised)?;
        let hands = rules.hands.0.iter().map(|(name, (place, brief))| (name.clone(), json!([place, brief]))).collect();
        let others = prompts::neighbours(&hands, part)?;
        let hand = Hand {
            hand_id: part.to_owned(),
            place: place.clone(),
            brief: brief.clone(),
            choices: rules.choices.clone(),
            standing: Some(places(rules, part)),
        };
        prompts::hand_prompt(&rules.ask, &rules.data, &space, &world, &hand, &others, now)?
    };
    let drawer = child(stage, answer, part, prompt, None)?;
    draw(stage, answer, part, drawer, cancel).await?;
    let now = clock(stage).mono();
    if ruled(answer, |rules| rules.hand_done(part, now))? {
        richer(stage, answer, part)?;
    }
    Ok(())
}

/// Starts `_refine`, which `_make_richer` has decided on.
fn richer(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, part: &str) -> Result<(), Stop> {
    let (s, a, name) = (Rc::clone(stage), Rc::clone(answer), part.to_owned());
    let task = work(answer)?.spawn("richer", |cancel| async move { refine(&s, &a, &name, &cancel).await })?;
    let mut answer = answer.borrow_mut();
    answer.refining.retain(|task| !task.is_done());
    answer.refining.push(task);
    Ok(())
}

pub(crate) fn make_richer(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, part: &str) -> Result<(), Stop> {
    if ruled(answer, |rules| rules.make_richer(part))? {
        richer(stage, answer, part)?;
    }
    Ok(())
}

/// The same part once more, now that all of it can be seen (`_refine`).
async fn refine(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, part: &str, cancel: &Cancel) -> Result<(), Stop> {
    let p = patterns(stage)?;
    let prompt = {
        let now = today(stage)?;
        let light = light_here(answer);
        let answer = answer.borrow();
        let rules = &answer.rules;
        let (place, _) = rules.hands.get(&part.to_owned()).ok_or_else(|| raised(Wrong::Key))?;
        let brief = rules.richer_brief(part).map_err(raised)?;
        let (mine, around) = rules.around(&p, part, Some(&light)).map_err(raised)?;
        let hand = Hand {
            hand_id: part.to_owned(),
            place: place.clone(),
            brief,
            choices: rules.choices.clone(),
            standing: Some(places(rules, part)),
        };
        prompts::richer_prompt(&rules.ask, &rules.data, &rules.space().map_err(raised)?, &hand, &mine, &around, now)?
    };
    let drawer = child(stage, answer, &format!("{part}+"), prompt, Some(RICHER))?;
    draw(stage, answer, part, drawer, cancel).await
}

/// What a hand writes goes where its part belongs (`_draw`).
async fn draw(
    stage: &Rc<RefCell<Stage>>,
    answer: &Rc<RefCell<Answer>>,
    part: &str,
    hand: Rc<RefCell<Stream>>,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let p = patterns(stage)?;
    // its area is the one it was given when it began
    let area = cues::box_(&p, answer.borrow().rules.hands.get(&part.to_owned()).map(|(place, _)| place.as_str()));
    let mut reading = read(stage, answer, hand);
    while let Some(cue) = reading.next(cancel).await? {
        let now = clock(stage).mono();
        ruled(answer, |rules| rules.drawn_cue(&p, part, area, cue.as_ref().to_owned(), now))?;
    }
    Ok(())
}

pub(crate) fn lay_ground(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>) -> Result<(), Stop> {
    let p = patterns(stage)?;
    let now = clock(stage).mono();
    ruled(answer, |rules| rules.lay_ground(&p, now))
}

pub(crate) fn put_up(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>) -> Result<(), Stop> {
    let p = patterns(stage)?;
    let now = clock(stage).mono();
    ruled(answer, |rules| rules.put_up(&p, now))
}

/// Says again what must change (`_revise`); `only`: the one part that may.
pub(crate) async fn revise(
    stage: &Rc<RefCell<Stage>>,
    answer: &Rc<RefCell<Answer>>,
    why: &str,
    only: &str,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let p = patterns(stage)?;
    let fonts = streams::fonts(stage)?;
    let now = clock(stage).mono();
    let Some(shown) = ruled(answer, |rules| rules.revision(&p, only, &fonts, now))? else { return Ok(()) };
    let prompt = {
        let now = today(stage)?;
        let answer = answer.borrow();
        let rules = &answer.rules;
        let room = if rules.room.0 == FULL { prompts::Room::Full } else { prompts::Room::Placed(rules.room.0) };
        prompts::revise_prompt(&rules.ask, &rules.data, &rules.hello, room, &shown, why, now)?
    };
    let again = child(stage, answer, "again", prompt, None)?;
    let mut reading = read(stage, answer, again);
    while let Some(cue) = reading.next(cancel).await? {
        let now = clock(stage).mono();
        ruled(answer, |rules| rules.revised(&p, cue.as_ref().to_owned(), only, &fonts, now))?;
    }
    Ok(())
}

/// Its facts or its room are not what they were.
pub(crate) fn change(answer: &Rc<RefCell<Answer>>, why: &str) {
    let mut answer = answer.borrow_mut();
    if answer.rules.change(why) {
        for task in &answer.refining {
            task.cancel();
        }
    }
}

/// What he asked about can be shown now, or better than before.
pub(crate) fn see(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>, materials: Value) -> Result<(), Stop> {
    let p = patterns(stage)?;
    let now = clock(stage).mono();
    if ruled(answer, |rules| rules.see(&p, materials, now))? {
        richer(stage, answer, "thing")?;
    }
    Ok(())
}

/// A prepared answer has been asked for.
pub(crate) fn wanted(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>) {
    let now = clock(stage).mono();
    let children = {
        let mut answer = answer.borrow_mut();
        answer.rules.wanted(now);
        answer.children.clone()
    };
    for child in children {
        child.borrow_mut().rules.rank = HANDS;
    }
    // the line is asked for every rank: nothing of a stream may be held here
    let models = stage.borrow().models.clone();
    models.promoted();
}

/// The rest of the facts came after it had begun.
pub(crate) fn add(stage: &Rc<RefCell<Stage>>, answer: &Rc<RefCell<Answer>>) -> Result<(), Stop> {
    let Some((why, only)) = answer.borrow().rules.add() else { return Ok(()) };
    let (s, a) = (Rc::clone(stage), Rc::clone(answer));
    work(answer)?.spawn("again", |cancel| async move { revise(&s, &a, why, only, &cancel).await })?;
    Ok(())
}
