//! S3, a request on the screen: `director.py` `ask`, `teach`, `_look`, `_tell_facts`, `_instead`, `_perform`, `_show`,
//! `_draw`, `_relay`, `_put_up`, `_share`, `_placed`, `more` and `_learn`.

use crate::answer::Answer;
use crate::between::{Answering, LookUp, NewAnswer};
use crate::board::{self, object};
#[cfg(test)]
use crate::links::course::stand::{foresight, lesson, look, table};
#[cfg(not(test))]
use crate::lookup::look;
use crate::state::{Session, Stage};
use crate::streams::{self, clock, patterns};
#[cfg(not(test))]
use crate::{foresight, lesson, table};
use crate::{hands, links};
use serde_json::{Value, json};
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::oneshot;
use velody_logic::cues::{self, FULL, Patterns};
use velody_logic::director::{self, Object};
use velody_logic::foresight::Prepared;
use velody_logic::py::{text, value};
use velody_logic::streams::{HANDS, Next, Room, Wrong};
use velody_logic::{prompts, sys};
use velody_serve::{Cancel, Stop, Task, Turnstile, until};

/// Requests this close together are answered side by side.
const TOGETHER_S: f64 = 8.0;
const ROOMS: usize = 4;
/// The drawing begins with the facts there are when nothing has been added for this long.
const NEARLY_S: f64 = 2.5;
/// A phone that is just opening its page has a screen by then.
const PAGE_S: f64 = 8.0;
/// A request is no longer than this.
const ASK_CHARS: usize = 500;
/// What was said in one breath arrives together, and then shares the screen from the start.
const BREATH_S: f64 = 0.12;

/// What this course alone keeps of a screen.
#[derive(Default)]
pub(crate) struct PerScreen {
    /// What several answers put up reaches the page in order.
    sending: Turnstile,
    /// Key of a predicted follow-up -> its question.
    ready: HashMap<String, String>,
}

/// What this course alone keeps of an answer.
#[derive(Default)]
pub(crate) struct Asked {
    /// Others see and hear it.
    guests: bool,
    /// That this answer is needed, and nothing prepared takes its place; or that nobody waits for it now.
    sure: Cancel,
    /// What looks up its facts.
    looking: Option<Task>,
}

/// The follow-ups this screen knows the question of, by their keys.
#[cfg(test)]
pub(crate) fn predicted(session: &Session) -> &HashMap<String, String> {
    &session.asking.ready
}

/// `asyncio.current_task()` of what this course runs: an answer that is drawn again remembers it, to be ended with it.
pub(crate) type Me = Rc<OnceCell<Task>>;

/// `Session.spawn` of what has to know its own task.
pub(crate) fn spawn_me<F>(session: &Rc<RefCell<Session>>, body: impl FnOnce(Rc<RefCell<Session>>, Me, Cancel) -> F) -> Task
where
    F: Future<Output = Result<(), Stop>> + 'static,
{
    let me = Me::default();
    let mine = Rc::clone(&me);
    let task = board::spawn(session, |session, cancel| body(session, mine, cancel));
    me.get_or_init(|| task).clone()
}

/// What Python would have raised.
fn raised(wrong: Wrong) -> Stop {
    streams::raised(wrong)
}

fn said(request: &Object, name: &str) -> bool {
    request.get(name).is_some_and(value::truthy)
}

/// `request.get(name)`
fn given(request: &Object, name: &str) -> Value {
    request.get(name).cloned().unwrap_or_default()
}

/// Whether a screen is wider than it is high (`hello.get("w", 475) > hello.get("h", 751)`).
pub(crate) fn wide(hello: &Object) -> Result<bool, Stop> {
    let side = |name, usual| hello.get(name).map_or(Some(usual), value::number).ok_or_else(|| raised(Wrong::Type));
    Ok(side("w", 475.0)? > side("h", 751.0)?)
}

/// Whether an answer is still among those of the screen (`a in self.answers`).
fn holds(session: &Rc<RefCell<Session>>, answer: &Rc<RefCell<Answer>>) -> bool {
    session.borrow().answers.iter().any(|one| Rc::ptr_eq(one, answer))
}

async fn send(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, message: Object, cancel: &Cancel) -> Result<i64, Stop> {
    board::send(stage, session, message, None, cancel).await
}

