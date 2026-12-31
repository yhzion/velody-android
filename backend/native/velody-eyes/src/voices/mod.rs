//! `velody-eyes voices OUT PARTS`: speaks a script with several voices of Libra-TTS into one WAV file, `tools/podcast/voices.py`. The
//! lines come as `[[voice, text], …]` on the standard input. Each line is kept in a folder of its own, under the same name as the
//! Python gives it, so that a line that was spoken is never spoken again.

mod text;
mod torch;

use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use tokenizers::Tokenizer;
use torch::{GROUPS, Graphs, Prompt, SAMPLES, Shape};
use velody_logic::mac::sha256_hex;
use velody_logic::py::num;
use velody_logic::py::text::{len_chars, lower};
use velody_logic::sys;
use velody_logic::voice_gateway::{sound, wave};

/// The revision the TTS server speaks with, so that Velody sounds here as everywhere. It is part of a line's name.
const MODEL: &str = ".cache/huggingface/hub/models--Ekam--Libra-TTS/snapshots/a29b9e64155bffd08966f180502ca412cb358c92";
const STYLE: &str = "documentary";
const PACE: &str = "fast";
const SEED: i64 = 1234;
/// Seconds between two lines of one voice, and where the other takes over.
const PAUSE_S: f64 = 0.15;
const TURN_S: f64 = 0.45;
/// Seconds between two utterances of one line.
const GAP_S: f64 = 0.3;
/// Utterances that are made in one go.
const TOGETHER: usize = 64;

#[derive(Deserialize)]
struct Stack {
    layers: i64,
    kv_heads: i64,
    head_dim: i64,
    hidden: i64,
    vocab: i64,
}

#[derive(Deserialize)]
struct Codec {
    sliding_window: i64,
    num_quantizers: i64,
    decode_upsample_rate: i64,
}

#[derive(Deserialize)]
struct Tokens {
    im_start: i64,
    im_end: i64,
    tts_pad: i64,
    tts_bos: i64,
    tts_eos: i64,
}

#[derive(Deserialize)]
struct Marks {
    pad: i64,
    bos: i64,
    think: i64,
    think_bos: i64,
    think_eos: i64,
}

#[derive(Deserialize)]
struct Language {
    id: i64,
    chars_per_second: f64,
}

#[derive(Deserialize)]
struct Voice {
    name: String,
    id: i64,
}

/// `config.json` of the model.
#[derive(Deserialize)]
struct Config {
    sample_rate: u32,
    frame_rate: f64,
    max_frames: usize,
    talker: Stack,
    predictor: Stack,
    codec: Codec,
    tokens: Tokens,
    codec_ids: Marks,
    languages: HashMap<String, Language>,
    voices: Vec<Voice>,
    styles: HashMap<String, Vec<String>>,
    paces: HashMap<String, String>,
}

struct Speaker {
    graphs: Graphs,
    words: Tokenizer,
    config: Config,
    korean: Language,
    style: Vec<i64>,
}

/// Python's `int`, of what is never below 0.
fn whole(x: f64) -> usize {
    usize::try_from(num::round_half_even(x.trunc())).unwrap_or(0)
}

fn silence(seconds: f64, rate: u32) -> usize {
    whole(f64::from(rate) * seconds)
}

impl Speaker {
    fn load(folder: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(folder.join("config.json")).map_err(|why| format!("no voice at {}: {why}", folder.display()))?;
        let mut config: Config = serde_json::from_str(&text).map_err(|why| why.to_string())?;
        let (groups, frame) = (config.codec.num_quantizers, config.codec.decode_upsample_rate);
        if usize::try_from(groups) != Ok(GROUPS) || usize::try_from(frame) != Ok(SAMPLES) {
            return Err("a voice of another kind".to_owned());
        }
        let (talker, near) = (&config.talker, &config.predictor);
        let shape = Shape {
            layers: talker.layers,
            kv: talker.kv_heads,
            side: talker.head_dim,
            hidden: talker.hidden,
            vocab: talker.vocab,
            near_layers: near.layers,
            near_kv: near.kv_heads,
            near_side: near.head_dim,
            groups,
            window: config.codec.sliding_window,
            frame,
        };
        let words = Tokenizer::from_file(folder.join("tokenizer.json")).map_err(|why| why.to_string())?;
        let korean = config.languages.remove("ko").ok_or("a voice without Korean")?;
        let style =
            config.styles.get(STYLE).and_then(|ways| ways.first()).zip(config.paces.get(PACE)).ok_or("a voice without this style")?;
        let style = ids(&words, &format!("<|im_start|>user\n{}, {}<|im_end|>\n", style.0, style.1))?;
        Ok(Self { graphs: Graphs::load(folder, &shape)?, words, korean, style, config })
    }

