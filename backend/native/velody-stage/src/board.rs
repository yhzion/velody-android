//! S1, the board of a screen and its pages: `director.py` `_chosen`, `screen_model`, `cards_model`, `song_model`,
//! `present`, and of `Session` `spawn`, `send`, the watchers, `air`, the question, `tell`, `arrive`, `world`, `outside`,
//! the sky, `record`, `settle`, `leave`, `clear` and `rest`. (`session` and `Session.__init__` stand in `state.rs`; `store`
//! is `foresight`'s.) What is reckoned of them is `velody_logic::director`; here are the sockets, tasks and files.

use crate::answer::Answer;
use crate::state::{LINE_S, Page, Session, Stage};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use velody_logic::cues::Patterns;
use velody_logic::director::{Effect, Object};
use velody_logic::foresight::{self as reckoned, World};
use velody_logic::py::re::{Flags, Re, ReError};
use velody_logic::py::{date, num, value};
use velody_out::model_choice::{BASE_URL, Models};
use velody_serve::socket::{Data, Utf8Bytes};
use velody_serve::{Cancel, Queue, Stop, Turnstile, WhenFull, until};

/// A course over this file runs with stand-ins for what other slices do; without a script they are the real ones.
#[cfg(test)]
#[path = "board_course.rs"]
mod course;
#[cfg(not(test))]
use crate::{foresight, table};
#[cfg(test)]
use course::{foresight, table};

static PATTERNS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);
/// The key in an address: a recording is kept and passed on, the key is not.
static KEY_SAID: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"([?&]token=)[\w-]+", Flags::EMPTY));
/// What may not stand in the name of a file.
static NO_WORD: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"\W+", Flags::EMPTY));

/// What the board alone keeps of a screen.
#[derive(Default)]
pub(crate) struct PerScreen {
    /// The number of the last cue of each stream.
    seqs: HashMap<String, i64>,
    /// What a page has missed reaches it before anything newer.
    line: Turnstile,
    /// Where the resting world on the screen is true.
    rest_region: Option<String>,
    /// The recording of what the screen is sent, and when it began.
    rec: Option<BufWriter<File>>,
    t0: f64,
    /// How often another place was taken for the one around the phone: Python compares the dict itself with `is`.
    places: u64,
}

/// What Python would have raised.
fn fell(why: impl fmt::Debug) -> Stop {
    Stop::Failed(format!("director: {why:?}").into())
}

/// A message with its fields in this order.
fn object<const N: usize>(fields: [(&str, Value); N]) -> Object {
    fields.into_iter().map(|(name, value)| (name.to_owned(), value)).collect()
}

/// `json.dumps(message, ensure_ascii=False)`.
fn dumps(message: &Value) -> Utf8Bytes {
    num::json_dumps(message, false, false, false).into()
}

/// [`dumps`] of a dict, which is lent to the writer and not copied.
fn line_of(message: &mut Object) -> Utf8Bytes {
    let mut whole = Value::Object(std::mem::take(message));
    let line = dumps(&whole);
    if let Value::Object(back) = &mut whole {
        std::mem::swap(message, back);
    }
    line
}

/// `_pass_on`: a line that takes nothing is cut, one that is gone is let be.
async fn pass(page: &Page, line: Utf8Bytes, cancel: &Cancel) -> Result<(), Stop> {
    until(cancel, page.link.pass_on(LINE_S, Data::Text(line))).await?;
    Ok(())
}

/// `Session.spawn`.
pub(crate) fn spawn<F>(session: &Rc<RefCell<Session>>, body: impl FnOnce(Rc<RefCell<Session>>, Cancel) -> F)
where
    F: Future<Output = Result<(), Stop>> + 'static,
{
    let shared = Rc::clone(session);
    let screen = session.borrow();
    screen.tasks.spawn(screen.device.to_string(), |cancel| body(shared, cancel));
}

/// `_chosen`: the model the server was started with, else what the boss has chosen for the role.
fn chosen(stage: &Rc<RefCell<Stage>>, role: &str) -> Result<String, Stop> {
    let config = Arc::clone(&stage.borrow().config);
    if !config.default_model.is_empty() {
        return Ok(config.default_model.clone());
    }
    Ok(Models::new(BASE_URL, config.models_file.clone()).chosen(role)?)
}

