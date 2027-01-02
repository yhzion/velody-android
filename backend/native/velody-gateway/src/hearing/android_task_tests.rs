//! Synthetic microphone handovers through the real caller. A counting action port stands in front of all legacy
//! planning. Ping is a barrier on the same in-memory socket, so a missing draft cannot hide an extra one.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use futures_util::StreamExt as _;
use serde_json::{Value, json};
use tokio::io::{DuplexStream, duplex};
use tokio::task::LocalSet;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role as Side;
use velody_serve::socket::{self, Incoming, Limits};
use velody_serve::{Cancel, Chance, Clock, Ids};

use crate::answer::Turn;
use crate::config::Config;
use crate::deps::Deps;
use crate::gateway::Core;
use crate::handover::{Handed, Sentence};
use crate::phone::{Mode, Phone, PhoneRef, Question};
use crate::promise::Promise;
use crate::speech::{Audience, Guests};
use crate::{line, side_talk};

mod lookup;
mod readback;

const LOOKUP: &str = "벨로디야, 다른 휴대전화인 별빛에서 내일 회의 메일 찾아 줘.";
const MANUAL: &str = "0123456789abcdef0123456789abcdef";

struct Rig {
    core: Rc<Core>,
    planned: Rc<RefCell<Vec<String>>>,
}

impl Rig {
    fn new() -> Self {
        Self::with(Deps::default())
    }

    fn with(deps: Deps) -> Self {
        let planned = Rc::new(RefCell::new(Vec::new()));
        let calls = Rc::clone(&planned);
        let deps = Deps {
            on_user_text: Some(Rc::new(move |_, text| {
                calls.borrow_mut().push(text);
                Box::pin(async { Ok(()) })
            })),
            for_her: deps.for_her.or_else(|| Some(Rc::new(|_, _, _, _| Box::pin(async { Ok(true) })))),
            ..deps
        };
        let core = Core::new(Config::read().unwrap(), Clock::system(), Ids::Random, Chance::First, deps).unwrap();
        Self { core, planned }
    }

    async fn connect(&self, id: &str) -> Client {
        let (near, far) = duplex(1 << 16);
        // The deadline cases advance nearly 50 seconds without a WebSocket control reader.
        let limits = Limits { ping_every: 60.0, ..Limits::new(1 << 16) };
        let (socket, incoming) = socket::open(near, limits, self.core.clock.clone(), &Cancel::new()).await;
        let state = line::State { socket, aecho_declared: false };
        let phone = Rc::new(RefCell::new(Phone::new(Rc::clone(&self.core), id.to_owned(), state, &Cancel::new())));
        let peer = WebSocketStream::from_raw_socket(far, Side::Client, None).await;
        Client { phone, peer, _incoming: incoming }
    }

    async fn open(&self, device: &str, capability: Option<Value>) -> Client {
        let client = self.connect(device).await;
        let mut hello =
            json!({"type":"hello", "device":device, "app_version":"test", "wake":false, "aecho":true, "mode":"idle", "location":null});
        if let Some(value) = capability {
            hello["android_tasks"] = value;
        }
        client.control(&hello).await;
        client.phone.borrow_mut().mode = Mode::Tap;
        side_talk::begins(&client.phone, "orb_press");
        client
    }
}

struct Client {
    phone: PhoneRef,
    peer: WebSocketStream<DuplexStream>,
    _incoming: Incoming,
}

impl Client {
    async fn control(&self, data: &Value) {
        line::on_control(&self.phone, &data.to_string()).await.unwrap();
    }

    async fn report(&self, id: &str, state: &str) {
        self.control(&json!({"type":"android_task_state", "id":id, "state":state})).await;
    }

    async fn messages(&mut self) -> Vec<Value> {
        self.control(&json!({"type":"ping", "t":7})).await;
        let mut messages = Vec::new();
        loop {
            let next = tokio::time::timeout(Duration::from_secs(2), self.peer.next()).await.unwrap().unwrap().unwrap();
            let value: Value = serde_json::from_str(next.to_text().unwrap()).unwrap();
            if value == json!({"type":"pong", "t":7}) {
                return messages;
            }
            messages.push(value);
        }
    }

    fn begin(&self, words: &str, over: bool) -> Rc<Handed> {
        side_talk::begins(&self.phone, "orb_press");
        self.hear(words, over)
    }

    fn hear(&self, words: &str, over: bool) -> Rc<Handed> {
        let began = self.phone.borrow().core.clock.mono();
        side_talk::hears(&self.phone, words, began);
        let handed = Handed::new(words.to_owned(), began, over, &Sentence::default());
        let current = Rc::clone(&handed);
        drop(crate::phone::spawn(&self.phone, "test hearing", |phone| async move { super::handle(&phone, &current, None).await }));
        handed
    }

    async fn say(&self, words: &str) {
        let handed = self.begin(words, false);
        handed.settle();
        tokio::task::yield_now().await;
        handed.gone().await;
        // `act` is a separate task of the request, even for the positive legacy control.
        handed.gone().await;
    }

