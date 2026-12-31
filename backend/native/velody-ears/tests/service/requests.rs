//! Requests through the production handler and its serial worker, without a listener, native libraries or model files.

use super::*;
use serde_json::json;

fn run(work: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    runtime.block_on(async { tokio::time::timeout(Duration::from_secs(10), work).await.unwrap() });
}

struct Exchange {
    code: u16,
    body: Value,
    output: String,
    access: String,
}

async fn call(service: &Service, request: Request<Full<Bytes>>) -> Exchange {
    let (mut output, mut access) = (String::new(), String::new());
    let answer = handle(service, request, |line| output = line.to_string(), |line| access = line.to_string()).await.unwrap();
    assert_eq!(answer.headers()[CONNECTION], "close");
    assert_eq!(answer.headers()[CONTENT_TYPE], "application/json; charset=utf-8");
    let code = answer.status().as_u16();
    let bytes = answer.into_body().collect().await.unwrap().to_bytes();
    Exchange { code, body: serde_json::from_slice(&bytes).unwrap(), output, access }
}

fn post(path: &str, body: Value) -> Request<Full<Bytes>> {
    let body = body.to_string();
    Request::post(path).header(CONTENT_LENGTH, body.len()).body(Full::new(Bytes::from(body))).unwrap()
}

fn model() -> ModelInfo {
    ModelInfo { runtime: "cuda:1:float16".into(), loaded_at: 123.25 }
}

fn heard(text: &str) -> Heard {
    Heard {
        text: text.into(),
        language: "ko".into(),
        language_probability: 0.75,
        detected_language: "ko".into(),
        fallback_language: false,
        passes: 1,
    }
}

#[test]
fn private_success_and_failure_keep_words_out_of_both_logs() {
    run(async {
        let (service, queued) = Service::new(model());
        let worker = sys::blocking(move || {
            let mut calls = Vec::new();
            recognize(
                |samples, words| {
                    // Both channels matter, and a resampled impulse has a nonzero neighbour.
                    assert_eq!(samples.len(), 4000);
                    assert!((-0.501..-0.499).contains(&samples[0]));
                    assert!(samples[1] < -0.2);
                    calls.push(words.to_owned());
                    match words {
                        "숨긴 단어" => Ok(heard("비공개")),
                        "실패 단어" => Err(format!("{words}\n{}", "오".repeat(401))),
                        "" => Ok(heard(&format!("{}끝", "가".repeat(80)))),
                        _ => Err("unexpected prompt".into()),
                    }
                },
                queued,
            );
            calls
        });
        // 2,000 stereo frames at 8 kHz, with a full-scale negative impulse in just the left channel.
        let mut wav = b"RIFF\x64\x1f\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x40\x1f\0\0\0\x7d\0\0\x04\0\x10\0data\x40\x1f\0\0".to_vec();
        wav.extend(i16::MIN.to_le_bytes());
        wav.extend([0; 7998]);
        let encode = |bytes: &[u8]| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes);
        let audio = encode(&wav);
        let failed = json!({"audio_wav_b64": audio, "words": "실패 단어", "private": true});
        let failure = call(&service, post("/transcribe", failed)).await;
        assert_eq!((failure.code, failure.body), (500, json!({"ok":false, "error":format!("실패 단어\n{}", "오".repeat(394))})));
        assert!(failure.output.is_empty());
        assert!(failure.access.ends_with("\"POST /transcribe HTTP/1.1\" 500 -"));
        assert!(!failure.access.contains("실패") && !failure.access.contains('오'));

        let private = json!({"audio_wav_b64": audio, "words": "숨긴 단어", "private": "false"});
        let success = call(&service, post("///transcribe", private)).await;
        assert_eq!((success.code, &success.body["text"], &success.body["duration_s"]), (200, &json!("비공개"), &json!(0.25)));
        assert!(success.access.is_empty());
        assert!(success.output.ends_with("passes=1 lang=ko fb=0 3 characters"));
        assert!(!success.output.contains("비공개") && !success.output.contains("숨긴"));

        let public = json!({"audio_wav_b64": audio, "private": []});
        let success = call(&service, post("/transcribe", public)).await;
        assert_eq!((success.code, &success.body["text"]), (200, &json!(format!("{}끝", "가".repeat(80)))));
        assert!(success.output.ends_with(&format!("text='{}'", "가".repeat(80))));
        assert!(success.access.is_empty());

        wav.pop();
        let bad = json!({"audio_wav_b64": encode(&wav), "private": true, "words": "거절"});
        let error = call(&service, post("/transcribe", bad)).await;
        assert_eq!((error.code, error.body), (500, json!({"ok":false, "error":"buffer size must be a multiple of element size"})));
        assert!(error.output.is_empty() && !error.access.contains("거절"));
        drop(service);
        assert_eq!(worker.await.unwrap(), ["실패 단어", "숨긴 단어", ""]);
    });
}

