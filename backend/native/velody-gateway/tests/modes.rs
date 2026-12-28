//! What a phone and the workstation hear of the modes while no Haru is set, and of the operator's line.

#![expect(clippy::expect_used, reason = "a test fails by panicking, also in its helpers")]

use std::cell::RefCell;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use futures_util::StreamExt as _;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream, duplex};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::LocalSet;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role as Side;
use velody_gateway::config::Config;
use velody_gateway::deps::Deps;
use velody_gateway::gateway::{Core, Gateway};
use velody_gateway::passed::Opening;
use velody_gateway::phone::{Mode, Phone, PhoneRef, Question, Words};
use velody_gateway::promise::Promise;
use velody_gateway::{haru, line, server};
use velody_logic::memory::Role;
use velody_logic::sys;
use velody_out::net::{SecretString, WsMessage, WsReq, ws_connect};
use velody_serve::socket::{self, Limits};
use velody_serve::{Cancel, Chance, Clock, Ids};
use velody_store::memory::Memory;

fn core(change: impl FnOnce(&mut Config), deps: Deps) -> Rc<Core> {
    let mut config = Config::read().expect("a configuration");
    config.haru = false;
    change(&mut config);
    Core::new(config, Clock::system(), Ids::Random, Chance::Random, deps).expect("a core")
}

type Peer = WebSocketStream<DuplexStream>;

/// A phone with a line of its own, and the other end of it.
async fn connected(core: Rc<Core>) -> (PhoneRef, Peer) {
    let (ours, theirs) = duplex(1 << 16);
    let (socket, _incoming) = socket::open(ours, Limits::new(1 << 16), Clock::system(), &Cancel::new()).await;
    let state = line::State { socket, aecho_declared: false };
    let phone = Rc::new(RefCell::new(Phone::new(core, "0123456789ab".to_owned(), state, &Cancel::new())));
    (phone, WebSocketStream::from_raw_socket(theirs, Side::Client, None).await)
}

async fn heard(peer: &mut Peer) -> Value {
    let message = peer.next().await.expect("a message").expect("a whole one");
    serde_json::from_str(message.to_text().expect("text")).expect("JSON")
}

fn said_state(state: &str) -> Value {
    json!({"type": "state", "state": state})
}

