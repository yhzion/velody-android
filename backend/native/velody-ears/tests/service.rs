//! Recognition decisions with a scripted engine, and HTTP requests with a fake transcriber. Neither loads native libraries.

use std::net::SocketAddr;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use velody_ears::mel::{Extractor, Product};
use velody_ears::recognizer::{Decoding, Engine, Generated, Heard, Recognizer, Specials, Words};
use velody_ears::service;

// The fake tokenizer uses Unicode scalar values as text ids. Specials must not swallow Korean letters.
const EOT: u32 = 0x11_0000;
const SOT: u32 = EOT + 1;
const KO: u32 = EOT + 2;
const EN: u32 = EOT + 3;
const JA: u32 = EOT + 4;
const TRANSCRIBE: u32 = EOT + 5;
const SOT_PREV: u32 = EOT + 6;
const NO_TIMESTAMPS: u32 = EOT + 7;

/// A vocabulary of characters: a word is its code points, a special token its own number.
struct Letters;

impl Words for Letters {
    fn id(&self, token: &str) -> Option<u32> {
        Some(match token {
            "<|endoftext|>" => EOT,
            "<|startoftranscript|>" => SOT,
            "<|ko|>" => KO,
            "<|en|>" => EN,
            "<|ja|>" => JA,
            "<|transcribe|>" => TRANSCRIBE,
            "<|startofprev|>" => SOT_PREV,
            "<|notimestamps|>" => NO_TIMESTAMPS,
            "<|translate|>" | "<|startoflm|>" | "<|nospeech|>" => EOT + 100,
            _ => return None,
        })
    }

    fn encode(&self, text: &str) -> Result<Vec<u32>, String> {
        Ok(text.chars().map(u32::from).collect())
    }

    fn decode(&self, ids: &[u32]) -> Result<String, String> {
        Ok(ids.iter().filter_map(|id| char::from_u32(*id)).collect())
    }
}

/// The first language token and what the answer to a prompt in it is.
struct Course {
    detected: &'static str,
    chance: f32,
    /// What is heard when the language is guessed, and when Korean is asked for.
    guessed: &'static str,
    korean: &'static str,
    no_speech: f32,
    score: f32,
}

struct Says {
    course: Course,
    prompts: Vec<Vec<u32>>,
    detected: bool,
}

impl Engine for Says {
    type Encoded = ();

    fn encode(&mut self, window: Vec<f32>) -> Result<(), String> {
        assert_eq!(window.len(), 80 * 3000);
        Ok(())
    }

    fn languages(&mut self, (): &()) -> Result<Vec<(String, f32)>, String> {
        self.detected = true;
        Ok(vec![(format!("<|{}|>", self.course.detected), self.course.chance)])
    }

    fn generate(&mut self, (): &(), prompt: &[u32], suppressed: &[i32], how: &Decoding) -> Result<Generated, String> {
        assert_eq!((how.beam_size, how.sampling_topk, how.max_initial_timestamp_index), (1, 1, 50));
        assert!(!suppressed.is_empty() && suppressed.array_windows().all(|[a, b]| a < b));
        self.prompts.push(prompt.to_vec());
        // The first pass guesses the language; a second is in Korean.
        let said = if std::mem::take(&mut self.detected) { self.course.guessed } else { self.course.korean };
        Ok(Generated { ids: Letters.encode(said)?, score: self.course.score, no_speech: self.course.no_speech })
    }
}

struct Plain;

impl Product for Plain {
    fn product(&self, bands: usize, frames: usize, filters: &[f32], power: &[f32], into: &mut [f32]) -> Result<(), String> {
        let bins = filters.len().checked_div(bands).ok_or("no bands")?;
        for (out, row) in into.chunks_exact_mut(frames).zip(filters.chunks_exact(bins)) {
            for (value, bin) in out.iter_mut().zip(power.chunks_exact(bins)) {
                *value = row.iter().zip(bin).map(|(a, b)| a * b).sum();
            }
        }
        Ok(())
    }
}

const SURE: Course = Course { detected: "ko", chance: 0.9, guessed: " 안녕 ", korean: "다시", no_speech: 0.0, score: -0.1 };

fn heard(course: Course, hot: &str) -> Result<(Heard, Vec<Vec<u32>>), String> {
    let engine = Says { course, prompts: Vec::new(), detected: false };
    let specials = Specials::of(&Letters)?;
    let mut recognizer = Recognizer { engine, words: Letters, product: Plain, mel: Extractor::new(80), specials };
    let heard = recognizer.transcribe(&[0.0; 16_000], hot)?;
    Ok((heard, recognizer.engine.prompts))
}