#[cfg_attr(not(test), allow(dead_code, reason = "called by S3, which is not written yet"))]
pub(crate) fn screen_model(stage: &Rc<RefCell<Stage>>) -> Result<String, Stop> {
    chosen(stage, "screen")
}

/// Who writes the cards of conversation support: they are waited for while people talk, a screen may take longer.
pub(crate) fn cards_model(stage: &Rc<RefCell<Stage>>) -> Result<String, Stop> {
    chosen(stage, "cards")
}

/// Who writes her songs and stages every song.
pub(crate) fn song_model(stage: &Rc<RefCell<Stage>>) -> Result<String, Stop> {
    chosen(stage, "song")
}

/// The devices, the one that was used last first (`present`).
#[cfg_attr(not(test), allow(dead_code, reason = "called by S2, which is not written yet"))]
pub(crate) fn present(stage: &Rc<RefCell<Stage>>) -> Vec<Rc<RefCell<Session>>> {
    let mut present: Vec<_> = stage.borrow().sessions.iter().filter(|session| !session.borrow().rules.hello.is_empty()).cloned().collect();
    // Stable, as `sorted(reverse=True)`: equal ones stay in the order they came.
    present.sort_by(|a, b| {
        let (a, b) = (a.borrow(), b.borrow());
        (!b.pages.is_empty()).cmp(&!a.pages.is_empty()).then(b.rules.at.total_cmp(&a.rules.at))
    });
    present
}

/// Puts a message on the screen and returns the number of the present one. `of`: the one the message belongs to; when
/// that is over, nothing of it comes any more.
pub(crate) async fn send(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    mut message: Object,
    of: Option<i64>,
    cancel: &Cancel,
) -> Result<i64, Stop> {
    let turn = session.borrow().board.line.enter();
    let _turn = until(cancel, turn).await?;
    let (now, start) = {
        let stage = stage.borrow();
        (stage.clock.mono(), stage.start)
    };
    let kind = message.get("type").ok_or_else(|| fell("no type"))?.as_str().unwrap_or_default().to_owned();
    let moment = session.borrow().rules.moment;
    if of.is_some_and(|of| of != moment) {
        return Ok(moment);
    }
    let mut effects = Vec::new();
    let (line, page) = {
        let mut screen = session.borrow_mut();
        let screen = &mut *screen;
        // What the message gets before it is written down.
        match kind.as_str() {
            "moment" | "clear" => {
                screen.rules.board.0.clear();
                screen.rules.screen.clear();
                screen.rules.moment = screen.rules.moment.saturating_add(1);
                message.insert("id".to_owned(), screen.rules.moment.into());
                effects = screen.rules.keep_question(now).map_err(fell)?;
            }
            "cue" => {
                let stream = message.get("stream").and_then(Value::as_str).ok_or_else(|| fell("no stream"))?;
                let seq = screen.board.seqs.entry(stream.to_owned()).or_insert(start);
                *seq = seq.saturating_add(1);
                message.insert("seq".to_owned(), (*seq).into());
            }
            _ => {}
        }
        let recorded = kind != "question" && screen.board.rec.is_some() && !screen.answers.iter().any(|answer| answer.borrow().private);
        let watched = screen.rules.on_air && !screen.watchers.is_empty();
        // Written down once, before the board takes the message.
        let line = (recorded || watched || !screen.pages.is_empty()).then(|| line_of(&mut message));
        let id = |name| message.get(name).ok_or_else(|| fell(format_args!("no {name}")));
        match kind.as_str() {
            "stream" => {
                let key = json!(["stream", id("id")?]);
                screen.rules.board.set(key, message);
            }
            // without what she dances a page that comes back in a song shows her without her dance
            "data" | "play" | "dance" => {
                let key = json!([kind, message.get("key")]);
                screen.rules.board.set(key, message);
            }
            // of what she says only the last counts for a page that comes back
            "lesson" | "saying" => {
                let key = Value::from(kind.as_str());
                screen.rules.board.pop(&key);
                screen.rules.board.set(key, message);
            }
            "cue" => {
                let patterns = PATTERNS.as_ref().map_err(fell)?;
                let stream = id("stream")?.as_str().unwrap_or_default().to_owned();
                screen.rules.pin(patterns, &stream, message).map_err(fell)?;
            }
            "question" => {
                let key = json!(["question", message.get("id")]);
                if message.get("done").is_some_and(value::truthy) {
                    screen.rules.board.pop(&key);
                } else {
                    screen.rules.board.set(key, message);
                }
            }
            _ => {}
        }
        screen.rules.at = now;
        if let Some(line) = &line {
            if recorded && let Some(file) = &mut screen.board.rec {
                let after = num::round_to(now - screen.board.t0, 3).map_err(fell)?;
                let mut said = format!("{{\"dt\": {}, {}\n", num::float_str(after), line.get(1..).unwrap_or_default());
                if said.contains("token=") {
                    said = KEY_SAID.as_ref().map_err(fell)?.sub(r"\1", &said).map_err(fell)?;
                }
                // A full disk costs the recording, not the screen. What did not fit is kept and written with the next line, so none is
                // cut in the middle.
                file.write_all(said.as_bytes()).and_then(|()| file.flush()).unwrap_or_default();
            }
            if screen.rules.on_air {
                for news in &screen.watchers {
                    drop(news.put(line.clone(), WhenFull::Refuse));
                }
            }
        }
        (line, screen.pages.last().cloned())
    };
    follow(stage, session, effects);
    if let (Some(page), Some(line)) = (page, line) {
        pass(&page, line, cancel).await?;
    }
    Ok(session.borrow().rules.moment)
}

