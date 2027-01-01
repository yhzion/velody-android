//! Her ears, her voice and her senses, asked as `stt_transcribe`, `overhear` and `tts_synthesize` of `voice_gateway.py` and
//! `senses.py` ask them. What is asked and what the answers mean stands in `velody_logic::{voice_gateway::services, senses}`.

use crate::{
    behind::Behind,
    net::{self, Headers, HttpReq, Method, OutError},
};
use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, PoisonError},
};
use velody_logic::senses::{self, DIM, Unreadable};
use velody_logic::sys;
use velody_logic::voice_gateway::services::{self, SOUNDS_KEPT, Unusable};

const EAR: &str = "http://127.0.0.1:8130/transcribe";
const SYNTHESIS: &str = "http://127.0.0.1:18765";
const SENSES: &str = "http://127.0.0.1:8131";
// How long each may stay silent, in seconds.
const EAR_S: f64 = 30.0;
const SYNTH_S: f64 = 60.0;
const FETCH_S: f64 = 30.0;
const SOUND_S: f64 = 4.0;
const JSON: Option<&str> = Some("application/json");

/// A GET without a body, a POST with one.
async fn ask(url: String, body: Option<Vec<u8>>, kind: Option<&str>, timeout_s: f64) -> Result<Vec<u8>, OutError> {
    let mut headers = Headers::default();
    if let Some(kind) = kind {
        headers.set("Content-Type", kind);
    }
    let method = if body.is_some() { Method::Post } else { Method::Get };
    net::http_bytes(HttpReq { url: url.into(), method, headers, body, timeout_s, error_body: false, ..HttpReq::default() }).await
}

/// Why nothing was heard or said.
#[derive(Debug)]
pub enum VoiceError {
    /// The service was not reached, was too slow or refused.
    Net(OutError),
    Answer(Unusable),
    /// The asking ended without telling how.
    Lost,
}

impl fmt::Display for VoiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Net(why) => write!(f, "{why}"),
            Self::Answer(why) => write!(f, "{why}"),
            Self::Lost => f.write_str("the asking was lost"),
        }
    }
}

impl std::error::Error for VoiceError {}

impl From<OutError> for VoiceError {
    fn from(error: OutError) -> Self {
        Self::Net(error)
    }
}

impl From<Unusable> for VoiceError {
    fn from(error: Unusable) -> Self {
        Self::Answer(error)
    }
}

/// Her ears and her voice. Only ordinary synthesis keeps sounds by their words.
pub struct Voice {
    synthesis: Option<Arc<str>>,
    sounds: Mutex<HashMap<String, Arc<Vec<f32>>>>,
    behind: Behind,
}

impl Default for Voice {
    fn default() -> Self {
        Self::at(SYNTHESIS)
    }
}

fn local_service(base: &str) -> Option<String> {
    let port = base.strip_suffix('/').unwrap_or(base).strip_prefix("http://127.0.0.1:")?;
    if !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = port.parse::<std::num::NonZeroU16>().ok()?;
    Some(format!("http://127.0.0.1:{port}"))
}

#[derive(serde::Deserialize)]
struct Health {
    private_synthesis: bool,
}

fn private_request(url: String, limit: usize, timeout_s: f64) -> HttpReq {
    HttpReq {
        url: url.into(),
        timeout_s,
        max_bytes: Some(limit),
        redirects: net::Redirects::None,
        use_proxy: false,
        decode: net::Decode::Raw,
        error_body: false,
        ..HttpReq::default()
    }
}

async fn private_response(request: HttpReq) -> Option<net::HttpResp> {
    let within = std::time::Duration::from_secs_f64(request.timeout_s);
    let reply = tokio::time::timeout(within, net::http(request)).await.ok()?.ok()?;
    (reply.status == 200).then_some(reply)
}

impl Voice {
    /// Only a port may vary, not the host, scheme, path, credentials or query. A bad override disables synthesis.
    pub fn at(base: &str) -> Self {
        let synthesis = local_service(base).map(Arc::from);
        Self { synthesis, sounds: Mutex::default(), behind: Behind::default() }
    }

