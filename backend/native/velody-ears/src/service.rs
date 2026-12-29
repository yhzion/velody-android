//! `velody-stt`, the recognition service of `backend/voice_service.py`: `POST /transcribe {audio_wav_b64, words?, private?}`
//! and `GET /health`, one recording at a time in the order they arrive, on the card it is given, on the other when that one
//! is full or fails, and on the processor last.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Body, Bytes, Incoming};
use hyper::header::{CONTENT_LENGTH, CONTENT_TYPE, SERVER};
use hyper::{Method, Request, Response, StatusCode};
use serde_json::{Map, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc, oneshot};
use velody_logic::py::{date, num, os, value};
use velody_logic::{line, sys};

use crate::ct2::{Blas, Ct2, Model};
use crate::mel::Extractor;
use crate::recognizer::{Heard, Recognizer, Specials};
use crate::{tokens, wav};

const MODEL_NAME: &str = "faster-whisper-large-v3-turbo";
const SNAPSHOT: &str =
    ".cache/hf-whisper/hub/models--mobiuslabsgmbh--faster-whisper-large-v3-turbo/snapshots/0a363e9161cbc7ed1431c9597a8ceaf0c4f78fcf";
const BODY_MAX: u64 = 32 * 1024 * 1024;
/// What a caller's head may take, and his whole body.
const HEAD_PATIENCE: Duration = Duration::from_secs(10);
const BODY_PATIENCE: Duration = Duration::from_secs(60);
/// Recordings held in memory at once; who comes after them waits at the door.
const AT_ONCE: usize = 16;

type Recognition = Recognizer<Model, tokenizers::Tokenizer, Blas>;

/// What the environment says, with the defaults of the Python.
pub struct Settings {
    pub model: PathBuf,
    /// `cuda`, `cuda:N` or `cpu`.
    pub device: String,
    pub compute_type: String,
    /// Used on the processor only.
    pub threads: usize,
}

impl Settings {
    /// # Errors
    /// A value that is no value of its kind.
    pub fn read() -> Result<Self, String> {
        let text = |name: &str, fallback: &str| sys::env_var(name).unwrap_or_else(|_unset| fallback.to_owned());
        let threads = text("VELODY_WHISPER_THREADS", "16");
        Ok(Self {
            model: sys::env_var("VELODY_WHISPER_DIR").map_or_else(|_unset| sys::home_dir().join(SNAPSHOT), PathBuf::from),
            device: text("VELODY_WHISPER_DEVICE", "cuda"),
            compute_type: text("VELODY_WHISPER_COMPUTE", "float16"),
            threads: threads.trim().parse().map_err(|error| format!("VELODY_WHISPER_THREADS={threads:?}: {error}"))?,
        })
    }
}

/// Where to try the model.
#[derive(Debug, PartialEq, Eq)]
pub struct Place {
    pub card: Option<i32>,
    pub compute_type: String,
    pub label: String,
}

/// `_places`: the wanted card, the other one, the processor.
///
/// # Errors
/// The number of the card is none.
pub fn places(device: &str, compute_type: &str) -> Result<Vec<Place>, String> {
    let processor = || Place { card: None, compute_type: "int8".to_owned(), label: "the CPU".to_owned() };
    if !device.starts_with("cuda") {
        return Ok(vec![processor()]);
    }
    let index: i32 = match device.split(':').nth(1) {
        Some(number) => number.trim().parse().map_err(|error| format!("{device:?}: {error}"))?,
        None => 0,
    };
    let card = |number: i32| Place { card: Some(number), compute_type: compute_type.to_owned(), label: format!("GPU {number}") };
    Ok(vec![card(index), card(1_i32.saturating_sub(index)), processor()])
}

/// The number of mel bands the model's `preprocessor_config.json` asks for; the rest of it must be Whisper's own.
fn bands(model: &Path) -> Result<usize, String> {
    let file = model.join("preprocessor_config.json");
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(80),
        Err(error) => return Err(format!("{}: {error}", file.display())),
    };
    let config: Map<String, Value> = serde_json::from_str(&text).map_err(|error| format!("{}: {error}", file.display()))?;
    for (key, ours) in [("sampling_rate", 16_000), ("hop_length", 160), ("chunk_length", 30), ("n_fft", 400)] {
        if config.get(key).is_some_and(|theirs| theirs.as_u64() != Some(ours)) {
            return Err(format!("{}: {key} is not {ours}", file.display()));
        }
    }
    config.get("feature_size").map_or(Ok(80), |size| {
        size.as_u64()
            .filter(|size| *size != 0)
            .and_then(|size| usize::try_from(size).ok())
            .ok_or_else(|| format!("{}: feature_size", file.display()))
    })
}

