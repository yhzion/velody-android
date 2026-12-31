//! S8, the phone's camera on a way (`eyes.py`): the newest of its pictures is shown to the service, and what it finds is followed
//! from picture to picture and told the page. Every so often the reality view makes the picture itself into his surroundings in 3D.
//! Nothing of the camera is kept.
//!
//! The phone sends frames on `/eyes` while he is on a way and the app is in front: 4 bytes big-endian length of a JSON header
//! {"focal": pixels of the upright picture, "turn": degrees the picture must be turned clockwise to stand upright}, then the JPEG.

use crate::state::{Session, Stage};
use crate::table;
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::rc::Rc;
use tokio::sync::Notify;
use velody_logic::eyes::{self, Tracks};
use velody_logic::py::num::{self, NumError};
use velody_logic::py::value;
use velody_logic::sys;
use velody_serve::socket::{Bytes, Data, Incoming};
use velody_serve::{Cancel, Clock, Stop, until};

/// His surroundings are made anew no more often: each is about 120 KB to the phone.
const SURFACE_S: f64 = 0.5;
/// A reality view that is not there is asked again after so long.
const ABSENT_S: f64 = 10.0;

/// The JPEG, the pixels of its focal length, how far it is to be turned, and for his surroundings `at` of the way as the camera
/// took it, where they are placed.
type Frame = (Bytes, f64, i64, Option<Value>);

/// The newest frame that nobody has looked at.
#[derive(Default)]
struct Latest {
    frame: RefCell<Option<Frame>>,
    new: Notify,
}

/// The camera of one phone. Only the newest frame is looked at: while one is looked at, the ones between are passed over. The things
/// on the road and his surroundings are each made of the newest, at their own pace.
pub(crate) async fn link(stage: &Rc<RefCell<Stage>>, session: Rc<RefCell<Session>>, mut incoming: Incoming) {
    let (latest, around) = (Rc::<Latest>::default(), Rc::<Latest>::default());
    let (looking, surrounding) = {
        let stage = stage.borrow();
        let (url, clock) = (stage.config.eyes_url.clone(), stage.clock.clone());
        let (latest, shared, around_shared) = (Rc::clone(&latest), Rc::clone(&session), Rc::clone(&session));
        let session = session.borrow();
        let looking = session.tasks.spawn(session.device.to_string(), {
            let clock = clock.clone();
            |cancel| async move { until(&cancel, look(shared, latest, url, clock)).await? }
        });
        let url = stage.config.reality_url.clone();
        let around = Rc::clone(&around);
        let surrounding = session.tasks.spawn(session.device.to_string(), |cancel| async move {
            until(&cancel, surround(around_shared, around, url, clock, &cancel)).await?
        });
        (looking, surrounding)
    };
    while let Some(data) = incoming.recv().await {
        let Data::Binary(raw) = data else { continue };
        if let Some((jpeg, focal, turn)) = eyes::frame(&raw) {
            let jpeg = raw.slice_ref(jpeg);
            let at = session.borrow().table.way.as_ref().and_then(|way| way.get("at").cloned());
            for (waiting, at) in [(&latest, None), (&around, at)] {
                *waiting.frame.borrow_mut() = Some((jpeg.clone(), focal, turn, at));
                waiting.new.notify_one();
            }
        }
    }
    looking.cancel();
    surrounding.cancel();
}

async fn surround(session: Rc<RefCell<Session>>, around: Rc<Latest>, url: String, clock: Clock, cancel: &Cancel) -> Result<(), Stop> {
    let mut away = false;
    loop {
        around.new.notified().await;
        let Some((jpeg, focal, turn, Some(at))) = around.frame.borrow_mut().take() else { continue };
        let unseen = {
            let session = session.borrow();
            session.table.way.is_none() || session.pages.is_empty()
        };
        if unseen {
            continue;
        }
        match velody_out::eyes::surface(&url, jpeg.into(), turn, focal).await {
            Ok(mut made) => {
                away = false;
                if let Value::Object(made) = &mut made {
                    made.insert("at".to_owned(), at);
                }
                table::surroundings(&session, &made, cancel).await?;
                clock.sleep(SURFACE_S).await;
            }
            Err(why) => {
                // the figures on the map stand without it
                if !away {
                    sys::report(format_args!("velody-stage: no reality view: {why}"));
                }
                away = true;
                clock.sleep(ABSENT_S).await;
            }
        }
    }
}

