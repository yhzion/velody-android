//! What faster-whisper 1.2.1 decides around the model, and `transcribe_audio` of `voice_service.py` around that, decision by
//! decision for the settings the service uses: one language guess, windows of 30 s, greedy search at temperature 0, no
//! timestamps, no voice filter, hot words, no text carried from window to window.

use velody_logic::py::text;

use crate::mel::{Extractor, Mel, Product, WINDOW};

/// The longest answer and prompt together.
const MAX_LENGTH: usize = 448;
/// `max_length // 2`: the most hot words, plus one.
const HALF: usize = 224;
/// What the model does with `beam_size`, `patience`, the sampling and the first timestamp (field for field
/// `VelodyDecoding` of `shim/ct2.cpp`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decoding {
    pub beam_size: usize,
    pub patience: f32,
    pub max_length: usize,
    pub max_initial_timestamp_index: usize,
    pub temperature: f32,
    pub hypotheses: usize,
    pub sampling_topk: usize,
}

/// Greedy search at temperature 0.
pub const GREEDY: Decoding = Decoding {
    beam_size: 1,
    patience: 1.0,
    max_length: MAX_LENGTH,
    max_initial_timestamp_index: 50,
    temperature: 1.0,
    hypotheses: 1,
    sampling_topk: 1,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Generated {
    pub ids: Vec<u32>,
    pub score: f32,
    pub no_speech: f32,
}

/// The model.
pub trait Engine {
    type Encoded;
    /// One window of log-mel bands, its rows one after another.
    ///
    /// # Errors
    /// What the model runtime says.
    fn encode(&mut self, window: Vec<f32>) -> Result<Self::Encoded, String>;
    /// Language tokens (`<|ko|>`) and their chances, the most likely first.
    ///
    /// # Errors
    /// What the model runtime says.
    fn languages(&mut self, encoded: &Self::Encoded) -> Result<Vec<(String, f32)>, String>;
    /// # Errors
    /// What the model runtime says.
    fn generate(&mut self, encoded: &Self::Encoded, prompt: &[u32], suppressed: &[i32], how: &Decoding) -> Result<Generated, String>;
}

/// The tokenizer of the model.
pub trait Words {
    fn id(&self, token: &str) -> Option<u32>;
    /// Without the special tokens.
    ///
    /// # Errors
    /// What the tokenizer says.
    fn encode(&self, text: &str) -> Result<Vec<u32>, String>;
    /// # Errors
    /// What the tokenizer says.
    fn decode(&self, ids: &[u32]) -> Result<String, String>;
}

/// What the tokenizer's special tokens are, and what is never to be said.
#[derive(Debug, Clone)]
pub struct Specials {
    eot: u32,
    sot: u32,
    sot_prev: u32,
    transcribe: u32,
    timestamps: u32,
    no_timestamps: u32,
    pub suppressed: Vec<i32>,
}

impl Specials {
    /// `get_suppressed_tokens(tokenizer, [-1])` with `Tokenizer.non_speech_tokens`, and the ids of the special tokens.
    ///
    /// # Errors
    /// The vocabulary lacks a token.
    pub fn of(words: &dyn Words) -> Result<Self, String> {
        let id = |token: &str| words.id(token).ok_or_else(|| format!("the vocabulary has no {token}"));
        let first = |said: &str| words.encode(said)?.first().copied().ok_or_else(|| format!("no token for {said:?}"));
        let mut quiet = vec![first(" -")?, first(" '")?];
        const SINGLE: &str = "\"#()*+/:;<=>@[\\]^_`{|}~「」『』";
        const WORDS: [&str; 20] =
            ["<<", ">>", "<<<", ">>>", "--", "---", "-(", "-[", "('", "(\"", "((", "))", "(((", ")))", "[[", "]]", "{{", "}}", "♪♪", "♪♪♪"];
        const MUSIC: &str = "♩♪♫♬♭♮♯";
        let mut buffer = [0; 4];
        let mut symbols: Vec<(String, bool)> = SINGLE.chars().map(|c| (c.encode_utf8(&mut buffer).to_owned(), false)).collect();
        symbols.extend(WORDS.iter().map(|word| ((*word).to_owned(), false)));
        symbols.extend(MUSIC.chars().map(|c| (c.to_string(), true)));
        for (symbol, always) in &symbols {
            for said in [symbol.clone(), format!(" {symbol}")] {
                let tokens = words.encode(&said)?;
                if let [only, rest @ ..] = tokens.as_slice()
                    && (rest.is_empty() || *always)
                {
                    quiet.push(*only);
                }
            }
        }
        let transcribe = id("<|transcribe|>")?;
        let sot = id("<|startoftranscript|>")?;
        let sot_prev = id("<|startofprev|>")?;
        let no_timestamps = id("<|notimestamps|>")?;
        let no_speech = id("<|nospeech|>").or_else(|_missing| id("<|nocaptions|>"))?;
        quiet.extend([transcribe, id("<|translate|>")?, sot, sot_prev, id("<|startoflm|>")?, no_speech]);
        quiet.sort_unstable();
        quiet.dedup();
        let suppressed =
            quiet.into_iter().map(|token| i32::try_from(token).map_err(|error| error.to_string())).collect::<Result<_, _>>()?;
        Ok(Self {
            eot: id("<|endoftext|>")?,
            sot,
            sot_prev,
            transcribe,
            timestamps: no_timestamps.saturating_add(1),
            no_timestamps,
            suppressed,
        })
    }
}

/// The model and what goes with it.
pub struct Recognizer<E, W, P> {
    pub engine: E,
    pub words: W,
    pub product: P,
    pub mel: Extractor,
    pub specials: Specials,
}

/// One pass over a recording.
struct Pass {
    text: String,
    language: String,
    chance: f64,
}

/// What `transcribe_audio` answers (without its times).
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub text: String,
    pub language: String,
    pub language_probability: f64,
    pub detected_language: String,
    pub fallback_language: bool,
    pub passes: u8,
}