/// The model and all that goes with it, on the first place that takes it, warmed up.
///
/// # Errors
/// A part that is missing, or no place for the model.
pub fn load(settings: &Settings) -> Result<(Recognition, String), String> {
    let began = Instant::now();
    let ct2 = Ct2::open().map_err(|error| error.to_string())?;
    let blas = Blas::open().map_err(|error| error.to_string())?;
    let model = crate::native::weights(&settings.model).map_err(|error| error.to_string())?;
    let bands = bands(model)?;
    for place in places(&settings.device, &settings.compute_type)? {
        let words = tokens::read(model)?;
        let specials = Specials::of(&words)?;
        let device = if place.card.is_some() { "cuda" } else { "cpu" };
        say(format_args!("loading Whisper {} {device}:{} compute={}", model.display(), place.card.unwrap_or(0), place.compute_type));
        // Warm up here, inside the fallback: loading fits and the first inference may not.
        let tried = ct2.load(model, place.card, &place.compute_type, settings.threads).and_then(|engine| {
            if engine.mels() != bands {
                return Err(format!("the model takes {} bands, not {bands}", engine.mels()));
            }
            let mut recognizer = Recognizer { engine, words, product: blas, mel: Extractor::new(bands), specials };
            recognizer.run_language(&[0.0; 16_000], "ko")?;
            Ok(recognizer)
        });
        match tried {
            Ok(recognizer) => {
                let runtime = match place.card {
                    Some(card) => format!("cuda:{card}:{}", place.compute_type),
                    None => format!("cpu:{}", place.compute_type),
                };
                say(format_args!("voice service models loaded in {:.2}s (stt={runtime})", began.elapsed().as_secs_f64()));
                return Ok((recognizer, runtime));
            }
            Err(error) => say(format_args!("Whisper on {} unavailable ({error})", place.label)),
        }
    }
    Err("no device left for Whisper".to_owned())
}

/// `print(..., flush=True)`; a closed pipe does not end the service.
pub fn say(line: std::fmt::Arguments<'_>) {
    let mut out = io::stdout().lock();
    if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
        sys::report(format_args!("velody-stt: stdout is closed"));
    }
}

struct Job {
    samples: Vec<f32>,
    words: String,
    asked: Instant,
    answer: oneshot::Sender<(Result<Heard, String>, u64, u64)>,
}

struct Service {
    jobs: mpsc::Sender<Job>,
    door: Semaphore,
    runtime: String,
    loaded_at: f64,
}

fn millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

/// The one thread that speaks to the model: one recording after another, in the order they were asked.
fn recognize(mut transcribe: impl FnMut(&[f32], &str) -> Result<Heard, String>, mut jobs: mpsc::Receiver<Job>) {
    while let Some(job) = jobs.blocking_recv() {
        let waited = job.asked.elapsed();
        let began = Instant::now();
        let heard = transcribe(&job.samples, &job.words);
        // Nobody listens any more when the caller has gone.
        drop(job.answer.send((heard, millis(waited), millis(began.elapsed()))));
    }
}

/// Stop accepting requests on shutdown and release the model before returning.
///
/// # Errors
/// The recognizer stops unexpectedly or the listener ends.
pub async fn serve(
    transcribe: impl FnMut(&[f32], &str) -> Result<Heard, String> + Send + 'static,
    runtime: String,
    listener: TcpListener,
    stop: impl Future<Output = ()>,
) -> io::Result<()> {
    let loaded_at = sys::wall_secs();
    let (jobs, queued) = mpsc::channel(AT_ONCE);
    let mut recognizing = sys::blocking(move || recognize(transcribe, queued));
    let service = Arc::new(Service { jobs, door: Semaphore::new(AT_ONCE), runtime, loaded_at });
    let result = tokio::select! {
        () = stop => Ok(()),
        ended = &mut recognizing => {
            ended.map_err(io::Error::other)?;
            return Err(io::Error::other("the recognizer ended"));
        }
        () = line::accept(listener, |stream, _| connection(stream, Arc::clone(&service)), |error| sys::report(format_args!("velody-stt: {error}"))) => {
            Err(io::Error::other("the listener ended"))
        }
    };
    // Dropping the accept loop cancels the connections. Release the last sender before waiting for native teardown.
    drop(service);
    recognizing.await.map_err(io::Error::other)?;
    result
}