    /// Positive opt-in only. A slow, missing or older service leaves the phone in screen-only mode.
    pub async fn private_synthesis(&self) -> bool {
        let Some(base) = &self.synthesis else { return false };
        let request = private_request(format!("{base}/health"), 16 * 1024, 0.5);
        let Some(reply) = private_response(request).await else { return false };
        let net::HttpValue::Raw(bytes) = reply.value else { return false };
        // Serde can also read a struct from a positional array. Only a named field grants this capability.
        bytes.trim_ascii_start().starts_with(b"{") && serde_json::from_slice::<Health>(&bytes).is_ok_and(|health| health.private_synthesis)
    }

    /// A single in-memory response, never a cache key, file or follow-up URL. Cancellation drops the exchange.
    pub async fn synthesize_private(&self, text: &str) -> Option<Vec<f32>> {
        // The service may have changed since the welcome. Never give an older one the words.
        if !self.private_synthesis().await {
            return None;
        }
        let base = self.synthesis.as_deref()?;
        let mut request = private_request(format!("{base}/synth-private"), 8 * 1024 * 1024, SYNTH_S);
        request.method = Method::Post;
        request.headers.set("Content-Type", "application/json");
        request.body = Some(services::synth_request(text).into_bytes());
        let reply = private_response(request).await?;
        let has = |key: &str, expected: &str| {
            reply.headers.iter().any(|(name, value)| name.eq_ignore_ascii_case(key) && value.trim().eq_ignore_ascii_case(expected))
        };
        if !has("Content-Type", "audio/wav") || !has("Cache-Control", "no-store") {
            return None;
        }
        let net::HttpValue::Raw(file) = reply.value else { return None };
        let (samples, rate) = velody_logic::voice_gateway::wave::whole(&file)?;
        // Bound also the resampled size before asking the decoder to allocate it.
        if !(8_000..=96_000).contains(&rate) || samples.len() > usize::try_from(rate).ok()?.saturating_mul(240) {
            return None;
        }
        services::spoken(&file).ok()
    }

    /// What is said in a WAV file.
    pub async fn transcribe(&self, wav: &[u8]) -> Result<String, VoiceError> {
        self.ear(services::ear_request(wav, None)).await
    }

    /// What is said around him: with the names and terms that are likely to occur, and without a trace in the log of the recogniser.
    pub async fn overhear(&self, wav: &[u8], words: &str) -> Result<String, VoiceError> {
        self.ear(services::ear_request(wav, Some(words))).await
    }

    async fn ear(&self, body: String) -> Result<String, VoiceError> {
        let heard = self.behind.start(async move {
            let answer = ask(EAR.into(), Some(body.into_bytes()), JSON, EAR_S).await?;
            Ok::<_, VoiceError>(services::heard(&answer)?)
        });
        heard.await.unwrap_or(Err(VoiceError::Lost))
    }

    /// `text` in her voice, at 24 kHz. A sound is kept once somebody has waited for it to its end.
    pub async fn synthesize(&self, text: &str) -> Result<Arc<Vec<f32>>, VoiceError> {
        if let Some(sound) = self.kept(text) {
            return Ok(sound);
        }
        let base = self.synthesis.clone().ok_or(Unusable("no local synthesis service"))?;
        let body = services::synth_request(text).into_bytes();
        let made = self.behind.start(async move {
            let answer = ask(format!("{base}/synth"), Some(body), JSON, SYNTH_S).await?;
            let file = ask(services::sound_address(&base, &answer)?, None, None, FETCH_S).await?;
            Ok::<_, VoiceError>(Arc::new(services::spoken(&file)?))
        });
        let sound = made.await.unwrap_or(Err(VoiceError::Lost))?;
        self.keep(text, Arc::clone(&sound));
        Ok(sound)
    }

    fn kept(&self, text: &str) -> Option<Arc<Vec<f32>>> {
        self.sounds.lock().unwrap_or_else(PoisonError::into_inner).get(text).cloned()
    }

