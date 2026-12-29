//! S8, the phone's screen and sound on their way to the slides, unopened (`cast.py`). What is kept for a receiver that comes late,
//! and what each receiver is still to be sent, are the rules' (`velody_logic::cast`). Here are the sockets: which sender counts,
//! what the two ends are told, and one writer for each receiver, so that one that is slow holds back nobody else, and not the
//! phone.

use crate::board;
use crate::gate;
use crate::state::{Session, Stage};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use tokio::sync::Notify;
use velody_logic::cast::{self as relay, Frame, Said};
use velody_logic::py::json;
use velody_logic::sys;
use velody_serve::socket::{Bytes, Data, Incoming, Sender, Utf8Bytes};
use velody_serve::until;

/// A phone that takes a short text for so long is gone.
const SLOW_S: f64 = 3.0;
/// A socket that was replaced has this long to say goodbye, then it is cut.
const CLOSE_S: f64 = 2.0;
const KEY: Utf8Bytes = Utf8Bytes::from_static(r#"{"type": "key"}"#);
const WANTED: Utf8Bytes = Utf8Bytes::from_static(r#"{"type": "wanted", "on": true}"#);
const UNWANTED: Utf8Bytes = Utf8Bytes::from_static(r#"{"type": "wanted", "on": false}"#);
const HEARS_NOT: Utf8Bytes = Utf8Bytes::from_static(r#"{"type": "hears", "on": false, "delayMs": 0}"#);

/// The phone's app, or the tool that stands in for it.
struct Phone {
    line: Sender,
    /// The last `wanted` it was sent.
    told: Cell<Option<bool>>,
}

impl Phone {
    /// One that takes nothing is cut, one that is gone is let be.
    async fn send(&self, text: Utf8Bytes) {
        self.line.pass_on(SLOW_S, Data::Text(text)).await;
    }
}

/// What one device casts: its senders, of which one counts (the tool, else the app), and the receivers, of which the newest hears.
#[derive(Default)]
pub(crate) struct Cast {
    rules: relay::Cast,
    app: Option<Rc<Phone>>,
    tool: Option<Rc<Phone>>,
    /// What wakes the writer of each of `rules.receivers`, in their order: it also tells which receiver is which.
    writers: Vec<Rc<Notify>>,
}

impl Cast {
    fn active(&self) -> Option<&Rc<Phone>> {
        self.tool.as_ref().or(self.app.as_ref())
    }

    fn counts(&self, phone: &Rc<Phone>) -> bool {
        self.active().is_some_and(|active| Rc::ptr_eq(active, phone))
    }

    /// Whether the sender that counts is still the one that did, or still none.
    fn still(&self, before: Option<&Rc<Phone>>) -> bool {
        before.map_or_else(|| self.active().is_none(), |before| self.counts(before))
    }

    /// Whether it is on the slides now: somebody sends and somebody receives.
    pub(crate) fn under_way(&self) -> bool {
        !self.rules.receivers.is_empty() && self.active().is_some()
    }

    fn wake(&self) {
        self.writers.iter().for_each(|writer| writer.notify_one());
    }

    /// Another sender counts now, or none: what the one before it had said is no more.
    fn end_what_was_said(&mut self) {
        let parsed = |said: &Option<std::sync::Arc<str>>, then: &dyn Fn(&json::Json<'_>) -> Option<String>| {
            let said = json::parse(said.as_deref()?)?;
            said.get("on").is_some_and(json::Json::truthy).then(|| then(&said)).flatten()
        };
        let state = parsed(&self.rules.sending, &|_| Some(r#"{"type": "state", "on": false}"#.to_owned()));
        // whatever the state was: the sound is with the phone now
        let quiet = parsed(&self.rules.quiet, &|said| {
            let at = said.get("at").map_or_else(|| Some("0".to_owned()), json::Json::render)?;
            Some(format!(r#"{{"type": "quiet", "on": false, "at": {at}}}"#))
        });
        self.rules.forget();
        // no word of the new sender takes the place of the "ended" state in a line
        for (kind, text) in [("ended", state), ("quiet", quiet)] {
            if let Some(text) = text {
                let _texts_are_never_refused = self.rules.tell_receivers(&Said::Text(kind.to_owned(), text.into()));
            }
        }
        self.rules.receivers.iter_mut().for_each(|receiver| receiver.bare = true);
        self.wake();
    }

    /// A receiver comes: what it has missed waits in its line before it is one of them. Whether it is the first, and how many
    /// there are.
    fn come(&mut self, writer: &Rc<Notify>) -> (bool, usize) {
        let kept = &mut self.rules;
        let first = kept.receivers.is_empty();
        let mut receiver = relay::Receiver::default();
        for (kind, said) in [("state", &kept.sending), ("quiet", &kept.quiet)] {
            if let Some(said) = said {
                receiver.put(Said::Text(kind.to_owned(), said.clone()));
            }
        }
        for frame in kept.video.iter().chain(&kept.tune).chain(&kept.tail) {
            receiver.put(Said::Frame(frame.clone()));
        }
        receiver.bare = kept.idle && kept.tail.is_empty();
        kept.idle = false;
        kept.receivers.push(receiver);
        self.writers.push(Rc::clone(writer));
        (first, kept.receivers.len())
    }

    /// A receiver goes. Whether it was the newest, the one that hears.
    fn leave(&mut self, writer: &Rc<Notify>) -> bool {
        let Some(at) = self.writers.iter().position(|one| Rc::ptr_eq(one, writer)) else { return false };
        let newest = at.checked_add(1) == Some(self.writers.len());
        self.writers.remove(at);
        self.rules.receivers.remove(at);
        if self.rules.receivers.is_empty() {
            // the phone holds now: what it has sent before is old when somebody comes
            self.rules.tail.clear();
            (self.rules.weight, self.rules.idle) = (0, true);
        }
        newest
    }

    /// The next message that waits for a receiver.
    fn next(&mut self, writer: &Rc<Notify>) -> Option<Data> {
        let at = self.writers.iter().position(|one| Rc::ptr_eq(one, writer))?;
        let receiver = self.rules.receivers.get_mut(at)?;
        Some(match receiver.line.pop_front()? {
            Said::Frame(frame) => {
                receiver.weight = receiver.weight.saturating_sub(frame.len());
                Data::Binary(Bytes::from_owner(frame))
            }
            Said::Text(_, text) => Data::Text(text.as_ref().into()),
        })
    }
}

/// Tells each sender whether it is to send, when that has changed for it.
async fn tell_wanted(cast: &RefCell<Cast>) {
    let both = {
        let cast = cast.borrow();
        [cast.app.clone(), cast.tool.clone()]
    };
    for phone in both.into_iter().flatten() {
        // asked anew for each: telling the one before may have taken long
        let now = {
            let cast = cast.borrow();
            !cast.rules.receivers.is_empty() && cast.counts(&phone)
        };
        if phone.told.replace(Some(now)) != Some(now) {
            phone.send(if now { WANTED } else { UNWANTED }).await;
        }
    }
}

/// After a sender has come or gone; `before` is the one that counted until then.
async fn switch(cast: &RefCell<Cast>, before: Option<Rc<Phone>>) {
    {
        let mut cast = cast.borrow_mut();
        if !cast.still(before.as_ref()) {
            cast.end_what_was_said();
        }
    }
    tell_wanted(cast).await;
    // the new one begins with a whole picture
    let new = {
        let cast = cast.borrow();
        cast.active().filter(|_| !cast.still(before.as_ref()) && !cast.rules.receivers.is_empty()).cloned()
    };
    if let Some(phone) = new {
        phone.send(KEY).await;
    }
}

/// One socket of `/cast?device=<name>` (the app), with `&tool=1` (the tool beside it), or of `/cast?watch=<name>` (a receiver);
/// `session` is the screen of that name.
pub(crate) async fn link(stage: &Rc<RefCell<Stage>>, session: &Rc<RefCell<Session>>, ws: Sender, incoming: Incoming, query: &[u8]) {
    let device = Rc::clone(&session.borrow().device);
    let cast = Rc::clone(stage.borrow_mut().casts.entry(device).or_default());
    if gate::first(query, "watch").is_some() {
        watch_side(stage, session, &cast, ws, incoming).await;
    } else {
        let tool = gate::query(query).filter(|(key, _)| key == "tool").map(|(_, value)| value).eq(["1"]);
        send_side(stage, &cast, ws, incoming, tool).await;
    }
}

/// The phone's app, or the tool that stands in for it.
async fn send_side(stage: &Rc<RefCell<Stage>>, cast: &RefCell<Cast>, ws: Sender, mut incoming: Incoming, tool: bool) {
    let me = Rc::new(Phone { line: ws, told: Cell::new(None) });
    let (before, older) = {
        let mut cast = cast.borrow_mut();
        let before = cast.active().cloned();
        let place = if tool { &mut cast.tool } else { &mut cast.app };
        (before, place.replace(Rc::clone(&me)))
    };
    if let Some(older) = older {
        // It is told so on the side: a socket that is half dead answers late, and the new one waits for nobody.
        let stage = stage.borrow();
        let clock = stage.clock.clone();
        stage.tasks.spawn("cast replaced", |cancel| async move {
            let closed = clock.timeout(CLOSE_S, older.line.close(1000, "replaced"));
            if until(&cancel, closed).await?.is_err() {
                older.line.abort();
            }
            Ok(())
        });
    }
    switch(cast, before).await;
    sys::report(format_args!("cast: {} sends", if tool { "tool" } else { "app" }));
    while let Some(data) = incoming.recv().await {
        let mut cast = cast.borrow_mut();
        if !cast.counts(&me) {
            continue;
        }
        // only a binary message of no bytes is refused, and that is none of a kind
        let _never_empty = match &data {
            Data::Binary(bytes) => cast.rules.take_frame(&Frame::from(&bytes[..])),
            Data::Text(text) => cast.rules.take_text(text),
        };
        cast.wake();
    }
    let before = {
        let mut cast = cast.borrow_mut();
        let before = cast.active().cloned();
        if cast.tool.as_ref().is_some_and(|tool| Rc::ptr_eq(tool, &me)) {
            cast.tool = None;
        } else if cast.app.as_ref().is_some_and(|app| Rc::ptr_eq(app, &me)) {
            cast.app = None;
        }
        before
    };
    switch(cast, before).await;
}

/// Sends a receiver what waits for it, until its line is gone.
async fn write(cast: Rc<RefCell<Cast>>, writer: Rc<Notify>, ws: Sender) {
    loop {
        let next = cast.borrow_mut().next(&writer);
        match next {
            Some(data) => {
                if ws.send(data).await.is_err() {
                    return;
                }
            }
            None => writer.notified().await,
        }
    }
}

/// A window of the slides, that shows what is cast.
async fn watch_side(
    stage: &Rc<RefCell<Stage>>,
    session: &Rc<RefCell<Session>>,
    cast: &Rc<RefCell<Cast>>,
    ws: Sender,
    mut incoming: Incoming,
) {
    let writer = Rc::new(Notify::new());
    let (first, count) = cast.borrow_mut().come(&writer);
    let pump = {
        let (cast, writer) = (Rc::clone(cast), Rc::clone(&writer));
        stage.borrow().tasks.spawn("cast receiver", |cancel| async move {
            until(&cancel, write(cast, writer, ws)).await?;
            Ok(())
        })
    };
    sys::report(format_args!("cast: {count} receive"));
    tell_wanted(cast).await;
    if first {
        let asked = {
            let cast = cast.borrow();
            cast.active().filter(|_| cast.rules.tail.is_empty()).cloned()
        };
        if let Some(phone) = asked {
            phone.send(KEY).await;
        }
        board::receiving(session, true).await;
    }
    while let Some(data) = incoming.recv().await {
        if let Data::Text(text) = data {
            ask(cast, &writer, text).await;
        }
    }
    pump.cancel();
    let heard = {
        let mut cast = cast.borrow_mut();
        let newest = cast.leave(&writer);
        cast.active().filter(|_| newest).cloned()
    };
    // what it heard is left with the phone
    if let Some(phone) = heard {
        phone.send(HEARS_NOT).await;
    }
    tell_wanted(cast).await;
    let nobody = cast.borrow().rules.receivers.is_empty();
    if nobody {
        board::receiving(session, false).await;
    }
}

/// What a receiver asks of the phone; who hears is said by the newest alone.
async fn ask(cast: &RefCell<Cast>, writer: &Rc<Notify>, text: Utf8Bytes) {
    let Some(kind) = relay::asked(&text) else { return };
    let phone = {
        let cast = cast.borrow();
        let newest = cast.writers.last().is_some_and(|last| Rc::ptr_eq(last, writer));
        cast.active().filter(|_| kind != "hears" || newest).cloned()
    };
    if let Some(phone) = phone {
        phone.send(text).await;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::Config;
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio::io::{DuplexStream, duplex};
    use tokio::task::LocalSet;
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::protocol::Role;
    use velody_serve::socket::{Limits, open};
    use velody_serve::{Cancel, Clock};

    pub(crate) type Peer = WebSocketStream<DuplexStream>;

    /// A stage of a home of its own, its clocks moved by tokio's time.
    pub(crate) fn stage(change: impl FnOnce(&mut Config)) -> (Rc<RefCell<Stage>>, tempfile::TempDir) {
        let home = tempfile::tempdir().unwrap();
        let mut config = Config::at(home.path()).unwrap();
        change(&mut config);
        (Rc::new(RefCell::new(Stage::new(std::sync::Arc::new(config), Clock::by_hand(100.0, 0.0)))), home)
    }

    /// A line of the stage and the other end of it.
    pub(crate) async fn line() -> (Sender, Incoming, Peer) {
        let (ours, theirs) = duplex(1 << 16);
        let (sender, incoming) = open(ours, Limits::new(1 << 22), Clock::by_hand(100.0, 0.0), &Cancel::new()).await;
        (sender, incoming, WebSocketStream::from_raw_socket(theirs, Role::Client, None).await)
    }

    /// The next message that is no ping, as words; `None` when the line is over.
    pub(crate) async fn heard(peer: &mut Peer) -> Option<String> {
        let next = async {
            loop {
                match peer.next().await? {
                    Ok(Message::Text(text)) => return Some(text.to_string()),
                    Ok(Message::Binary(bytes)) => return Some(format!("frame {bytes:?}")),
                    Ok(_) => {}
                    Err(_) => return None,
                }
            }
        };
        // pings keep a silent line talking for ever
        Clock::by_hand(0.0, 0.0).timeout(10.0, next).await.ok().flatten()
    }

    /// A socket of `/cast` with this query, served as `links` serves it.
    async fn join(stage: &Rc<RefCell<Stage>>, query: &'static str) -> Peer {
        let (ws, incoming, peer) = line().await;
        let session = stage.borrow_mut().session("fold");
        let stage = Rc::clone(stage);
        drop(sys::local(async move { link(&stage, &session, ws, incoming, query.as_bytes()).await }));
        peer
    }

    fn picture(kind: u8, at: u8) -> Message {
        Message::Binary(vec![kind, 0, 0, 0, 0, 0, 0, 0, at].into())
    }

    fn said(picture: &Message) -> String {
        format!("frame {:?}", picture.clone().into_data())
    }

    const ON: &str = r#"{"type": "wanted", "on": true}"#;
    const OFF: &str = r#"{"type": "wanted", "on": false}"#;
    const ASKS: &str = r#"{"type": "key"}"#;

    #[tokio::test(start_paused = true)]
    async fn a_phone_that_returns_does_not_wait_for_the_one_it_replaces() {
        LocalSet::new()
            .run_until(async {
                let (stage, _home) = stage(|_| {});
                let clock = Clock::by_hand(0.0, 0.0);
                let mut old = join(&stage, "device=fold").await;
                assert_eq!(heard(&mut old).await.as_deref(), Some(OFF));
                let mut hall = join(&stage, "watch=fold").await;
                assert_eq!(heard(&mut old).await.as_deref(), Some(ON));
                assert_eq!(heard(&mut old).await.as_deref(), Some(ASKS));
                // half dead: it reads nothing and so never says goodbye
                let mut new = join(&stage, "device=fold").await;
                assert_eq!(heard(&mut new).await.as_deref(), Some(ON));
                assert_eq!(heard(&mut new).await.as_deref(), Some(ASKS));
                new.send(picture(2, 7)).await.unwrap();
                assert_eq!(heard(&mut hall).await, Some(said(&picture(2, 7))));
                assert!(clock.mono() < 0.5, "{}", clock.mono());
                clock.sleep(1.5).await;
                assert!(old.send(picture(2, 8)).await.is_ok(), "cut too soon");
                clock.sleep(1.0).await;
                assert!(old.send(picture(2, 9)).await.is_err(), "not cut");
                assert!(stage.borrow().casting());
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn one_that_comes_late_has_what_it_missed_before_what_comes_after() {
        LocalSet::new()
            .run_until(async {
                let (stage, _home) = stage(|_| {});
                let mut phone = join(&stage, "device=fold").await;
                let mut hall = join(&stage, "watch=fold").await;
                let sent = [picture(1, 0), picture(2, 1), picture(3, 2)];
                for one in &sent {
                    phone.send(one.clone()).await.unwrap();
                    assert_eq!(heard(&mut hall).await, Some(said(one)));
                }
                // A picture is on its way while the late one is still being taken in.
                phone.send(picture(3, 3)).await.unwrap();
                let mut late = join(&stage, "watch=fold").await;
                phone.send(picture(3, 4)).await.unwrap();
                for one in sent.iter().chain([&picture(3, 3), &picture(3, 4)]) {
                    assert_eq!(heard(&mut late).await, Some(said(one)));
                }
            })
            .await;
    }
}