    /// Text and sound codes of an utterance: the style, the role, six places that steer, the text, and where the sound begins.
    fn prompt(&self, said: &str, voice: i64) -> Result<Prompt, String> {
        let (tokens, marks) = (&self.config.tokens, &self.config.codec_ids);
        let asked = ids(&self.words, &format!("<|im_start|>assistant\n{said}<|im_end|>\n<|im_start|>assistant\n"))?;
        let parts = asked.split_at_checked(3).and_then(|(role, rest)| Some((role, rest.split_last_chunk::<5>()?)));
        let fits = |(role, (_, [end, ..])): &(&[i64], (&[i64], &[i64; 5]))| role.first() == Some(&tokens.im_start) && *end == tokens.im_end;
        let (role, (said, _)) = parts.filter(fits).ok_or("unexpected template")?;
        let mut one = Prompt::default();
        let mut put = |text: i64, codec: Option<i64>| {
            one.text.push(text);
            one.codec.push(codec.unwrap_or(0));
            one.real.push(u8::from(codec.is_some()));
        };
        self.style.iter().chain(role).for_each(|&id| put(id, None));
        for mark in [marks.think, marks.think_bos, self.korean.id, marks.think_eos, voice] {
            put(tokens.tts_pad, Some(mark));
        }
        put(tokens.tts_bos, Some(marks.pad));
        said.iter().for_each(|&id| put(id, Some(marks.pad)));
        put(tokens.tts_eos, Some(marks.pad));
        put(tokens.tts_pad, Some(marks.bos));
        Ok(one)
    }

    /// `LibraTTS.synthesize`.
    fn say(&mut self, said: &str, voice: &str) -> Result<Vec<f32>, String> {
        let known = self.config.voices.iter().find(|one| one.name == lower(voice));
        let voice = known.ok_or_else(|| format!("unknown voice {voice}"))?.id;
        let utterances = text::utterances(said, self.korean.chars_per_second)?;
        let most = self.config.max_frames;
        let mut prompts = Vec::with_capacity(utterances.len());
        let mut lengths = Vec::with_capacity(utterances.len());
        for (said, nth) in utterances.iter().zip(0_i64..) {
            let frames = len_chars(said) as f64 / self.korean.chars_per_second * self.config.frame_rate;
            let seed = SEED.wrapping_mul(1_000_003).wrapping_add(nth.wrapping_mul(7919)) & 0x7FFF_FFFF;
            let cap = whole(frames * 2.5).saturating_add(75).min(most);
            prompts.push(Prompt { seed, cap: i64::try_from(cap).unwrap_or(i64::MAX), ..self.prompt(said, voice)? });
            lengths.push(frames);
        }
        let mut codes = Vec::with_capacity(prompts.len());
        for together in prompts.chunks(TOGETHER) {
            codes.extend(self.graphs.speak(together, most)?);
        }
        let mut out = Vec::new();
        for (nth, (codes, &frames)) in codes.iter().zip(&lengths).enumerate() {
            if nth > 0 {
                out.resize(out.len().saturating_add(silence(GAP_S, self.config.sample_rate)), 0.0);
            }
            let heard = self.graphs.sound(codes)?;
            out.extend_from_slice(ended(&heard, frames));
        }
        Ok(out)
    }
}

fn ids(words: &Tokenizer, text: &str) -> Result<Vec<i64>, String> {
    let said = words.encode(text, false).map_err(|why| why.to_string())?;
    Ok(said.get_ids().iter().map(|&id| i64::from(id)).collect())
}