async fn look(session: Rc<RefCell<Session>>, latest: Rc<Latest>, url: String, clock: Clock) -> Result<(), Stop> {
    let mut tracks = Tracks::default();
    let mut away = false;
    loop {
        latest.new.notified().await;
        let Some((jpeg, focal, turn, _)) = latest.frame.borrow_mut().take() else { continue };
        // `at` of the way as it stands when the picture is sent off, not of the one he is on when it is answered
        let Some(at) = session.borrow().table.way.as_ref().map(|way| way.get("at").cloned()) else { continue };
        let seen = match velody_out::eyes::look(&url, jpeg.into(), turn, focal).await {
            Ok(seen) => seen,
            Err(why) => {
                // the map goes on without the camera's things
                if !away {
                    sys::report(format_args!("velody-stage: the eyes are away: {why}"));
                    table::scene(&session, serde_json::json!({"away": true}));
                }
                away = true;
                continue;
            }
        };
        away = false;
        let shown = tracks.update(&seen.things, clock.mono(), speed(at.as_ref())?)?;
        let mut scene = Map::new();
        scene.insert("objects".to_owned(), serde_json::to_value(shown)?);
        scene.insert("lanes".to_owned(), serde_json::to_value(seen.lanes)?);
        table::scene(&session, Value::Object(scene));
    }
}

