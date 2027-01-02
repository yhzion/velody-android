//! Exercise the microphone handover and both actual line endpoints. No socket frame stands in for an
//! assertion about planner inputs, and all negative controls have a fresh positive control on the same rig.

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Arc;

use tokio_tungstenite::tungstenite::Message;
use velody_logic::audio::f32_to_pcm16;
use velody_logic::voice_gateway::sound::FRAME_SAMPLES;
use velody_store::memory::Memory;
use velody_store::support_store::Store;

use super::*;
use crate::hearing;
use crate::passed::StageHands;
use crate::stage_link::StageLink;
use crate::support::Support;

const BATTERY: &str = "배터리 몇 퍼센트야?";
const ALARM: &str = "내 폰에서 첫 번째 알람이 몇 시인지 알려 줘";
const FACT: &str = "private-canary 다음 예약 알람은 오전 7시 59분이에요.";

fn greeting(device: &str) -> Value {
    json!({"type":"hello", "device":device, "app_version":"999.999.999", "mode":"idle", "wake":true,
        "aecho":true, "location":null, "android_tasks":true, "android_lookups":true})
}

impl Rig {
    async fn negotiated(&self, device: &str) -> Client {
        let client = self.connect(device).await;
        client.control(&greeting(device)).await;
        client.phone.borrow_mut().mode = Mode::Tap;
        client
    }
}

fn offer_id(frames: &[Value], words: &str) -> String {
    let [offer] = frames else { panic!("expected exactly one offer for {words}: {frames:?}") };
    let id = offer["id"].as_str().unwrap();
    assert!((1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic()));
    assert_eq!(*offer, json!({"type":"android_lookup", "id":id, "text":words}));
    id.to_owned()
}

async fn settle(handed: &Handed) {
    handed.settle();
    tokio::task::yield_now().await;
    handed.gone().await;
    handed.gone().await;
}

impl Client {
    async fn offer(&mut self, words: &str) -> String {
        self.say(words).await;
        offer_id(&self.messages().await, words)
    }

    async fn finish(&self, id: &str) {
        self.control(&json!({"type":"android_lookup_done", "id":id})).await;
    }

    async fn speak(&self, id: &str) {
        self.control(&json!({"type":"android_lookup_done", "id":id, "speak":true})).await;
    }

    async fn answer(&self, id: &str, text: &str) {
        self.control(&json!({"type":"android_task_answer", "id":id, "text":text})).await;
    }

    async fn pending(&mut self, words: &str) -> Rc<Handed> {
        let held = self.begin(words, false);
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        assert!(held.line.borrow().is_some(), "did not enter the microphone handover: {words}");
        assert!(self.messages().await.is_empty(), "dispatched before settlement: {words}");
        held
    }

    async fn packet(&mut self) -> Message {
        tokio::time::timeout(Duration::from_secs(2), self.peer.next()).await.unwrap().unwrap().unwrap()
    }

    async fn reading(&mut self, id: &str) {
        let speaking = self.packet().await;
        assert_eq!(serde_json::from_str::<Value>(speaking.to_text().unwrap()).unwrap(), json!({"type":"state", "state":"speaking"}));
        let Message::Binary(audio) = self.packet().await else { panic!("missing private PCM") };
        assert_eq!(audio.as_ref(), f32_to_pcm16(&[0.25; FRAME_SAMPLES]).as_slice());
        for frame in [json!({"type":"state", "state":"listening"}), json!({"type":"android_task_speech_end", "id":id})] {
            assert_eq!(serde_json::from_str::<Value>(self.packet().await.to_text().unwrap()).unwrap(), frame);
        }
        assert!(self.messages().await.is_empty());
    }
}

fn caption(words: &str, seq: usize) -> Value {
    json!({"type":"user_text", "text":words, "final":true, "seq":seq})
}