async fn connection(stream: TcpStream, service: Arc<Service>) {
    let handler = hyper::service::service_fn(move |request| {
        let service = Arc::clone(&service);
        async move { handle(&service, request).await }
    });
    // A caller who goes away in the middle is no fault of ours.
    drop(line::builder(HEAD_PATIENCE, 64 * 1024).serve_connection(line::io(stream), handler).await);
}

type Answer = Response<Full<Bytes>>;

fn reply(code: StatusCode, body: &Map<String, Value>) -> Result<Answer, hyper::http::Error> {
    Response::builder()
        .status(code)
        .header(SERVER, "velody-voice/0.3")
        .header(CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Full::new(Bytes::from(num::json_dumps_object(body))))
}

fn failed(code: StatusCode, error: &str) -> Result<Answer, hyper::http::Error> {
    let body = [("ok".to_owned(), Value::Bool(false)), ("error".to_owned(), Value::from(error.chars().take(400).collect::<String>()))];
    reply(code, &body.into_iter().collect())
}

async fn handle(service: &Service, request: Request<Incoming>) -> Result<Answer, hyper::http::Error> {
    let line = format!("{} {} {:?}", request.method(), request.uri(), request.version());
    let path = request.uri().path_and_query().map_or("", |path| path.as_str()).to_owned();
    let answer = route(service, request, &path).await?;
    // Every request but a good transcription is in the log.
    if answer.status() != StatusCode::OK || path != "/transcribe" {
        let at = date::strftime_system("%H:%M:%S", sys::wall_secs()).unwrap_or_default();
        sys::report(format_args!("{at} \"{line}\" {} -", answer.status().as_u16()));
    }
    Ok(answer)
}

async fn route(service: &Service, request: Request<Incoming>, path: &str) -> Result<Answer, hyper::http::Error> {
    if request.method() == Method::GET {
        if path != "/health" {
            return failed(StatusCode::NOT_FOUND, "not found");
        }
        let body = [
            ("ok".to_owned(), Value::Bool(!service.jobs.is_closed())),
            ("stt_model".to_owned(), Value::from(MODEL_NAME)),
            ("whisper_runtime".to_owned(), Value::from(service.runtime.as_str())),
            ("loaded_at".to_owned(), Value::from(service.loaded_at)),
        ];
        return reply(StatusCode::OK, &body.into_iter().collect());
    }
    if request.method() != Method::POST {
        return Response::builder()
            .status(StatusCode::NOT_IMPLEMENTED)
            .header(SERVER, "velody-voice/0.3")
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Full::new(Bytes::from_static(b"not implemented\n")));
    }
    if path != "/transcribe" {
        return failed(StatusCode::NOT_FOUND, "not found");
    }
    match transcribe(service, request).await {
        Ok(body) => reply(StatusCode::OK, &body),
        Err(error) => {
            sys::report(format_args!("velody-stt: the transcription failed: {error}"));
            failed(StatusCode::INTERNAL_SERVER_ERROR, &error)
        }
    }
}

/// `int(headers.get("Content-Length") or "0")` within its bounds, then the body.
async fn body(request: Request<Incoming>) -> Result<Bytes, String> {
    let length = request.headers().get(CONTENT_LENGTH).and_then(|value| value.to_str().ok()).unwrap_or("0");
    let length: u64 = length.trim().parse().map_err(|_not_a_number| format!("invalid literal for int() with base 10: {length:?}"))?;
    let body = request.into_body();
    if length == 0 || length > BODY_MAX || body.size_hint().exact() != Some(length) {
        return Err("invalid body size".to_owned());
    }
    let limit = usize::try_from(length).map_err(|error| error.to_string())?;
    let read = tokio::time::timeout(BODY_PATIENCE, Limited::new(body, limit).collect());
    let read = read.await.map_err(|elapsed| elapsed.to_string())?.map_err(|error| error.to_string())?;
    Ok(read.to_bytes())
}

/// What the caller asks: the base64 text, the words that may occur, and whether what is understood stays out of the log.
#[derive(Debug, PartialEq, Eq)]
pub struct Asked {
    pub audio: String,
    pub words: String,
    pub private: bool,
}