/// `end_run_on`: once something was said, three and a half seconds of near silence end an utterance that does not stop by itself, though
/// not before three tenths of the frames it was thought to take.
fn ended(heard: &[f32], frames: f64) -> &[f32] {
    /// -50 dB.
    const SILENT: f64 = 1e-5;
    /// Frames of silence, and samples of it that are kept.
    const ENOUGH: usize = 44;
    const TAIL: usize = 8400;
    let (mut last, mut still) = (None, 0_usize);
    for (nth, frame) in heard.as_chunks::<SAMPLES>().0.iter().enumerate() {
        let next = nth.saturating_add(1);
        if sound::power(frame) > SILENT {
            (last, still) = (Some(next), 0);
        } else if let Some(last) = last {
            still = still.saturating_add(1);
            if still >= ENOUGH && next as f64 >= 0.3 * frames {
                let end = last.saturating_mul(SAMPLES).saturating_add(TAIL);
                return heard.get(..end).unwrap_or(heard);
            }
        }
    }
    heard
}

/// The model is loaded only when a line is not there yet.
struct Lines<'a> {
    parts: &'a Path,
    folder: PathBuf,
    model: String,
    speaker: Option<Speaker>,
}

impl Lines<'_> {
    /// The sound of a line and its rate.
    fn line(&mut self, voice: &str, said: &str) -> Result<(Vec<u8>, u32), String> {
        let name = sha256_hex(num::json_dumps(&json!([self.model, STYLE, PACE, SEED, voice, said]), true, false, false).as_bytes());
        let path = self.parts.join(format!("{name}.wav"));
        if let Ok(file) = std::fs::read(&path)
            && let Some((sound, rate)) = wave::whole(&file)
        {
            return Ok((sound.to_vec(), rate));
        }
        let speaker = match &mut self.speaker {
            Some(speaker) => speaker,
            none => none.insert(Speaker::load(&self.folder)?),
        };
        let heard = speaker.say(said, voice)?;
        let rate = speaker.config.sample_rate;
        let file = sound::wav_bytes(&heard, rate).map_err(|why| why.text().to_owned())?;
        sys::replace_file(&path, 0o666, &file).map_err(|why| why.to_string())?;
        let mut sound = Vec::with_capacity(heard.len().saturating_mul(2));
        sound::pcm16(&heard, &mut sound);
        Ok((sound, rate))
    }
}

pub(crate) fn speak(out: &Path, parts: &Path) -> Result<(), String> {
    let mut asked = String::new();
    std::io::stdin().read_to_string(&mut asked).map_err(|why| why.to_string())?;
    let asked: Vec<(String, String)> = serde_json::from_str(&asked).map_err(|why| why.to_string())?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(parts).map_err(|why| why.to_string())?;
    let home = sys::home_dir();
    let folder = std::env::var_os("VELODY_VOICES_DIR").map_or_else(|| home.join(".local/share/velody/voices/native"), PathBuf::from);
    let mut lines = Lines { parts, folder, model: home.join(MODEL).to_string_lossy().into_owned(), speaker: None };
    let mut all = Vec::new();
    // who spoke last, and the rate of the first line, which is that of the file
    let (mut last, mut first) = (None, 0);
    for (voice, said) in &asked {
        let (sound, rate) = lines.line(voice, said)?;
        if let Some(last) = last {
            let pause = silence(if last == voice { PAUSE_S } else { TURN_S }, rate);
            all.resize(all.len().saturating_add(pause.saturating_mul(2)), 0);
        } else {
            first = rate;
        }
        last = Some(voice);
        all.extend_from_slice(&sound);
    }
    let mut file = sound::wav_header(all.len(), first).map_err(|why| why.text().to_owned())?;
    file.append(&mut all);
    sys::replace_file(out, 0o666, &file).map_err(|why| why.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_silence_ends_an_utterance_only_late_enough() {
        let sound = |loud: usize, still: usize| [vec![0.1_f32; loud * SAMPLES], vec![0.0; still * SAMPLES]].concat();
        let cut = 2 * SAMPLES + 8400;
        for (loud, still, frames, left) in [
            (2, 44, 100.0, cut),
            (2, 43, 100.0, 45 * SAMPLES),
            (2, 44, 200.0, 46 * SAMPLES),
            (2, 60, 200.0, cut),
            (0, 60, 1.0, 60 * SAMPLES),
        ] {
            assert_eq!(ended(&sound(loud, still), frames).len(), left, "{loud} {still} {frames}");
        }
    }
}