/// What a rule of the question wants done.
fn follow(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, effects: Vec<Effect>) {
    for effect in effects {
        let stage = Rc::clone(stage);
        match effect {
            Effect::Send(message) => {
                spawn(session, |session, cancel| async move { send(&stage, &session, message, None, &cancel).await.map(drop) });
            }
            Effect::Expire { id: _, until } => {
                spawn(session, |session, cancel| async move { question_expires(&stage, &session, until, &cancel).await });
            }
        }
    }
}

async fn question_expires(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, at: f64, cancel: &Cancel) -> Result<(), Stop> {
    let clock = stage.borrow().clock.clone();
    until(cancel, clock.sleep_until(at)).await?;
    keep_question(stage, session)
}

/// The waiting question is not part of any one screen (`Session.keep_question`).
fn keep_question(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) -> Result<(), Stop> {
    let now = stage.borrow().clock.mono();
    let effects = session.borrow_mut().rules.keep_question(now).map_err(fell)?;
    follow(stage, session, effects);
    Ok(())
}

/// What happens on the phone, for the big screens: only as long as he sends it there.
pub(crate) fn show_watchers(session: &Rc<RefCell<Session>>, messages: &[Value]) {
    let screen = session.borrow();
    if screen.rules.on_air {
        tell_watchers(&screen, messages);
    }
}

/// Never waits: a big screen on a bad line must not hold up the phone.
fn tell_watchers(screen: &Session, messages: &[Value]) {
    if screen.watchers.is_empty() {
        return;
    }
    for message in messages {
        let line = dumps(message);
        for news in &screen.watchers {
            drop(news.put(line.clone(), WhenFull::Refuse));
        }
    }
}

/// He sends this screen to the big screens, or stops. True when that is news.
pub(crate) fn air(session: &Rc<RefCell<Session>>, on: bool) -> bool {
    let shots = session.borrow_mut().rules().air(on);
    match shots {
        Ok(Some(shots)) => {
            tell_watchers(&session.borrow(), &shots);
            true
        }
        Ok(None) => false,
        // Only a message without a type can fail a snapshot, and `send` takes none.
        Err(_) => true,
    }
}