/// What the look-up of `request` is asked, as the screen stands now.
fn asked_of(session: &Rc<RefCell<Session>>, ask: String, model: String, have: Object, guests: bool) -> LookUp {
    let screen = session.borrow();
    LookUp {
        ask,
        model,
        have: Some(have),
        location: screen.rules.location.clone(),
        said: screen.said.clone(),
        guests,
        facts_only: false,
        ahead: false,
    }
}

/// Puts one request on the screen; returns when all of it is drawn. Its caller spawns it with [`spawn_me`].
pub(crate) async fn ask(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    request: Object,
    me: Me,
    cancel: &Cancel,
) -> Result<(), Stop> {
    if let Some(place) = request.get("location").filter(|place| value::truthy(place)) {
        session.borrow_mut().rules.location = Some(place.clone());
    }
    let spoken = value::str_or(request.get("ask"), "");
    let mut ask: String = text::strip(&spoken).chars().take(ASK_CHARS).collect();
    if ask.is_empty() {
        ask = match request.get("key").filter(|key| value::truthy(key)) {
            Some(Value::String(key)) => session.borrow().asking.ready.get(key).cloned().unwrap_or_default(),
            // what cannot be the key of a dict
            Some(Value::Array(_) | Value::Object(_)) => return Err(raised(Wrong::Type)),
            _ => String::new(),
        };
    }
    if ask.is_empty() {
        return Ok(());
    }
    if session.borrow().rules.hello.is_empty() {
        let there = session.borrow().there.clone();
        let clock = clock(stage);
        if until(cancel, clock.timeout(PAGE_S, there.cancelled())).await?.is_err() {
            return without_a_screen(stage, session, &request, ask, cancel).await;
        }
    }
    if said(&request, "lesson") {
        return teach(stage, session, ask, request, cancel).await;
    }
    if said(&request, "optional") {
        let lectured = session.borrow().lecture.as_ref().is_some_and(|lecture| {
            let lecture = lecture.borrow();
            lecture.begun && !lecture.over
        });
        let busy = lectured || session.borrow_mut().rules().singing() || {
            let screen = session.borrow();
            screen.answers.iter().any(|answer| {
                let answer = answer.borrow();
                !(*answer.out.done.borrow() || answer.rules.optional)
            })
        };
        if busy {
            return Ok(()); // the voice says it; he is looking at what he asked for
        }
    }
    let look = said(&request, "look_up");
    let (answer, shown) = new(stage, session, &request, ask.clone(), me.get().cloned())?;
    place(stage, session, &answer, cancel).await?;
    // However this task ends, nobody waits for the answer any more.
    let mut _ended = None;
    if look {
        let sure = answer.borrow().asked.sure.clone();
        _ended = Some(sure.drop_guard());
        let (tell, told) = oneshot::channel();
        answer.borrow_mut().facts = Some(told);
        let (stage, a) = (Rc::clone(stage), Rc::clone(&answer));
        // beside the search for a prepared answer, which takes a second
        let looking = spawn_me(session, |session, me, cancel| async move {
            let first = First(Rc::new(RefCell::new(Some(tell))));
            facts_of(&stage, &session, &a, &first, shown, &me, &cancel).await
        });
        answer.borrow_mut().asked.looking = Some(looking);
    } else {
        until(cancel, clock(stage).sleep(BREATH_S)).await?;
    }
    let location = session.borrow().rules.location.clone();
    foresight::tidy(stage, location.as_ref())?; // what was prepared elsewhere is not true here
    let hello = session.borrow().rules.hello.clone();
    let wanted = {
        let a = answer.borrow();
        if look && a.rules.room.0 == FULL && !a.rules.in_3d { ask.clone() } else { String::new() }
    };
    let Answering { ready, busy } = foresight::answering(stage, wanted, hello, cancel).await?;
    let answer = match ready {
        Some(ready) => instead(stage, session, answer, ready, cancel).await?,
        None => {
            if look {
                answer.borrow().asked.sure.cancel();
            }
            answer
        }
    };
    perform(stage, session, &answer, cancel).await?;
    drop(busy);
    let (data, nexts): (Object, Vec<Next>) = {
        let a = answer.borrow();
        if !value::truthy(&a.rules.data) || a.rules.optional || a.private {
            return Ok(());
        }
        (a.rules.data.as_object().cloned().ok_or_else(|| raised(Wrong::Type))?, a.rules.nexts.clone())
    };
    {
        let mut screen = session.borrow_mut();
        screen.data.clone_from(&data);
        screen.said.clone_from(&ask);
    }
    foresight::answered(stage, &ask, &data, &nexts)
}