#[test]
fn health_and_invalid_lengths_do_not_wait_for_a_full_queue() {
    run(async {
        let (service, queued) = Service::new(model());
        let mut answers = Vec::new();
        for i in 0..16 {
            let (answer, receive) = oneshot::channel();
            let job = Job {
                samples: vec![0.0; 4000],
                words: i.to_string(),
                asked: Instant::now().checked_sub(Duration::from_millis(100)).unwrap(),
                answer,
                _held: Arc::clone(&service.door).try_acquire_owned().unwrap(),
            };
            assert!(service.jobs.try_send(job).is_ok());
            answers.push(receive);
        }
        let response = call(&service, Request::get("//health").body(Full::default()).unwrap()).await;
        assert_eq!(
            (response.code, response.body),
            (200, json!({"ok":true, "stt_model":"faster-whisper-large-v3-turbo", "whisper_runtime":"cuda:1:float16", "loaded_at":123.25}))
        );
        for target in ["http://example.invalid/health", "/health?words=hidden"] {
            let response = call(&service, Request::get(target).body(Full::default()).unwrap()).await;
            assert_eq!((response.code, response.body), (404, json!({"ok":false, "error":"not found"})));
            assert!(!response.access.contains("hidden"));
        }
        let response = call(&service, post("http://example.invalid/transcribe", json!({}))).await;
        assert_eq!((response.code, response.body), (404, json!({"ok":false, "error":"not found"})));
        for length in [0, 1, 3, 33_554_433] {
            let request = Request::post("/transcribe").header(CONTENT_LENGTH, length).body(Full::new(Bytes::from_static(b"{}"))).unwrap();
            let response = call(&service, request).await;
            assert_eq!((response.code, response.body), (500, json!({"ok":false, "error":"invalid body size"})));
        }

        // Nobody is listening to the second answer by the time the worker starts.
        drop(answers.remove(1));
        drop(service);
        let worker = sys::blocking(move || {
            let mut calls = Vec::new();
            recognize(
                |_, words| {
                    calls.push(words.to_owned());
                    Ok(heard(words))
                },
                queued,
            );
            calls
        });
        let expected: Vec<_> = (0..16).filter(|i| *i != 1).map(|i| i.to_string()).collect();
        for (answer, word) in answers.into_iter().zip(&expected) {
            let (result, times) = answer.await.unwrap();
            assert_eq!(result.unwrap(), heard(word));
            assert!(times.wait_ms >= 100 && times.latency_ms >= times.wait_ms.saturating_add(times.infer_ms));
        }
        assert_eq!(worker.await.unwrap(), expected);
    });
}

#[test]
fn a_closed_worker_is_unhealthy_and_cannot_accept_an_utterance() {
    run(async {
        let (service, queued) = Service::new(model());
        drop(queued);
        let response = call(&service, Request::get("/health").body(Full::default()).unwrap()).await;
        assert_eq!(
            (response.code, response.body),
            (200, json!({"ok":false, "stt_model":"faster-whisper-large-v3-turbo", "whisper_runtime":"cuda:1:float16", "loaded_at":123.25}))
        );
        let mut wav = b"RIFF\x64\x1f\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data\x40\x1f\0\0".to_vec();
        wav.extend([0; 8000]);
        let audio = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, wav);
        let result = call(&service, post("/transcribe", json!({"audio_wav_b64":audio, "private":true}))).await;
        assert_eq!((result.code, result.body), (500, json!({"ok":false, "error":"the recognizer has ended"})));
        assert!(result.output.is_empty());
    });
}