/// A big screen comes, and gets what stands on the phone, or goes (`Session.watch`).
pub(crate) async fn watch(
    _stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    news: &Queue<Utf8Bytes>,
    on: bool,
    cancel: &Cancel,
) -> Result<(), Stop> {
    {
        let mut screen = session.borrow_mut();
        if on {
            // what it showed before its line broke is past
            for message in screen.rules().snapshot().map_err(fell)? {
                drop(news.put(dumps(&message), WhenFull::Refuse));
            }
            screen.watchers.push(news.clone());
        } else {
            screen.watchers.retain(|one| !one.is(news));
        }
    }
    until(cancel, tell_page_who_looks(session)).await?;
    Ok(())
}

/// The phone's page tells what only it knows as long as somebody looks.
async fn tell_page_who_looks(session: &Rc<RefCell<Session>>) {
    let (page, on) = {
        let mut screen = session.borrow_mut();
        let on = screen.rules().looked_at();
        (screen.pages.last().cloned(), on)
    };
    if let Some(page) = page {
        page.link.pass_on(LINE_S, Data::Text(dumps(&json!({"type": "watched", "on": on})))).await;
    }
}

/// Whether the slides receive the phone's screen now (`Session.receiving`): its page is told that somebody looks.
pub(crate) async fn receiving(session: &Rc<RefCell<Session>>, there: bool) {
    session.borrow_mut().rules.cast_there = there;
    tell_page_who_looks(session).await;
}

/// A question with buttons from the gateway.
pub(crate) fn question(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, request: &Object) -> Result<(), Stop> {
    let now = stage.borrow().clock.mono();
    let effects = session.borrow_mut().rules.question(request, now).map_err(fell)?;
    follow(stage, session, effects);
    Ok(())
}

/// To the gateway (`Session.tell`).
pub(crate) async fn tell(stage: &Rc<RefCell<Stage>>, mut message: Object, cancel: &Cancel) -> Result<(), Stop> {
    let links = stage.borrow().controls.clone();
    let line = line_of(&mut message);
    for link in links {
        until(cancel, link.pass_on(LINE_S, Data::Text(line.clone()))).await?;
    }
    Ok(())
}

/// `have.keys() - {"rest"}`: the page holds cues of some answer.
fn holds_an_answer(have: Option<&Value>) -> Result<bool, Stop> {
    match have {
        None => Ok(false),
        Some(Value::Object(have)) => Ok(have.keys().any(|stream| stream != "rest")),
        Some(_) => Err(fell("`have` is no dict")),
    }
}