/// There is no screen, but the voice still waits for its facts.
async fn without_a_screen(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    request: &Object,
    ask: String,
    cancel: &Cancel,
) -> Result<(), Stop> {
    if said(request, "lesson") {
        let failed = object([("type", "lesson".into()), ("id", given(request, "id")), ("failed", "no page is open".into())]);
        return board::tell(stage, failed, cancel).await;
    }
    if said(request, "look_up") {
        let model = board::screen_model(stage)?;
        let have = session.borrow().data.clone();
        let data = look::look_up(stage, asked_of(session, ask, model, have, said(request, "guests")), cancel).await?;
        let song = data.get("song").filter(|song| value::truthy(song)).map(value::str);
        tell_facts(stage, given(request, "id"), data, cancel).await?;
        if let Some(song) = song {
            links::sing_anew(stage, session, song);
        }
    }
    Ok(())
}

/// The answer to a request, and the pictures of what stood on the screen before anything of it leaves.
fn new(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    request: &Object,
    ask: String,
    task: Option<Task>,
) -> Result<(Rc<RefCell<Answer>>, Vec<String>), Stop> {
    let p = patterns(stage)?;
    let shown = director::on_screen(&p, &session.borrow().rules.board).map_err(|why| Stop::Failed(format!("director: {why:?}").into()))?;
    let model = match request.get("model").filter(|model| value::truthy(model)) {
        Some(model) => value::str(model),
        None => board::screen_model(stage)?,
    };
    let (n, hello, past) = {
        let mut screen = session.borrow_mut();
        screen.n = screen.n.saturating_add(1);
        (screen.n, screen.rules.hello.clone(), screen.past.clone())
    };
    let data = match request.get("data").filter(|data| value::truthy(data)) {
        None => Object::new(),
        Some(Value::Object(data)) => data.clone(),
        Some(_) => return Err(raised(Wrong::Type)),
    };
    // `list(choices or ())`
    let choices = match request.get("choices").filter(|choices| value::truthy(choices)) {
        None => Vec::new(),
        Some(Value::Array(choices)) => choices.clone(),
        Some(Value::String(letters)) => letters.chars().map(|letter| letter.to_string().into()).collect(),
        Some(Value::Object(named)) => named.keys().map(|name| name.as_str().into()).collect(),
        Some(_) => return Err(raised(Wrong::Type)),
    };
    let new = NewAnswer {
        id: format!("q{n}"),
        model,
        ask,
        data,
        hello,
        situation: "ask".to_owned(),
        before: None,
        facts: None,
        choices,
        optional: said(request, "optional"),
        past,
        rank: HANDS,
    };
    let answer = streams::new_answer(stage, new)?;
    {
        let mut a = answer.borrow_mut();
        a.req = request.get("id").filter(|id| value::truthy(id)).cloned().unwrap_or_else(|| a.rules.id.as_str().into());
        a.private = said(request, "private");
        a.asked.guests = said(request, "guests");
        a.task = task;
    }
    Ok((answer, shown))
}

/// Where the new answer goes: beside those just asked, above a song, or in place of what stands.
async fn place(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    answer: &Rc<RefCell<Answer>>,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let now = clock(stage).mono();
    let beside: Vec<_> = session
        .borrow()
        .answers
        .iter()
        .filter(|x| {
            let x = x.borrow();
            !(*x.out.done.borrow() || x.rules.optional || x.pop.is_some()) && now - x.rules.asked < TOGETHER_S
        })
        .cloned()
        .collect();
    let optional = answer.borrow().rules.optional;
    let (singing, performing) = {
        let mut screen = session.borrow_mut();
        let rules = screen.rules();
        (rules.singing(), rules.performing())
    };
    if !beside.is_empty() && !optional && !singing && beside.len() < ROOMS {
        let mut answers = beside;
        answers.push(Rc::clone(answer));
        session.borrow_mut().answers = answers;
        share(stage, session, answer, cancel).await?;
    } else if !optional && performing {
        // a song is on the stage: the answer lies above it, and the song goes on
        board::settle(session, None);
        session.borrow_mut().answers = vec![Rc::clone(answer)];
        answer.borrow_mut().pop = Some(table::Popup { laid: None });
    } else {
        let before = session.borrow().rules.screen.iter().map(|(_, line)| line.clone()).collect();
        answer.borrow_mut().before = Some(before);
        if !optional {
            board::leave(stage, session, None);
        }
        session.borrow_mut().answers.push(Rc::clone(answer));
    }
    Ok(())
}

