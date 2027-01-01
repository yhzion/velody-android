//! The far end of each duplex socket sees the actual control frames and PCM. Only the voice service is substituted.

use std::cell::Cell;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message;
use tracing::{Event, Metadata, Subscriber, span};
use velody_logic::audio::f32_to_pcm16;
use velody_logic::voice_gateway::sound::{FRAME_SAMPLES, wav_bytes};
use velody_store::memory::Memory;
use velody_store::support_store::Store;

use super::*;
use crate::hearing;
use crate::passed::StageHands;
use crate::stage_link::StageLink;
use crate::support::Support;

const MARKER: &str = "private-canary 내일 오전 일곱 시예요.";
const OTHER: &str = "1123456789abcdef0123456789abcdef";

struct Room(std::path::PathBuf);

impl Room {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("velody-readback-{}", Ids::Random.hex(16).unwrap()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

impl Client {
    async fn submit(&self, id: &str, text: &str) {
        self.control(&json!({"type":"android_task_answer", "id":id, "text":text})).await;
    }

    async fn next(&mut self) -> Message {
        tokio::time::timeout(Duration::from_secs(3), self.peer.next()).await.unwrap().unwrap().unwrap()
    }

    async fn expect(&mut self, expected: Value) {
        let frame = self.next().await;
        assert!(frame.is_text(), "unexpected audio");
        assert_eq!(serde_json::from_str::<Value>(frame.to_text().unwrap()).unwrap(), expected);
    }

    async fn reply(&mut self, id: &str) {
        self.report(id, "active").await;
        self.report(id, "reply").await;
        self.expect(json!({"type":"assistant_text", "delta":"휴대폰에 답이 도착했어요. 화면에서 확인해 주세요."})).await;
    }

    async fn end(&mut self, id: &str) {
        self.expect(json!({"type":"android_task_speech_end", "id":id})).await;
        assert!(self.messages().await.is_empty(), "another frame after the end");
    }

    fn guests(&self, here: bool) {
        let guests = Guests { audience: Audience::default(), began: 0.0, until: f64::INFINITY, line: None };
        self.phone.borrow().context.borrow_mut().guests = here.then(|| Rc::new(RefCell::new(guests)));
    }
}

#[derive(Default)]
struct Recording {
    private: RefCell<Vec<String>>,
    ordinary: RefCell<Vec<String>>,
    clips: RefCell<Vec<String>>,
    stage: RefCell<Vec<Value>>,
    ears: Cell<usize>,
    heard: Notify,
}

impl Recording {
    fn deps(self: &Rc<Self>) -> Deps {
        let (voice, normal, stage, ear) = (Rc::clone(self), Rc::clone(self), Rc::clone(self), Rc::clone(self));
        Deps {
            synthesize_private: Some(Rc::new(move |text| {
                voice.private.borrow_mut().push(text.to_owned());
                Box::pin(async { Some(vec![0.25; FRAME_SAMPLES * 6]) })
            })),
            synthesize: Some(Rc::new(move |text| {
                normal.ordinary.borrow_mut().push(text);
                Box::pin(async { Ok(Rc::from([0.5])) })
            })),
            transcribe: Some(Rc::new(move |_| {
                ear.ears.set(ear.ears.get().saturating_add(1));
                ear.heard.notify_one();
                Box::pin(async { Ok(String::new()) })
            })),
            to_stage: Some(Rc::new(move |data| stage.stage.borrow_mut().push(data))),
            ..Deps::default()
        }
    }
}

struct Log(Arc<Mutex<Vec<String>>>);

impl Subscriber for Log {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }

    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}