/// A page says how large it is. If it is new or was away, it gets what it has missed.
pub(crate) async fn arrive(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    page: &Rc<Page>,
    hello: Object,
    cancel: &Cancel,
) -> Result<(), Stop> {
    if !session.borrow().pages.last().is_some_and(|last| Rc::ptr_eq(last, page)) {
        return Ok(());
    }
    let said = |name| hello.get(name).is_some_and(value::truthy);
    let again = said("seen") && !session.borrow().rules.hello.get("seen").is_none_or(value::truthy);
    let (app, on_air) = (said("app"), said("onair"));
    let have = hello.get("have").filter(|have| value::truthy(have)).cloned();
    let shown = hello.get("moment").cloned();
    {
        let mut screen = session.borrow_mut();
        screen.rules.hello = hello;
        screen.there.cancel();
    }
    // only the phone's page has the switch; it keeps it, and a server that has started anew learns it again from there
    if app {
        air(session, on_air);
    }
    let shape = {
        let mut screen = session.borrow_mut();
        (!screen.watchers.is_empty()).then(|| screen.rules().shape())
    };
    if let Some(shape) = shape {
        show_watchers(session, &[shape]);
    }
    let looked_at = session.borrow_mut().rules().looked_at();
    if looked_at {
        pass(page, dumps(&json!({"type": "watched", "on": true})), cancel).await?;
    }
    let now = stage.borrow().clock.mono();
    let (over, resting, at) = {
        let mut screen = session.borrow_mut();
        let over = screen.rules().over(now);
        (over, screen.resting, screen.rules.at)
    };
    if again && over && !resting {
        return clear(stage, session, false, cancel).await;
    }
    // this server is new, the answer on the page is not over
    if at == 0.0 && holds_an_answer(have.as_ref())? {
        let mut screen = session.borrow_mut();
        (screen.resting, screen.inherited) = (false, true);
    }
    if have.is_none() && over {
        {
            let mut screen = session.borrow_mut();
            screen.rules.board.0.clear();
            screen.resting = true;
        }
        keep_question(stage, session)?;
        // a big screen must not keep what the phone has given up
        let mut screen = session.borrow_mut();
        let screen = &mut *screen;
        if screen.rules.on_air && !screen.watchers.is_empty() {
            tell_watchers(screen, &[json!({"type": "clear"})]);
            for (_, message) in &mut screen.rules.board.0 {
                let line = line_of(message);
                for news in &screen.watchers {
                    drop(news.put(line.clone(), WhenFull::Refuse));
                }
            }
        }
    }
    // while it was away, and nothing has come since that its past could give way to
    let (resting, empty, cued) = {
        let screen = session.borrow();
        let cued = screen.rules.board.0.iter().any(|(_, message)| message.get("type").is_some_and(|kind| kind == "cue"));
        (screen.resting, screen.rules.board.0.is_empty(), cued)
    };
    let cleared = resting && holds_an_answer(have.as_ref())? && !cued;
    if !empty || cleared {
        let turn = session.borrow().board.line.enter();
        let _turn = until(cancel, turn).await?;
        let mut have = have;
        let present = session.borrow().rules.moment;
        // what it shows is the past of the present screen
        if have.is_some() && shown.as_ref().and_then(value::number) != value::number(&present.into()) {
            have = None;
            let kind = if cleared { "clear" } else { "moment" };
            pass(page, dumps(&json!({"type": kind, "id": present})), cancel).await?;
        }
        catch_up(session, page, have.as_ref(), cancel).await?;
    } else if resting && let Some(world) = world(stage, session)? {
        rest(stage, session, world, cancel).await?;
    }
    Ok(())
}

/// Whether a page that has `have` (stream -> the last number it holds) lacks this message.
fn missed(message: &Object, have: Option<&Value>) -> Result<bool, Stop> {
    if message.get("type").is_none_or(|kind| kind != "cue") {
        return Ok(true);
    }
    let had = match have {
        None => None,
        Some(Value::Object(have)) => message.get("stream").and_then(Value::as_str).and_then(|stream| have.get(stream)),
        Some(_) => return Err(fell("`have` is no dict")),
    };
    let had = had.map_or(Some(0.0), value::number).ok_or_else(|| fell("`have` holds no number"))?;
    let seq = message.get("seq").and_then(value::number).ok_or_else(|| fell("no seq"))?;
    Ok(seq > had)
}

/// Everything of the present screen that a page does not have. The caller holds `line`, so no message of it changes
/// meanwhile.
async fn catch_up(session: &Rc<RefCell<Session>>, page: &Page, have: Option<&Value>, cancel: &Cancel) -> Result<(), Stop> {
    let mut lines = Vec::new();
    let mut fault = Ok(());
    for (_, message) in &mut session.borrow_mut().rules.board.0 {
        match missed(message, have) {
            Ok(true) => lines.push(line_of(message)),
            Ok(false) => {}
            Err(why) => {
                fault = Err(why);
                break;
            }
        }
    }
    for line in lines {
        pass(page, line, cancel).await?;
    }
    fault
}

/// `foresight.region` of what `nearby()` gives, which need not be a dict.
fn area(place: Option<&Value>) -> Result<String, Stop> {
    let odd;
    let place = match place {
        None => None,
        Some(Value::Object(place)) => Some(place),
        // the Python takes what it cannot read for Seoul
        Some(_) => {
            odd = object([("", Value::Null)]);
            Some(&odd)
        }
    };
    reckoned::region(place).map_err(fell)
}

/// The phone says where it is.
pub(crate) fn outside(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, place: Option<Value>) {
    let now = stage.borrow().clock.mono();
    let anew = {
        let mut screen = session.borrow_mut();
        let anew = screen.rules().outside(place.filter(|place| !place.is_null()), now);
        if anew {
            screen.board.places = screen.board.places.wrapping_add(1);
        }
        anew
    };
    if anew {
        refresh_sky(stage, session);
    }
}