    async fn start(&mut self, text: &str) -> String {
        self.say(text).await;
        let messages = self.messages().await;
        let id = messages.first().and_then(|frame| frame["id"].as_str()).unwrap();
        assert!(!id.is_empty() && id.len() <= 64 && id.is_ascii());
        assert_eq!(messages, [json!({"type":"android_task", "action":"start", "id":id, "text":text})]);
        id.to_owned()
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_named_destination_is_not_a_gateway_route_and_a_revision_is_not_another_start() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut caller = rig.open("origin", Some(json!(true))).await;
            let mut other = rig.open("별빛", Some(json!(true))).await;
            let id = caller.start(LOOKUP).await;
            other.report(&id, "active").await;
            other.report(&id, "verified").await;
            assert!(other.messages().await.is_empty());
            caller.report(&id, "verified").await; // not active yet.
            caller.report("wrong", "active").await;
            caller.report(&id, "active").await;
            caller.report("wrong", "cancelled").await;
            caller.report(MANUAL, "active").await;
            assert!(caller.messages().await.is_empty());
            for (words, action) in [("아니, 모레로 바꿔 줘", "guide"), ("오후 세 시 말고 네 시로", "guide"), ("취소해 주세요", "cancel")]
            {
                caller.say(words).await;
                assert_eq!(caller.messages().await, [json!({"type":"android_task", "id":id, "action":action, "text":words})]);
            }
            caller.report(&id, "cancelled").await;
            caller.report(&id, "verified").await;
            caller.report(&id, "active").await;
            caller.report(&id, "reply").await;
            assert_eq!(caller.messages().await, [json!({"type":"assistant_text", "delta":"휴대폰 작업이 취소됐어요."})]);
            assert!(rig.planned.borrow().is_empty());
            assert!(caller.phone.borrow().transcript.is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_manual_confirmation_crossing_a_draft_keeps_its_own_cancel_and_terminal() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut caller = rig.open("origin", Some(json!(true))).await;
            let mut other = rig.open("second", Some(json!(true))).await;
            let unrelated = other.start(LOOKUP).await;
            let draft = caller.start(LOOKUP).await;
            caller.report(&unrelated, "active").await;
            caller.report(MANUAL, "active").await;
            caller.report(&draft, "declined").await;
            caller.report(&draft, "verified").await;
            caller.say("그 작업 취소해 줘").await;
            assert_eq!(
                caller.messages().await,
                [json!({"type":"android_task", "id":MANUAL, "action":"cancel", "text":"그 작업 취소해 줘"})]
            );
            caller.report(MANUAL, "cancelled").await;
            assert_eq!(caller.messages().await, [json!({"type":"assistant_text", "delta":"휴대폰 작업이 취소됐어요."})]);
            assert_ne!(caller.start(LOOKUP).await, draft);
            assert!(rig.planned.borrow().is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_pending_draft_is_not_replaced_and_a_dropped_line_cannot_finish_it() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut caller = rig.open("caller", Some(json!(true))).await;
            let id = caller.start(LOOKUP).await;
            caller.say("내 폰에서 다시 읽어 줘").await;
            assert_eq!(
                caller.messages().await,
                [json!({"type":"assistant_text", "delta":"먼저 휴대폰에서 대기 중인 요청을 확인하거나 닫아 주세요."})]
            );
            caller.report(&id, "active").await;
            assert!(crate::android_tasks::request(&caller.phone.borrow(), "대화 종료").is_none());
            assert!(crate::android_tasks::request(&caller.phone.borrow(), "그만").is_none());
            let pending = caller.begin("내일 말고 다음 주로 바꿔 줘", false);
            tokio::task::yield_now().await;
            caller.phone.borrow_mut().closed = true;
            pending.settle();
            pending.gone().await;
            caller.report(&id, "verified").await;
            assert!(caller.messages().await.is_empty());
            assert!(rig.planned.borrow().is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn only_complete_directed_requests_bypass_the_planner() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut caller = rig.open("caller", Some(json!(true))).await;
            for partial in ["내일 일정 알려줘", "이 폰에서 메일 찾아 줘"] {
                let unfinished = caller.begin(partial, false);
                for _ in 0..4 {
                    tokio::task::yield_now().await;
                }
                super::take_back(&caller.phone, &unfinished);
                unfinished.gone().await;
            }
            assert!(!caller.messages().await.iter().any(|m| m["type"] == "android_task"));
            for words in [
                "커넥터 쓰지 말고 휴대폰 앱에서 내일 일정 확인해 줘",
                "캘린더 앱에 Café  Bleu 모임을 비공개 일정으로 추가해 줘",
                "보조 기기에서 그 모임을 다음 주 금요일로 옮겨 줘",
                "내 폰으로 오늘 온 메일 읽어 줄래?",
            ] {
                let id = caller.start(words).await;
                caller.report(&id, "declined").await;
                assert_eq!(caller.messages().await, [json!({"type":"assistant_text", "delta":"휴대폰 작업이 승인되지 않았어요."})]);
            }
            assert!(rig.planned.borrow().is_empty());
            let ordinary = ["내일 일정 알려줘", "이어폰으로 노래 틀어 줘", "어떤 휴대폰이 좋아", "서울 날씨 알려줘"];
            for words in ordinary {
                caller.say(words).await;
            }
            assert_eq!(rig.planned.borrow().as_slice(), ordinary);
        })
        .await;
}

/// Words that cannot become a task of the phone are answered while he may still go on, as before there were such tasks.
#[tokio::test(flavor = "current_thread")]
async fn only_what_the_phone_could_be_asked_for_waits_for_the_end_of_the_sentence() {
    LocalSet::new()
        .run_until(async {
            let begun = async |rig: &Rig, caller: &Client, words: &str| {
                let unfinished = caller.begin(words, false);
                for _ in 0..8 {
                    tokio::task::yield_now().await;
                }
                let begun = rig.planned.borrow().iter().any(|planned| planned == words);
                unfinished.settle();
                tokio::task::yield_now().await;
                unfinished.gone().await;
                unfinished.gone().await;
                assert_eq!(rig.planned.borrow().iter().filter(|planned| *planned == words).count(), 1, "{words}");
                begun
            };
            let rig = Rig::new();
            let mut caller = rig.open("able", Some(json!(true))).await;
            for words in ["서울 날씨 알려줘", "이어폰으로 노래 틀어 줘", "우주는 왜 까매"] {
                assert!(begun(&rig, &caller, words).await, "nothing was begun while he could still go on");
            }
            for words in ["내일 일정 알려줘", "오늘 온 메일 읽어 줘", "세 시에 알람 맞춰 줘", "내일 회의 몇 시야"]
            {
                assert!(!begun(&rig, &caller, words).await, "{words}");
            }
            caller.report(MANUAL, "active").await; // what he says next may be for the task
            assert!(!begun(&rig, &caller, "부산 날씨 알려줘").await);
            assert!(!caller.messages().await.iter().any(|message| message["type"] == "android_task"));
            let old = rig.open("without", None).await;
            assert!(begun(&rig, &old, "모레 일정 알려줘").await, "there is no phone to ask");
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_button_that_is_left_to_him_is_told_apart_and_nothing_else_has_a_reason() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut caller = rig.open("caller", Some(json!(true))).await;
            caller.report(MANUAL, "active").await;
            for (state, reason) in
                [("reply", json!("press")), ("verified", json!("press")), ("blocked", json!("other")), ("blocked", json!(null))]
            {
                caller.control(&json!({"type":"android_task_state", "id":MANUAL, "state":state, "reason":reason})).await;
            }
            caller.report(MANUAL, "press").await;
            assert!(caller.messages().await.is_empty());
            caller.control(&json!({"type":"android_task_state", "id":MANUAL, "state":"blocked", "reason":"press"})).await;
            let left = "휴대폰에 직접 누르실 버튼만 남았어요. 화면을 확인하고, 맞으면 눌러 주세요.";
            assert_eq!(
                caller.messages().await,
                [json!({"type":"assistant_text", "delta":left})],
                "he is not told that a button is left to him"
            );
            caller.report("0123456789abcdef0123456789abcde0", "active").await;
            caller.report("0123456789abcdef0123456789abcde0", "blocked").await;
            assert_eq!(caller.messages().await, [json!({"type":"assistant_text", "delta":"휴대폰에서 작업을 진행할 수 없었어요."})]);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn no_fallback_for_missing_capability_guests_sound_buttons_injection_or_busy_turns() {
    LocalSet::new().run_until(async {
        let rig = Rig::new();
        for capability in [None, Some(json!("true")), Some(json!(false))] {
            let mut old = rig.open("old", capability).await;
            old.report(MANUAL, "active").await;
            old.report(MANUAL, "verified").await;
            old.say(LOOKUP).await;
            assert_eq!(old.messages().await, [json!({"type":"assistant_text", "delta":"지금은 이 연결에서 휴대폰 작업을 요청할 수 없어요. 다른 방법으로 실행하지 않았어요."})]);
        }
        let mut caller = rig.open("test", Some(json!(true))).await;
        caller.control(&json!({"type":"say", "text":LOOKUP})).await;
        super::unheard(&caller.phone, LOOKUP, false).await.unwrap();
        let sound = caller.begin(LOOKUP, true);
        sound.settle();
        tokio::task::yield_now().await;
        sound.gone().await;
        let context = Rc::clone(&caller.phone.borrow().context);
        let guests = Guests { audience: Audience::default(), began: 0.0, until: f64::INFINITY, line: None };
        context.borrow_mut().guests = Some(Rc::new(RefCell::new(guests)));
        caller.say(LOOKUP).await;
        context.borrow_mut().guests = None;
        assert!(caller.messages().await.is_empty());
        let question = Rc::new(Question {
            id: "q".to_owned(), text: "기존 질문".to_owned(), buttons: Vec::new(),
            answered: Promise::default(), posted_at: 0.0, by_word: true,
        });
        caller.phone.borrow_mut().question = Some(Rc::clone(&question));
        caller.say(LOOKUP).await;
        assert!(caller.phone.borrow().question.as_ref().is_some_and(|q| Rc::ptr_eq(q, &question)));
        caller.phone.borrow_mut().question = None;
        context.borrow_mut().working.push(Rc::new(RefCell::new(Turn::default())));
        caller.say(LOOKUP).await;
        context.borrow_mut().working.clear();
        for words in ["이 폰에서 그거 해 줘", "폰에서 메일 읽지 말아 줘", "폰에서 인증번호를 찾아 줘", "폰에서 adb shell 실행해 줘"] {
            caller.say(words).await;
        }
        assert!(caller.messages().await.iter().all(|m| m["type"] == "assistant_text"));
        caller.start(LOOKUP).await;
        assert!(rig.planned.borrow().is_empty());
    }).await;
}

#[tokio::test(flavor = "current_thread")]
async fn strict_status_frames_do_not_cross_reconnects_or_become_commands() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut first = rig.open("same", Some(json!(true))).await;
            first.report(MANUAL, "active").await;
            for key in ["text", "findings", "endpoint", "pin", "token", "rev"] {
                let mut frame = json!({"type":"android_task_state", "id":MANUAL, "state":"reply"});
                frame[key] = json!(LOOKUP);
                first.control(&frame).await;
            }
            let duplicate = format!(r#"{{"type":"android_task_state","id":"{MANUAL}","state":"blocked","state":"reply"}}"#);
            line::on_control(&first.phone, &duplicate).await.unwrap();
            first.say("그 작업 취소해 줘").await;
            assert_eq!(
                first.messages().await,
                [json!({"type":"android_task", "id":MANUAL, "action":"cancel", "text":"그 작업 취소해 줘"})]
            );
            let mut next = rig.open("same", Some(json!(true))).await;
            first.report(MANUAL, "verified").await;
            next.report(MANUAL, "active").await;
            next.report(MANUAL, "verified").await;
            for invalid in ["", "비밀", "with space", &"x".repeat(65)] {
                next.report(invalid, "active").await;
                next.report(invalid, "verified").await;
            }
            next.report("voice_1-a:42!", "active").await;
            next.report("voice_1-a:42!", "reply").await;
            assert!(first.messages().await.is_empty());
            assert_eq!(
                next.messages().await,
                [json!({"type":"assistant_text", "delta":"휴대폰에 답이 도착했어요. 화면에서 확인해 주세요."})]
            );
            assert!(rig.planned.borrow().is_empty());
            assert!(next.phone.borrow().transcript.is_empty());
        })
        .await;
}

use crate::android_tasks::{ToolMode, ToolPhase};

fn tool_hello(device: &str, tools: Option<Value>, legacy: Option<Value>) -> Value {
    let mut hello =
        json!({"type":"hello", "device":device, "app_version":"test", "wake":false, "aecho":true, "mode":"idle", "location":null});
    if let Some(value) = legacy {
        hello["android_tasks"] = value;
    }
    if let Some(value) = tools {
        hello["android_tools"] = value;
    }
    hello
}

async fn open_tools(rig: &Rig, device: &str, tools: Option<Value>, legacy: Option<Value>) -> Client {
    let client = rig.connect(device).await;
    client.control(&tool_hello(device, tools, legacy)).await;
    client.phone.borrow_mut().mode = Mode::Tap;
    client
}

async fn tool_offer(client: &Client, id: &str, nonce: &str, mode: crate::android_tasks::ToolMode) -> bool {
    crate::android_tasks::offer(&client.phone, id, nonce, mode).await.unwrap()
}

async fn drain(client: &mut Client, observed: &mut Vec<Value>) {
    observed.extend(client.messages().await);
}

fn mode_wire(mode: ToolMode) -> &'static str {
    match mode {
        ToolMode::Read => "read",
        ToolMode::Write => "write",
    }
}

#[tokio::test(flavor = "current_thread")]
async fn phone_decision_requires_first_identified_mutual_hello() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut enabled = open_tools(&rig, "enabled", Some(json!(true)), None).await;
            assert!(tool_offer(&enabled, "D", "N", crate::android_tasks::ToolMode::Write).await);
            assert_eq!(enabled.messages().await, [json!({"type":"phone_offer", "id":"D", "nonce":"N", "authorization":"write"})]);

            for tools in [None, Some(json!(false)), Some(json!("true")), Some(json!(1))] {
                let rig = Rig::new();
                let mut old = open_tools(&rig, "old", tools, None).await;
                assert!(!tool_offer(&old, "D", "N", crate::android_tasks::ToolMode::Write).await);
                assert!(old.messages().await.is_empty());
            }
            let rig = Rig::new();
            let mut anonymous = open_tools(&rig, "", Some(json!(true)), None).await;
            assert!(!tool_offer(&anonymous, "D", "N", crate::android_tasks::ToolMode::Write).await);
            assert!(anonymous.messages().await.is_empty());

            let rig = Rig::new();
            let mut late = open_tools(&rig, "late", None, None).await;
            late.control(&tool_hello("late", Some(json!(true)), None)).await;
            assert!(!tool_offer(&late, "D", "N", crate::android_tasks::ToolMode::Write).await);
            assert!(late.messages().await.is_empty());

            let rig = Rig::new();
            let mut old = open_tools(&rig, "legacy", Some(json!(false)), Some(json!(true))).await;
            assert!(!tool_offer(&old, "D", "N", crate::android_tasks::ToolMode::Write).await);
            old.report(MANUAL, "active").await;
            old.report(MANUAL, "verified").await;
            assert_eq!(old.messages().await, [json!({"type":"assistant_text", "delta":"휴대폰에서 작업 완료를 확인했어요."})]);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn phone_decision_rejects_replay_mismatch_and_injection() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut client = open_tools(&rig, "tools", Some(json!(true)), None).await;
            let mut observed = Vec::new();
            assert!(tool_offer(&client, "D", "N", ToolMode::Write).await);
            drain(&mut client, &mut observed).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));

            for raw in [
                r#"{"type":"phone_ready","id":"D","nonce":"N","authorization":"write","intent":"x"}"#,
                r#"{"type":"phone_ready","id":"D","id":"E","nonce":"N","authorization":"write"}"#,
                r#"{"type":"phone_ready","id":"D","nonce":"N","authorization":"read"}"#,
                r#"{"type":"phone_ready","id":"D","nonce":"N","authorization":1}"#,
                r#"{"type":"phone_ready","id":"D","nonce":"N","authorization":{"write":true}}"#,
                r#"{"type":"phone_ready","id":"D","nonce":"N","authorization":{"write":null}}"#,
            ] {
                line::on_control(&client.phone, raw).await.unwrap();
                assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)), "{raw}");
            }
            client.control(&json!({"type":"phone_approval", "id":"D", "nonce":"N", "authorization":"approved"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            client.control(&json!({"type":"phone_approval", "id":"D", "nonce":"N", "authorization":"declined"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));

            client.control(&json!({"type":"phone_ready", "id":"D", "nonce":"X", "authorization":"write"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            client.control(&json!({"type":"phone_completion", "id":"D", "nonce":"N", "result":"verified"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));

            client.control(&json!({"type":"phone_ready", "id":"D", "nonce":"N", "authorization":"write"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(ToolMode::Write)));
            client.control(&json!({"type":"phone_completion", "id":"D", "nonce":"N", "result":"verified"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(ToolMode::Write)));
            client.control(&json!({"type":"phone_approval", "id":"X", "nonce":"N", "authorization":"approved"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(ToolMode::Write)));
            client.control(&json!({"type":"phone_approval", "id":"D", "nonce":"N", "authorization":{"approved":true}})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(ToolMode::Write)));
            client.control(&json!({"type":"phone_approval", "id":"D", "nonce":"N", "authorization":{"approved":null}})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(ToolMode::Write)));

            client.control(&json!({"type":"phone_approval", "id":"D", "nonce":"N", "authorization":"approved"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Approved));
            client.control(&json!({"type":"phone_approval", "id":"D", "nonce":"N", "authorization":"approved"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Approved));
            client.control(&json!({"type":"phone_approval", "id":"D", "nonce":"N", "authorization":"revoked"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Approved));

            client.control(&json!({"type":"phone_completion", "id":"D", "nonce":"N", "result":{"verified":true}})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Approved));
            client.control(&json!({"type":"phone_completion", "id":"D", "nonce":"N", "result":{"verified":null}})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Approved));

            client.control(&json!({"type":"phone_completion", "id":"D", "nonce":"N", "result":"verified"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), None);
            client.control(&json!({"type":"phone_completion", "id":"D", "nonce":"N", "result":"verified"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), None);

            assert!(!tool_offer(&client, "D", "N", ToolMode::Write).await);
            assert!(!tool_offer(&client, "D", "N2", ToolMode::Write).await);
            assert!(!tool_offer(&client, "D2", "N", ToolMode::Write).await);
            assert!(tool_offer(&client, "D2", "N2", ToolMode::Write).await);
            drain(&mut client, &mut observed).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            client.control(&json!({"type":"phone_approval", "id":"D2", "nonce":"N2", "authorization":"revoked"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), None);
            client.control(&json!({"type":"phone_ready", "id":"D2", "nonce":"N2", "authorization":"write"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), None);

            assert!(tool_offer(&client, "R", "M", ToolMode::Read).await);
            drain(&mut client, &mut observed).await;
            client.control(&json!({"type":"phone_approval", "id":"R", "nonce":"M", "authorization":"approved"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Read)));
            client.control(&json!({"type":"phone_ready", "id":"R", "nonce":"M", "authorization":"read"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(ToolMode::Read)));
            client.control(&json!({"type":"phone_approval", "id":"R", "nonce":"M", "authorization":"approved"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(ToolMode::Read)));
            client.control(&json!({"type":"phone_approval", "id":"R", "nonce":"M", "authorization":"declined"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(ToolMode::Read)));

            client.control(&json!({"type":"phone_completion", "id":"R", "nonce":"M", "result":"unverified"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), None);

            assert!(tool_offer(&client, "D3", "N3", ToolMode::Write).await);
            drain(&mut client, &mut observed).await;
            client.control(&json!({"type":"phone_ready", "id":"D3", "nonce":"N3", "authorization":"write"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(ToolMode::Write)));
            client.control(&json!({"type":"phone_approval", "id":"D3", "nonce":"N3", "authorization":"declined"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), None);
            client.control(&json!({"type":"phone_completion", "id":"D3", "nonce":"N3", "result":"verified"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), None);

            assert!(tool_offer(&client, "D4", "N4", ToolMode::Write).await);
            drain(&mut client, &mut observed).await;
            drain(&mut client, &mut observed).await;
            assert_eq!(
                observed,
                [
                    json!({"type":"phone_offer", "id":"D", "nonce":"N", "authorization":"write"}),
                    json!({"type":"phone_offer", "id":"D2", "nonce":"N2", "authorization":"write"}),
                    json!({"type":"phone_offer", "id":"R", "nonce":"M", "authorization":"read"}),
                    json!({"type":"phone_offer", "id":"D3", "nonce":"N3", "authorization":"write"}),
                    json!({"type":"phone_offer", "id":"D4", "nonce":"N4", "authorization":"write"}),
                ]
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn phone_decision_revokes_in_offered_and_ready_for_both_modes() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut client = open_tools(&rig, "tools", Some(json!(true)), None).await;
            let mut observed = Vec::new();
            for (index, mode) in [ToolMode::Read, ToolMode::Write].into_iter().enumerate() {
                for ready in [false, true] {
                    let id = format!("R{index}{}", if ready { "R" } else { "O" });
                    let nonce = format!("N{index}{}", if ready { "R" } else { "O" });
                    assert!(tool_offer(&client, &id, &nonce, mode).await);
                    drain(&mut client, &mut observed).await;
                    assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(mode)));
                    if ready {
                        client
                            .control(
                                &json!({"type":"phone_ready", "id":id.as_str(), "nonce":nonce.as_str(), "authorization":mode_wire(mode)}),
                            )
                            .await;
                        assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(mode)));
                    }
                    client
                        .control(&json!({"type":"phone_approval", "id":id.as_str(), "nonce":nonce.as_str(), "authorization":"revoked"}))
                        .await;
                    assert_eq!(crate::android_tasks::decision_phase(&client.phone), None);
                    client
                        .control(&json!({"type":"phone_completion", "id":id.as_str(), "nonce":nonce.as_str(), "result":"verified"}))
                        .await;
                    assert_eq!(crate::android_tasks::decision_phase(&client.phone), None);
                    assert!(client.messages().await.is_empty());
                }
            }
            assert_eq!(observed.len(), 4);
            assert!(observed.iter().all(|frame| frame["type"] == "phone_offer"));
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn phone_decision_expiry_allows_fresh_pair_without_response() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut client = open_tools(&rig, "offer", Some(json!(true)), None).await;
            let mut observed = Vec::new();
            assert!(tool_offer(&client, "D", "N", ToolMode::Write).await);
            drain(&mut client, &mut observed).await;
            tokio::time::advance(Duration::from_secs(119)).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            assert!(!tool_offer(&client, "F", "G", ToolMode::Write).await);
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            tokio::time::advance(Duration::from_secs(1)).await;
            assert!(tool_offer(&client, "F", "G", ToolMode::Write).await);
            drain(&mut client, &mut observed).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            client.control(&json!({"type":"phone_ready", "id":"D", "nonce":"N", "authorization":"write"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            client.control(&json!({"type":"phone_completion", "id":"D", "nonce":"N", "result":"verified"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            client.control(&json!({"type":"phone_ready", "id":"F", "nonce":"G", "authorization":"write"})).await;
            client.control(&json!({"type":"phone_approval", "id":"F", "nonce":"G", "authorization":"approved"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Approved));
            client.control(&json!({"type":"phone_completion", "id":"F", "nonce":"G", "result":"verified"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), None);
            assert!(tool_offer(&client, "H", "I", ToolMode::Write).await);
            drain(&mut client, &mut observed).await;
            assert_eq!(
                observed,
                [
                    json!({"type":"phone_offer", "id":"D", "nonce":"N", "authorization":"write"}),
                    json!({"type":"phone_offer", "id":"F", "nonce":"G", "authorization":"write"}),
                    json!({"type":"phone_offer", "id":"H", "nonce":"I", "authorization":"write"}),
                ]
            );

            let rig = Rig::new();
            let mut client = open_tools(&rig, "ready", Some(json!(true)), None).await;
            let mut observed = Vec::new();
            assert!(tool_offer(&client, "A", "B", ToolMode::Write).await);
            drain(&mut client, &mut observed).await;
            client.control(&json!({"type":"phone_ready", "id":"A", "nonce":"B", "authorization":"write"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(ToolMode::Write)));
            tokio::time::advance(Duration::from_secs(29)).await;
            assert!(!tool_offer(&client, "C", "D", ToolMode::Write).await);
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(ToolMode::Write)));
            tokio::time::advance(Duration::from_secs(1)).await;
            assert!(tool_offer(&client, "C", "D", ToolMode::Write).await);
            drain(&mut client, &mut observed).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            client.control(&json!({"type":"phone_approval", "id":"A", "nonce":"B", "authorization":"approved"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            assert_eq!(
                observed,
                [
                    json!({"type":"phone_offer", "id":"A", "nonce":"B", "authorization":"write"}),
                    json!({"type":"phone_offer", "id":"C", "nonce":"D", "authorization":"write"}),
                ]
            );

            let rig = Rig::new();
            let mut client = open_tools(&rig, "approved", Some(json!(true)), None).await;
            let mut observed = Vec::new();
            assert!(tool_offer(&client, "E", "F", ToolMode::Write).await);
            drain(&mut client, &mut observed).await;
            client.control(&json!({"type":"phone_ready", "id":"E", "nonce":"F", "authorization":"write"})).await;
            client.control(&json!({"type":"phone_approval", "id":"E", "nonce":"F", "authorization":"approved"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Approved));
            tokio::time::advance(Duration::from_secs(119)).await;
            assert!(!tool_offer(&client, "G", "H", ToolMode::Write).await);
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Approved));
            tokio::time::advance(Duration::from_secs(1)).await;
            assert!(tool_offer(&client, "G", "H", ToolMode::Write).await);
            drain(&mut client, &mut observed).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            client.control(&json!({"type":"phone_completion", "id":"E", "nonce":"F", "result":"verified"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            assert_eq!(
                observed,
                [
                    json!({"type":"phone_offer", "id":"E", "nonce":"F", "authorization":"write"}),
                    json!({"type":"phone_offer", "id":"G", "nonce":"H", "authorization":"write"}),
                ]
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn phone_decision_starts_only_from_a_negotiated_private_request_and_keeps_the_turn() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut client = open_tools(&rig, "owner", Some(json!(true)), Some(json!(true))).await;
            let request = json!({"type":"phone_request", "id":"local", "authorization":"read"});
            let mut old = open_tools(&rig, "old", None, Some(json!(true))).await;
            old.control(&request).await;
            assert!(old.messages().await.is_empty());
            for bad in [
                json!({"type":"phone_request","id":"local","authorization":"read","text":"private"}),
                json!({"type":"phone_request","id":"local","authorization":{"read":null}}),
                json!({"type":"phone_request","id":"local","authorization":"approved"}),
                json!({"type":"phone_request","id":"bad id","authorization":"write"}),
            ] {
                client.control(&bad).await;
            }
            client.phone.borrow_mut().clip_playing = true;
            client.control(&request).await;
            client.phone.borrow_mut().clip_playing = false;
            assert!(client.messages().await.is_empty());
            client.control(&request).await;
            let frames = client.messages().await;
            let [offer] = frames.as_slice() else { panic!("expected one opaque read offer") };
            let nonce = offer["nonce"].as_str().unwrap();
            assert!(!nonce.is_empty() && nonce != "local");
            assert_eq!(offer, &json!({"type":"phone_offer", "id":"local", "nonce":nonce, "authorization":"read"}));
            client.control(&json!({"type":"phone_ready", "id":"local", "nonce":nonce, "authorization":"read"})).await;
            let write = json!({"type":"phone_request", "id":"next", "authorization":"write"});
            tokio::time::advance(Duration::from_secs(119)).await;
            assert!(!super::exchange_over(&client.phone, rig.core.clock.mono()));
            client.control(&write).await;
            assert!(client.messages().await.is_empty());
            tokio::time::advance(Duration::from_secs(1)).await;
            client.control(&request).await;
            client.control(&write).await;
            let frames = client.messages().await;
            let [next] = frames.as_slice() else { panic!("expected only a fresh write offer") };
            assert_eq!(next["id"], "next");
            assert_ne!(next["nonce"], nonce);
            client.control(&json!({"type":"phone_completion","id":"local","nonce":nonce,"result":"verified"})).await;
            assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Write)));
            assert!(client.phone.borrow().transcript.is_empty());
            assert!(rig.planned.borrow().is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn released_private_hold_ends_only_after_completion_or_revocation() {
    LocalSet::new()
        .run_until(async {
            for mode in ["read", "write"] {
                let rig = Rig::new();
                let mut client = rig.connect("owner").await;
                client.control(&tool_hello("owner", Some(json!(true)), Some(json!(true)))).await;
                let hold = json!({"type":"set_mode","mode":"tap","reason":"orb_hold"});
                client.control(&hold).await;
                assert!(client.messages().await.contains(&json!({"type":"mode","mode":"tap","reason":"orb_hold"})));
                client.control(&json!({"type":"phone_request","id":"local","authorization":mode})).await;
                client.control(&json!({"type":"release"})).await;
                let frames = client.messages().await;
                let [offer] = frames.as_slice() else { panic!("missing private offer") };
                let nonce = &offer["nonce"];
                let ticker = crate::phone::spawn(&client.phone, "test ticker", super::ticker);
                tokio::task::yield_now().await;
                tokio::time::advance(Duration::from_secs(2)).await;
                tokio::task::yield_now().await;
                assert_eq!(client.phone.borrow().turn.held, Some(false));
                assert_eq!(client.phone.borrow().mode, Mode::Tap);
                assert!(client.messages().await.is_empty());
                if mode == "read" {
                    client.control(&json!({"type":"phone_ready","id":"local","nonce":nonce,"authorization":mode})).await;
                    client.control(&json!({"type":"phone_completion","id":"local","nonce":nonce,"result":"verified"})).await;
                } else {
                    client.control(&json!({"type":"phone_approval","id":"local","nonce":nonce,"authorization":"revoked"})).await;
                }
                tokio::time::advance(Duration::from_millis(500)).await;
                tokio::task::yield_now().await;
                assert!(client.messages().await.contains(&json!({"type":"mode","mode":"idle","reason":"turn_end"})));
                assert_eq!(client.phone.borrow().mode, Mode::Idle);
                assert!(rig.planned.borrow().is_empty());
                ticker.cancel();
                ticker.done().await;
            }
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn cancelled_tool_frames_never_reopen_or_block_a_new_hold() {
    LocalSet::new()
        .run_until(async {
            for reason in ["orb_tap_cancel", "mute", "orb_tap", "orb_unmute", "stop_phrase", "support"] {
                let rig = Rig::new();
                let mut client = rig.connect("owner").await;
                client.control(&tool_hello("owner", Some(json!(true)), None)).await;
                let hold = json!({"type":"set_mode","mode":"tap","reason":"orb_hold"});
                client.control(&hold).await;
                assert!(tool_offer(&client, "old", "first", ToolMode::Write).await);
                client.control(&json!({"type":"release"})).await;
                let ready = json!({"type":"phone_ready","id":"old","nonce":"first","authorization":"write"});
                let approved = json!({"type":"phone_approval","id":"old","nonce":"first","authorization":"approved"});
                if reason != "orb_tap_cancel" {
                    client.control(&ready).await;
                    client.control(&hold).await;
                    client.control(&json!({"type":"release"})).await;
                    assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Ready(ToolMode::Write)));
                    client.control(&approved).await;
                    assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Approved));
                }
                if reason == "support" {
                    crate::modes::goes_silent(&client.phone).await.unwrap();
                } else if reason == "stop_phrase" {
                    crate::modes::set_mode(&client.phone, Mode::Idle, reason).await.unwrap();
                } else {
                    let mode = match reason {
                        "orb_tap_cancel" => "idle",
                        "mute" => "tap",
                        _ => "continuous",
                    };
                    client.control(&json!({"type":"set_mode","mode":mode,"reason":reason})).await;
                }
                client.control(&ready).await;
                client.control(&approved).await;
                assert_eq!(crate::android_tasks::decision_phase(&client.phone), None, "stale decision after {reason}");
                client.control(&hold).await;
                client.messages().await;
                client.control(&json!({"type":"phone_request","id":"old","authorization":"read"})).await;
                client.control(&json!({"type":"phone_request","id":"new","authorization":"read"})).await;
                let frames = client.messages().await;
                let [next] = frames.as_slice() else { panic!("fresh offer blocked after {reason}") };
                assert_eq!(next["id"], "new");
                client.control(&ready).await;
                assert_eq!(crate::android_tasks::decision_phase(&client.phone), Some(ToolPhase::Offered(ToolMode::Read)));
            }
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn welcome_advertises_android_tools_as_top_level_boolean() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut client = rig.connect("owner").await;
            line::welcome(&client.phone).await.unwrap();
            let frames = client.messages().await;
            assert_eq!(frames.len(), 1);
            let welcome = &frames[0];
            assert_eq!(welcome["android_tools"], json!(true));
            assert_eq!(
                welcome["features"],
                json!(["wake", "stop_phrase", "stage", "music", "memory", "models", "question", "connectors", "android_task_press"])
            );
        })
        .await;
}