#[test]
fn a_second_korean_pass_only_when_the_first_does_not_stand() -> Result<(), String> {
    for (detected, chance, guessed, passes, language, text) in [
        ("ko", 0.5, " 안녕 ", 1, "ko", "안녕"),
        ("en", 0.5, "hi", 1, "en", "hi"),
        ("en", 0.49, "hi", 2, "ko", "다시"),
        ("en", 0.9, "  ", 2, "ko", "다시"),
        ("ko", 0.4, "네", 2, "ko", "다시"),
        ("ja", 0.9, "はい", 2, "ko", "다시"),
    ] {
        let (heard, asked) = heard(Course { detected, chance, guessed, ..SURE }, "")?;
        assert_eq!((heard.passes, heard.language.as_str(), heard.text.as_str()), (passes, language, text), "{detected} {chance}");
        assert_eq!(heard.detected_language, detected);
        assert_eq!(heard.language_probability, f64::from(chance));
        assert_eq!(heard.fallback_language, passes == 2);
        assert_eq!(asked.len(), usize::from(passes));
    }
    Ok(())
}

#[test]
fn hot_words_stand_before_the_start_and_are_cut_to_half_the_room() -> Result<(), String> {
    let (_, asked) = heard(SURE, "  벨로디 ")?;
    let mut want = vec![SOT_PREV, u32::from(' ')];
    want.extend("벨로디".chars().map(u32::from));
    want.extend([SOT, KO, TRANSCRIBE, NO_TIMESTAMPS]);
    assert_eq!(asked, [want]);
    let (_, asked) = heard(SURE, "")?;
    assert_eq!(asked, [vec![SOT, KO, TRANSCRIBE, NO_TIMESTAMPS]]);
    let long = "a".repeat(300);
    let (_, asked) = heard(SURE, &long)?;
    let mut want = vec![SOT_PREV, u32::from(' ')];
    want.extend(std::iter::repeat_n(u32::from('a'), 222));
    want.extend([SOT, KO, TRANSCRIBE, NO_TIMESTAMPS]);
    assert_eq!(asked, [want]);
    let (_, asked) = heard(Course { detected: "ja", ..SURE }, "이름")?;
    let prompt = |language| vec![SOT_PREV, u32::from(' '), u32::from('이'), u32::from('름'), SOT, language, TRANSCRIBE, NO_TIMESTAMPS];
    assert_eq!(asked, [prompt(JA), prompt(KO)]);
    Ok(())
}

#[test]
fn silence_that_the_model_is_not_sure_of_says_nothing() -> Result<(), String> {
    // The f32 nearest 0.6 lies just above the f64 threshold. Four generated ids give a mean of -1 at score -1.25.
    for (no_speech, score, text) in
        [(0.7, -2.0, ""), (0.7, -0.5, "안녕"), (0.6, -2.0, ""), (0.6, -1.25, ""), (0.6_f32.next_down(), -2.0, "안녕")]
    {
        let (heard, asked) = heard(Course { no_speech, score, ..SURE }, "")?;
        assert_eq!(heard.text, text, "{no_speech} {score}");
        // A confident Korean pass stands even when silent.
        assert_eq!((heard.passes, heard.fallback_language, asked.len()), (1, false, 1));
    }
    Ok(())
}

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn model_info() -> service::ModelInfo {
    service::ModelInfo { runtime: "cpu:int8".to_owned(), loaded_at: 1234.5 }
}

fn with_service(
    transcribe: impl FnMut(&[f32], &str) -> Result<Heard, String> + Send + 'static,
    requests: impl AsyncFnOnce(SocketAddr) -> Check,
) -> Check {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    runtime.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let at = listener.local_addr()?;
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let serve = service::serve(transcribe, model_info(), listener, async { drop(stopped.await) });
        let client = async {
            requests(at).await?;
            stop.send(()).map_err(|()| "server stopped before the client finished")?;
            Ok::<_, Box<dyn std::error::Error>>(())
        };
        let (served, asked) = tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(serve, client) }).await?;
        served?;
        asked
    })
}

#[test]
fn shutdown_releases_the_model_even_with_an_unfinished_request() -> Check {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let model = std::sync::Arc::new(());
    let held = std::sync::Arc::downgrade(&model);
    let fake = move |_: &[f32], _: &str| {
        let _model = &model;
        Err("unexpected recognition".to_owned())
    };
    runtime.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let at = listener.local_addr()?;
        let mut unfinished = TcpStream::connect(at).await?;
        unfinished.write_all(b"POST /transcribe HTTP/1.1\r\nHost: x\r\nContent-Length: 15\r\n\r\n{").await?;
        let stop = async {
            let (status, _) = exchange(at, b"GET /health HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
            assert_eq!(status, 200);
            assert!(held.upgrade().is_some());
        };
        tokio::time::timeout(Duration::from_secs(5), service::serve(fake, model_info(), listener, stop)).await??;
        assert!(held.upgrade().is_none());
        Ok(())
    })
}

