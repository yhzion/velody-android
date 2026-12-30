use crate::args::{Args, Asked, NotAsked, base64, got};
use velody_logic::audio;

/// Audio as the models give it: numbers of 32 bits.
fn samples(args: &Args) -> Result<Vec<f32>, NotAsked> {
    let samples: Vec<f64> = args.read(0, "audio", None)?;
    let narrow = |x: f64| (f64::from(x as f32) == x).then_some(x as f32).ok_or_else(|| NotAsked("no number of 32 bits".to_owned()));
    samples.into_iter().map(narrow).collect()
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "f32_to_pcm16" => got(base64(&audio::f32_to_pcm16(&samples(args)?))),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