/// `json.loads(body.decode("utf-8"))` and what `do_POST` reads of it.
///
/// # Errors
/// What Python says of the body.
pub fn asked(body: &[u8]) -> Result<Asked, String> {
    let text = std::str::from_utf8(body).map_err(|_invalid| os::not_utf8(body))?;
    // `json.loads` reads more than serde_json does (NaN, huge numbers); only then is the slower reader asked.
    let read: Value = match serde_json::from_str(text) {
        Ok(read) => read,
        Err(error) => match velody_logic::py::json::parse(text) {
            Some(read) => read.serde(),
            None => return Err(velody_logic::py::json::loads_error(text).unwrap_or_else(|| error.to_string())),
        },
    };
    let Value::Object(mut fields) = read else {
        let kind = match read {
            Value::Null => "NoneType",
            Value::Bool(_) => "bool",
            Value::Number(number) if number.is_f64() => "float",
            Value::Number(_) => "int",
            Value::String(_) => "str",
            Value::Array(_) | Value::Object(_) => "list",
        };
        return Err(format!("'{kind}' object has no attribute 'get'"));
    };
    let mut said = |key: &str| match fields.remove(key) {
        Some(Value::String(said)) => said,
        Some(other) if value::truthy(&other) => value::str(&other),
        _ => String::new(),
    };
    let audio = said("audio_wav_b64");
    let mut words = said("words");
    if let Some((end, _)) = words.char_indices().nth(300) {
        words.truncate(end);
    }
    let private = fields.get("private").is_some_and(value::truthy);
    Ok(Asked { audio, words, private })
}

async fn transcribe(service: &Service, request: Request<Incoming>) -> Result<Map<String, Value>, String> {
    let _held = service.door.acquire().await.map_err(|closed| closed.to_string())?;
    let body = body(request).await?;
    let (samples, words, private) = sys::blocking(move || {
        let asked = asked(&body)?;
        Ok::<_, String>((wav::decode_wav_b64(&asked.audio)?, asked.words, asked.private))
    })
    .await
    .map_err(|died| died.to_string())??;
    let duration = f64::from(u32::try_from(samples.len()).map_err(|error| error.to_string())?) / 16_000.0;
    let (answer, heard) = oneshot::channel();
    let asked = Instant::now();
    let gone = "the recognizer has ended";
    service.jobs.send(Job { samples, words, asked, answer }).await.map_err(|_closed| gone.to_owned())?;
    let (heard, wait_ms, infer_ms) = heard.await.map_err(|_dropped| gone.to_owned())?;
    let heard = heard?;
    say(format_args!(
        "stt dur={duration:.2}s wait={wait_ms}ms infer={infer_ms}ms passes={} lang={} fb={} {}",
        heard.passes,
        heard.language,
        u8::from(heard.fallback_language),
        if private {
            format!("{} characters", heard.text.chars().count())
        } else {
            format!("text={}", velody_logic::py::text::repr_str(&heard.text.chars().take(80).collect::<String>()))
        }
    ));
    Ok(answer_of(heard, wait_ms, infer_ms, millis(asked.elapsed()), duration))
}

/// The answer, its fields in the order of the Python's.
#[must_use]
pub fn answer_of(heard: Heard, wait_ms: u64, infer_ms: u64, latency_ms: u64, duration: f64) -> Map<String, Value> {
    let tag = if heard.language == "ko" { "ko-KR" } else { "en-US" };
    // `round(duration, 3)`: correctly rounded from the decimal expansion, as Python does it.
    let rounded: f64 = format!("{duration:.3}").parse().unwrap_or(duration);
    [
        ("text", Value::from(heard.text)),
        ("language", Value::from(heard.language)),
        ("language_tag", Value::from(tag)),
        ("language_probability", Value::from(heard.language_probability)),
        ("detected_language", Value::from(heard.detected_language)),
        ("fallback_language", Value::from(heard.fallback_language)),
        ("passes", Value::from(heard.passes)),
        ("wait_ms", Value::from(wait_ms)),
        ("infer_ms", Value::from(infer_ms)),
        ("latency_ms", Value::from(latency_ms)),
        ("ok", Value::Bool(true)),
        ("duration_s", Value::from(rounded)),
        ("model", Value::from(MODEL_NAME)),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect()
}