pub(crate) fn refresh_sky(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) {
    if let Some(sky) = &session.borrow().sky {
        sky.cancel();
    }
    if !session.borrow_mut().rules().watched() {
        return;
    }
    let task = {
        let (stage, shared) = (Rc::clone(stage), Rc::clone(session));
        let screen = session.borrow();
        screen.tasks.spawn(screen.device.to_string(), |cancel| async move { sky(&stage, &shared, &cancel).await })
    };
    session.borrow_mut().sky = Some(task);
}

/// The sky around the phone, for as long as somebody looks at its page (`Session._sky`).
async fn sky(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, cancel: &Cancel) -> Result<(), Stop> {
    let clock = stage.borrow().clock.clone();
    while session.borrow_mut().rules().watched() {
        let (here, place) = {
            let screen = session.borrow();
            (screen.rules.nearby(clock.mono()).cloned(), screen.board.places)
        };
        // Whether somebody still looks, and the phone is still around the same place.
        let holds = || {
            let mut screen = session.borrow_mut();
            let same = screen.rules.nearby(clock.mono()).is_some() == here.is_some() && (here.is_none() || screen.board.places == place);
            same && screen.rules().watched()
        };
        let weather = match &here {
            Some(here) => foresight::forecast(stage, here.clone(), cancel).await?,
            None => Object::new(),
        };
        if !holds() {
            return Ok(());
        }
        let effect = if weather.is_empty() { "" } else { reckoned::effect(&weather).map_err(fell)? };
        let (page, left) = {
            let screen = session.borrow();
            (screen.pages.last().cloned(), screen.rules.outside_until - clock.mono())
        };
        // `min(600, max(0, left))`, whose ends are whole numbers
        let ttl = if left >= 600.0 {
            json!(600)
        } else if left > 0.0 {
            json!(left)
        } else {
            json!(0)
        };
        let told = |name, otherwise: Value| weather.get(name).cloned().unwrap_or(otherwise);
        let said = json!({"type": "outside", "effect": effect, "wind": told("wind_speed_10m", 0.into()),
            "rise": told("sunrise", Value::Null), "set": told("sunset", Value::Null), "ttl": ttl});
        if let Some(page) = page {
            pass(&page, dumps(&said), cancel).await?;
        }
        if !holds() {
            return Ok(());
        }
        if session.borrow().resting {
            let area = area(here.as_ref())?;
            if session.borrow().board.rest_region.as_deref() != Some(area.as_str()) {
                if let Some(world) = world(stage, session)? {
                    rest(stage, session, world, cancel).await?;
                } else if session.borrow().board.rest_region.is_some() {
                    session.borrow_mut().board.rest_region = None;
                    send(stage, session, object([("type", "clear".into())]), None, cancel).await?;
                }
            }
        }
        foresight::seen(stage)?;
        if here.is_none() {
            session.borrow_mut().rules.neighbourhood = None;
            return Ok(());
        }
        let left = session.borrow().rules.outside_until - clock.mono();
        until(cancel, clock.sleep(left.clamp(0.0, foresight::SKY_INTERVAL))).await?;
    }
    Ok(())
}

/// Begins a recording of what the screen is sent.
#[cfg_attr(not(test), allow(dead_code, reason = "called by S2 and S3, which are not written yet"))]
pub(crate) fn record(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, name: &str, model: &str) {
    let (folder, wall, now) = {
        let stage = stage.borrow();
        (stage.config.recordings.clone(), stage.clock.wall(), stage.clock.mono())
    };
    let mut screen = session.borrow_mut();
    // the one before is closed first
    screen.board.rec = None;
    screen.board.rec = date::strftime_system("%m%d-%H%M%S", wall).ok().and_then(|stamp| {
        let device = NO_WORD.as_ref().ok()?.sub("_", &screen.device).ok()?;
        let model = model.rsplit('/').next().unwrap_or(model);
        File::create(folder.join(format!("{name}-{stamp}-{device}-{model}.jsonl"))).ok().map(BufWriter::new)
    });
    screen.board.t0 = now;
}

