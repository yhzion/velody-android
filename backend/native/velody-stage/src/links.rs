//! S2, the sockets: who is on a line, and what its messages do (`director.py` `ws_handler`, `page_link`, `watch_link`,
//! `cast_link`, `control_link`). What `Session.signal`, `_hush`, `answer`, `perform`, `speech`, `_sing`, `inner_life` and
//! `produce` do belongs here too.
//!
//! The frame keeps who is there: the pages of a device and which of them are the app's, the gateway's lines, the size of a
//! page's screen, and that the archive is locked. Every other message is read and, until its slice is here, dropped.

use crate::state::{Page, Session, Stage};
use crate::websocket::{Admitted, Kind};
use crate::{cast, eyes, gate};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;
use velody_logic::py::{num, value};
use velody_logic::sys;
use velody_serve::Cancel;
use velody_serve::socket::{self, Data, Incoming, Limits, Sender};

/// `max_size` of the stage's server.
const MAX_MESSAGE: usize = 1 << 22;
/// A socket that takes nothing for so long belongs to nobody any more.
const LINE_S: f64 = 3.0;

/// What these sockets alone keep of a screen: `quiet`.
#[derive(Default)]
pub(crate) struct PerScreen {}

/// Why a line is closed with 1011: what would have raised in Python's handler.
#[derive(Debug)]
enum Fault {
    /// Not JSON, or not an object where one is read.
    Message,
    Token(std::io::Error),
}

impl fmt::Display for Fault {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // The message itself may hold his words.
            Self::Message => out.write_str("a message that is none"),
            Self::Token(why) => write!(out, "the token: {why}"),
        }
    }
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
        Kind::Control => control_link(&stage, &ws, incoming).await,
        Kind::Cast => {
            if let Some(name) = asked("watch").or_else(|| asked("device")) {
                // Its page learns that the slides receive.
                stage.borrow_mut().session(&name);
                cast::link(Rc::clone(&stage), ws.clone(), incoming, url.query).await;
            } else {
                ws.close(1008, "whose?").await;
            }
            Ok(())
        }
        Kind::Eyes => {
            let session = stage.borrow_mut().session(&device());
            eyes::link(session, ws.clone(), incoming).await;
            Ok(())
        }
        Kind::Watch => watch_link(&stage, incoming, &asked("watch").unwrap_or_default()).await,
        Kind::Page => {
            let app = gate::query(url.query).filter(|(key, _)| key == "app").map(|(_, value)| value).eq(["1"]);
            let session = stage.borrow_mut().session(&device());
            page_link(&stage, &session, Page { link: ws.clone(), call: Arc::clone(&call) }, incoming, app).await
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

async fn page_link(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    page: Page,
    mut incoming: Incoming,
    app: bool,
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
    let token = stage.borrow().config.token.clone();
    let over = async {
        while let Some(data) = incoming.recv().await {
            // Only a dict answers `get`.
            let Value::Object(message) = loads(&data)? else { return Err(Fault::Message) };
            match message.get("type").and_then(Value::as_str) {
                // A page that is not laid out yet has no size. Only the last page's counts.
                Some("hello") if ["w", "h"].iter().all(|side| message.get(*side).is_some_and(value::truthy)) => {
                    let mut s = session.borrow_mut();
                    if s.pages.last().is_some_and(|last| Rc::ptr_eq(last, &page)) {
                        s.rules.hello = message;
                        s.there.cancel();
                    }
                }
                Some("archive") => {
                    let locked = session.borrow().rules.on_air || gate::token_of(&token, &page.call).map_err(Fault::Token)?.is_none();
                    if locked {
                        let said = serde_json::json!({"type": "archive", "locked": true});
                        page.link.pass_on(LINE_S, num::json_dumps(&said, false, false, false).into()).await;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    .await;
    let mut s = session.borrow_mut();
    s.pages.retain(|one| !Rc::ptr_eq(one, &page));
    s.apps = s.apps.saturating_sub(usize::from(app));
    if s.pages.is_empty()
        && let Some(sky) = &s.sky
    {
        sky.cancel();
    }
    over
}

/// A big screen. All it says is read; what it may do with it comes with its slice.
async fn watch_link(stage: &Rc<RefCell<Stage>>, mut incoming: Incoming, device: &str) -> Result<(), Fault> {
    stage.borrow_mut().session(device);
    while let Some(data) = incoming.recv().await {
        loads(&data)?;
    }
    Ok(())
}

async fn control_link(stage: &Rc<RefCell<Stage>>, ws: &Sender, mut incoming: Incoming) -> Result<(), Fault> {
    stage.borrow_mut().controls.push(ws.clone());
    let over = async {
        while let Some(data) = incoming.recv().await {
            let Value::Object(_) = loads(&data)? else { return Err(Fault::Message) };
        }
        Ok(())
    }
    .await;
    stage.borrow_mut().controls.retain(|one| !one.is(ws));
    over
}
