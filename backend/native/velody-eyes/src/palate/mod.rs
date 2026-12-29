//! `palate.py`: hears what kind of music a recording is. One JSON request per line on stdin
//! (`{"id", "audio", "part": [from which second, how many] | null}`), answered on stdout by
//! `{"id", "took", "genre", "styles", "steps", "words", "every"}` or `{"id", "took", "error"}`.

mod genres;
mod reckon;
mod spectrum;

use crate::asked::{Requests, say};
use crate::ffmpeg;
use crate::onnx::{Net, Runtime};
use genres::Genres;
use serde_json::{Map, Value, json};
use spectrum::{BANDS, FPS, PATCH, RATE, Spectrum, patches};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use velody_logic::py::num::{float_str, round_to};
use velody_logic::sys;

/// Rows, 15 s, that MAEST gets at a time: half of what it could take, for a quarter of the work.
const LOOK: usize = 938;
/// Rows that MusiCNN sees at a time: 3 s.
const WIDE: usize = 187;
/// Patches at a time: more need more memory and no less time.
const BATCH: usize = 16;
/// A quarter of the machine, for a third of a second.
const THREADS: usize = 8;
/// After so long without a song it ends, as the ear does.
const IDLE: Duration = Duration::from_secs(1800);
/// So many looks stand for a whole song.
const LOOKS: usize = 6;
const STYLES: usize = 519;
const SENSE: usize = 768;
/// Numbers that Discogs-EffNet tells of one patch, and MusiCNN.
const EMBEDDING: usize = 1280;
const FEELING: usize = 200;

/// `VELODY_PALATE`, or where `tools/stage/palate/weights.py` puts them.
fn home() -> PathBuf {
    std::env::var_os("VELODY_PALATE").map_or_else(|| sys::home_dir().join(".local/share/velody/palate/weights"), PathBuf::from)
}

struct Labels {
    styles: Vec<String>,
    words: Vec<String>,
}

struct Palate {
    nets: BTreeMap<String, Net>,
    labels: Labels,
    genres: Genres,
    spectrum: Spectrum,
    runtime: tokio::runtime::Runtime,
}

impl Palate {
    fn new() -> Result<Self, String> {
        let home = home();
        let onnx = Runtime::load()?;
        let mut nets = BTreeMap::new();
        let found = std::fs::read_dir(&home).map_err(|why| format!("no weights at {}: {why}", home.display()))?;
        for entry in found {
            let file = entry.map_err(|why| why.to_string())?.path();
            let Some(name) = file.file_name().and_then(|name| name.to_str()).and_then(|name| name.strip_suffix(".onnx")) else {
                continue;
            };
            let heavy = file.metadata().map_err(|why| why.to_string())?.len() > 10_000_000;
            nets.insert(name.to_owned(), onnx.net(&file, if heavy { THREADS } else { 1 }, true)?);
        }
        let file = home.join("labels.json");
        let text = std::fs::read(&file).map_err(|why| format!("no labels at {}: {why}", file.display()))?;
        let read: Value = serde_json::from_slice(&text).map_err(|why| format!("{}: {why}", file.display()))?;
        let listed = |key: &str| {
            let list = read.get(key).and_then(Value::as_array).ok_or_else(|| format!("{}: no {key}", file.display()))?;
            Ok::<_, String>(list.iter().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>())
        };
        let labels = Labels { styles: listed("styles")?, words: listed("words")? };
        Ok(Self { nets, labels, genres: Genres::read()?, spectrum: Spectrum::new()?, runtime: ffmpeg::runtime()? })
    }

    fn net(&mut self, name: &str) -> Result<&mut Net, String> {
        self.nets.get_mut(name).ok_or_else(|| format!("'{name}'"))
    }

    /// `decode`: the recording, or the part of it, as mono sound of 16 kHz.
    fn decode(&self, audio: &str, part: Option<&Value>) -> Result<Vec<f32>, String> {
        let mut argv: Vec<String> = ["ffmpeg", "-loglevel", "error"].map(str::to_owned).into();
        // `str(part[0])`: a whole number without a point, any other as Python writes it.
        let number = |at: usize| {
            let one = part.and_then(|part| part.get(at)).ok_or_else(|| "list index out of range".to_owned())?;
            Ok::<_, String>(match one.as_i64() {
                Some(whole) => whole.to_string(),
                None => one.as_f64().map_or_else(|| one.as_str().unwrap_or_default().to_owned(), float_str),
            })
        };
        if part.is_some_and(|part| part.as_array().is_some_and(|part| !part.is_empty())) {
            argv.extend(["-ss".to_owned(), number(0)?, "-t".to_owned(), number(1)?]);
        }
        argv.extend(["-i", audio, "-ac", "1", "-ar"].map(str::to_owned));
        argv.extend([RATE.to_string()]);
        argv.extend(["-f", "f32le", "-"].map(str::to_owned));
        let raw = ffmpeg::output(&self.runtime, &argv)?;
        let (samples, rest) = raw.as_chunks::<4>();
        if !rest.is_empty() {
            return Err("buffer size must be a multiple of element size".to_owned());
        }
        Ok(samples.iter().map(|one| f32::from_le_bytes(*one)).collect())
    }