/// Prepares a lesson. What he asks meanwhile is answered on the same screen; the lesson waits until the voice begins it.
async fn teach(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    ask: String,
    request: Object,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let n = {
        let mut screen = session.borrow_mut();
        screen.n = screen.n.saturating_add(1);
        screen.n
    };
    let model = match request.get("model").filter(|model| value::truthy(model)) {
        Some(model) => value::str(model),
        None => board::screen_model(stage)?,
    };
    let id = request.get("id").filter(|id| value::truthy(id)).cloned().unwrap_or_else(|| "".into());
    let name = value::str(&id);
    let lecture = lesson::new(stage, session, format!("q{n}"), id);
    let (before, spoken, location) = {
        let mut screen = session.borrow_mut();
        match screen.lectures.iter_mut().find(|(had, _)| *had == name) {
            Some((_, had)) => *had = Rc::clone(&lecture),
            None => screen.lectures.push((name, Rc::clone(&lecture))),
        }
        let old = screen.lectures.len().saturating_sub(ROOMS);
        screen.lectures.drain(..old);
        (screen.data.clone(), screen.said.clone(), screen.rules.location.clone())
    };
    let asked =
        LookUp { ask: ask.clone(), model, have: Some(before), location, said: spoken, guests: false, facts_only: false, ahead: false };
    let (shared, screen, told, stop) = (Rc::clone(stage), Rc::clone(session), ask.clone(), cancel.clone());
    let facts: lesson::Facts = Box::pin(async move {
        let found = look::look_up(&shared, asked, &stop).await?;
        let mut screen = screen.borrow_mut();
        screen.data.clone_from(&found);
        screen.said = told;
        Ok(found)
    });
    lesson::prepare(stage, session, &lecture, request, ask, facts, cancel).await
}

/// `a.facts`, the future the answer waits on: whoever looks up resolves it once.
#[derive(Clone)]
struct First(Rc<RefCell<Option<oneshot::Sender<Option<Value>>>>>);

impl First {
    /// Resolved, or nobody waits any more because the wait was broken off.
    fn done(&self) -> bool {
        self.0.borrow().as_ref().is_none_or(oneshot::Sender::is_closed)
    }

    /// `if not first.done(): first.set_result(found)`.
    fn set(&self, found: Option<&Object>) {
        let tell = self.0.borrow_mut().take();
        if let Some(tell) = tell
            && !tell.is_closed()
        {
            // the receiver is there: nothing runs between
            drop(tell.send(found.cloned().map(Value::Object)));
        }
    }
}

/// What a look-up is at, between one of its items and the next.
#[derive(Default)]
struct Looked {
    /// All that is known so far.
    found: Object,
    /// The voice has its facts.
    told: bool,
    /// Begins the drawing when nothing more is added for a while (`call_later`).
    begin: Option<Task>,
}

/// Looks up what is true. The drawing begins with the first facts that are there. The voice gets all of them at once, but
/// waits for no picture: that appears on the screen by itself (`_look`).
async fn facts_of(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    answer: &Rc<RefCell<Answer>>,
    first: &First,
    shown: Vec<String>,
    me: &Me,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let sure = answer.borrow().asked.sure.clone();
    let mut looked = Looked::default();
    match grow(stage, session, answer, first, shown, &mut looked, cancel).await {
        Ok(()) => {}
        Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        // what is true is not known now: the screen says so, and the voice hears of it
        Err(Stop::Failed(why)) => {
            sys::report(format_args!("director: look-up failed: {:.200}", why.to_string()));
            looked.found = object([("not_found", json!([answer.borrow().rules.ask]))]);
        }
    }
    let Looked { found, told, begin } = looked;
    if let Some(begin) = begin {
        begin.cancel();
    }
    until(cancel, sure.cancelled()).await?;
    let req = answer.borrow().req.clone();
    if let Some(song) = found.get("song").filter(|song| value::truthy(song)).map(value::str) {
        let facts = object([("type", "facts".into()), ("id", req), ("data", Value::Object(found)), ("empty", false.into())]);
        board::tell(stage, facts, cancel).await?;
        first.set(None);
        links::sing_anew(stage, session, song);
        return Ok(());
    }
    if !told {
        tell_facts(stage, req, found.clone(), cancel).await?;
    }
    if !first.done() {
        first.set(Some(&found));
    } else if holds(session, answer) {
        // it is on its way with less than this
        learn(stage, session, answer, found, true, me, cancel).await?;
        let a = answer.borrow();
        let mut screen = session.borrow_mut();
        if a.rules.in_3d
            && !a.private
            && !a.rules.optional
            && screen.said == a.rules.ask
            && matches!(screen.answers.as_slice(), [one] if Rc::ptr_eq(one, answer))
            && let Some(materials) = a.rules.data.get("materials")
        {
            screen.data.insert("materials".into(), materials.clone());
        }
    }
    Ok(())
}

