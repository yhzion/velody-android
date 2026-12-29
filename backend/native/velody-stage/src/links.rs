//! S2, the sockets: who is on a line, and what its messages do (`director.py` `ws_handler`, `page_link`, `watch_link`,
//! `cast_link`, `control_link`). What `Session.signal`, `_hush`, `answer`, `perform`, `speech`, `_sing`, `inner_life` and
//! `produce` do belongs here too.
//!
//! The frame reads every message and hands it to the function that acts on it. No message is dropped that Python acts on:
//! where the slice of that function is not here, the function says so and ends the server.

#[cfg(test)]
pub(crate) mod course;

use crate::answer::Answer;
use crate::between::{Answering, LookUp, NewAnswer, Produced, Rooms, Screen};
use crate::board::{object, spawn};
#[cfg(not(test))]
use crate::lookup::look;
use crate::state::{LINE_S, Page, Session, Stage};
use crate::websocket::{Admitted, Kind};
use crate::{ask, board, cast, dance, eyes, gate, lesson, streams};
#[cfg(not(test))]
use crate::{foresight, performance, table};
#[cfg(test)]
use course::stand::{foresight, look, performance, table};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use velody_logic::director::{self, Object};
use velody_logic::foresight::World;
use velody_logic::py::{num, text, value};
use velody_logic::streams::{AHEAD, HANDS};
use velody_logic::{lesson as lessons, prompts, sys};
use velody_serve::socket::{self, Data, Incoming, Limits, Sender, Utf8Bytes};
use velody_serve::{Cancel, Queue, Stop, until};

/// `max_size` of the stage's server.
const MAX_MESSAGE: usize = 1 << 22;
/// A question that a big screen passes on is no longer than this.
const TOUCHED_CHARS: usize = 120;
/// While he speaks, nothing is prepared for so long at most.
const HUSH_S: f64 = 60.0;

/// What these sockets alone keep of a screen.
#[derive(Default)]
pub(crate) struct PerScreen {
    /// Set when he has finished speaking; there while he speaks.
    quiet: Option<Cancel>,
}

/// Why a line is closed with 1011: what would have raised in Python's handler.
#[derive(Debug)]
enum Fault {
    /// Not JSON, not an object where one is read, or without what is read of it.
    Message,
    Token(std::io::Error),
    /// What the function of a message raised.
    Slice(Stop),
}

impl From<Stop> for Fault {
    fn from(why: Stop) -> Self {
        Self::Slice(why)
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // The message itself may hold his words.
            Self::Message => out.write_str("a message that is none"),
            Self::Token(why) => write!(out, "the token: {why}"),
            Self::Slice(Stop::Cancelled) => out.write_str("cancelled"),
            Self::Slice(Stop::Failed(why)) => write!(out, "{why}"),
        }
    }
}

/// One answer in the course of something else, a song that is being recorded for instance (`Session.answer`).
#[cfg_attr(not(test), allow(dead_code, reason = "called by S6, which is not written yet"))]
pub(crate) fn answer(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    sid: String,
    ask: String,
    data: Object,
    model: String,
    situation: String,
) -> Result<(), Stop> {
    let (hello, before, past) = {
        let screen = session.borrow();
        let before = screen.rules.screen.iter().map(|(_, line)| line.clone()).collect();
        (screen.rules.hello.clone(), before, screen.past.clone())
    };
    let new = NewAnswer {
        id: sid,
        model,
        ask,
        data,
        hello,
        situation,
        before: Some(before),
        facts: None,
        choices: Vec::new(),
        optional: false,
        past,
        rank: HANDS,
    };
    let answer = streams::new_answer(stage, new)?;
    {
        let mut a = answer.borrow_mut();
        a.req = a.rules.id.as_str().into();
    }
    session.borrow_mut().answers = vec![Rc::clone(&answer)];
    let (stage, drawn) = (Rc::clone(stage), Rc::clone(&answer));
    let task = spawn(session, |session, cancel| async move { ask::perform(&stage, &session, &drawn, &cancel).await });
    answer.borrow_mut().task = Some(task);
    Ok(())
}

