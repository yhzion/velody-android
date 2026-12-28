use crate::args::{Args, Asked, NotAsked, base64, got};
use crate::helpers::{answer, map};
use velody_logic::haru_realtime::{self as haru, Template};

/// Audio as the models give it: numbers of 32 bits.
fn audio(args: &Args) -> Result<Vec<f32>, NotAsked> {
    let samples: Vec<f64> = args.read(0, "audio", None)?;
    let narrow = |x: f64| (f64::from(x as f32) == x).then_some(x as f32).ok_or_else(|| NotAsked("no number of 32 bits".to_owned()));
    samples.into_iter().map(narrow).collect()
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "render_card" => {
            let template: Option<Template> = args.read(1, "template", Some(None))?;
            answer(haru::render_card(&map(args, 0, "card")?, &template.unwrap_or_else(Template::korean)))
        }
        "f32_to_pcm16" => got(base64(&haru::f32_to_pcm16(&audio(args)?))),
        "wav_data_uri" => answer(haru::wav_data_uri(&audio(args)?)),
        "_error_message" => got(haru::error_message(&map(args, 0, "event")?)),
        "_error_code" => got(haru::error_code(&map(args, 0, "event")?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