/// The items of `look_up_stream` as they come.
async fn grow(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    answer: &Rc<RefCell<Answer>>,
    first: &First,
    shown: Vec<String>,
    looked: &mut Looked,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let sure = answer.borrow().asked.sure.clone();
    let asked = {
        let a = answer.borrow();
        let mut have = session.borrow().data.clone();
        if a.rules.in_3d {
            have.insert("on_screen".to_owned(), shown.into());
        }
        asked_of(session, a.rules.ask.clone(), a.model.clone(), have, a.asked.guests)
    };
    let mut parts = look::look_up_stream(stage, asked, cancel);
    while let Some(part) = until(cancel, parts.recv()).await? {
        looked.found = part?;
        let shaping = looked.found.shift_remove("shape").is_some_and(|hint| hint == true);
        if shaping {
            if !holds(session, answer) {
                break;
            }
            answer.borrow_mut().rules.in_3d = true;
        }
        let found = &looked.found;
        if first.done()
            && let Some(materials) = found.get("materials").filter(|materials| value::truthy(materials))
        {
            hands::see(stage, answer, materials.clone())?;
        }
        let pending = found.get("pending").filter(|pending| value::truthy(pending));
        // a picture alone gives the words nothing to say
        let facts = found.keys().any(|key| key != "materials" && director::tells(key));
        if (facts || (director::known(found) || shaping && found.contains_key("pending")) && pending.is_none()) && all_looks(pending)? {
            let late = first.done() && !looked.told;
            if !first.done() {
                first.set(Some(found));
            }
            if !looked.told {
                looked.told = true;
                until(cancel, sure.cancelled()).await?;
                if late && holds(session, answer) {
                    // it began with less than this
                    let (stage, a, data) = (Rc::clone(stage), Rc::clone(answer), looked.found.clone());
                    spawn_me(session, |session, me, cancel| async move { learn(&stage, &session, &a, data, true, &me, &cancel).await });
                }
                let mut data = looked.found.clone();
                data.shift_remove("pending");
                let req = answer.borrow().req.clone();
                tell_facts(stage, req, data, cancel).await?;
            }
        } else if facts && !first.done() {
            // what is nearly there may still come along
            if let Some(begin) = &looked.begin {
                begin.cancel();
            }
            let clock = clock(stage);
            let (at, first, now) = (clock.mono() + NEARLY_S, first.clone(), found.clone());
            looked.begin = Some(board::spawn(session, |_, cancel| async move {
                until(&cancel, clock.sleep_until(at)).await?;
                first.set(Some(&now));
                Ok(())
            }));
        }
    }
    Ok(())
}

/// `all(map(is_look, pending))`
fn all_looks(pending: Option<&Value>) -> Result<bool, Stop> {
    let look = |label: &Value| label.as_str().map(prompts::is_look).ok_or_else(|| raised(Wrong::Attribute));
    Ok(match pending {
        None => true,
        Some(Value::Array(labels)) => {
            for label in labels {
                if !look(label)? {
                    return Ok(false);
                }
            }
            true
        }
        // no letter and no key of one letter is a label of something to look at
        Some(Value::String(letters)) => letters.chars().all(|letter| prompts::is_look(letter.encode_utf8(&mut [0; 4]))),
        Some(Value::Object(named)) => named.keys().all(|name| prompts::is_look(name)),
        Some(_) => return Err(raised(Wrong::Type)),
    })
}