    /// How likely every style is, and every genre, on the average of a few looks from all over the recording.
    fn understand(&mut self, rows: &[f32]) -> Result<(Vec<f32>, Vec<f32>), String> {
        let height = rows.as_chunks::<BANDS>().0.len();
        let spare = height.saturating_sub(LOOK);
        let looks = if spare == 0 { 1 } else { LOOKS.min(height.div_ceil(LOOK)) };
        let mut styles = vec![0.0_f32; STYLES];
        let mut genres = vec![0.0_f32; self.genres.keys.len()];
        for look in 0..looks {
            // `numpy.linspace(0, spare, looks).astype(int)`
            let start = if look == looks.saturating_sub(1) {
                if looks == 1 { 0 } else { spare }
            } else {
                whole(spare, look, looks.saturating_sub(1))?
            };
            let from = start.saturating_mul(BANDS);
            let seen = rows.get(from..from.saturating_add(LOOK.min(height).saturating_mul(BANDS))).unwrap_or_default();
            let [logits, sense] = self.net("maest")?.run(&[1, seen.as_chunks::<BANDS>().0.len(), BANDS], seen, [0, 1])?;
            if logits.len() != STYLES || sense.len() != SENSE {
                return Err("maest told another number of things than it was made for".to_owned());
            }
            for (all, one) in styles.iter_mut().zip(&logits) {
                *all += 1.0 / (1.0 + (-one).exp());
            }
            for (all, one) in genres.iter_mut().zip(self.genres.of(&sense)) {
                *all += one;
            }
        }
        let looks = count(looks)?;
        styles.iter_mut().chain(&mut genres).for_each(|one| *one /= looks);
        Ok((styles, genres))
    }

    /// The outputs `out` of one network for so many things of `shape`, `BATCH` at a time, one after the other.
    fn ask(&mut self, name: &str, data: &[f32], shape: &[usize], out: usize) -> Result<Vec<f32>, String> {
        let one = shape.iter().try_fold(1_usize, |n, &side| n.checked_mul(side)).filter(|&n| n > 0).ok_or("invalid model input shape")?;
        let net = self.net(name)?;
        let mut sides = [&[0], shape].concat();
        let mut told = Vec::new();
        for batch in data.chunks(one.saturating_mul(BATCH)) {
            if let Some(many) = sides.first_mut() {
                *many = batch.len().checked_div(one).ok_or("invalid model input shape")?;
            }
            let [rows] = net.run(&sides, batch, [out])?;
            if told.is_empty() {
                told = rows;
            } else {
                told.extend_from_slice(&rows);
            }
        }
        Ok(told)
    }

    fn hear(&mut self, request: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let audio = request.get("audio").and_then(Value::as_str).ok_or_else(|| "'audio'".to_owned())?;
        let part = request.get("part").filter(|part| !part.is_null());
        let rows = self.spectrum.rows(&self.decode(audio, part)?)?;
        if count(rows.as_chunks::<BANDS>().0.len())? < 5.0 * to_f32(FPS) {
            return Err("too short to be judged".to_owned());
        }
        let (styles, genres) = self.understand(&rows)?;
        let (seen, many) = patches(&rows, PATCH);
        let sound = self.ask("effnet", &seen, &[PATCH, BANDS], 1)?;
        let (seen, _) = patches(&rows, WIDE);
        let feeling = self.ask("musicnn", &seen, &[WIDE, BANDS], 1)?;
        let words = self.ask("words", &sound, &[EMBEDDING], 0)?;
        let mut steps = Map::new();
        for (name, at) in [("dance", 0), ("female", 0), ("voice", 1), ("acoustic", 0), ("electronic", 0)] {
            let told = self.ask(name, &sound, &[EMBEDDING], 0)?;
            steps.insert(name.to_owned(), column(&told, many, at, |p| p)?);
        }
        // deam-msd-musicnn-2.json has the names of its two outputs the wrong way round: Slayer would be calm and glad
        let told = self.ask("deam", &feeling, &[FEELING], 0)?;
        let rows_of_feeling = feeling.as_chunks::<FEELING>().0.len();
        steps.insert("arousal".to_owned(), column(&told, rows_of_feeling, 0, |p| (p - 3.5) / 4.5)?);
        let told = self.ask("emomusic", &feeling, &[FEELING], 0)?;
        steps.insert("valence".to_owned(), column(&told, rows_of_feeling, 0, |p| (p - 2.5) / 4.0)?);

        let mut answer = Map::new();
        let genre = self.genres.keys.iter().zip(&genres).map(|(key, &p)| Ok((key.clone(), rounded(p, 3)?)));
        answer.insert("genre".to_owned(), Value::Object(genre.collect::<Result<_, String>>()?));
        let heard = self.labels.styles.iter().zip(&styles).filter(|&(_, &p)| p > 0.02);
        let heard = heard.map(|(name, &p)| Ok((name.clone(), rounded(p, 3)?)));
        answer.insert("styles".to_owned(), Value::Object(heard.collect::<Result<_, String>>()?));
        answer.insert("steps".to_owned(), Value::Object(steps));
        answer.insert("words".to_owned(), Value::Object(self.moods(&words, many)?));
        answer.insert("every".to_owned(), json!(128.0 / FPS));
        Ok(answer)
    }