/// A new song of her own (`Session._sing`); the gateway has promised it to him and hears when it does not come.
pub(crate) fn sing_anew(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, wish: String) {
    if let Some(making) = &session.borrow().making {
        making.cancel();
    }
    let stage = Rc::clone(stage);
    let task = spawn(session, |session, cancel| async move {
        let sung = async {
            let model = board::song_model(&stage)?;
            performance::sing(&stage, &session, wish, model, &cancel).await
        }
        .await;
        if let Err(Stop::Failed(_)) = &sung {
            let device = session.borrow().device.as_ref().into();
            let lost = object([("type", "song".into()), ("device", device), ("track", Value::Null)]);
            board::tell(&stage, lost, &cancel).await?;
        }
        sung
    });
    session.borrow_mut().making = Some(task);
}

/// `Session.perform`.
fn perform(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, mut track: Object) -> Result<(), Stop> {
    let missing = || Stop::Failed("KeyError".into());
    // her own new song, which began as soon as it was recorded, or one that goes on
    if !track.shift_remove("anew").as_ref().is_some_and(value::truthy) {
        let performing = match track.get("id").ok_or_else(missing)? {
            Value::String(id) => performance::performs(stage, session, id),
            // what cannot be the key of a dict
            Value::Array(_) | Value::Object(_) => return Err(Stop::Failed("TypeError".into())),
            Value::Null | Value::Bool(_) | Value::Number(_) => false,
        };
        if performing {
            return Ok(());
        }
    }
    if let Some(making) = &session.borrow().making {
        making.cancel();
    }
    board::leave(stage, session, None);
    {
        let mut screen = session.borrow_mut();
        screen.resting = false;
        if !screen.away.is_empty() {
            let id = track.get("id").ok_or_else(missing)?;
            screen.away.retain(|song, _| id.as_str() == Some(song));
        }
    }
    let model = board::song_model(stage)?;
    board::record(stage, session, "music", &model);
    // nobody here could take it away line by line
    if std::mem::take(&mut session.borrow_mut().inherited) {
        let stage = Rc::clone(stage);
        spawn(session, |session, cancel| async move {
            board::send(&stage, &session, object([("type", "clear".into())]), None, &cancel).await.map(drop)
        });
    }
    let shared = Rc::clone(stage);
    // what he asked while the song before was on
    spawn(session, |session, cancel| async move { table::away(&shared, &session, None, table::REPLY, &cancel).await });
    let shared = Rc::clone(stage);
    let play = spawn(session, |session, cancel| async move { performance::perform(&shared, &session, track, model, &cancel).await });
    session.borrow_mut().play = Some(play);
    Ok(())
}