    fn event(&self, event: &Event<'_>) {
        event.record(&mut |_: &tracing::field::Field, value: &dyn std::fmt::Debug| {
            self.0.lock().unwrap().push(format!("{value:?}"));
        });
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn one_private_reading_only_to_the_owner_and_no_echo_even_with_aecho() {
    LocalSet::new()
        .run_until(async {
            let log = Arc::new(Mutex::new(Vec::new()));
            let _capture = tracing::subscriber::set_default(Log(Arc::clone(&log)));
            tracing::info!("capture-control");
            let room = Room::new();
            let memory = Arc::new(Memory::new(room.0.join("memory.db")).unwrap());
            let calls = Rc::new(Recording::default());
            let rig = Rig::with(Deps { memory: Some(Arc::clone(&memory)), ..calls.deps() });
            let mut caller = rig.open("owner", Some(json!(true))).await;
            let mut other = rig.open("other", Some(json!(true))).await;
            let id = caller.start("내 폰에서 첫 번째 알람이 몇 시인지 알려 줘").await;
            caller.reply(&id).await;
            other.report(&id, "active").await;
            other.report(&id, "reply").await;
            other.submit(&id, MARKER).await;
            caller.submit("wrong", MARKER).await;
            let clips = Rc::clone(&calls);
            caller.phone.borrow_mut().on_clip = Some(Rc::new(move |text, _, _| clips.clips.borrow_mut().push(text.to_owned())));
            caller.phone.borrow_mut().mode = Mode::Continuous;
            caller.phone.borrow_mut().said = "이전 대화".to_owned();
            hearing::workers(&caller.phone);
            caller.submit(&id, MARKER).await;
            caller.expect(json!({"type":"state", "state":"speaking"})).await;
            assert_eq!(caller.phone.borrow().said, "이전 대화");
            caller.submit(&id, MARKER).await;
            let expected = f32_to_pcm16(&[0.25; FRAME_SAMPLES]);
            let mut echo = Vec::new();
            for _ in 0..6 {
                let Message::Binary(audio) = caller.next().await else { panic!("private audio ended early") };
                assert_eq!(audio.as_ref(), expected.as_slice());
                hearing::on_audio(&caller.phone, audio.clone()).await.unwrap();
                echo.extend_from_slice(&audio);
            }
            assert!(caller.phone.borrow().speak_lock.locked());
            assert!(caller.phone.borrow().voice_marks().is_empty());
            assert!(!caller.phone.borrow().turn.assistant_spoke);
            caller.expect(json!({"type":"state", "state":"listening"})).await;
            caller.end(&id).await;
            caller.report(&id, "reply").await;
            caller.submit(&id, MARKER).await;
            assert!(caller.messages().await.is_empty());
            assert!(other.messages().await.is_empty());
            hearing::on_audio(&caller.phone, echo.clone().into()).await.unwrap();
            hearing::close_speech(&caller.phone);
            {
                let phone = caller.phone.borrow();
                assert!(!phone.speak_lock.locked() && !phone.clip_playing);
                assert!(phone.transcript.is_empty() && phone.assistant_recent.is_empty());
                assert_eq!(phone.said, "이전 대화");
                assert!(phone.segments.is_empty() && phone.sentence.is_none() && phone.vad.recent.is_empty());
            }
            assert_eq!(calls.ears.get(), 0, "readback entered recognition");
            assert_eq!(calls.private.borrow().as_slice(), [MARKER]);
            assert!(calls.ordinary.borrow().is_empty() && calls.clips.borrow().is_empty() && calls.stage.borrow().is_empty());
            assert!(rig.planned.borrow().is_empty());
            assert_eq!(memory.recent_transcript(4096).unwrap(), "");
            let captured = log.lock().unwrap().join("\n");
            assert!(captured.contains("capture-control") && !captured.contains("private-canary"));
            // The same six voiced frames must reach the ear outside the private interval.
            tokio::time::advance(Duration::from_millis(1100)).await;
            hearing::on_audio(&caller.phone, echo.into()).await.unwrap();
            hearing::close_speech(&caller.phone);
            tokio::time::timeout(Duration::from_secs(1), calls.heard.notified()).await.unwrap();
            assert_eq!(calls.ears.get(), 1);
        })
        .await;
}

async fn reading(rig: &Rig) -> (Client, socket::Bytes) {
    let mut owner = rig.open("owner", Some(json!(true))).await;
    owner.reply(MANUAL).await;
    owner.submit(MANUAL, MARKER).await;
    owner.expect(json!({"type":"state", "state":"speaking"})).await;
    let Message::Binary(frame) = owner.next().await else { panic!("missing private audio") };
    (owner, frame)
}

fn unheard(client: &Client) {
    let phone = client.phone.borrow();
    assert!(phone.vad.recent.is_empty() && phone.vad.speech.is_empty() && phone.sentence.is_none() && phone.segments.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn without_private_playback_a_legacy_hello_does_not_split_an_utterance() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::new();
            let line = rig.connect("legacy").await;
            let half = socket::Bytes::from(f32_to_pcm16(&[0.5; FRAME_SAMPLES.div_ceil(2)]));
            hearing::on_audio(&line.phone, half.repeat(5).into()).await.unwrap();
            assert!(line.phone.borrow().vad.active, "clear audio waited for hello");
            line.control(&json!({"type":"hello"})).await;
            hearing::on_audio(&line.phone, half.repeat(5).into()).await.unwrap();
            hearing::close_speech(&line.phone);
            assert!(!line.phone.borrow().segments.is_empty(), "lost the half-frame across hello");
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn another_phones_opening_reaches_the_ear_once_in_order_after_hello() {
    LocalSet::new()
        .run_until(async {
            let calls = Rc::new(Recording::default());
            let rig = Rig::with(calls.deps());
            let known = rig.open("known", None).await;
            let (_owner, _) = reading(&rig).await;
            let early = rig.connect("new-line").await;
            hearing::workers(&early.phone);
            let mut expected = Vec::new();
            for level in [0.5, -0.5] {
                let block = socket::Bytes::from(f32_to_pcm16(&[level; FRAME_SAMPLES]).repeat(3));
                expected.extend_from_slice(&block);
                hearing::on_audio(&known.phone, block.clone()).await.unwrap();
                hearing::on_audio(&early.phone, block).await.unwrap();
                unheard(&early);
            }
            hearing::close_speech(&known.phone);
            assert!(!known.phone.borrow().segments.is_empty());
            let hello = json!({"type":"hello", "device":"other", "aecho":false});
            early.control(&hello).await;
            early.control(&hello).await;
            let heard = hearing::joined(&early.phone.borrow().vad.speech).unwrap();
            assert!(heard == velody_logic::audio::pcm16_to_f32(&expected).unwrap());
            hearing::close_speech(&early.phone);
            tokio::time::timeout(Duration::from_secs(1), calls.heard.notified()).await.unwrap();
            assert_eq!(calls.ears.get(), 1);
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn delayed_owner_hello_cannot_release_echo_after_the_old_line_and_tail_are_gone() {
    LocalSet::new()
        .run_until(async {
            let calls = Rc::new(Recording::default());
            let rig = Rig::with(calls.deps());
            let (mut owner, frame) = reading(&rig).await;
            let early = rig.connect("replacement").await;
            hearing::workers(&early.phone);
            let echo = socket::Bytes::from(frame.repeat(6));
            hearing::on_audio(&early.phone, echo.clone()).await.unwrap();
            unheard(&early);
            for _ in 1..6 {
                assert!(owner.next().await.is_binary());
            }
            owner.expect(json!({"type":"state", "state":"listening"})).await;
            owner.end(MANUAL).await;
            owner.phone.borrow_mut().closed = true;
            drop(owner);
            tokio::time::advance(Duration::from_millis(1100)).await;
            let intervening = rig.open("owner", None).await; // Prunes the old device and creates a fresh deadline.
            early.control(&json!({"type":"hello", "device":"owner", "aecho":false})).await;
            unheard(&early);
            unheard(&intervening);
            assert_eq!(calls.ears.get(), 0);
            // The very same block arriving now is ordinary speech.
            hearing::on_audio(&early.phone, echo).await.unwrap();
            hearing::close_speech(&early.phone);
            tokio::time::timeout(Duration::from_secs(1), calls.heard.notified()).await.unwrap();
            assert_eq!(calls.ears.get(), 1);
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn ambiguous_or_overflowed_openings_cannot_be_recovered_by_another_hello() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::with(Rc::new(Recording::default()).deps());
            let (_owner, frame) = reading(&rig).await;
            let hello = json!({"type":"hello", "device":"other"});
            for invalid in [json!({"type":"hello"}), json!({"type":"hello", "device":"  "})] {
                let line = rig.connect("unknown").await;
                hearing::on_audio(&line.phone, frame.clone()).await.unwrap();
                line.control(&invalid).await;
                hearing::on_audio(&line.phone, frame.clone()).await.unwrap();
                line.control(&hello).await;
                unheard(&line);
            }
            let line = rig.connect("overflow").await;
            hearing::on_audio(&line.phone, frame.repeat(6).into()).await.unwrap();
            hearing::on_audio(&line.phone, frame.repeat(3).into()).await.unwrap();
            hearing::on_audio(&line.phone, frame).await.unwrap();
            line.control(&hello).await;
            unheard(&line);
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn private_echo_follows_the_device_through_replacement_and_disconnect() {
    LocalSet::new()
        .run_until(async {
            let calls = Rc::new(Recording::default());
            let rig = Rig::with(calls.deps());
            let mut caller = rig.open("owner", Some(json!(true))).await;
            let other = rig.open("other", None).await;
            let no_echo_canceller = json!({"type":"aecho", "aecho":false});
            caller.control(&no_echo_canceller).await;
            caller.reply(MANUAL).await;
            caller.submit(MANUAL, MARKER).await;
            caller.expect(json!({"type":"state", "state":"speaking"})).await;
            let Message::Binary(audio) = caller.next().await else { panic!("missing private audio") };
            assert!(caller.next().await.is_binary());
            let echo = socket::Bytes::from(audio.repeat(6));
            let feed = async |client: &Client| {
                client.control(&no_echo_canceller).await;
                assert!(!client.phone.borrow().aecho);
                hearing::on_audio(&client.phone, echo.clone()).await.unwrap();
                hearing::close_speech(&client.phone);
            };
            let blocked = async |client: &Client| {
                feed(client).await;
                let phone = client.phone.borrow();
                assert!(phone.vad.recent.is_empty() && phone.sentence.is_none() && phone.segments.is_empty());
            };
            let replacement = rig.open("owner", Some(json!(true))).await;
            let lock = caller.phone.borrow().speak_lock.clone();
            let drain = caller.phone.borrow().speaking.plays_until;
            assert!(lock.locked() && drain > rig.core.clock.mono());
            blocked(&replacement).await;
            feed(&other).await;
            assert!(!other.phone.borrow().segments.is_empty());

            // Hang up mid-drain, then lose both sockets. Only the finite device deadline may survive.
            {
                let mut phone = caller.phone.borrow_mut();
                phone.closed = true;
                crate::android_tasks::disconnect(&mut phone);
                phone.tasks.cancel();
            }
            drop(tokio::time::timeout(Duration::from_secs(1), lock.enter()).await.unwrap());
            let old = Rc::downgrade(&caller.phone);
            drop(caller);
            drop(replacement);
            assert!(old.upgrade().is_none());
            let tail = rig.open("owner", None).await;
            rig.core.clock.sleep_until(drain + crate::phone::ECHO_TAIL_S - 0.02).await;
            blocked(&tail).await;
            tokio::time::advance(Duration::from_millis(300)).await;
            feed(&tail).await;
            hearing::workers(&tail.phone);
            tokio::time::timeout(Duration::from_secs(1), calls.heard.notified()).await.unwrap();
            assert_eq!(calls.ears.get(), 1);
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn private_frames_preserve_the_previous_public_voice() {
    LocalSet::new()
        .run_until(async {
            let rig = Rig::with(Rc::new(Recording::default()).deps());
            let mut caller = rig.open("owner", Some(json!(true))).await;
            tokio::time::advance(Duration::from_secs(1)).await;
            assert!(crate::speak::play_frame(&caller.phone, &[0.5; FRAME_SAMPLES]).await.unwrap());
            assert!(caller.next().await.is_binary());
            let public = caller.phone.borrow().assistant_last_voice;
            let unchanged = |phone: &Phone| {
                assert!(phone.voice_marks().iter().copied().eq([public]));
                assert_eq!(
                    (phone.assistant_last_voice, phone.turn.last_assistant_voice, phone.turn.assistant_spoke),
                    (public, public, true)
                );
            };
            unchanged(&caller.phone.borrow());
            tokio::time::advance(Duration::from_secs(2)).await;
            caller.reply(MANUAL).await;
            caller.phone.borrow_mut().mode = Mode::Idle;
            caller.submit(MANUAL, MARKER).await;
            caller.expect(json!({"type":"mode", "mode":"tap", "reason":"report"})).await;
            caller.expect(json!({"type":"state", "state":"speaking"})).await;
            for _ in 0..6 {
                assert!(caller.next().await.is_binary());
                unchanged(&caller.phone.borrow());
            }
            caller.expect(json!({"type":"state", "state":"idle"})).await;
            caller.expect(json!({"type":"mode", "mode":"idle", "reason":"stop_phrase"})).await;
            caller.end(MANUAL).await;
            unchanged(&caller.phone.borrow());
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn only_a_fresh_matching_reply_allows_one_bounded_answer() {
    LocalSet::new()
        .run_until(async {
            let calls = Rc::new(Recording::default());
            let rig = Rig::with(calls.deps());
            let mut caller = rig.open("owner", Some(json!(true))).await;
            caller.submit(MANUAL, MARKER).await;
            caller.report(MANUAL, "active").await;
            caller.submit(MANUAL, MARKER).await;
            caller.control(&json!({"type":"android_task_state", "state":"reply", "text":MARKER, "id":MANUAL})).await;
            caller.submit(MANUAL, MARKER).await;
            assert!(caller.messages().await.is_empty());
            caller.reply(MANUAL).await;
            tokio::time::advance(Duration::from_secs(10)).await;
            caller.submit(MANUAL, MARKER).await;
            caller.end(MANUAL).await;
            for (i, bad) in ["", " \t\n", &"가".repeat(301), &"𐐀".repeat(151)].into_iter().enumerate() {
                let id = format!("invalid{i}");
                caller.reply(&id).await;
                caller.submit(&id, bad).await;
                caller.submit(&id, MARKER).await;
                caller.end(&id).await;
            }
            caller.reply("before").await;
            caller.reply("after").await;
            caller.submit("before", MARKER).await;
            let mut replacement = rig.open("owner", Some(json!(true))).await;
            caller.submit("after", MARKER).await;
            replacement.submit("after", MARKER).await;
            assert!(caller.messages().await.is_empty() && replacement.messages().await.is_empty());
            replacement.reply(OTHER).await;
            replacement.control(&json!({"type":"android_task_answer","id":OTHER,"text":MARKER,"extra":true})).await;
            let duplicate = format!(r#"{{"type":"android_task_answer","id":"{OTHER}","text":"x","text":"y"}}"#);
            line::on_control(&replacement.phone, &duplicate).await.unwrap();
            let valid = "가".repeat(300);
            replacement.phone.borrow_mut().mode = Mode::Idle;
            replacement.submit(OTHER, &valid).await;
            replacement.expect(json!({"type":"mode", "mode":"tap", "reason":"report"})).await;
            replacement.expect(json!({"type":"state", "state":"speaking"})).await;
            for _ in 0..6 {
                assert!(replacement.next().await.is_binary());
            }
            replacement.expect(json!({"type":"state", "state":"idle"})).await;
            replacement.expect(json!({"type":"mode", "mode":"idle", "reason":"stop_phrase"})).await;
            replacement.end(OTHER).await;
            assert_eq!(calls.private.borrow().as_slice(), [valid]);
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn guests_silence_sounds_or_a_busy_voice_drop_instead_of_queueing() {
    LocalSet::new()
        .run_until(async {
            let calls = Rc::new(Recording::default());
            let rig = Rig::with(calls.deps());
            let mut caller = rig.open("owner", Some(json!(true))).await;
            let room = Room::new();
            let hands = StageHands {
                on_song: Rc::new(|_, _| Box::pin(async { Ok(()) })),
                on_next: Rc::new(|_, _| {}),
                on_lesson: Rc::new(|_| {}),
                on_back: Rc::new(|| {}),
                on_sing: Rc::new(|_, _| {}),
                on_support: Rc::new(|_, _| {}),
            };
            let stage = StageLink::new("ws://127.0.0.1:1/control", hands);
            let store = Arc::new(Store::new(room.0.join("support.db")).unwrap());
            let support = Support::new(&rig.core, &stage, &caller.phone, store).unwrap();
            caller.phone.borrow_mut().support = Some(Rc::clone(&support));
            for id in ["guests", "music", "support", "talking", "busy"] {
                caller.reply(id).await;
                caller.guests(id == "guests");
                caller.phone.borrow_mut().sounds.music = id == "music";
                caller.phone.borrow_mut().vad.active = id == "talking";
                support.on.set(id == "support");
                let lock = caller.phone.borrow().speak_lock.clone();
                let floor = if id == "busy" { Some(lock.enter().await) } else { None };
                caller.submit(id, MARKER).await;
                drop(floor);
                support.on.set(false);
                caller.guests(false);
                caller.phone.borrow_mut().sounds.music = false;
                caller.phone.borrow_mut().vad.active = false;
                caller.submit(id, MARKER).await;
                caller.end(id).await;
            }
            assert!(calls.private.borrow().is_empty() && calls.ordinary.borrow().is_empty());
            assert!(support.lines.borrow().is_empty());
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn pending_synthesis_does_not_stall_the_line_or_play_after_privacy_changes() {
    LocalSet::new()
        .run_until(async {
            let began = Rc::new(Notify::new());
            let release = Rc::new(Notify::new());
            let (started, wait) = (Rc::clone(&began), Rc::clone(&release));
            let rig = Rig::with(Deps {
                synthesize_private: Some(Rc::new(move |_| {
                    started.notify_one();
                    let wait = Rc::clone(&wait);
                    Box::pin(async move {
                        wait.notified().await;
                        Some(vec![0.25; FRAME_SAMPLES])
                    })
                })),
                ..Deps::default()
            });
            let mut caller = rig.open("owner", Some(json!(true))).await;
            for id in ["guests", "superseded"] {
                caller.reply(id).await;
                tokio::time::timeout(Duration::from_secs(1), caller.submit(id, MARKER)).await.unwrap();
                tokio::time::timeout(Duration::from_secs(1), began.notified()).await.unwrap();
                caller.submit(id, MARKER).await;
                assert!(caller.messages().await.is_empty(), "the duplicate ended speech early");
                if id == "guests" {
                    caller.guests(true);
                    release.notify_one();
                } else {
                    caller.report(OTHER, "active").await;
                }
                caller.end(id).await;
                caller.guests(false);
            }
            caller.report(OTHER, "verified").await;
            caller.expect(json!({"type":"assistant_text", "delta":"휴대폰에서 작업 완료를 확인했어요."})).await;
        })
        .await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_guest_arriving_during_playback_stops_further_frames() {
    LocalSet::new()
        .run_until(async {
            let calls = Rc::new(Recording::default());
            let rig = Rig::with(calls.deps());
            let mut caller = rig.open("owner", Some(json!(true))).await;
            caller.reply(MANUAL).await;
            caller.submit(MANUAL, MARKER).await;
            caller.expect(json!({"type":"state", "state":"speaking"})).await;
            assert!(caller.next().await.is_binary());
            caller.guests(true);
            // Already sent frames may drain, but the rest of the six-frame clip must be withheld.
            let mut sent = 1_usize;
            loop {
                let frame = caller.next().await;
                if frame.is_text() {
                    let value: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                    assert_eq!(value, json!({"type":"state", "state":"listening"}));
                    break;
                }
                sent = sent.saturating_add(1);
            }
            assert!(sent < 6);
            caller.end(MANUAL).await;
            assert!(caller.phone.borrow().said.is_empty());
        })
        .await;
}

mod service;