#[tokio::test(flavor = "current_thread")]
async fn only_the_first_identified_greeting_with_both_literal_flags_allows_an_offer() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut enabled = rig.negotiated("enabled").await;
            let first = enabled.offer(BATTERY).await;
            let mut cases = Vec::new();
            for key in ["android_tasks", "android_lookups", "device"] {
                let mut absent = greeting("old");
                absent.as_object_mut().unwrap().remove(key);
                cases.push(absent);
                for bad in [Value::Null, json!(false), json!(1), json!(" \t")] {
                    let mut hello = greeting("old");
                    hello[key] = bad;
                    cases.push(hello);
                }
                if key != "device" {
                    let mut hello = greeting("old");
                    hello[key] = json!("true");
                    cases.push(hello);
                }
            }
            for hello in cases {
                let mut old = rig.connect("old").await;
                old.control(&hello).await;
                old.phone.borrow_mut().mode = Mode::Tap;
                for seq in 1..=2 {
                    old.say(BATTERY).await;
                    assert_eq!(old.messages().await, [caption(BATTERY, seq)], "{hello}");
                    assert_eq!(std::mem::take(&mut *rig.planned.borrow_mut()), [BATTERY]);
                    old.control(&greeting("old")).await;
                }
            }
            assert!(enabled.messages().await.is_empty());
            let mut replacement = rig.open("enabled", Some(json!(true))).await;
            enabled.speak(&first).await;
            replacement.speak(&first).await;
            replacement.say(BATTERY).await;
            assert_eq!(replacement.messages().await, [caption(BATTERY, 1)]);
            assert_eq!(rig.planned.borrow().as_slice(), [BATTERY]);
            // This was a reviewed task on legacy phones; the same text on a new phone is never a draft.
            replacement.start(ALARM).await;
            assert!(enabled.messages().await.is_empty());
            let mut fresh = rig.negotiated("enabled").await;
            assert_ne!(fresh.offer(ALARM).await, first);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn waits_for_the_whole_question_and_only_the_original_mic_gets_it() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut caller = rig.negotiated("caller").await;
            let mut other = rig.negotiated("별빛").await;
            for prefix in ["배터리", "충전", "내부 저장", "다음 알람", "내 폰에서 내일 첫 알람 몇 시야?"] {
                let held = caller.pending(prefix).await;
                hearing::take_back(&caller.phone, &held);
                held.gone().await;
                assert!(caller.messages().await.is_empty());
            }
            let mut ids = HashSet::new();
            for words in [
                "벨로디야, 오늘 첫 알람 몇 시야?",
                "내일 알람 있어?",
                "시계의 첫 번째 알람 시각",
                ALARM,
                "내일 첫 알람이 몇 시인지 알려 줘",
                "다음 알람 언제야?",
                BATTERY,
                "충전 중이야?",
                "내부 저장 공간 얼마나 남았어?",
                "내장 저장 공간 얼마나 남았어?",
                "다른 폰 배터리 알려 줘",
                "배터리 알려 줘, 다른 폰 거",
                "배터리 알려 줘, 여기 말고 다른 폰에서",
                "시계 앱 알람 목록 보여 줘",
                "삼성 시계 앱에 등록된 두 번째 알람 시각 알려 줘",
                "별빛 폰에서 꺼져 있는 알람도 보여 줘",
                "내 폰 배터리 상태는 어때?",
                "시계 앱에 설정해 둔 알람이 언제야?",
                "충전 상태가 어떻게 돼?",
                "내 폰에서 배송 조회해 줘",
                "은행 앱에서 잔액 확인해 줘",
                "카톡에 안 읽은 메시지가 몇 개야?",
                "밧데리 몇 프로야?",
                "완충됐어?",
                "스토리지 얼마나 남았어?",
                "남은 용량 알려 줘",
                "거래 내역 조회해 줘",
                "내 폰으로 오늘 온 메일 읽어 줄래?",
                "휴대폰 앱에서 내일 일정 확인해 줘",
                "메일 앱에서 안 읽은 메일 몇 개야?",
                "커넥터로 카톡 잔액 조회해 줘",
                LOOKUP,
            ] {
                let held = caller.pending(words).await;
                settle(&held).await;
                let id = offer_id(&caller.messages().await, words);
                caller.finish(&id).await;
                assert!(ids.insert(id));
                assert!(caller.messages().await.is_empty() && other.messages().await.is_empty());
            }
            caller.phone.borrow_mut().mode = Mode::Idle;
            let words = "헤이 벨로디, 다음 알람 언제야?";
            caller.say(words).await;
            let frames = caller.messages().await;
            let [state, mode, offer] = frames.as_slice() else { panic!("wrong wake frames: {frames:?}") };
            assert_eq!(*state, json!({"type":"state", "state":"listening"}));
            assert_eq!(*mode, json!({"type":"mode", "mode":"continuous", "reason":"wake"}));
            let id = offer_id(std::slice::from_ref(offer), words);
            caller.finish(&id).await;
            assert!(ids.insert(id));
            assert!(caller.messages().await.is_empty() && other.messages().await.is_empty());
            assert!(rig.planned.borrow().is_empty() && caller.phone.borrow().transcript.is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn ordinary_routes_and_reviewed_changes_survive_without_a_read_becoming_a_guide() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut caller = rig.negotiated("caller").await;
            let mut old = rig.open("old", Some(json!(true))).await;
            let ordinary = [
                "서울 날씨 알려 줘",
                "웹에서 배터리 수명 검색해 줘",
                "근처 충전소까지 길 안내해 줘",
                "승인한 커넥터로 오늘 온 메일 읽어 줘",
                "내일 캘린더 일정 알려 줘",
                "배터리 오래 쓰는 법은?",
                "알람 어떻게 설정해?",
                "알람 몇 시로 맞출까?",
                "배터리 수명 어떻게 늘려?",
                "메일에서 배송 내역 찾아 줘",
            ];
            let captions: Vec<_> = ordinary.iter().enumerate().map(|(n, words)| caption(words, n.saturating_add(1))).collect();
            for line in [&mut old, &mut caller] {
                for words in ordinary {
                    let held = line.begin(words, false);
                    if words == "서울 날씨 알려 줘" {
                        for _ in 0..8 {
                            tokio::task::yield_now().await;
                        }
                        assert_eq!(rig.planned.borrow().as_slice(), [words], "weather waited for settlement");
                    }
                    settle(&held).await;
                }
                assert_eq!(std::mem::take(&mut *rig.planned.borrow_mut()), ordinary);
                assert_eq!(line.messages().await, captions);
            }
            for action in [
                "시계 앱 열어 줘",
                "은행 앱 열어 줘",
                "카톡 앱에서 메시지 보내 줘",
                "다른 폰에서 일곱 시에 알람 설정해 줘",
                "내 폰에서 알람 시간을 바꿔 줘",
                "내 폰에서 알람을 예약해 줘",
                "캘린더 앱에서 내일 모임을 추가해 줘",
            ] {
                let id = caller.start(action).await;
                caller.report(&id, "active").await;
                for read in [
                    ALARM,
                    "내일 알람 시간은?",
                    "시계 앱 알람 목록 보여 줘",
                    "배터리 알려 줘, 여기 말고 다른 폰에서",
                    "내 폰에서 배송 조회해 줘",
                    "은행 앱에서 잔액 확인해 줘",
                    "카톡에 안 읽은 메시지가 몇 개야?",
                ] {
                    caller.say(read).await;
                }
                for (words, kind) in [("내일 말고 모레로 바꿔 줘", "guide"), ("그 작업 취소해 줘", "cancel")] {
                    caller.say(words).await;
                    assert_eq!(caller.messages().await, [json!({"type":"android_task", "id":id, "action":kind, "text":words})]);
                }
                caller.report(&id, "cancelled").await;
                caller.report(&id, "verified").await;
                assert_eq!(caller.messages().await, [json!({"type":"assistant_text", "delta":"휴대폰 작업이 취소됐어요."})]);
            }
            assert!(old.messages().await.is_empty() && rig.planned.borrow().is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn neither_order_of_a_mixed_request_nor_an_unsafe_tail_can_escape() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut caller = rig.negotiated("origin").await;
            let mut other = rig.negotiated("second").await;
            let padding = "가".repeat(1400);
            for words in [
                "알람 몇 시야? 알려 주지 마",
                "충전 상태 확인하지 말아 줘",
                "내일 첫 알람 알려 줘, 아니 됐어",
                "완충됐어? 아니, 됐어요",
                "웹에서 adb shell",
                "배터리 오래 쓰는 법은? 알람 설정해 줘",
                "내 폰에서 배터리 확인하고 메일 보내 줘",
                "알람 맞춰 주고 배터리 알려 줘",
                "다음 알람 알려 주고 그걸 꺼 줘",
                "은행 앱에서 잔액 확인하고 돈 보내 줘",
                "카톡에 안 읽은 메시지가 몇 개야? 그리고 카톡 열어 줘",
                "카톡에 안 읽은 메시지가 몇 개야? 메일로 보내 줘",
                &format!("휴대폰에서 {padding} 배터리 몇 퍼센트야? 그리고 앱 열어 줘"),
                &format!("다른 폰에서 시계 앱 열고 {padding} 첫 알람이 몇 시인지 알려 줘"),
                &format!("{BATTERY} {padding} {padding} 메일로 보내 줘"),
                &format!("{BATTERY} {padding} {padding}"),
                "배터리 알려 줘 비밀번호 1234",
                "내일 알람 알려 줘 인증번호 5678",
                "배터리 알려 줘 PIN 1122",
                "배터리 알려 줘 sk-synthetic",
                "배터리 알려 줘 adb shell",
                "배터리 알려 줘 https://invalid.test",
                "충전 중이야?\u{1}",
            ] {
                caller.say(words).await;
                assert!(caller.messages().await.is_empty(), "{words}");
            }
            assert!(caller.phone.borrow().transcript.is_empty() && other.messages().await.is_empty() && rig.planned.borrow().is_empty());
            caller.offer(BATTERY).await;
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn only_an_original_private_address_counts_even_with_a_task_or_a_recent_wake() {
    LocalSet::new()
        .run_until(async {
            let ears = Rc::new(Cell::new(0_usize));
            let calls = Rc::clone(&ears);
            let rig = Rig::with(Deps {
                for_her: Some(Rc::new(move |_, _, _, _| {
                    calls.set(calls.get().saturating_add(1));
                    Box::pin(async { Ok(false) })
                })),
                ..Deps::default()
            });
            let mut caller = rig.negotiated("caller").await;
            let mut other = rig.negotiated("other").await;
            caller.phone.borrow_mut().mode = Mode::Continuous;
            settle(&caller.hear("배터리", false)).await;
            assert!(caller.messages().await.is_empty());
            assert_eq!(ears.get(), 1, "the side-talk veto was never asked");
            // Isolate the veto from the address check: the first part was declined before a trailing wake.
            side_talk::hears(&caller.phone, "배터리", rig.core.clock.mono());
            tokio::task::yield_now().await;
            assert!(caller.phone.borrow().side.speaking.as_ref().is_some_and(|words| words.denied));
            settle(&caller.hear("배터리 몇 퍼센트야, 벨로디야?", false)).await;
            assert!(caller.messages().await.is_empty());
            let id = caller.offer("벨로디야, 충전 중이야?").await;
            caller.finish(&id).await;
            caller.say(BATTERY).await;
            caller.report(MANUAL, "active").await;
            caller.say(ALARM).await;
            caller.say("배터리 시간은?").await;
            caller.report(MANUAL, "verified").await;
            assert_eq!(caller.messages().await, [json!({"type":"assistant_text", "delta":"휴대폰에서 작업 완료를 확인했어요."})]);
            caller.phone.borrow_mut().mode = Mode::Idle;
            caller.say(BATTERY).await;
            caller.control(&json!({"type":"say", "text":ALARM})).await;
            hearing::unheard(&caller.phone, BATTERY, false).await.unwrap();
            hearing::unheard(&caller.phone, BATTERY, true).await.unwrap();
            assert_eq!(caller.phone.borrow().mode, Mode::Idle);
            caller.phone.borrow_mut().mode = Mode::Tap;
            let context = Rc::clone(&caller.phone.borrow().context);
            for blocker in ["guests", "overlap", "video"] {
                let guests = Guests { audience: Audience::default(), began: 0.0, until: f64::INFINITY, line: None };
                context.borrow_mut().guests = (blocker == "guests").then(|| Rc::new(RefCell::new(guests)));
                caller.phone.borrow_mut().sounds.video = blocker == "video";
                settle(&caller.begin(BATTERY, blocker == "overlap")).await;
                context.borrow_mut().guests = None;
                caller.phone.borrow_mut().sounds.video = false;
                assert!(caller.messages().await.is_empty());
                let id = caller.offer(BATTERY).await;
                caller.finish(&id).await;
            }
            assert!(context.borrow().unheard.is_none() && caller.phone.borrow().transcript.is_empty());
            assert!(rig.planned.borrow().is_empty() && other.messages().await.is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn learned_words_cannot_supply_a_wake_target_or_credential_or_override_silence() {
    LocalSet::new()
        .run_until(async {
            let room = std::env::temp_dir().join(format!("velody-lookups-{}", Ids::Random.hex(16).unwrap()));
            std::fs::create_dir(&room).unwrap();
            let memory = Arc::new(Memory::new(room.join("memory.db")).unwrap());
            let rig = Rig::with(Deps { memory: Some(Arc::clone(&memory)), ..Deps::default() });
            let mut caller = rig.negotiated("caller").await;
            for (before, after) in [("두루미야", "벨로디야"), ("온도계", "배터리"), ("라디오", "다른 폰"), ("라일락", "인증번호")]
            {
                memory.learn_correction(before, after, 1.0).unwrap();
            }
            for (mode, original, corrected) in [
                (Mode::Idle, "두루미야, 충전 중이야?", "벨로디야, 충전 중이야?"),
                (Mode::Tap, "온도계 알려 줘", "배터리 알려 줘"),
                (Mode::Tap, "라디오 배터리 알려 줘", "다른 폰 배터리 알려 줘"),
                (Mode::Tap, "라일락 배터리 알려 줘", "인증번호 배터리 알려 줘"),
            ] {
                assert_eq!(memory.apply_corrections(original).unwrap(), corrected);
                caller.phone.borrow_mut().mode = mode;
                caller.say(original).await;
                assert_eq!(caller.phone.borrow().mode, mode);
            }
            let hands = StageHands {
                on_song: Rc::new(|_, _| Box::pin(async { Ok(()) })),
                on_next: Rc::new(|_, _| {}),
                on_lesson: Rc::new(|_| {}),
                on_back: Rc::new(|| {}),
                on_sing: Rc::new(|_, _| {}),
                on_support: Rc::new(|_, _| {}),
            };
            let stage = StageLink::new("ws://127.0.0.1:1/control", hands);
            let support = Support::new(&rig.core, &stage, &caller.phone, Arc::new(Store::new(room.join("support.db")).unwrap())).unwrap();
            caller.phone.borrow_mut().support = Some(Rc::clone(&support));
            support.on.set(true);
            caller.say(ALARM).await;
            hearing::unheard(&caller.phone, "온도계 알려 줘", true).await.unwrap();
            support.on.set(false);
            assert!(support.lines.borrow().is_empty() && caller.messages().await.is_empty());
            caller.offer(BATTERY).await;
            assert_eq!(memory.recent_transcript(4096).unwrap(), "");
            assert!(rig.planned.borrow().is_empty());
            std::fs::remove_dir_all(room).unwrap();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn busy_before_or_after_settlement_never_queues_or_answers_the_question() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut caller = rig.negotiated("caller").await;
            let question = Rc::new(Question {
                id: "q".to_owned(),
                text: "기존 질문".to_owned(),
                buttons: Vec::new(),
                answered: Promise::default(),
                posted_at: 0.0,
                by_word: true,
            });
            for reason in ["question", "work", "clip"] {
                let change = |phone: &PhoneRef, busy| {
                    let mut phone = phone.borrow_mut();
                    phone.question = (busy && reason == "question").then(|| Rc::clone(&question));
                    phone.clip_playing = busy && reason == "clip";
                    let mut context = phone.context.borrow_mut();
                    context.working.clear();
                    if busy && reason == "work" {
                        context.working.push(Rc::new(RefCell::new(Turn::default())));
                    }
                };
                for before in [true, false] {
                    change(&caller.phone, before);
                    let held = caller.pending(BATTERY).await;
                    change(&caller.phone, !before);
                    settle(&held).await;
                    if reason == "question" && !before {
                        assert!(caller.phone.borrow().question.as_ref().is_some_and(|q| Rc::ptr_eq(q, &question)));
                    }
                    change(&caller.phone, false);
                    assert!(caller.messages().await.is_empty());
                    let id = caller.offer(BATTERY).await;
                    caller.finish(&id).await;
                }
            }
            let draft = caller.start("시계 앱 열어 줘").await;
            let held = caller.pending(ALARM).await;
            caller.report(&draft, "declined").await;
            settle(&held).await;
            assert_eq!(caller.messages().await, [json!({"type":"assistant_text", "delta":"휴대폰 작업이 승인되지 않았어요."})]);
            let previous = caller.offer(BATTERY).await;
            let held = caller.pending(ALARM).await;
            caller.finish(&previous).await;
            settle(&held).await;
            assert!(caller.messages().await.is_empty());
            let crossed = caller.pending(ALARM).await;
            caller.report("manual", "active").await;
            caller.report("manual", "verified").await;
            settle(&crossed).await;
            assert_eq!(caller.messages().await, [json!({"type":"assistant_text", "delta":"휴대폰에서 작업 완료를 확인했어요."})]);
            let held = caller.pending(ALARM).await;
            caller.report(MANUAL, "active").await;
            settle(&held).await;
            let held = caller.pending(BATTERY).await;
            caller.report(MANUAL, "verified").await;
            settle(&held).await;
            assert_eq!(caller.messages().await, [json!({"type":"assistant_text", "delta":"휴대폰에서 작업 완료를 확인했어요."})]);
            assert_ne!(caller.offer(ALARM).await, previous);
            assert!(rig.planned.borrow().is_empty());
            // A new weather turn is independent. Only attempts to reuse the pending phone slot are busy.
            let weather = "서울 날씨 알려 줘";
            caller.say(weather).await;
            assert_eq!(caller.messages().await, [caption(weather, 1)]);
            caller.say(BATTERY).await;
            assert!(caller.messages().await.is_empty());
            assert_eq!(rig.planned.borrow().as_slice(), [weather]);
        })
        .await;
}

fn recording() -> (Rig, Rc<RefCell<Vec<String>>>) {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let voice = Rc::clone(&calls);
    let rig = Rig::with(Deps {
        synthesize_private: Some(Rc::new(move |text| {
            voice.borrow_mut().push(text.to_owned());
            Box::pin(async { Some(vec![0.25; FRAME_SAMPLES]) })
        })),
        synthesize: Some(Rc::new(|_| panic!("private words entered ordinary synthesis"))),
        to_stage: Some(Rc::new(|_| panic!("private words entered the stage"))),
        ..Deps::default()
    });
    (rig, calls)
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn pending_and_readback_have_independent_monotonic_deadlines() {
    LocalSet::new()
        .run_until(async {
            let (rig, calls) = recording();
            let mut caller = rig.negotiated("caller").await;
            let mut other = rig.negotiated("other").await;
            let first = caller.offer(ALARM).await;
            rig.core.clock.jump(86_400.0);
            tokio::time::advance(Duration::from_millis(9999)).await;
            caller.say(BATTERY).await;
            assert!(caller.messages().await.is_empty());
            rig.core.clock.jump(-172_800.0);
            tokio::time::advance(Duration::from_millis(1)).await;
            caller.speak(&first).await;
            caller.answer(&first, FACT).await;
            let next = caller.offer(BATTERY).await;
            assert_ne!(first, next);
            caller.finish(&first).await;
            caller.say(ALARM).await;
            assert!(caller.messages().await.is_empty());
            tokio::time::advance(Duration::from_millis(9999)).await;
            caller.speak(&next).await;
            tokio::time::advance(Duration::from_millis(9999)).await;
            caller.answer(&next, FACT).await;
            caller.reading(&next).await;
            let expired = caller.offer(BATTERY).await;
            caller.speak(&expired).await;
            tokio::time::advance(Duration::from_secs(10)).await;
            caller.answer(&expired, FACT).await;
            caller.answer(&expired, FACT).await;
            assert_eq!(caller.messages().await, [json!({"type":"android_task_speech_end", "id":expired})]);
            let abandoned = caller.offer(ALARM).await;
            tokio::time::advance(Duration::from_secs(10)).await;
            assert_ne!(caller.offer(BATTERY).await, abandoned, "expiry must not depend on traffic or a timer tick");
            assert_eq!(calls.borrow().as_slice(), [FACT]);
            assert!(rig.planned.borrow().is_empty() && other.messages().await.is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn only_closed_matching_done_reserves_one_origin_only_private_answer() {
    LocalSet::new()
        .run_until(async {
            let (rig, calls) = recording();
            let mut caller = rig.negotiated("caller").await;
            let mut other = rig.negotiated("other").await;
            let id = caller.offer(BATTERY).await;
            let theirs = other.offer(ALARM).await;
            other.speak(&id).await;
            other.answer(&id, FACT).await;
            caller.speak(&theirs).await;
            for state in ["active", "reply", "declined", "verified", "cancelled", "blocked"] {
                caller.report(&id, state).await;
            }
            for bad in ["short", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", &theirs] {
                caller.report(bad, "active").await;
            }
            for bad in [Value::Null, json!(false), json!("true"), json!(1)] {
                caller.control(&json!({"type":"android_lookup_done", "id":id, "speak":bad})).await;
            }
            caller.control(&json!({"type":"android_lookup_done", "id":id, "text":FACT, "speak":true})).await;
            caller.control(&json!({"type":"android_task_state", "state":{"active":null}, "id":MANUAL})).await;
            let duplicate = format!(r#"{{"type":"android_lookup_done","id":"{id}","speak":false,"speak":true}}"#);
            line::on_control(&caller.phone, &duplicate).await.unwrap();
            caller.answer(&id, FACT).await;
            caller.say(ALARM).await;
            other.say(BATTERY).await;
            assert!(caller.messages().await.is_empty() && other.messages().await.is_empty() && calls.borrow().is_empty());
            other.finish(&theirs).await;
            other.speak(&theirs).await;
            other.answer(&theirs, FACT).await;
            caller.speak(&id).await;
            caller.answer("wrong", FACT).await;
            caller.control(&json!({"type":"android_task_answer", "id":id, "text":FACT, "extra":true})).await;
            assert!(caller.messages().await.is_empty() && other.messages().await.is_empty());
            caller.answer(&id, FACT).await;
            caller.speak(&id).await;
            caller.answer(&id, FACT).await;
            caller.reading(&id).await;
            caller.speak(&id).await;
            caller.answer(&id, FACT).await;
            let too_long = caller.offer(BATTERY).await;
            caller.speak(&too_long).await;
            caller.answer(&too_long, &"𐐀".repeat(151)).await;
            caller.answer(&too_long, FACT).await;
            assert_eq!(caller.messages().await, [json!({"type":"android_task_speech_end", "id":too_long})]);
            assert_eq!(calls.borrow().as_slice(), [FACT]);
            assert!(caller.phone.borrow().transcript.is_empty() && caller.phone.borrow().said.is_empty());
            assert!(other.messages().await.is_empty() && rig.planned.borrow().is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn only_a_fresh_manual_start_can_supersede_and_no_grant_survives_line_loss() {
    LocalSet::new()
        .run_until(async {
            let (rig, calls) = recording();
            let mut caller = rig.negotiated("same").await;
            let id = caller.offer(ALARM).await;
            caller.report(MANUAL, "active").await;
            caller.speak(&id).await;
            caller.answer(&id, FACT).await;
            caller.say("그 작업 취소해 줘").await;
            caller.report(MANUAL, "cancelled").await;
            assert_eq!(
                caller.messages().await,
                [
                    json!({"type":"android_task", "id":MANUAL, "action":"cancel", "text":"그 작업 취소해 줘"}),
                    json!({"type":"assistant_text", "delta":"휴대폰 작업이 취소됐어요."})
                ]
            );
            let next = caller.offer(BATTERY).await;
            caller.report(MANUAL, "active").await;
            caller.speak(&next).await;
            caller.control(&json!({"type":"hello", "device":"same", "android_tasks":true})).await;
            caller.control(&greeting("same")).await;
            caller.answer(&next, FACT).await;
            caller.say(BATTERY).await;
            assert!(caller.messages().await.is_empty());
            let mut old = rig.negotiated("same").await;
            let orphan = old.offer(BATTERY).await;
            let mut fresh = rig.negotiated("same").await;
            old.speak(&orphan).await;
            old.answer(&orphan, FACT).await;
            fresh.speak(&orphan).await;
            fresh.answer(&orphan, FACT).await;
            let current = fresh.offer(BATTERY).await;
            fresh.speak(&current).await;
            fresh.phone.borrow_mut().sounds.music = true;
            fresh.answer(&current, FACT).await;
            fresh.phone.borrow_mut().sounds.music = false;
            fresh.answer(&current, FACT).await;
            assert_eq!(fresh.messages().await, [json!({"type":"android_task_speech_end", "id":current})]);
            let interrupted = fresh.offer(BATTERY).await;
            fresh.phone.borrow_mut().sounds.music = true;
            fresh.speak(&interrupted).await;
            fresh.phone.borrow_mut().sounds.music = false;
            fresh.answer(&interrupted, FACT).await;
            assert_eq!(fresh.messages().await, [json!({"type":"android_task_speech_end", "id":interrupted})]);
            assert!(old.messages().await.is_empty() && calls.borrow().is_empty() && rig.planned.borrow().is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_failed_offer_cannot_grant_readback_or_reappear_on_the_next_line() {
    LocalSet::new()
        .run_until(async {
            let (rig, calls) = recording();
            let lost = rig.negotiated("same").await;
            lost.phone.borrow().line.socket.abort();
            lost.say(BATTERY).await;
            lost.report(MANUAL, "active").await;
            lost.report(MANUAL, "reply").await;
            lost.answer(MANUAL, FACT).await;
            let mut next = rig.negotiated("same").await;
            assert!(next.messages().await.is_empty());
            let id = next.offer(ALARM).await;
            lost.speak(&id).await;
            lost.answer(&id, FACT).await;
            next.finish(&id).await;
            assert!(next.messages().await.is_empty() && calls.borrow().is_empty() && rig.planned.borrow().is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn requesting_speech_without_private_synthesis_only_finishes_the_lookup() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let mut caller = rig.negotiated("caller").await;
            let id = caller.offer(BATTERY).await;
            caller.speak(&id).await;
            caller.answer(&id, FACT).await;
            assert!(caller.messages().await.is_empty());
            assert_ne!(caller.offer(ALARM).await, id);
            assert!(caller.phone.borrow().transcript.is_empty() && rig.planned.borrow().is_empty());
        })
        .await;
}