#[tokio::test(flavor = "current_thread")]
async fn without_a_voice_what_she_must_report_is_shown_and_kept() {
    LocalSet::new()
        .run_until(async {
            let (phone, mut peer) = connected(core(|_| {}, Deps::default())).await;
            phone.borrow_mut().mode = Mode::Continuous;
            let opening = Opening { report: Some("내일은 비가 와요.".to_owned()), ..Opening::default() };
            haru::open_haru(&phone, opening).await.expect("opens");
            assert_eq!(heard(&mut peer).await, json!({"type": "assistant_text", "delta": "내일은 비가 와요. "}));
            assert_eq!(heard(&mut peer).await, said_state("listening"));
            let kept = phone.borrow().transcript.last().map(|line| (line.role.as_str(), line.text()));
            assert_eq!(kept, Some(("assistant", "내일은 비가 와요.".to_owned())));
            assert!(matches!(phone.borrow().transcript.last().map(|line| &line.words), Some(Words::Plain(_))));
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_conversation_held_for_work_stays_held_while_a_question_waits() {
    LocalSet::new()
        .run_until(async {
            let (phone, mut peer) = connected(core(|_| {}, Deps::default())).await;
            phone.borrow_mut().mode = Mode::Continuous;
            phone.borrow_mut().busy_actions = 1;
            haru::hold_haru(&phone).await.expect("holds");
            assert_eq!(heard(&mut peer).await, said_state("thinking"));
            // another action is still at work: nothing is given back
            haru::release_haru(&phone, true).await.expect("releases");
            assert!(phone.borrow().held && phone.borrow().modes.holding);
            phone.borrow_mut().busy_actions = 0;
            let question = Question {
                id: "q".to_owned(),
                text: "켤까요?".to_owned(),
                buttons: Vec::new(),
                answered: Promise::default(),
                posted_at: 0.0,
                by_word: false,
            };
            phone.borrow_mut().question = Some(Rc::new(question));
            haru::release_haru(&phone, true).await.expect("releases");
            assert_eq!(heard(&mut peer).await, said_state("listening"), "the phone does not stay on thinking");
            assert!(phone.borrow().held, "and she stays muted for his answer");
            phone.borrow_mut().question = None;
            haru::release_haru(&phone, true).await.expect("releases");
            assert!(!phone.borrow().held && !phone.borrow().modes.holding);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_muted_conversation_is_shown_as_a_tap_and_stays_what_it_was() {
    LocalSet::new()
        .run_until(async {
            let (phone, mut peer) = connected(core(|_| {}, Deps::default())).await;
            phone.borrow_mut().mode = Mode::Continuous;
            haru::set_mode(&phone, Mode::Tap, "mute", None).await.expect("mutes");
            assert_eq!(heard(&mut peer).await, json!({"type": "mode", "mode": "tap", "reason": "mute"}));
            assert_eq!(phone.borrow().mode, Mode::Continuous);
            assert_eq!(phone.borrow().turn.held, Some(false), "nobody is heard any more");
        })
        .await;
}

/// A folder that goes with it.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("velody-gateway-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        Self(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

/// A model gateway that answers every request with `said`.
async fn model(said: String) -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("a port");
    let address = listener.local_addr().expect("its address");
    sys::local(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            read_request(&mut stream).await;
            let body = json!({"choices": [{"message": {"content": said}}]}).to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.expect("answers");
        }
    });
    address
}

/// The head of a request and as much body as it says it has.
async fn read_request(stream: &mut TcpStream) {
    let mut request = Vec::new();
    let mut part = [0; 4096];
    loop {
        let text = String::from_utf8_lossy(&request).to_lowercase();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head.lines().find_map(|line| line.strip_prefix("content-length:"));
            let length: usize = length.and_then(|length| length.trim().parse().ok()).unwrap_or(0);
            if body.len() >= length {
                return;
            }
        }
        let read = stream.read(&mut part).await.expect("a request");
        assert!(read > 0, "the request was cut off");
        request.extend_from_slice(part.get(..read).expect("what was read"));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn what_he_said_is_distilled_into_what_she_knows_of_him() {
    LocalSet::new()
        .run_until(async {
            let folder = Folder::new("distill");
            let memory = Arc::new(Memory::new(folder.0.join("memory.db")).expect("a memory"));
            memory.record(Role::User, "나는 녹차를 좋아해", "0123456789ab", "voice", 100.0).expect("records");
            let fact = json!({"facts": [{"key": "drink", "value": "녹차를 좋아한다", "kind": "preference", "confidence": 0.9}]});
            let address = model(fact.to_string()).await;
            let deps = Deps { memory: Some(Arc::clone(&memory)), ..Deps::default() };
            let change = |config: &mut Config| {
                config.models_url = format!("http://{address}/v1");
                config.models_file = folder.0.join("models.json");
            };
            let (phone, _peer) = connected(core(change, deps)).await;
            haru::distill(&phone).await.expect("distils");
            let known = memory.card_context(900, false).expect("a card");
            assert!(known.contains("녹차를 좋아한다"), "{known}");
            // nothing is left to read: nobody is asked, and it ends all the same
            haru::distill(&phone).await.expect("distils");
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn the_operator_is_told_what_is_wrong_and_junk_does_not_end_his_line() {
    LocalSet::new()
        .run_until(async {
            let gateway = Gateway::new(core(|_| {}, Deps::default()), SecretString::new("t0ken"), Vec::new());
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("a port");
            let port = listener.local_addr().expect("its address").port();
            sys::local(server::serve(gateway, listener));
            let url = format!("ws://127.0.0.1:{port}/v1/operator?token=t0ken");
            let request = WsReq {
                url: SecretString::new(&url),
                open_timeout_s: 5.0,
                ping_interval_s: None,
                close_timeout_s: 5.0,
                max_size: None,
                use_proxy: false,
            };
            let mut operator = ws_connect(request).await.expect("the operator's line");
            for junk in [WsMessage::Text("{\"type\": ".to_owned()), WsMessage::Binary(vec![0xff, 0x00, 0x7b])] {
                operator.send(junk).await.expect("sends");
            }
            let inject = json!({"type": "inject", "text": "불 켜 줘"}).to_string();
            operator.send(WsMessage::Text(inject)).await.expect("sends");
            let reply = operator.recv().await.expect("a reply").expect("not closed");
            let WsMessage::Text(reply) = reply else { panic!("a text was expected") };
            assert_eq!(reply, r#"{"ok": false, "error": "no phone session"}"#);
            // what is no object ends the line, as `data.get` did
            operator.send(WsMessage::Text("[1]".to_owned())).await.expect("sends");
            assert!(!matches!(operator.recv().await, Ok(Some(_))), "the line is closed");
        })
        .await;
}
