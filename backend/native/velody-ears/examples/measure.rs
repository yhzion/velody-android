//! Offline differential probe for the stage measurements, independently of voice or beat inference.

use serde::Deserialize;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use velody_ears::listener::Meter;

#[derive(Deserialize)]
struct Case {
    samples: PathBuf,
    beats: Vec<f64>,
    bars: Vec<usize>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let native = std::env::args_os().nth(1).map(PathBuf::from).ok_or("missing native directory")?;
    let meter = Meter::load(&native)?;
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let case: Case = serde_json::from_str(&line?)?;
        let raw = std::fs::read(&case.samples)?;
        let (frames, tail) = raw.as_chunks::<8>();
        if !tail.is_empty() {
            return Err("incomplete mono/voice pair".into());
        }
        let (mono, voice): (Vec<_>, Vec<_>) =
            frames.iter().map(|&[a, b, c, d, e, f, g, h]| (f32::from_le_bytes([a, b, c, d]), f32::from_le_bytes([e, f, g, h]))).unzip();
        let result = meter.measure(&mono, &voice, case.beats, case.bars)?;
        serde_json::to_writer(&mut out, &result)?;
        writeln!(out)?;
        out.flush()?;
    }
    Ok(())
}
