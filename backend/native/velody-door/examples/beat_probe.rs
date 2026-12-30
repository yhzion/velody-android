//! Offline companion to tools/ears-model/probe_beats.py. Only the harness supplies files, never an audio request.

use serde::Deserialize;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;
use velody_align::BeatTracker;
use velody_logic::analyze;

type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Request {
    Compare(usize),
    Listen(usize),
}

fn samples(path: &Path) -> io::Result<Vec<f32>> {
    let bytes = fs::read(path)?;
    let (all, tail) = bytes.as_chunks::<4>();
    if !tail.is_empty() {
        return Err(io::Error::other("incomplete float32 sample"));
    }
    Ok(all.iter().copied().map(f32::from_le_bytes).collect())
}

fn verify(path: &Path, label: &str, actual: &[f32]) -> Result<()> {
    let expected = samples(&path.with_extension(label))?;
    if expected.len() != actual.len() {
        return Err(format!("{label}: expected {} values, got {}", expected.len(), actual.len()).into());
    }
    if let Some(i) = expected.iter().zip(actual).position(|(a, b)| a.to_bits() != b.to_bits()) {
        let count = expected.iter().zip(actual).filter(|(a, b)| a.to_bits() != b.to_bits()).count();
        return Err(format!("{label}: {count} bit differences, first at {i}").into());
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let mut tracker = BeatTracker::load(&args.next().ok_or("missing native installation")?)?;
    let inputs = args.map(|path| samples(&path).map(|audio| (path, audio))).collect::<io::Result<Vec<_>>>()?;
    let mut out = io::stdout().lock();
    writeln!(out, "ready")?;
    out.flush()?;
    for row in io::stdin().lock().lines() {
        let request = serde_json::from_str::<Request>(&row?)?;
        let index = match request {
            Request::Compare(i) | Request::Listen(i) => i,
        };
        let (path, mono) = inputs.get(index).ok_or("unknown input")?;
        let start = Instant::now();
        let logits = match request {
            Request::Compare(_) => {
                let audio = tracker.resample(mono)?;
                verify(path, "resampled", &audio)?;
                let mel = tracker.spectrogram(audio)?;
                verify(path, "mel", mel.as_flattened())?;
                let logits = tracker.predict(mel)?;
                verify(path, "beat", &logits.beat)?;
                verify(path, "downbeat", &logits.downbeat)?;
                logits
            }
            Request::Listen(_) => tracker.listen(mono)?,
        };
        let events = analyze::pulse(&logits.beat, &logits.downbeat).map_err(|fault| fault.name())?;
        let elapsed = start.elapsed().as_nanos();
        serde_json::to_writer(&mut out, &(events, elapsed))?;
        writeln!(out)?;
        out.flush()?;
    }
    Ok(())
}