async fn tell_facts(stage: &Rc<RefCell<Stage>>, id: Value, data: Object, cancel: &Cancel) -> Result<(), Stop> {
    let empty = !director::known(&data);
    let facts = object([("type", "facts".into()), ("id", id), ("data", Value::Object(data)), ("empty", empty.into())]);
    board::tell(stage, facts, cancel).await
}

/// What he asks has been prepared: that is his answer, or at least its facts are (`_instead`).
async fn instead(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    answer: Rc<RefCell<Answer>>,
    ready: Prepared<Rc<RefCell<Answer>>>,
    cancel: &Cancel,
) -> Result<Rc<RefCell<Answer>>, Stop> {
    if let Some(looking) = &answer.borrow().asked.looking {
        looking.cancel();
    }
    let facts = |of: &Value| of.as_object().cloned().ok_or_else(|| raised(Wrong::Attribute));
    let (req, data) = (answer.borrow().req.clone(), facts(&ready.stream.borrow().rules.data)?);
    tell_facts(stage, req, data, cancel).await?;
    let fits = ready.fits(&session.borrow().rules.hello).map_err(|why| Stop::Failed(why.0.into()))?;
    if !(fits && answer.borrow().rules.room.0 == FULL) {
        // drawn for another screen, or he has asked for something more meanwhile
        ready.stream.borrow().out.stop.cancel();
        let data = ready.stream.borrow().rules.data.clone();
        {
            let mut a = answer.borrow_mut();
            a.rules.data = data;
            a.facts = None;
        }
        return Ok(answer);
    }
    let prepared = ready.stream;
    hands::wanted(stage, &prepared);
    {
        let mut b = prepared.borrow_mut();
        let mut a = answer.borrow_mut();
        b.pop = a.pop.take();
        b.before.clone_from(&a.before);
        b.rules.id.clone_from(&a.rules.id);
        b.req.clone_from(&a.req);
        b.begun = false;
        b.held.clear();
        b.task.clone_from(&a.task);
        b.rules.asked = a.rules.asked;
    }
    for one in &mut session.borrow_mut().answers {
        if Rc::ptr_eq(one, &answer) {
            *one = Rc::clone(&prepared);
        }
    }
    Ok(prepared)
}

/// Draws an answer onto the screen (`_perform`).
pub(crate) async fn perform(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    answer: &Rc<RefCell<Answer>>,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let under_way = {
        let a = answer.borrow();
        a.rules.running || *a.out.done.borrow()
    };
    if under_way {
        // prepared, or just being prepared
        let cues = streams::subscribe(answer, true);
        relay(stage, session, answer, &cues, cancel).await?;
    }
    draw(stage, session, answer, cancel).await?;
    let a = answer.borrow();
    if a.pop.is_none() {
        let great = a.rules.great.as_str();
        let lead = || "lead".to_owned();
        if a.rules.now.contains(&Some(lead())) {
            let now: Object = [lead(), great.to_owned(), "velody".to_owned()]
                .into_iter()
                .filter_map(|id| {
                    let key = Some(id);
                    let cue = a.rules.now.get(&key)?.as_str().into();
                    Some((key?, cue))
                })
                .collect();
            session.borrow_mut().past = prompts::composition(&now, great)?;
        }
    }
    Ok(())
}

async fn draw(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    answer: &Rc<RefCell<Answer>>,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let cues = streams::subscribe(answer, false);
    let (shared, a) = (Rc::clone(stage), Rc::clone(answer));
    let drawing = board::spawn(session, |_, cancel| async move { streams::run(&shared, &a, &cancel).await });
    let over = relay(stage, session, answer, &cues, cancel).await;
    drawing.cancel();
    over
}