    fn keep(&self, text: &str, sound: Arc<Vec<f32>>) {
        let mut sounds = self.sounds.lock().unwrap_or_else(PoisonError::into_inner);
        if sounds.len() > SOUNDS_KEPT {
            sounds.clear();
        }
        sounds.insert(text.to_owned(), sound);
        drop(sounds);
    }

    /// Waits for what is still being asked.
    pub async fn settle(&self) {
        self.behind.settle().await;
    }
}

/// Why the senses could not tell.
#[derive(Debug)]
pub enum SensesError {
    Net(OutError),
    Answer(Unreadable),
    /// The asking ended without telling how.
    Lost,
}

impl SensesError {
    /// Whether whoever searches by meaning goes on with the letters: the Python caught `OSError`, `ValueError` and `KeyError`, and
    /// a body cut short is none of them.
    pub fn letters_must_do(&self) -> bool {
        match self {
            Self::Net(why) => !why.body_cut(),
            Self::Answer(why) => why.letters_must_do(),
            Self::Lost => false,
        }
    }
}

impl fmt::Display for SensesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Net(why) => write!(f, "{why}"),
            Self::Answer(why) => write!(f, "{why}"),
            Self::Lost => f.write_str("the asking was lost"),
        }
    }
}

impl std::error::Error for SensesError {}

impl From<OutError> for SensesError {
    fn from(error: OutError) -> Self {
        Self::Net(error)
    }
}

impl From<Unreadable> for SensesError {
    fn from(error: Unreadable) -> Self {
        Self::Answer(error)
    }
}

/// The line to the senses. They may be away: whoever asks must go on without an answer.
pub struct Senses {
    url: String,
    behind: Behind,
}

impl Senses {
    /// At `VELODY_SENSES`, or where the service of this machine listens.
    pub fn from_env() -> Self {
        Self::at(sys::env_var("VELODY_SENSES").unwrap_or_else(|_absent| SENSES.into()))
    }

    pub fn at(url: String) -> Self {
        Self { url, behind: Behind::default() }
    }

    async fn post<T: Send + 'static>(
        &self,
        path: &str,
        body: Vec<u8>,
        within: f64,
        read: fn(&[u8]) -> Result<T, Unreadable>,
    ) -> Result<T, SensesError> {
        let url = format!("{}{path}", self.url);
        let told = self.behind.start(async move { Ok::<_, SensesError>(read(&ask(url, Some(body), None, within).await?)?) });
        told.await.unwrap_or(Err(SensesError::Lost))
    }

    /// The share of `audio` (24 kHz, -1..1) in which each kind of sound can be heard: "speech", "singing", "music", "hymn",
    /// "sermon", "meeting", "chat", "crowd", "car".
    pub async fn sound(&self, audio: &[f32]) -> Result<Vec<(String, f64)>, SensesError> {
        self.post("/sound", senses::sound_request(audio), SOUND_S, senses::sounds).await
    }

    /// One row for each text; the more two rows point the same way, the closer their meaning. A question is read otherwise than
    /// what may answer it.
    pub async fn mean(&self, texts: &[&str], question: bool, within: f64) -> Result<Vec<[f32; DIM]>, SensesError> {
        self.post("/mean", senses::mean_request(texts, question).into_bytes(), within, senses::vectors).await
    }

    /// Waits for what is still being asked.
    pub async fn settle(&self) {
        self.behind.settle().await;
    }
}

#[cfg(test)]
mod android_task_tests {
    use super::local_service;

    #[test]
    fn the_override_can_only_change_the_loopback_port() {
        assert_eq!(local_service("http://127.0.0.1:24321/").as_deref(), Some("http://127.0.0.1:24321"));
        for address in [
            "",
            "http://127.0.0.1:0",
            "http://127.0.0.1:65536",
            "http://localhost:1234",
            "http://127.0.0.2:1234",
            "http://127.0.0.1:1234@other.invalid",
            "http://127.0.0.1:1234/synth",
            "http://127.0.0.1:1234?x=1",
            "http://127.0.0.1:1234#other",
            "https://127.0.0.1:1234",
            "http://other.invalid:1234",
        ] {
            assert_eq!(local_service(address), None, "{address}");
        }
    }
}