async fn exchange(at: SocketAddr, request: &[u8]) -> Check<(u16, String)> {
    let mut line = TcpStream::connect(at).await?;
    line.write_all(request).await?;
    let mut answer = String::new();
    line.read_to_string(&mut answer).await?;
    let (head, body) = answer.split_once("\r\n\r\n").ok_or("missing HTTP response headers")?;
    let code = head.split_whitespace().nth(1).ok_or("missing HTTP status")?.parse()?;
    let header = |name: &str| {
        head.lines()
            .filter_map(|line| line.split_once(": "))
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
            .ok_or_else(|| format!("missing {name} header"))
    };
    assert_eq!(header("server")?, "velody-voice/0.3");
    assert_eq!(header("content-length")?.parse::<usize>()?, body.len());
    assert_eq!(header("content-type")?, if code == 501 { "text/plain; charset=utf-8" } else { "application/json; charset=utf-8" });
    answer.drain(..answer.len().saturating_sub(body.len()));
    Ok((code, answer))
}

async fn post(at: SocketAddr, path: &str, body: &[u8]) -> Check<(u16, Value)> {
    let mut request = format!("POST {path} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
    request.extend(body);
    let (code, body) = exchange(at, &request).await?;
    Ok((code, serde_json::from_str(&body)?))
}

/// A second of 16 kHz PCM with distinct signed samples at each end.
fn recording() -> String {
    let mut file = b"RIFF\x24\x7d\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data\0\x7d\0\0".to_vec();
    file.extend(i16::MIN.to_le_bytes());
    file.extend([0; 31_996]);
    file.extend(16_384_i16.to_le_bytes());
    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, file)
}

#[test]
fn health_and_unknown_routes_do_not_transcribe() -> Check {
    with_service(
        |_, _| Err("unexpected recognition".to_owned()),
        async |at| {
            let (code, body) = exchange(at, b"GET /health HTTP/1.1\r\nHost: x\r\n\r\n").await?;
            let health: Value = serde_json::from_str(&body)?;
            assert_eq!(
                (code, health),
                (
                    200,
                    json!({
                        "ok": true, "stt_model": "faster-whisper-large-v3-turbo", "whisper_runtime": "cpu:int8", "loaded_at": 1234.5
                    })
                )
            );
            for path in ["/health?x", "/transcribe/", "/transcribe"] {
                let (code, body) = exchange(at, format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).await?;
                assert_eq!((code, body.as_str()), (404, "{\"ok\": false, \"error\": \"not found\"}"), "{path}");
            }
            for path in ["/health", "/transcribe?x", "/transcribe/"] {
                assert_eq!(post(at, path, b"{}").await?, (404, json!({"ok": false, "error": "not found"})), "{path}");
            }
            assert_eq!(exchange(at, b"PUT /transcribe HTTP/1.1\r\nHost: x\r\n\r\n").await?, (501, "not implemented\n".to_owned()));
            Ok(())
        },
    )
}