async fn relay(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    answer: &Rc<RefCell<Answer>>,
    cues: &velody_serve::Queue<Option<Rc<str>>>,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let p = patterns(stage)?;
    while let Some(cue) = until(cancel, cues.get()).await? {
        let attr = |name| cues::attr(&p, &cue, name);
        if attr("op")?.as_deref() == Some("next")
            && let Some(key) = attr("key")?.filter(|key| !key.is_empty())
            && let Some(ask) = attr("ask")?.filter(|ask| !ask.is_empty())
        {
            session.borrow_mut().asking.ready.insert(key, ask);
        }
        answer.borrow_mut().held.push_back(cue.as_ref().to_owned());
        let begun = {
            let a = answer.borrow();
            a.begun || a.rules.optional
        } || session.borrow().answers.iter().any(|x| x.borrow().begun);
        if !begun && !director::says(&p, &cue)? {
            continue; // the old answer stays until something of the new one is there to be read or seen
        }
        put_up(stage, session, answer, &p, cancel).await?;
    }
    let silent = {
        let a = answer.borrow();
        // it has no words; when nobody could draw anything the old answer stays
        !a.held.is_empty() && a.rules.opened && a.rules.now.0.iter().any(|(id, _)| id.as_deref() != Some("velody"))
    };
    if silent {
        put_up(stage, session, answer, &p, cancel).await?;
    }
    let end = {
        let a = answer.borrow();
        let failed = a.out.error.as_ref().is_some_and(|why| !why.is_empty());
        a.begun.then(|| {
            let state = if failed { "error" } else { "end" };
            object([("type", "stream".into()), ("id", a.rules.id.as_str().into()), ("state", state.into())])
        })
    };
    if let Some(end) = end {
        send(stage, session, end, cancel).await?;
    }
    Ok(())
}

/// Sends what an answer has written so far. With the first thing that says something the screen turns away from what it
/// showed; of those that share it, whoever is first does this for all (`_put_up`).
async fn put_up(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    answer: &Rc<RefCell<Answer>>,
    p: &Patterns,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let turn = session.borrow().asking.sending.enter();
    let _turn = until(cancel, turn).await?;
    if !holds(session, answer) {
        return Ok(());
    }
    let (popup, leaves) = {
        let a = answer.borrow();
        (a.pop.is_some(), a.rules.optional && !a.begun)
    };
    if popup {
        return table::put_popup(stage, session, answer, cancel).await;
    }
    if leaves {
        board::leave(stage, session, Some(answer));
    }
    if !session.borrow().answers.iter().any(|x| x.borrow().begun) {
        let model = answer.borrow().model.clone();
        board::record(stage, session, "ask", &model);
        session.borrow_mut().resting = false;
        send(stage, session, object([("type", "moment".into())]), cancel).await?;
    }
    let mut answers = session.borrow().answers.clone();
    answers.sort_by_key(|x| x.borrow().rules.kid); // the light comes with her, not with a child
    for x in answers {
        let begins = {
            let mut x = x.borrow_mut();
            let begins = !x.held.is_empty() && !x.begun;
            x.begun |= begins;
            begins
        };
        if begins {
            let say = object([("type", "say".into()), ("text", x.borrow().rules.ask.as_str().into())]);
            send(stage, session, say, cancel).await?;
            let start = {
                let x = x.borrow();
                object([
                    ("type", "stream".into()),
                    ("id", x.rules.id.as_str().into()),
                    ("state", "start".into()),
                    ("model", x.model.as_str().into()),
                ])
            };
            send(stage, session, start, cancel).await?;
        }
        loop {
            let (id, cue) = {
                let mut x = x.borrow_mut();
                let Some(cue) = x.held.pop_front() else { break };
                (x.rules.id.clone(), placed(p, &x, cue)?)
            };
            show(stage, session, id, cue, cancel).await?;
        }
    }
    Ok(())
}

/// One cue of an answer; before words that are bodies go the shapes of their letters (`_show`).
async fn show(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    stream: String,
    mut cue: String,
    cancel: &Cancel,
) -> Result<(), Stop> {
    if cue.contains("layer=\"letters\"") {
        let glyphs = Arc::clone(&stage.borrow().glyphs);
        let (set, shapes) = until(cancel, sys::blocking(move || glyphs.ready(&cue))).await???;
        cue = set;
        if let Some(Value::Object(shapes)) = shapes {
            send(stage, session, shapes, cancel).await?;
        }
    }
    let message = object([("type", "cue".into()), ("stream", stream.into()), ("xml", cue.into())]);
    send(stage, session, message, cancel).await.map(drop)
}