impl<E: Engine, W: Words, P: Product> Recognizer<E, W, P> {
    /// One Whisper pass when the detected language stands; a second, Korean, pass only when the first was not Korean with
    /// enough confidence (a short clip is often taken for another language).
    ///
    /// # Errors
    /// What the model or the tokenizer says.
    pub fn transcribe(&mut self, samples: &[f32], hot_words: &str) -> Result<Heard, String> {
        let Pass { mut text, language: detected, chance } = self.run(samples, None, hot_words)?;
        let mut language = detected.clone();
        let (mut fallback, mut passes) = (false, 1);
        if !(detected == "ko" && chance >= 0.5) && (!matches!(detected.as_str(), "ko" | "en") || chance < 0.5 || text.is_empty()) {
            fallback = true;
            "ko".clone_into(&mut language);
            text = self.run(samples, Some("ko"), hot_words)?.text;
            passes = 2;
        }
        Ok(Heard { text, language, language_probability: chance, detected_language: detected, fallback_language: fallback, passes })
    }

    /// One pass in a language that is given, its text only: the warm-up.
    ///
    /// # Errors
    /// What the model or the tokenizer says.
    pub fn run_language(&mut self, samples: &[f32], language: &str) -> Result<String, String> {
        Ok(self.run(samples, Some(language), "")?.text)
    }

    /// `WhisperModel.transcribe` and the reading of all its segments.
    fn run(&mut self, samples: &[f32], language: Option<&str>, hot_words: &str) -> Result<Pass, String> {
        let mel = self.mel.features(samples, &self.product)?;
        let (language, chance) = match language {
            Some(language) => (language.to_owned(), 1.0),
            None => self.detect(&mel)?,
        };
        let token = self.words.id(&format!("<|{language}|>")).ok_or_else(|| format!("'{language}' is not a valid language code"))?;
        let text = self.segments(&mel, token, hot_words)?;
        Ok(Pass { text, language, chance })
    }