#[test]
fn warm_up_can_disqualify_a_device_that_loaded() {
    let mut tried = Vec::new();
    let mut warmed = Vec::new();
    let (winner, info) = load_on(
        Path::new("synthetic"),
        places("cuda: +０_１ ", "float16").unwrap(),
        Instant::now(),
        |place| {
            tried.push((place.card, place.compute_type.clone()));
            if place.card == Some(0) { Err("load failed".into()) } else { Ok(place.card) }
        },
        |card, samples, language| {
            assert_eq!(samples, [0.0; 16_000]);
            assert_eq!(language, "ko");
            warmed.push(*card);
            if card.is_some() { Err("warm-up failed".into()) } else { Ok(String::new()) }
        },
    )
    .unwrap();
    assert_eq!(tried, [(Some(1), "float16".into()), (Some(0), "float16".into()), (None, "int8".into())]);
    assert_eq!(warmed, [Some(1), None]);
    assert_eq!((winner, info.runtime.as_str()), (None, "cpu:int8"));
    assert!(info.loaded_at > 0.0);

    let failed = load_on(
        Path::new("synthetic"),
        places("cpu", "float16").unwrap(),
        Instant::now(),
        |place| Ok(place.card),
        |_, _, _| Err("warm-up failed".into()),
    );
    assert_eq!(failed.unwrap_err(), "no device left for Whisper");
    assert!(places("cuda:1_", "float16").is_err());
}

/// Advertise a real Content-Length without allocating a 32 MiB recording. A read is observable even if it fails.
struct BrokenUpload(u64);

impl Body for BrokenUpload {
    type Data = Bytes;
    type Error = io::Error;

    fn size_hint(&self) -> hyper::body::SizeHint {
        hyper::body::SizeHint::with_exact(self.0)
    }

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, io::Error>>> {
        std::task::Poll::Ready(Some(Err(io::Error::other("synthetic read failure"))))
    }
}

async fn upload_error(service: &Service, size: u64) -> Value {
    let request = Request::post("/transcribe").header(CONTENT_LENGTH, size).body(BrokenUpload(size)).unwrap();
    let answer = handle(
        service,
        request,
        |_| panic!("failed upload logged as speech"),
        |line| {
            assert!(!line.to_string().contains("synthetic read failure"));
        },
    )
    .await
    .unwrap();
    assert_eq!(answer.status(), 500);
    let bytes = answer.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn a_cancelled_caller_does_not_free_a_slot_while_its_recording_is_still_queued() {
    run(async {
        let (service, mut queued) = Service::new(model());
        let _other_uploads = service.door.try_acquire_many(15).unwrap();
        let mut wav = b"RIFF\x64\x1f\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data\x40\x1f\0\0".to_vec();
        wav.extend([0; 8000]);
        let audio = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, wav);
        let words = format!("{}끝", "한".repeat(299));
        let request = post("/transcribe", json!({"audio_wav_b64":audio, "words":format!("{words}더"), "private":true}));
        // Drop the handler only once an actual recording has reached the worker.
        let job = tokio::select! {
            reply = call(&service, request) => panic!("unexpected reply before recognition: {}", reply.code),
            next = queued.recv() => next.unwrap(),
        };
        assert!(job.answer.is_closed());
        assert_eq!(job.words, words);

        // Matching hints isolate the upper bound from the separate length-mismatch guard.
        assert_eq!(upload_error(&service, 33_554_433).await, json!({"ok":false, "error":"invalid body size"}));
        let mut allowed = std::pin::pin!(upload_error(&service, 33_554_432));
        tokio::select! {
            biased;
            result = &mut allowed => panic!("read before a recording slot was free: {result}"),
            () = std::future::ready(()) => {}
        }
        drop(job);
        assert_eq!(allowed.await, json!({"ok":false, "error":"synthetic read failure"}));
    });
}
