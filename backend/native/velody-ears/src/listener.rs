//! The two stage replies: movement as soon as the beat is known, then the placed words.

use crate::helper;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::io::{self, Write};
use std::num::NonZeroU16;
use std::path::Path;
use std::time::{Duration, Instant};
use velody_align::{BeatTracker, Ear, Roots, WIDTH, on_card};
use velody_logic::align::{self, Emission, Words};
use velody_logic::analyze::{self, LoudnessError};
use velody_logic::py::num;
use velody_logic::series::{self, Fault};
use velody_out::net::{self, HttpReq, Method, Redirects};

const RATE: usize = 44100;
const FPS: usize = 30;
const HOP: usize = 1470;

#[derive(Debug)]
pub enum Error {
    Tensor(velody_align::Error),
    Input(Fault),
    Outside(String),
}

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        Self::Input(fault)
    }
}

impl From<velody_align::Error> for Error {
    fn from(error: velody_align::Error) -> Self {
        Self::Tensor(error)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tensor(error) => error.fmt(f),
            Self::Input(fault) => f.write_str(fault.name()),
            Self::Outside(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Deserialize)]
struct Line {
    text: String,
    t: Option<f64>,
}

#[derive(Deserialize)]
struct Request {
    id: u64,
    audio: String,
    lines: Option<Vec<Line>>,
    partial: Option<bool>,
    agreed: Option<bool>,
    settle: Option<bool>,
    transcribe: Option<bool>,
}

impl Request {
    fn words(self) -> Words {
        Words {
            lines: self.lines.into_iter().flatten().map(|line| (line.text, line.t)).collect(),
            partial: self.partial.unwrap_or(false),
            transcribe: self.transcribe.unwrap_or(true),
            agreed: self.agreed.unwrap_or(false),
            settle: self.settle.unwrap_or(false),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Measurements {
    /// A plain 0 without beats.
    tempo: Value,
    beats: Vec<f64>,
    downbeats: Vec<usize>,
    downbeat_phase: usize,
    fps: usize,
    bass: Vec<f64>,
    mid: Vec<f64>,
    high: Vec<f64>,
    rms: Vec<f64>,
    onset: Vec<f64>,
    vocal: Vec<f64>,
    energy: Vec<f64>,
    sections: Vec<f64>,
    duration: f64,
}

fn round(value: f64, places: i64) -> Result<f64, Fault> {
    num::round_to(value, places).map_err(|_error| Fault::Overflow)
}

fn phase(bars: &[usize]) -> usize {
    let mut counts = [0_usize; 4];
    for &index in bars {
        if let Some(count) = counts.get_mut(index % 4) {
            *count = count.saturating_add(1);
        }
    }
    counts.iter().enumerate().max_by_key(|&(i, count)| (*count, std::cmp::Reverse(i))).map_or(0, |(i, _)| i)
}

fn volume(roots: &Roots, voice: &[f32], hop: usize) -> Result<Vec<f32>, Error> {
    if let Some(rms) = roots.loudness(voice, hop)? {
        return Ok(analyze::level(rms)?);
    }
    analyze::loudness(voice, hop, |v| roots.apply(v)).map_err(|error| match error {
        LoudnessError::Input(fault) => Error::Input(fault),
        LoudnessError::Kernel(error) => Error::Tensor(error),
    })
}

/// A spectrum and filter bank are independent of the voice separation model.
pub struct Meter {
    roots: Roots,
    fold: Vec<f32>,
}

impl Meter {
    pub fn load(native: &Path) -> Result<Self, Error> {
        Ok(Self { roots: Roots::load(native)?, fold: analyze::fold() })
    }

    pub fn measure(&self, mono: &[f32], voice: &[f32], beats: Vec<f64>, downbeats: Vec<usize>) -> Result<Measurements, Error> {
        if voice.len() != mono.len() {
            return Err(Fault::Value.into());
        }
        let duration = mono.len() as f64 / RATE as f64;
        let vocal = volume(&self.roots, voice, HOP)?;
        let n = vocal.len();
        let mut features = self.roots.features(mono, &self.fold)?;
        let mut rows = features.bands.chunks_exact(n.saturating_add(1));
        let mut next = || analyze::level(rows.next().ok_or(Fault::Index)?.to_vec());
        let (bass, mid, high, rms, onset) = (next()?, next()?, next()?, next()?, next()?);
        let mut energy = analyze::energy(&rms)?;
        energy.truncate(n);
        let sections = analyze::sections(&mut features.colour, &energy, &vocal, &beats, &downbeats, duration)?;
        let tempo = if beats.len() > 1 {
            let mut steps: Vec<_> = beats.array_windows().map(|[a, b]| b - a).collect();
            let period = series::median(&mut steps);
            if period == 0.0 {
                return Err(Fault::ZeroDivision.into());
            }
            round(60.0 / period, 2)?.into()
        } else {
            0.into()
        };
        let rounded = |row: Vec<f32>| row.into_iter().take(n).map(|q| round(f64::from(q), 3)).collect::<Result<Vec<_>, _>>();
        for q in &mut energy {
            *q = round(*q, 3)?;
        }
        Ok(Measurements {
            tempo,
            beats,
            downbeat_phase: phase(&downbeats),
            downbeats,
            fps: FPS,
            bass: rounded(bass)?,
            mid: rounded(mid)?,
            high: rounded(high)?,
            rms: rounded(rms)?,
            onset: rounded(onset)?,
            vocal: rounded(vocal)?,
            energy,
            sections,
            duration: round(duration, 3)?,
        })
    }
}

fn decode(path: &str) -> Result<Vec<[f32; 2]>, Error> {
    let raw = helper::output(
        ["ffmpeg", "-loglevel", "error", "-i", path, "-ac", "2", "-ar", "44100", "-f", "f32le", "-"].into_iter().map(Into::into).collect(),
    )
    .map_err(Error::Outside)?;
    let (frames, tail) = raw.as_chunks::<8>();
    if !tail.is_empty() || frames.is_empty() {
        return Err(Fault::Value.into());
    }
    Ok(frames.iter().map(|&[a, b, c, d, e, f, g, h]| [f32::from_le_bytes([a, b, c, d]), f32::from_le_bytes([e, f, g, h])]).collect())
}

#[derive(Deserialize)]
struct Transcript {
    #[serde(default)]
    text: String,
}

fn transcribe(samples: &[f32], port: NonZeroU16) -> Result<String, Error> {
    let audio = align::wav_b64(samples)?;
    let req = HttpReq {
        url: format!("http://127.0.0.1:{port}/transcribe").into(),
        method: Method::Post,
        body: Some(format!("{{\"audio_wav_b64\": \"{audio}\"}}").into_bytes()),
        redirects: Redirects::None,
        use_proxy: false,
        error_body: false,
        timeout_s: 30.0,
        ..HttpReq::default()
    };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| Error::Outside(e.to_string()))?;
    let answer = runtime.block_on(net::http_bytes(req)).map_err(|e| Error::Outside(e.to_string()))?;
    let result: Transcript = serde_json::from_slice(&answer).map_err(|e| Error::Outside(e.to_string()))?;
    Ok(result.text)
}

struct Listener {
    meter: Meter,
    pulse: BeatTracker,
    ear: Ear,
    card: bool,
    port: NonZeroU16,
}

impl Listener {
    fn hear(&mut self, request: Request, mut emit: impl FnMut(&Measurements) -> io::Result<()>) -> Result<Value, Error> {
        let mix = decode(&request.audio)?;
        let voice = self.ear.isolate(&mix)?;
        let mono: Vec<_> = mix.iter().map(|[left, right]| (left + right) * 0.5).collect();
        drop(mix);
        let scores = self.pulse.listen(&mono)?;
        let (beats, bars) = analyze::pulse(&scores.beat, &scores.downbeat)?;
        let measurements = self.meter.measure(&mono, &voice, beats, bars)?;
        emit(&measurements).map_err(|e| Error::Outside(e.to_string()))?;
        let mut sounds = self.ear.sounds(&voice, &mono)?;
        let env = volume(&self.meter.roots, &voice, RATE.div_euclid(align::FINE))?;
        align::hush(sounds.log.as_flattened_mut(), WIDTH, sounds.step, &env)?;
        let (prob, unlikely) = self.ear.probabilities(&sounds)?;
        let emission = Emission::new(sounds.log.as_flattened(), &prob, WIDTH, unlikely, self.card)?;
        let mut resampled: Option<Vec<f32>> = None;
        align::words(&emission, sounds.step, &env, &request.words(), measurements.duration, |start, end| {
            let audio = match &resampled {
                Some(audio) => audio,
                None => resampled.insert(self.ear.voice16(&voice)?),
            };
            let part = audio.get(start..end.min(audio.len())).ok_or(Fault::Index)?;
            transcribe(part, self.port)
        })
    }
}

fn send(out: &mut impl Write, answer: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *out, answer)?;
    out.write_all(b"\n")?;
    out.flush()
}

/// A request may fail after the first reply; the next request still uses the same models.
pub fn serve(native: &Path, port: NonZeroU16) -> Result<(), Error> {
    let mut listener =
        Listener { meter: Meter::load(native)?, pulse: BeatTracker::load(native)?, ear: Ear::load(native)?, card: on_card(native), port };
    let mut out = io::stdout().lock();
    let outside = |e: io::Error| Error::Outside(e.to_string());
    send(&mut out, &json!({"ready": true})).map_err(outside)?;
    for row in helper::requests(Duration::from_secs(1800)) {
        let request: Request = serde_json::from_slice(&row).map_err(|e| Error::Outside(e.to_string()))?;
        let id = request.id;
        let start = Instant::now();
        let took = || round(start.elapsed().as_secs_f64(), 2).unwrap_or_default();
        let result = listener.hear(request, |beats| send(&mut out, &json!({"id": id, "took": took(), "beats": beats})));
        match result {
            Ok(words) => {
                let Value::Object(words) = words else { return Err(Fault::Value.into()) };
                let mut answer = Map::from_iter([("id".to_owned(), id.into()), ("took".to_owned(), took().into())]);
                answer.extend(words);
                send(&mut out, &answer).map_err(outside)?;
            }
            Err(error) => {
                send(&mut out, &json!({"id": id, "error":error.to_string().chars().take(300).collect::<String>()})).map_err(outside)?
            }
        }
        listener.ear.rest();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tied_downbeat_phases_use_the_lower_residue() {
        assert_eq!(phase(&[3, 6, 7, 10]), 2);
        assert_eq!(phase(&[]), 0);
    }

    #[test]
    fn null_lines_preserve_the_transcription_decision() {
        let request: Request = serde_json::from_str(r#"{"id":9,"audio":"x","lines":null,"transcribe":false}"#).unwrap();
        let words = request.words();
        assert!(!words.transcribe && words.lines.is_empty());
    }
}