/// The hands of every answer but `but` stop.
pub(crate) fn settle(session: &Rc<RefCell<Session>>, but: Option<&Rc<RefCell<Answer>>>) {
    let before = std::mem::replace(&mut session.borrow_mut().answers, but.map(Rc::clone).into_iter().collect());
    for answer in before {
        if but.is_some_and(|but| Rc::ptr_eq(but, &answer)) {
            continue;
        }
        let answer = answer.borrow();
        answer.out.stop.cancel();
        if let Some(task) = &answer.task {
            task.cancel();
        }
    }
}

/// The hands of everything that was asked before stop.
pub(crate) fn leave(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, but: Option<&Rc<RefCell<Answer>>>) {
    session.borrow_mut().speaks_in = None;
    settle(session, but);
    let lecture = session.borrow_mut().lecture.take();
    if let Some(lecture) = lecture {
        let lecture = lecture.borrow();
        if lecture.begun && !lecture.over {
            let told = object([("type", "lesson".into()), ("id", lecture.req.clone()), ("dropped", true.into())]);
            let stage = Rc::clone(stage);
            spawn(session, |_, cancel| async move { tell(&stage, told, &cancel).await });
        }
    }
    let play = session.borrow_mut().play.take();
    if let Some(play) = play {
        play.cancel();
    }
}

/// Nothing of before is left. `song`: one is playing, and its stage is set up anew where it is.
pub(crate) async fn clear(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, song: bool, cancel: &Cancel) -> Result<(), Stop> {
    if song && session.borrow_mut().rules().performing() {
        let turn = session.borrow().board.line.enter();
        let _turn = until(cancel, turn).await?;
        let (page, present) = {
            let mut screen = session.borrow_mut();
            let screen = &mut *screen;
            let present = screen.rules.moment;
            if screen.rules.on_air && !screen.watchers.is_empty() {
                tell_watchers(screen, &[json!({"type": "clear"}), json!({"type": "moment", "id": present})]);
                for (_, message) in &mut screen.rules.board.0 {
                    let line = line_of(message);
                    for news in &screen.watchers {
                        drop(news.put(line.clone(), WhenFull::Refuse));
                    }
                }
            }
            (screen.pages.last().cloned(), present)
        };
        // it may leave meanwhile
        if let Some(page) = page {
            pass(&page, dumps(&json!({"type": "clear"})), cancel).await?;
            pass(&page, dumps(&json!({"type": "moment", "id": present})), cancel).await?;
            catch_up(session, &page, None, cancel).await?;
        }
        return Ok(());
    }
    leave(stage, session, None);
    session.borrow_mut().resting = true;
    send(stage, session, object([("type", "clear".into())]), None, cancel).await?;
    // what he asked while a song was on
    table::away(stage, session, None, table::REPLY, cancel).await?;
    let waits = {
        let screen = session.borrow();
        screen.resting && !screen.rules.hello.is_empty()
    };
    if waits && let Some(world) = world(stage, session)? {
        rest(stage, session, world, cancel).await?;
    }
    Ok(())
}

/// Her resting world for this screen, if one is ready (`Session.world`).
pub(crate) fn world(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) -> Result<Option<World>, Stop> {
    let now = stage.borrow().clock.mono();
    let screen = session.borrow();
    let area = area(screen.rules.nearby(now))?;
    foresight::world(stage, &screen.rules.hello, &area)
}

/// Her own world, when nobody has asked anything.
pub(crate) async fn rest(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, world: World, cancel: &Cancel) -> Result<(), Stop> {
    session.borrow_mut().board.rest_region = Some(world.region);
    let now = Some(send(stage, session, object([("type", "moment".into())]), None, cancel).await?);
    let stream = |state: &str| object([("type", "stream".into()), ("id", "rest".into()), ("state", state.into())]);
    send(stage, session, stream("start"), now, cancel).await?;
    for cue in world.cues {
        let cue = object([("type", "cue".into()), ("stream", "rest".into()), ("xml", cue.into())]);
        send(stage, session, cue, now, cancel).await?;
    }
    send(stage, session, stream("end"), now, cancel).await?;
    Ok(())
}