/// `float((way.get("at") or {}).get("speed") or 0)`: what Python cannot read as one ends the looking.
fn speed(at: Option<&Value>) -> Result<f64, NumError> {
    let Some(at) = at.filter(|at| value::truthy(at)) else { return Ok(0.0) };
    let Value::Object(at) = at else { return Err(NumError::Value) };
    match at.get("speed").filter(|speed| value::truthy(speed)) {
        None => Ok(0.0),
        Some(Value::String(text)) => num::float_of(text),
        Some(other) => value::number(other).ok_or(NumError::Value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cast::tests::{heard, line, stage};
    use crate::http::Call;
    use crate::state::Page;
    use futures_util::SinkExt as _;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::task::LocalSet;
    use tokio_tungstenite::tungstenite::Message;

    const SEEN: &str = r#"{"size": [640, 480], "objects": [{"kind": "car", "score": 0.9, "box": [270, 200, 370, 300], "depth": 15.0}],
        "lanes": [[[120, 400, 8.0], [220, 330, 16.0]]], "thumb": "dGh1bWI="}"#;
    /// What Python sends the page for it, to the byte.
    const TOLD: &str = concat!(
        r#"{"type": "navigation", "scene": {"objects": [{"id": 1, "kind": "car", "x": 0.0, "z": 15.0}], "#,
        r#""lanes": [[[-4.0, 8.0], [-4.0, 16.0]]]}}"#
    );
    const AWAY: &str = r#"{"type": "navigation", "scene": {"away": true}}"#;
    /// No service answers there.
    const NOBODY: &str = "http://127.0.0.1:9";

    /// The next picture the service is shown: the line to answer on, and what came.
    async fn shown(service: &TcpListener) -> (TcpStream, String) {
        let (mut line, _) = service.accept().await.unwrap();
        let mut asked = Vec::new();
        while !asked.ends_with(b"jpeg") {
            assert_ne!(line.read_buf(&mut asked).await.unwrap(), 0);
        }
        (line, String::from_utf8(asked).unwrap())
    }

    async fn answer(mut line: TcpStream, status: u16, body: &str) {
        let said = format!("HTTP/1.1 {status} -\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        line.write_all(said.as_bytes()).await.unwrap();
    }

    fn frame(name: &str) -> Message {
        let head = r#"{"focal": 400, "turn": 90}"#;
        let mut frame = u32::try_from(head.len()).unwrap().to_be_bytes().to_vec();
        frame.extend_from_slice(head.as_bytes());
        frame.extend_from_slice(format!("{name} jpeg").as_bytes());
        Message::Binary(frame.into())
    }

    #[tokio::test]
    async fn on_a_way_the_newest_picture_is_looked_at_and_the_page_is_told() {
        LocalSet::new()
            .run_until(async {
                let service = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let url = format!("http://{}", service.local_addr().unwrap());
                let (stage, _home) = stage(|config| (config.eyes_url, config.reality_url) = (url, NOBODY.to_owned()));
                let session = stage.borrow_mut().session("fold");
                let (link_of_page, _page_says, mut page) = line().await;
                let call = Arc::new(Call { target: Arc::from(&b"/ws"[..]), peer: [127, 0, 0, 1].into(), headers: Default::default() });
                session.borrow_mut().pages.push(Rc::new(Page { link: link_of_page, call }));
                let (_camera, incoming, mut phone) = line().await;
                let (shared, its) = (Rc::clone(&session), Rc::clone(&stage));
                drop(sys::local(async move { link(&its, shared, incoming).await }));

                // without a way nothing is looked at
                phone.send(frame("early")).await.unwrap();
                let early = stage.borrow().clock.clone();
                assert!(early.timeout(0.2, service.accept()).await.is_err());
                let way = serde_json::json!({"at": {"speed": 3.0}});
                session.borrow_mut().table.way = way.as_object().cloned();

                phone.send(Message::Binary(vec![0, 0, 0, 9, b'{', b'}'].into())).await.unwrap();
                phone.send(frame("first")).await.unwrap();
                let (first, asked) = shown(&service).await;
                assert!(asked.starts_with("POST /see HTTP/1.1\r\n") && asked.ends_with("first jpeg"), "{asked}");
                assert!(asked.to_ascii_lowercase().contains("x-turn: 90\r\n"), "{asked}");
                phone.send(frame("passed over")).await.unwrap();
                phone.send(frame("newest")).await.unwrap();
                early.sleep(0.1).await;
                answer(first, 200, SEEN).await;
                assert_eq!(heard(&mut page).await.as_deref(), Some(TOLD));
                let (newest, asked) = shown(&service).await;
                assert!(asked.ends_with("newest jpeg"), "{asked}");

                // a service that is away is said once
                answer(newest, 500, "").await;
                assert_eq!(heard(&mut page).await.as_deref(), Some(AWAY));
                phone.send(frame("again")).await.unwrap();
                answer(shown(&service).await.0, 500, "").await;
                phone.send(frame("back")).await.unwrap();
                answer(shown(&service).await.0, 200, SEEN).await;
                assert_eq!(heard(&mut page).await.as_deref(), Some(TOLD));
            })
            .await;
    }

    #[tokio::test]
    async fn on_a_way_the_page_is_given_his_surroundings_of_the_newest_picture() {
        LocalSet::new()
            .run_until(async {
                let service = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let url = format!("http://{}", service.local_addr().unwrap());
                let (stage, _home) = stage(|config| (config.eyes_url, config.reality_url) = (NOBODY.to_owned(), url));
                let session = stage.borrow_mut().session("fold");
                let (link_of_page, _page_says, mut page) = line().await;
                let call = Arc::new(Call { target: Arc::from(&b"/ws"[..]), peer: [127, 0, 0, 1].into(), headers: Default::default() });
                session.borrow_mut().pages.push(Rc::new(Page { link: link_of_page, call }));
                let (_camera, incoming, mut phone) = line().await;
                let (shared, its) = (Rc::clone(&session), Rc::clone(&stage));
                drop(sys::local(async move { link(&its, shared, incoming).await }));
                session.borrow_mut().table.way = serde_json::json!({"at": {"speed": 3.0}}).as_object().cloned();

                phone.send(frame("first")).await.unwrap();
                let (first, asked) = shown(&service).await;
                let asked = asked.to_ascii_lowercase();
                assert!(asked.starts_with("post /surface http/1.1\r\n") && asked.ends_with("first jpeg"), "{asked}");
                assert!(asked.contains("x-turn: 90\r\n") && asked.contains("x-focal: 400\r\n"), "{asked}");
                answer(first, 200, r#"{"columns": 2}"#).await;
                let mut told = Vec::new();
                while told.len() < 2 {
                    told.push(heard(&mut page).await.unwrap());
                }
                // the eyes are away, and the surroundings come all the same
                assert!(told.contains(&AWAY.to_owned()), "{told:?}");
                let made = r#"{"type": "navigation", "scene": {"surface": {"columns": 2, "at": {"speed": 3.0}}}}"#;
                assert!(told.contains(&made.to_owned()), "{told:?}");
            })
            .await;
    }

    #[tokio::test]
    async fn his_surroundings_are_placed_where_he_was_when_the_camera_saw_them() {
        LocalSet::new()
            .run_until(async {
                let service = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let url = format!("http://{}", service.local_addr().unwrap());
                let (stage, _home) = stage(|config| (config.eyes_url, config.reality_url) = (NOBODY.to_owned(), url));
                let session = stage.borrow_mut().session("fold");
                let (link_of_page, _page_says, mut page) = line().await;
                let call = Arc::new(Call { target: Arc::from(&b"/ws"[..]), peer: [127, 0, 0, 1].into(), headers: Default::default() });
                session.borrow_mut().pages.push(Rc::new(Page { link: link_of_page, call }));
                let (_camera, incoming, mut phone) = line().await;
                let (shared, its) = (Rc::clone(&session), Rc::clone(&stage));
                drop(sys::local(async move { link(&its, shared, incoming).await }));
                let clock = stage.borrow().clock.clone();
                let drive = |lon: f64| session.borrow_mut().table.way = serde_json::json!({"at": {"lon": lon}}).as_object().cloned();

                drive(1.0);
                phone.send(frame("first")).await.unwrap();
                let (first, _) = shown(&service).await;
                // one that waits its turn is of the place where it was taken too
                phone.send(frame("second")).await.unwrap();
                clock.sleep(0.1).await;
                drive(2.0);
                answer(first, 200, r#"{"columns": 1}"#).await;
                let second = shown(&service).await.0;
                answer(second, 200, r#"{"columns": 2}"#).await;
                let mut told = Vec::new();
                while told.len() < 2 {
                    let heard = heard(&mut page).await.unwrap();
                    if heard.contains("surface") {
                        told.push(heard);
                    }
                }
                for (made, columns) in told.iter().zip(1..) {
                    let placed = format!(r#"{{"columns": {columns}, "at": {{"lon": 1.0}}}}}}}}"#);
                    assert!(made.ends_with(&placed), "not placed where the camera saw it: {made}");
                }
            })
            .await;
    }

    #[tokio::test]
    async fn with_no_page_to_show_them_on_his_surroundings_are_not_made() {
        LocalSet::new()
            .run_until(async {
                let service = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let url = format!("http://{}", service.local_addr().unwrap());
                let (stage, _home) = stage(|config| (config.eyes_url, config.reality_url) = (NOBODY.to_owned(), url));
                let session = stage.borrow_mut().session("fold");
                let (_camera, incoming, mut phone) = line().await;
                let (shared, its) = (Rc::clone(&session), Rc::clone(&stage));
                drop(sys::local(async move { link(&its, shared, incoming).await }));
                session.borrow_mut().table.way = serde_json::json!({"at": {"speed": 3.0}}).as_object().cloned();

                phone.send(frame("first")).await.unwrap();
                let clock = stage.borrow().clock.clone();
                assert!(clock.timeout(SURFACE_S, service.accept()).await.is_err(), "asked with nobody to show it to");
            })
            .await;
    }

    #[tokio::test]
    async fn a_line_that_has_not_taken_his_surroundings_gets_no_more() {
        LocalSet::new()
            .run_until(async {
                let service = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let url = format!("http://{}", service.local_addr().unwrap());
                let (stage, _home) = stage(|config| (config.eyes_url, config.reality_url) = (NOBODY.to_owned(), url));
                let session = stage.borrow_mut().session("fold");
                let (link_of_page, _page_says, mut page) = line().await;
                let call = Arc::new(Call { target: Arc::from(&b"/ws"[..]), peer: [127, 0, 0, 1].into(), headers: Default::default() });
                session.borrow_mut().pages.push(Rc::new(Page { link: link_of_page, call }));
                let (_camera, incoming, mut phone) = line().await;
                let (shared, its) = (Rc::clone(&session), Rc::clone(&stage));
                drop(sys::local(async move { link(&its, shared, incoming).await }));
                session.borrow_mut().table.way = serde_json::json!({"at": {"speed": 3.0}}).as_object().cloned();

                phone.send(frame("first")).await.unwrap();
                // more than the line holds while the page takes nothing
                let big = format!(r#"{{"picture": "{}"}}"#, "a".repeat(1 << 18));
                answer(shown(&service).await.0, 200, &big).await;
                let clock = stage.borrow().clock.clone();
                clock.sleep(SURFACE_S).await;
                phone.send(frame("second")).await.unwrap();
                assert!(clock.timeout(SURFACE_S, service.accept()).await.is_err(), "asked anew before the page had it");
                while !heard(&mut page).await.unwrap().contains("surface") {}
                assert!(shown(&service).await.1.ends_with("second jpeg"));
            })
            .await;
    }
}