    /// The twenty likeliest moods on the average of all patches, the likeliest first.
    fn moods(&self, told: &[f32], many: usize) -> Result<Map<String, Value>, String> {
        let wide = told.len().checked_div(many).ok_or("no mood predictions")?;
        let mut mean = vec![0.0_f32; wide];
        for row in told.chunks_exact(wide.max(1)) {
            mean.iter_mut().zip(row).for_each(|(all, one)| *all += one);
        }
        let many = count(many)?;
        mean.iter_mut().for_each(|one| *one /= many);
        let mut order: Vec<(&String, f32)> = self.labels.words.iter().zip(mean).collect();
        order.sort_by(|a, b| b.1.total_cmp(&a.1));
        order.into_iter().take(20).map(|(word, p)| Ok((word.clone(), rounded(p, 3)?))).collect()
    }
}

/// `spare * at / parts`, cut off.
fn whole(spare: usize, at: usize, parts: usize) -> Result<usize, String> {
    let step = count(spare)? / count(parts)?;
    let place = f64::from(u32::try_from(at).map_err(|why| why.to_string())?) * f64::from(step);
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "`astype(int)` of a place inside the recording")]
    let place = place as usize;
    Ok(place)
}

/// How many, as the number that divides a sum.
fn count(many: usize) -> Result<f32, String> {
    u32::try_from(many).map(to_f32_u32).map_err(|why| why.to_string())
}

#[expect(clippy::cast_possible_truncation, reason = "`numpy.float32` of a small number")]
fn to_f32(number: f64) -> f32 {
    number as f32
}

fn to_f32_u32(number: u32) -> f32 {
    to_f32(f64::from(number))
}

/// `round(float(p), digits)`.
fn rounded(p: f32, digits: i64) -> Result<Value, String> {
    round_to(f64::from(p), digits).map(Value::from).map_err(|why| why.to_string())
}

/// Column `at` of the rows that a network told, made of it what `of` says, between 0 and 1.
fn column(told: &[f32], rows: usize, at: usize, of: impl Fn(f32) -> f32) -> Result<Value, String> {
    let wide = told.len().checked_div(rows).ok_or("no predictions")?;
    let column = told.chunks_exact(wide.max(1)).map(|row| rounded(of(row.get(at).copied().unwrap_or_default()).clamp(0.0, 1.0), 2));
    column.collect::<Result<Vec<_>, _>>().map(Value::Array)
}

fn answer(palate: &mut Palate, row: &[u8]) -> Result<String, String> {
    let began = Instant::now();
    // A row that is no request ends the program, as in Python.
    let request: Map<String, Value> = serde_json::from_slice(row).map_err(|why| format!("no request: {why}"))?;
    let id = request.get("id").ok_or("a request without 'id'")?;
    let heard = palate.hear(&request).unwrap_or_else(|why| {
        sys::report(format_args!("palate: {why}"));
        Map::from_iter([("error".to_owned(), Value::from(why.chars().take(300).collect::<String>()))])
    });
    let took = round_to(began.elapsed().as_secs_f64(), 2).map_err(|why| why.to_string())?;
    let mut told = Map::from_iter([("id".to_owned(), id.clone()), ("took".to_owned(), Value::from(took))]);
    told.extend(heard);
    Ok(Value::Object(told).to_string())
}

pub(crate) fn serve() -> Result<(), String> {
    let mut palate = Palate::new()?;
    say(r#"{"ready": true}"#)?;
    for row in Requests::new(IDLE)? {
        say(&answer(&mut palate, &row)?)?;
    }
    Ok(())
}