/// Makes room for one more: those who are there move together at once and then say the same in less space (`_share`).
async fn share(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, new: &Rc<RefCell<Answer>>, cancel: &Cancel) -> Result<(), Stop> {
    const SHARED: &str = "The screen is now shared with other answers and your room has become much smaller. Say the same in it, with fewer and larger things.";
    let p = patterns(stage)?;
    let answers = session.borrow().answers.clone();
    {
        let mut new = new.borrow_mut();
        new.rules.kid = true;
        new.host = answers.first().cloned();
    }
    let wide = wide(&session.borrow().rules.hello)?;
    let count = i64::try_from(answers.len()).map_err(|_beyond| raised(Wrong::Value))?;
    for (a, room) in answers.iter().zip(cues::share(count, wide)) {
        a.borrow_mut().rules.room = Room(room);
        if Rc::ptr_eq(a, new) {
            continue;
        }
        hands::change(a, SHARED);
        let now: Vec<String> = a.borrow().rules.now.0.iter().map(|(_, cue)| cue.clone()).collect();
        for cue in now {
            if !a.borrow().begun {
                continue;
            }
            let attr = |name| cues::attr(&p, &cue, name);
            let op = if attr("op")?.as_deref() == Some("velody") { "velody" } else { "patch" };
            let id = attr("id")?.unwrap_or_else(|| "None".to_owned());
            let place = attr("place")?.filter(|place| !place.is_empty()).unwrap_or_else(|| "full".to_owned());
            let moved = format!(r#"<cue op="{op}" id="{id}" place="{place}"></cue>"#);
            let message = {
                let a = a.borrow();
                let xml = placed(&p, &a, moved)?;
                object([("type", "cue".into()), ("stream", a.rules.id.as_str().into()), ("xml", xml.into())])
            };
            send(stage, session, message, cancel).await?;
        }
    }
    Ok(())
}

/// Every answer writes as if it had the screen for itself; here it gets its room (`_placed`).
fn placed(p: &Patterns, answer: &Answer, cue: String) -> Result<String, Stop> {
    if answer.rules.room.0 == FULL {
        return Ok(cue);
    }
    director::placed(p, answer.rules.room.0, &cue)?.ok_or_else(|| raised(Wrong::Attribute))
}

/// More true facts for something that is on the screen. Its caller spawns it with [`spawn_me`].
pub(crate) async fn more(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    request: Object,
    me: Me,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let id = given(&request, "id");
    let answer = session.borrow().answers.iter().find(|x| value::equal(&x.borrow().req, &id)).cloned();
    let Some(answer) = answer else { return Ok(()) };
    let data = {
        let mut a = answer.borrow_mut();
        a.private |= said(&request, "private");
        let told = match request.get("data").filter(|data| value::truthy(data)) {
            None => None,
            Some(Value::Object(told)) => Some(told),
            Some(_) => return Err(raised(Wrong::Attribute)),
        };
        let mut data = a.rules.data.as_object().cloned().ok_or_else(|| raised(Wrong::Type))?;
        // materials are found here; what a model calls so is none
        data.extend(told.into_iter().flatten().filter(|(key, _)| *key != "materials").map(|(key, v)| (key.clone(), v.clone())));
        data
    };
    learn(stage, session, &answer, data, false, &me, cancel).await
}

/// New facts for an answer; `words`: only its words may be said again (`a.add`), else all of it may (`_learn`).
async fn learn(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    answer: &Rc<RefCell<Answer>>,
    data: Object,
    words: bool,
    me: &Me,
    cancel: &Cancel,
) -> Result<(), Stop> {
    let (materials, news) = {
        let a = answer.borrow();
        let had = a.rules.data.as_object().ok_or_else(|| raised(Wrong::Attribute))?;
        let new = |key: &str, v: &Value| !value::equal(had.get(key).unwrap_or(&Value::Null), v);
        let materials = data.get("materials").filter(|v| new("materials", v)).cloned();
        // the names of goods tell nothing new
        let news = data.iter().any(|(key, v)| !matches!(key.as_str(), "pending" | "goods" | "materials") && new(key, v));
        (materials, news)
    };
    if let Some(materials) = materials {
        hands::see(stage, answer, materials)?; // a picture finds its place by itself
    }
    answer.borrow_mut().rules.data = Value::Object(data);
    if news {
        if words {
            hands::add(stage, answer)?;
        } else {
            hands::change(answer, "More has become known since; what is true above includes it.");
        }
    } else {
        let a = answer.borrow();
        let shown = prompts::shown(&a.rules.data, a.rules.thing.as_ref())?;
        if a.rules.up.len() == shown.len() && a.rules.up.iter().zip(&shown).all(|(up, now)| value::equal_object(&up.0, &now.0)) {
            return Ok(());
        }
    }
    let done = *answer.borrow().out.done.borrow();
    if done {
        answer.borrow_mut().task = me.get().cloned();
        draw(stage, session, answer, cancel).await?;
    }
    Ok(())
}