    fn detect(&mut self, mel: &Mel) -> Result<(String, f64), String> {
        let encoded = self.engine.encode(mel.window(0, mel.frames)?)?;
        let languages = self.engine.languages(&encoded)?;
        let (token, chance) = languages.first().ok_or("the model knows no language")?;
        // `token[2:-2]` of `<|ko|>`.
        let code = token.get(2..token.len().saturating_sub(2)).unwrap_or_default();
        Ok((code.to_owned(), f64::from(*chance)))
    }

    /// `get_prompt` with no previous text: the hot words behind `<|startofprev|>`, then the start of the transcript.
    fn prompt(&self, language: u32, hot_words: &str) -> Result<Vec<u32>, String> {
        let specials = &self.specials;
        let mut prompt = Vec::new();
        if !hot_words.is_empty() {
            prompt.push(specials.sot_prev);
            let mut hot = self.words.encode(&format!(" {}", text::strip(hot_words)))?;
            if hot.len() >= HALF {
                hot.truncate(HALF.saturating_sub(1));
            }
            prompt.append(&mut hot);
        }
        prompt.extend([specials.sot, language, specials.transcribe, specials.no_timestamps]);
        Ok(prompt)
    }

    /// `generate_segments`: the texts of the segments, stripped and joined by spaces.
    fn segments(&mut self, mel: &Mel, language: u32, hot_words: &str) -> Result<String, String> {
        let content = mel.frames.saturating_sub(1);
        let prompt = self.prompt(language, hot_words)?;
        let mut said = Vec::new();
        let mut seek = 0;
        while seek < content {
            let size = WINDOW.min(content.saturating_sub(seek));
            let encoded = self.engine.encode(mel.window(seek, size)?)?;
            let result = self.engine.generate(&encoded, &prompt, &self.specials.suppressed, &GREEDY)?;
            let length = result.ids.len();
            let count = u32::try_from(length).map_err(|error| error.to_string())?;
            // `score * len ** 1.0 / (len + 1)`, in float64 as Python reckons it.
            let mean = f64::from(result.score) * f64::from(count) / (f64::from(count) + 1.0);
            // Nothing is said, and the model is not sure of its words either: no segment.
            if f64::from(result.no_speech) > 0.6 && mean <= -1.0 {
                seek = seek.saturating_add(size);
                continue;
            }
            let (pieces, advance) = split(&result.ids, self.specials.timestamps, size);
            for piece in pieces {
                let text = self.words.decode(&piece.iter().copied().filter(|id| *id < self.specials.eot).collect::<Vec<_>>())?;
                let text = text::strip(&text);
                if !text.is_empty() {
                    said.push(text.to_owned());
                }
            }
            // A window that would be heard again and again moves on whole.
            seek = seek.saturating_add(if advance == 0 { size } else { advance });
        }
        Ok(text::strip(&said.join(" ")).to_owned())
    }
}

/// `_split_segments_by_timestamps`: the answer cut where two timestamps follow each other, and how far the next window
/// begins. Without timestamps in the prompt the model still may say one.
fn split(ids: &[u32], timestamps: u32, size: usize) -> (Vec<&[u32]>, usize) {
    let stamp = |at: usize| ids.get(at).is_some_and(|id| *id >= timestamps);
    let single_ending = ids.len() >= 2 && !stamp(ids.len().saturating_sub(2)) && stamp(ids.len().saturating_sub(1));
    let mut cuts: Vec<usize> = (1..ids.len()).filter(|at| stamp(*at) && stamp(at.saturating_sub(1))).collect();
    if cuts.is_empty() {
        return (vec![ids], size);
    }
    if single_ending {
        cuts.push(ids.len());
    }
    let mut pieces = Vec::with_capacity(cuts.len());
    let mut from = 0;
    for cut in cuts {
        let piece = ids.get(from..cut).unwrap_or_default();
        // A segment of no length (it starts and ends on the same timestamp) says nothing.
        if piece.first() != piece.last() {
            pieces.push(piece);
        }
        from = cut;
    }
    // A timestamp is 20 ms, two frames.
    let last = ids.get(from.saturating_sub(1)).map_or(0, |id| id.saturating_sub(timestamps));
    let advance = if single_ending { size } else { usize::try_from(last).unwrap_or(0).saturating_mul(2) };
    (pieces, advance)
}