#[test]
fn invalid_bodies_are_refused_before_recognition() -> Check {
    let (called, calls) = std::sync::mpsc::sync_channel(1);
    with_service(
        move |_, _| {
            called.try_send(()).map_err(|error| error.to_string())?;
            Err("unexpected recognition".to_owned())
        },
        async |at| {
            for header in ["", "Content-Length: 33554433\r\n", "Transfer-Encoding: chunked\r\n"] {
                let request = format!("POST /transcribe HTTP/1.1\r\nHost: x\r\n{header}\r\n");
                let (code, body) = exchange(at, request.as_bytes()).await?;
                assert_eq!((code, body.as_str()), (500, "{\"ok\": false, \"error\": \"invalid body size\"}"), "{header}");
            }
            for (body, error) in [
                (&b""[..], "invalid body size"),
                (b"[1]", "'list' object has no attribute 'get'"),
                (b"2.5", "'float' object has no attribute 'get'"),
                (b"{", "Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"),
                (b"\xff", "'utf-8' codec can't decode byte 0xff in position 0: invalid start byte"),
                (b"\"\xe2\x80", "'utf-8' codec can't decode bytes in position 1-2: unexpected end of data"),
                (b"{}", ""),
                (
                    br#"{"audio_wav_b64": 12345}"#,
                    "Invalid base64-encoded string: number of data characters (5) cannot be 1 more than a multiple of 4",
                ),
                (br#"{"audio_wav_b64": "AAAA"}"#, ""),
                (br#"{"audio_wav_b64": "AAA"}"#, "Incorrect padding"),
            ] {
                assert_eq!(post(at, "/transcribe", body).await?, (500, json!({"ok": false, "error": error})), "{body:?}");
            }
            assert_eq!(calls.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
            Ok(())
        },
    )
}

#[test]
fn transcribe_passes_decoded_audio_and_300_characters_and_returns_the_whole_answer() -> Check {
    let fake = |samples: &[f32], words: &str| {
        let mut expected = [0.0; 16_000];
        expected[0] = -1.0;
        expected[15_999] = 0.5;
        assert_eq!(samples, expected);
        assert_eq!(words, format!("{}끝", "가".repeat(299)));
        Ok(Heard {
            text: "안녕".to_owned(),
            language: "ko".to_owned(),
            language_probability: f64::from(0.9_f32),
            detected_language: "ja".to_owned(),
            fallback_language: true,
            passes: 2,
        })
    };
    with_service(fake, async |at| {
        let body = json!({"audio_wav_b64": recording(), "words": format!("{}끝버림", "가".repeat(299)), "private": true});
        let (code, answer) = post(at, "/transcribe", body.to_string().as_bytes()).await?;
        assert_eq!(code, 200, "{answer}");
        let keys: Vec<&str> = answer.as_object().ok_or("expected an object")?.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "text",
                "language",
                "language_tag",
                "language_probability",
                "detected_language",
                "fallback_language",
                "passes",
                "wait_ms",
                "infer_ms",
                "latency_ms",
                "ok",
                "duration_s",
                "model"
            ]
        );
        let wait = answer["wait_ms"].as_u64().ok_or("invalid wait_ms")?;
        let infer = answer["infer_ms"].as_u64().ok_or("invalid infer_ms")?;
        let latency = answer["latency_ms"].as_u64().ok_or("invalid latency_ms")?;
        assert!(latency >= wait.checked_add(infer).ok_or("timing overflow")?);
        assert_eq!(
            answer,
            json!({
                "text": "안녕", "language": "ko", "language_tag": "ko-KR", "language_probability": f64::from(0.9_f32),
                "detected_language": "ja", "fallback_language": true, "passes": 2,
                "wait_ms": wait, "infer_ms": infer, "latency_ms": latency, "ok": true,
                "duration_s": 1.0, "model": "faster-whisper-large-v3-turbo"
            })
        );
        Ok(())
    })
}

#[test]
fn a_transcription_failure_is_bounded_and_does_not_poison_the_next_request() -> Check {
    let mut first = true;
    let fake = move |_: &[f32], words: &str| {
        if std::mem::take(&mut first) {
            return Err("오".repeat(401));
        }
        assert!(words.is_empty());
        Ok(Heard {
            text: "hello".to_owned(),
            language: "en".to_owned(),
            language_probability: 0.8,
            detected_language: "en".to_owned(),
            fallback_language: false,
            passes: 1,
        })
    };
    with_service(fake, async |at| {
        let body = json!({"audio_wav_b64": recording()}).to_string();
        assert_eq!(post(at, "/transcribe", body.as_bytes()).await?, (500, json!({"ok": false, "error": "오".repeat(400)})));
        let (code, answer) = post(at, "/transcribe", body.as_bytes()).await?;
        assert_eq!((code, &answer["text"], &answer["language_tag"]), (200, &json!("hello"), &json!("en-US")));
        Ok(())
    })
}

#[test]
fn python_numbers_keep_their_type_and_their_hot_word_spelling() -> Result<(), String> {
    for (source, kind) in [("-0", "int"), ("18446744073709551617", "int"), ("1e3", "float"), ("NaN", "float")] {
        assert_eq!(service::asked(source.as_bytes()), Err(format!("'{kind}' object has no attribute 'get'")), "{source}");
    }
    for (source, words) in [
        ("18446744073709551617", "18446744073709551617"),
        ("-0", ""),
        ("1e3", "1000.0"),
        ("NaN", "nan"),
        ("Infinity", "inf"),
        ("-1e999", "-inf"),
        (r#"["서울", true, null]"#, "['서울', True, None]"),
    ] {
        let body = format!(r#"{{"audio_wav_b64":false,"words":{source},"private":"false"}}"#);
        assert_eq!(service::asked(body.as_bytes())?, service::Asked { audio: String::new(), words: words.to_owned(), private: true });
    }
    Ok(())
}