/// She speaks to them (`backend/speech.py`). They look at a phone from some way off: whom she speaks to, and then the one
/// thought they are to remember (`Session.speech`).
async fn speech(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, request: Object, cancel: &Cancel) -> Result<(), Stop> {
    let (wide, mut moment) = {
        let screen = session.borrow();
        if screen.rules.hello.is_empty() {
            return Ok(());
        }
        (ask::wide(&screen.rules.hello)?, screen.rules.moment)
    };
    let pick = |on_wide: &'static str, on_tall: &'static str| if wide { on_wide } else { on_tall };
    let id = request.get("id").cloned().unwrap_or_default();
    let words = |name: &str| value::str_or(request.get(name), "");
    let send = async |message: Object, of: Option<i64>| board::send(stage, session, message, of, cancel).await;
    let cues = if let Some(thought) = request.get("thought") {
        if !value::equal(session.borrow().speaks_in.as_ref().unwrap_or(&Value::Null), &id) {
            return Ok(()); // something else has taken the screen meanwhile
        }
        vec![
            format!(r#"<cue op="patch" id="velody" place="{}" mood="happy"></cue>"#, pick("0.36 0.04 0.28 0.32", "0.3 0.6 0.4 0.26")),
            director::large("lead", &value::str(thought), 2.6, pick("0.08 0.4 0.84 0.4", "0.07 0.14 0.86 0.42"), 1.0),
        ]
    } else {
        board::leave(stage, session, None);
        {
            let mut screen = session.borrow_mut();
            screen.n = screen.n.saturating_add(1);
            screen.speaks_in = Some(id).filter(|id| !id.is_null());
            screen.resting = false;
            // they see the screen: nothing they ask goes on from what he had asked before
            screen.data.clear();
            screen.said.clear();
            screen.past.clear();
        }
        moment = send(object([("type", "moment".into())]), None).await?;
        let start = object([
            ("type", "stream".into()),
            ("id", format!("q{}", session.borrow().n).into()),
            ("state", "start".into()),
            ("model", "".into()),
        ]);
        send(start, Some(moment)).await?;
        let mut cues = vec![
            lessons::SCENE.to_owned(),
            format!(
                r##"<cue op="velody" id="velody" place="{}" mood="talk" palette="#ffd479 #ff9fb2 #8ec5ff" shape="0.3"></cue>"##,
                pick("0.3 0.06 0.4 0.6", "0.18 0.16 0.64 0.42")
            ),
            director::large("lead", &words("to"), 1.7, pick("0.08 0.7 0.84 0.16", "0.07 0.64 0.86 0.14"), 1.0),
        ];
        let occasion = words("occasion");
        if !occasion.is_empty() {
            cues.push(director::large("occasion", &occasion, 1.0, pick("0.08 0.87 0.84 0.08", "0.07 0.79 0.86 0.07"), 0.8));
        }
        cues
    };
    for cue in cues {
        let stream = format!("q{}", session.borrow().n);
        send(object([("type", "cue".into()), ("stream", stream.into()), ("xml", cue.into())]), Some(moment)).await?;
    }
    Ok(())
}

/// While he speaks, nothing is prepared: the next request needs every hand (`Session.signal`).
fn signal(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, voice: Option<&str>) {
    let listening = voice == Some("listening");
    let over = {
        let quiet = &mut session.borrow_mut().links.quiet;
        match (listening, quiet.is_some()) {
            (true, false) => {
                let over = Cancel::new();
                *quiet = Some(over.clone());
                over
            }
            (false, true) => {
                if let Some(over) = quiet.take() {
                    over.cancel();
                }
                return;
            }
            _ => return,
        }
    };
    let stage = Rc::clone(stage);
    spawn(session, |_, cancel| async move { hush(&stage, &over, &cancel).await });
}

async fn hush(stage: &Rc<RefCell<Stage>>, over: &Cancel, cancel: &Cancel) -> Result<(), Stop> {
    let Answering { busy, .. } = foresight::answering(stage, String::new(), Object::new(), cancel).await?;
    let clock = streams::clock(stage);
    // late is as good as heard
    drop(until(cancel, clock.timeout(HUSH_S, over.cancelled())).await?);
    drop(busy);
    Ok(())
}

// ------------------------------------------------------------------ what is ready before he asks

/// Her quiet life: what is prepared and what rests on the screens (`inner_life`). Ends only cancelled, or when the store
/// cannot be opened.
pub(crate) async fn inner_life(stage: &Rc<RefCell<Stage>>, cancel: &Cancel) -> Result<(), Stop> {
    foresight::live(stage, Rc::new(Screens(Rc::clone(stage))), cancel).await
}

/// The screens as `foresight` asks them.
struct Screens(Rc<RefCell<Stage>>);

impl Rooms for Screens {
    fn screens(&self) -> Box<dyn Iterator<Item = Screen>> {
        let clock = streams::clock(&self.0);
        Box::new(board::present(&self.0).into_iter().filter_map(move |session| {
            let mut screen = session.borrow_mut();
            if !screen.rules().watched() {
                return None;
            }
            Some(Screen {
                device: Rc::clone(&screen.device),
                hello: screen.rules.hello.clone(),
                said: screen.hellos,
                nearby: screen.rules.nearby(clock.mono()).cloned(),
            })
        }))
    }

    fn produce(&self, ask: String, screen: Screen) -> Produced {
        let stage = Rc::clone(&self.0);
        Box::pin(async move { produce(&stage, ask, screen).await })
    }

    fn show(&self, world: World) -> Pin<Box<dyn Future<Output = Result<(), Stop>>>> {
        let stage = Rc::clone(&self.0);
        Box::pin(async move {
            for session in board::present(&stage) {
                let shows = {
                    let mut screen = session.borrow_mut();
                    screen.rules().watched() && screen.resting
                };
                // `s.world() is world`: a world is told from another by when it was made and where it is true
                if shows
                    && let Some(here) = board::world(&stage, &session)?
                    && here.made.total_cmp(&world.made).is_eq()
                    && here.region == world.region
                {
                    // whoever gives up on this drops it: nothing of it has a clean-up
                    board::rest(&stage, &session, here, &Cancel::new()).await?;
                }
            }
            Ok(())
        })
    }

    fn awake(&self) -> bool {
        let sessions = self.0.borrow().sessions.clone();
        sessions.iter().any(|session| session.borrow_mut().rules().watched())
    }

    fn model(&self) -> Result<String, Stop> {
        board::screen_model(&self.0)
    }
}

/// The facts for a request nobody has made yet, as an answer that has not been run (`produce`).
pub(crate) async fn produce(stage: &Rc<RefCell<Stage>>, ask: String, asked: Screen) -> Result<Option<Rc<RefCell<Answer>>>, Stop> {
    // making a thing takes a good part of a card: only when he asks for it
    if streams::phrases(stage)?.in_3d(&ask) {
        return Ok(None);
    }
    let found = board::present(stage).into_iter().find(|session| {
        let mut screen = session.borrow_mut();
        screen.device == asked.device && screen.hellos == asked.said && screen.rules().watched()
    });
    let Some(session) = found else { return Ok(None) };
    let model = board::screen_model(stage)?;
    let looked = {
        let screen = session.borrow();
        LookUp {
            ask: ask.clone(),
            model,
            have: Some(screen.data.clone()),
            location: screen.rules.location.clone(),
            said: screen.said.clone(),
            guests: false,
            facts_only: false,
            ahead: true,
        }
    };
    // whoever gives up on this drops it, and the look-up goes on as Python's thread does
    let data = look::look_up(stage, looked, &Cancel::new()).await?;
    // where he is, is true only at the moment he asks
    if data.get("song").is_some_and(value::truthy) || data.contains_key("map") {
        return Ok(None);
    }
    let data = Value::Object(data);
    if prompts::the_map(&data)?.is_some() {
        return Ok(None);
    }
    let Value::Object(data) = data else { return Ok(None) };
    let (n, past) = {
        let mut screen = session.borrow_mut();
        screen.n = screen.n.saturating_add(1);
        (screen.n, screen.past.clone())
    };
    let new = NewAnswer {
        id: format!("p{n}"),
        model: board::screen_model(stage)?,
        ask,
        data,
        hello: asked.hello,
        situation: "ask".to_owned(),
        before: None,
        facts: None,
        choices: Vec::new(),
        optional: false,
        past,
        rank: AHEAD,
    };
    let answer = streams::new_answer(stage, new)?;
    // its end comes when it is done, however soon it is drawn again
    let drawn = streams::subscribe(&answer, false);
    let stage = Rc::clone(stage);
    spawn(&session, |session, cancel| async move {
        while until(&cancel, drawn.get()).await?.is_some() {}
        let asks = foresight::ready_asks(&stage)?;
        let device = session.borrow().device.as_ref().into();
        let next = object([("type", "next".into()), ("device", device), ("asks", asks.into())]);
        board::tell(&stage, next, &cancel).await
    });
    Ok(Some(answer))
}

/// One socket from its first message to its end (`ws_handler`). The `parent` ends it without a word.
pub(crate) async fn serve(stage: Rc<RefCell<Stage>>, admitted: Admitted, parent: Cancel) {
    let Admitted { kind, call, socket } = admitted;
    let clock = stage.borrow().clock.clone();
    let (ws, incoming) = socket::open(TokioIo::new(socket), Limits::new(MAX_MESSAGE), clock, &parent).await;
    let url = gate::Url::split(&call.target);
    // `asked.get(name, [""])[0]`: a blank value is no value.
    let asked = |name| gate::first(url.query, name);
    let device = || asked("device").unwrap_or(Cow::Borrowed("browser"));
    let over = match kind {
        Kind::Control => control_link(&stage, &ws, incoming, &parent).await,
        Kind::Cast => {
            if let Some(name) = asked("watch").or_else(|| asked("device")) {
                // Its page learns that the slides receive.
                let session = stage.borrow_mut().session(&name);
                cast::link(&stage, &session, ws.clone(), incoming, url.query).await;
            } else {
                ws.close(1008, "whose?").await;
            }
            Ok(())
        }
        Kind::Eyes => {
            let session = stage.borrow_mut().session(&device());
            eyes::link(&stage, session, incoming).await;
            Ok(())
        }
        Kind::Watch => watch_link(&stage, &ws, incoming, &asked("watch").unwrap_or_default(), &parent).await,
        Kind::Page => {
            let app = gate::query(url.query).filter(|(key, _)| key == "app").map(|(_, value)| value).eq(["1"]);
            let session = stage.borrow_mut().session(&device());
            page_link(&stage, &session, Page { link: ws.clone(), call: Arc::clone(&call) }, incoming, app, &parent).await
        }
    };
    match over {
        Ok(()) => ws.close(1000, "").await,
        Err(why) => {
            sys::report(format_args!("velody-stage: connection handler failed: {why}"));
            ws.close(1011, "").await;
        }
    }
}

/// `json.loads`: what is not JSON raises.
fn loads(data: &Data) -> Result<Value, Fault> {
    match data {
        Data::Text(text) => serde_json::from_str(text),
        Data::Binary(bytes) => serde_json::from_slice(bytes),
    }
    .map_err(|_his_words| Fault::Message)
}

/// `json.dumps(message, ensure_ascii=ascii)` as a text frame.
fn framed(message: &Value, ascii: bool) -> Data {
    num::json_dumps(message, ascii, false, false).into()
}

/// The sky around the phone is looked at again, if it is known where that is or it was being looked at.
fn look_at_the_sky(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>) {
    let asked = {
        let screen = session.borrow();
        screen.rules.neighbourhood.as_ref().is_some_and(value::truthy) || screen.sky.is_some()
    };
    if asked {
        board::refresh_sky(stage, session);
    }
}

/// Tells the big screens how large the phone's screen is, and whether it is looked at.
fn show_shape(session: &Rc<RefCell<Session>>) {
    let shape = session.borrow_mut().rules().shape();
    board::show_watchers(session, &[shape]);
}

async fn page_link(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    page: Page,
    mut incoming: Incoming,
    app: bool,
    parent: &Cancel,
) -> Result<(), Fault> {
    let page = Rc::new(page);
    {
        let mut s = session.borrow_mut();
        // Whoever opens this screen elsewhere does not take it from the phone.
        let at = if app { s.pages.len() } else { s.pages.len().saturating_sub(s.apps) };
        s.pages.insert(at, Rc::clone(&page));
        s.apps = s.apps.saturating_add(usize::from(app));
        sys::report(format_args!("page of {} opened, {} now", s.device, s.pages.len()));
    }
    let over = async {
        while let Some(data) = incoming.recv().await {
            // Only a dict answers `get`.
            let Value::Object(message) = loads(&data)? else { return Err(Fault::Message) };
            paged(stage, session, &page, message, parent).await?;
        }
        Ok(())
    }
    .await;
    {
        let mut s = session.borrow_mut();
        s.pages.retain(|one| !Rc::ptr_eq(one, &page));
        s.apps = s.apps.saturating_sub(usize::from(app));
        if s.pages.is_empty()
            && let Some(sky) = &s.sky
        {
            sky.cancel();
        }
    }
    show_shape(session);
    over
}

/// What one message of a page does.
async fn paged(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    page: &Rc<Page>,
    message: Object,
    parent: &Cancel,
) -> Result<(), Fault> {
    let said = |name: &str| message.get(name).is_some_and(value::truthy);
    let last = || session.borrow().pages.last().is_some_and(|last| Rc::ptr_eq(last, page));
    match message.get("type").and_then(Value::as_str) {
        // A page that is not laid out yet has no size.
        Some("hello") if said("w") && said("h") => {
            // First of all whether anything may sound.
            table::arrive(stage, session, page, parent).await?;
            board::arrive(stage, session, page, message, parent).await?;
            look_at_the_sky(stage, session);
        }
        Some(kind @ ("support" | "card" | "records" | "archive")) => {
            let token = stage.borrow().config.token.clone();
            let locked =
                kind == "archive" && (session.borrow().rules.on_air || gate::token_of(&token, &page.call).map_err(Fault::Token)?.is_none());
            if locked {
                page.link.pass_on(LINE_S, framed(&json!({"type": "archive", "locked": true}), false)).await;
            } else {
                let (stage, page) = (Rc::clone(stage), Rc::clone(page));
                spawn(session, |session, cancel| async move { table::touched(&stage, &session, page, message, &cancel).await });
            }
        }
        // A page of its own (no app): the key of a predicted follow-up is its question.
        Some("open") => {
            let mut request = Object::from_iter([("look_up".to_owned(), Value::Bool(true))]);
            request.extend(message);
            let stage = Rc::clone(stage);
            ask::spawn_me(session, |session, me, cancel| async move { ask::ask(&stage, &session, request, me, &cancel).await });
        }
        Some("signal") => match message.get("seen") {
            None => signal(stage, session, message.get("voice").and_then(Value::as_str)),
            Some(seen) if last() => {
                {
                    let mut screen = session.borrow_mut();
                    screen.rules.hello.insert("seen".to_owned(), seen.clone());
                    screen.hellos = screen.hellos.wrapping_add(1);
                }
                show_shape(session);
                look_at_the_sky(stage, session);
                if value::truthy(seen) {
                    foresight::seen(stage)?;
                    let now = stage.borrow().clock.mono();
                    let over = {
                        let mut s = session.borrow_mut();
                        !s.resting && s.rules().over(now)
                    };
                    if over {
                        board::clear(stage, session, false, parent).await?;
                    }
                }
            }
            Some(_) => {}
        },
        // What the app has told the page: her voice, his words, where the song is.
        Some("show") if last() => {
            board::show_watchers(session, &[json!({"type": "phone", "m": message.get("m")})]);
        }
        // He has pressed it on the phone.
        Some("onair") if last() => {
            if board::air(session, said("on")) && session.borrow().rules.on_air {
                // The slides turn to it.
                board::show_watchers(session, &[json!({"type": "onair"})]);
            }
        }
        Some("steer") => {
            let lecture = session.borrow().lecture.as_ref().map(|lecture| lecture.borrow().req.clone());
            if let Some(id) = lecture {
                let told = Object::from_iter([
                    ("type".to_owned(), Value::from("steer")),
                    ("id".to_owned(), id),
                    ("do".to_owned(), message.get("do").map_or_else(|| "None".to_owned(), value::str).into()),
                ]);
                board::tell(stage, told, parent).await?;
            }
        }
        Some("rest" | "cleared") => board::clear(stage, session, false, parent).await?,
        Some("clock") => performance::clock(stage, session, &message)?,
        Some("pace") => {
            let line = director::how_it_went(&message).map_err(|_his_words| Fault::Message)?;
            sys::report(format_args!("pace {}: {line}", session.borrow().device));
        }
        _ => {}
    }
    Ok(())
}

/// A big screen that shows what the phone of that name shows, at a talk. It is never the page that counts. All it can do is
/// touch a question for him, which the phone's page passes on as if his finger had been there.
async fn watch_link(stage: &Rc<RefCell<Stage>>, ws: &Sender, mut incoming: Incoming, device: &str, parent: &Cancel) -> Result<(), Fault> {
    let session = stage.borrow_mut().session(device);
    let news: Queue<Utf8Bytes> = Queue::unbounded();
    let (line, lines) = (ws.clone(), news.clone());
    let sender = stage.borrow().tasks.spawn("watcher", |cancel| async move {
        loop {
            let said = velody_serve::until(&cancel, lines.get()).await?;
            // A line that is gone ends what sends on it.
            if velody_serve::until(&cancel, line.send(Data::Text(said))).await?.is_err() {
                return Ok(());
            }
        }
    });
    let over = async {
        board::watch(stage, &session, &news, true, parent).await?;
        sys::report(format_args!("{device} is watched, by {} now", session.borrow().watchers.len()));
        while let Some(data) = incoming.recv().await {
            let message = loads(&data)?;
            if message.get("type").and_then(Value::as_str) != Some("say") {
                continue;
            }
            let said = value::str_or(message.get("text"), "");
            let said = text::strip(&said);
            let page = {
                let s = session.borrow();
                s.pages.last().filter(|_| s.rules.on_air).cloned()
            };
            if let Some(page) = page
                && (1..=TOUCHED_CHARS).contains(&said.chars().count())
            {
                page.link.pass_on(LINE_S, framed(&json!({"type": "touched", "text": said}), false)).await;
            }
        }
        Ok(())
    }
    .await;
    sender.cancel();
    board::watch(stage, &session, &news, false, parent).await?;
    over
}

/// The gateway's line.
async fn control_link(stage: &Rc<RefCell<Stage>>, ws: &Sender, mut incoming: Incoming, parent: &Cancel) -> Result<(), Fault> {
    stage.borrow_mut().controls.push(ws.clone());
    let over = async {
        while let Some(data) = incoming.recv().await {
            let Value::Object(message) = loads(&data)? else { return Err(Fault::Message) };
            controlled(stage, ws, message, parent).await?;
        }
        Ok(())
    }
    .await;
    stage.borrow_mut().controls.retain(|one| !one.is(ws));
    if stage.borrow().controls.is_empty() {
        // Nobody is left to tell of the sub-tasks of his agent, or of the way: what stood there may be over since long.
        let sessions = stage.borrow().sessions.clone();
        for session in &sessions {
            let (jobs, way) = {
                let s = session.borrow();
                (s.table.jobs.as_ref().is_some_and(value::truthy), s.table.way.is_some())
            };
            if jobs {
                table::queue(stage, session, json!([]));
            }
            if way {
                table::navigation(stage, session, &Object::from_iter([("off".to_owned(), Value::Bool(true))]));
            }
        }
    }
    over
}

/// What one order of the gateway does.
async fn controlled(stage: &Rc<RefCell<Stage>>, ws: &Sender, message: Object, parent: &Cancel) -> Result<(), Fault> {
    let kind = value::str_or(message.get("type"), "");
    // Where he is on the way comes every second.
    if !message.contains_key("at") {
        let who = message.get("device").filter(|device| value::truthy(device)).or_else(|| message.get("id"));
        let asked: String = value::str_or(message.get("ask"), "").chars().take(80).collect();
        sys::report(format_args!("control {kind} {} {asked}", who.map_or_else(|| "None".to_owned(), value::str)));
    }
    let named = message.get("device").cloned().unwrap_or(Value::Null);
    let screen = || stage.borrow_mut().session(&value::str(&named));
    let every = || stage.borrow().sessions.clone();
    let field = |name: &str| message.get(name).cloned().ok_or(Fault::Message);
    let object = |name: &str| match message.get(name) {
        Some(Value::Object(object)) => Ok(object.clone()),
        _ => Err(Fault::Message),
    };
    match kind.as_str() {
        "show" => {
            let stage = Rc::clone(stage);
            ask::spawn_me(&screen(), |session, me, cancel| async move { ask::ask(&stage, &session, message, me, &cancel).await });
        }
        "outside" => board::outside(stage, &screen(), message.get("location").cloned()),
        "question" => board::question(stage, &screen(), &message)?,
        "support" => table::support(stage, &screen(), field("state")?),
        "queue" => table::queue(stage, &screen(), field("jobs")?),
        "navigation" => table::navigation(stage, &screen(), &message),
        "card" => {
            let (card, model) = (field("card")?, board::cards_model(stage)?);
            let stage = Rc::clone(stage);
            spawn(&screen(), |session, cancel| async move { table::put(&stage, &session, card, model, &cancel).await });
        }
        "card_away" => {
            let id = message.get("id").filter(|id| value::truthy(id)).map(value::str);
            let stage = Rc::clone(stage);
            spawn(&screen(), |session, cancel| async move { table::away(&stage, &session, id, "", &cancel).await });
        }
        "speech" => {
            let sessions = if value::truthy(&named) { vec![screen()] } else { every() };
            for session in &sessions {
                let (stage, request) = (Rc::clone(stage), message.clone());
                spawn(session, |session, cancel| async move { speech(&stage, &session, request, &cancel).await });
            }
        }
        "facts" => {
            for session in &every() {
                let (stage, request) = (Rc::clone(stage), message.clone());
                ask::spawn_me(session, |session, me, cancel| async move { ask::more(&stage, &session, request, me, &cancel).await });
            }
        }
        "begin" => {
            let id = field("id")?;
            for session in &every() {
                let lecture =
                    session.borrow().lectures.iter().find(|(sid, _)| id.as_str() == Some(sid)).map(|(_, lecture)| Rc::clone(lecture));
                if let Some(lecture) = lecture {
                    let stage = Rc::clone(stage);
                    spawn(session, |session, cancel| async move { lesson::begin(&stage, &session, &lecture, &cancel).await });
                }
            }
        }
        "saying" | "answered" => {
            let id = field("id")?;
            for session in &every() {
                let lecture = session.borrow().lecture.clone().filter(|lecture| lecture.borrow().req == id);
                let Some(lecture) = lecture else { continue };
                let stage = Rc::clone(stage);
                if kind == "saying" {
                    let message = message.clone();
                    spawn(session, |session, cancel| async move { lesson::saying(&stage, &session, &lecture, message, &cancel).await });
                } else {
                    let n = field("n")?.as_i64().ok_or(Fault::Message)?;
                    let words = value::str(&field("said")?);
                    spawn(session, |session, cancel| async move { lesson::answered(&stage, &session, &lecture, n, words, &cancel).await });
                }
            }
        }
        "perform" => perform(stage, &screen(), object("track")?)?,
        "prepare" => {
            let (session, track, model) = (screen(), object("track")?, board::song_model(stage)?);
            let hello = session.borrow().rules.hello.clone();
            let stage = Rc::clone(stage);
            spawn(&session, |_, cancel| async move { performance::prepare(&stage, hello, track, model, &cancel).await });
        }
        "scout" => {
            let Some(Value::Array(tracks)) = message.get("tracks") else { return Err(Fault::Message) };
            for track in tracks {
                let Value::Object(track) = track else { return Err(Fault::Message) };
                if dance::known(stage, track).await.is_none() {
                    dance::scout(stage, track, false);
                }
            }
        }
        "dance" => {
            let id = field("id")?;
            let found = dance::asked_for(stage, object("track")?, parent).await?;
            // A line that is gone ends its link by itself.
            ws.send(framed(&json!({"type": "facts", "id": id, "data": {"dance": found}}), true)).await.unwrap_or_default();
        }
        "lyrics" => {
            let track = object("track")?;
            let shared = Rc::clone(stage);
            // after a song that was sent just before
            stage.borrow().tasks.spawn("lyrics", |_| async move {
                performance::late_lyrics(&shared, &track);
                Ok(())
            });
        }
        "wish" => {
            let id = field("id")?;
            let cannot = performance::wish(stage, &screen(), &object("wish")?)?;
            ws.send(framed(&json!({"type": "facts", "id": id, "data": {"cannot": cannot}}), false)).await.unwrap_or_default();
        }
        "clear" => {
            let session = screen();
            {
                let s = session.borrow();
                if let Some(making) = &s.making
                    && !s.play.as_ref().is_some_and(|play| play.is(making))
                {
                    making.cancel();
                }
            }
            let song = message.get("song").is_some_and(value::truthy);
            if message.get("anew").is_some_and(value::truthy) {
                performance::start_anew(stage, &session);
            }
            if !song {
                performance::forget_prepared(stage, &session);
            }
            board::clear(stage, &session, song, parent).await?;
        }
        _ => {}
    }
    Ok(())
}
