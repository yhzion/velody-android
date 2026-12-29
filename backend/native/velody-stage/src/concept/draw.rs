//! One look of a model at everything that was found (`draw_up`), the pictures the painter gets, and what the official video
//! does with light along the song (`course`).

use super::house::{House, Picture, Trouble, artist_of, blocking, named, told};
use super::look_up::{self, Evidence, Seen};
use super::models::Request;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use velody_logic::director::Object;
use velody_logic::music::names as music;
use velody_logic::song_concept::{self as rules, course as light, sheet as written, sources};
use velody_logic::sys;
use velody_out::net::StreamEvent;
use velody_pil::{Mode, Picture as Pixels, encode, filter, paste, resize};
use velody_serve::{Cancel, Queue, Turnstile, WhenFull};

/// A sheet that takes longer comes too late for the song.
const SHEET_S: f64 = 30.0;
const COURSE_S: f64 = 25.0;
const MOST_TOKENS: u32 = 1500;
/// The numbers 1 to 31 at 20 and `S0` to `S199` at 22 of Pillow's default font, as `ImageDraw.text` puts them around their
/// middle: per label `dx`, `dy`, width, height and the coverage of each pixel. Made by `W3/outside/concept/make_labels.py`.
const LABELS: &[u8] = include_bytes!("labels.bin");
/// Where the parts' labels begin.
const PART_LABELS: usize = 31;

/// What gets the sheet whenever another line of it is complete.
pub(crate) type Grow = Box<dyn Fn(BTreeMap<String, String>)>;

/// What `song_concept.course` is asked.
pub(crate) struct Course {
    pub track: Object,
    pub scenes: Vec<Value>,
    pub palette: Vec<String>,
    pub model: String,
    pub found: Option<Rc<Evidence>>,
}

/// `ImageDraw.text((x, y), .., fill="white", anchor="mm")` of one of the labels.
fn label(picture: &mut Pixels, index: usize, (x, y): (i32, i32)) -> Result<(), Trouble> {
    let mut rest = LABELS;
    let mut skip = index;
    let missing = || Trouble::other("ValueError");
    let (dx, dy, wide, high, mask) = loop {
        let &[dx, dy, wide, high, ref body @ ..] = rest else { return Err(missing()) };
        let length = usize::from(wide).saturating_mul(usize::from(high));
        let mask = body.get(..length).ok_or_else(missing)?;
        if skip == 0 {
            break (dx.cast_signed(), dy.cast_signed(), u32::from(wide), u32::from(high), mask);
        }
        skip = skip.saturating_sub(1);
        rest = body.get(length..).ok_or_else(missing)?;
    };
    let white = Pixels::new(Mode::RGB, wide, high, vec![255; mask.len().saturating_mul(3)])?;
    let cover = Pixels::new(Mode::L, wide, high, mask.to_vec())?;
    let at = (x.saturating_add(i32::from(dx)), y.saturating_add(i32::from(dy)));
    Ok(paste::paste_into(picture, &white, at, Some(&cover))?)
}

fn url(jpeg: &[u8]) -> Value {
    json!({"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg))}})
}

fn side(of: usize) -> Result<u32, Trouble> {
    u32::try_from(of).map_err(Trouble::other)
}

fn at(of: u32) -> Result<i32, Trouble> {
    i32::try_from(of).map_err(Trouble::other)
}

/// The frames of the video, four in a row, each with its number.
fn strip(frames: &[Picture], first: usize) -> Result<Vec<u8>, Trouble> {
    let (w, h): (u32, u32) = (320, 180);
    let rows = side(frames.len().div_ceil(4))?;
    let mut board = Pixels::zeros(Mode::RGB, w.saturating_mul(4), rows.saturating_mul(h))?;
    // a black box, both corners in it
    let box_ = Pixels::zeros(Mode::RGB, 35, 27)?;
    for (i, frame) in frames.iter().enumerate() {
        let column = side(i.checked_rem(4).unwrap_or(0))?;
        let row = side(i.checked_div(4).unwrap_or(0))?;
        let (x, y) = (at(column.saturating_mul(w))?, at(row.saturating_mul(h))?);
        paste::paste_into(&mut board, &resize(frame, (w, h), "BICUBIC", None, None)?, (x, y), None)?;
        paste::paste_into(&mut board, &box_, (x, y), None)?;
        let number = first.saturating_add(i);
        let index = number.checked_sub(1).filter(|index| *index < PART_LABELS).ok_or_else(|| Trouble::other("ValueError"))?;
        label(&mut board, index, (x.saturating_add(17), y.saturating_add(13)))?;
    }
    Ok(encode::encode_jpeg(&board, 85)?)
}

/// Each picture once: the covers, the video, then the artist.
async fn chosen(house: &House, pictures: &[Rc<Seen>]) -> Result<Vec<Rc<Seen>>, Trouble> {
    let kinds: Vec<_> = pictures.iter().map(|p| p.kind).collect();
    let shown: Vec<Picture> = pictures.iter().map(|p| Arc::clone(&p.picture)).collect();
    let same = house.darkroom.same;
    let kept = blocking(move || {
        let same = same(&shown);
        Ok(written::chosen(&kinds, same))
    })
    .await?;
    Ok(kept.into_iter().filter_map(|at| pictures.get(at).map(Rc::clone)).collect())
}

/// What the model is shown and told (`_question`).
async fn question(house: &House, track: &Object, found: &Evidence, pictures: &[Rc<Seen>]) -> Result<Vec<Value>, Trouble> {
    let mut out = Vec::new();
    // the words are read before any picture is made
    let lyrics = written::lyrics(track)?;
    if !pictures.is_empty() {
        let shown: Vec<Picture> = pictures.iter().map(|p| Arc::clone(&p.picture)).collect();
        let sheet = house.darkroom.sheet;
        out.push(url(&blocking(move || sheet(&shown, 3, 400)).await?));
    }
    if !found.frames.is_empty() {
        let (frames, first) = (found.frames.clone(), pictures.len().saturating_add(1));
        out.push(url(&blocking(move || strip(&frames, first)).await?));
    }
    let captions: Vec<(&str, &str)> = pictures.iter().map(|p| (p.caption.as_str(), p.source.as_str())).collect();
    let text = written::question(track, lyrics, &captions, found.frames.len(), found.official, &found.texts)?;
    out.push(json!({"type": "text", "text": text}));
    Ok(out)
}

/// The files of the artwork, once there are any.
#[derive(Default)]
struct Artwork {
    files: Option<String>,
    tone: Option<String>,
}

/// One sheet being written by two halves.
struct Drawing {
    house: Rc<House>,
    track: Object,
    found: Rc<Evidence>,
    pictures: Vec<Rc<Seen>>,
    question: Value,
    halves: RefCell<[String; 2]>,
    artwork: RefCell<Artwork>,
    /// Python's lock around the sheet so far.
    turn: Turnstile,
    grow: Grow,
}

/// `path.write_bytes(data)` as PIL's `save` writes: the whole file, or what a crash leaves of it.
fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    File::create(path)?.write_all(data)
}

/// The pictures that the painter gets beside his words, as files next to the sheet: only the cover and what the official
/// video shows. Whatever is not said to be empty of people goes as a blur of colours, in which nobody can be recognised or
/// copied (`_keep_artwork`). Returns their names and the first of them.
fn keep_artwork(kept: &Path, track: &Object, everything: &[Picture], picks: &[(usize, bool)]) -> Result<(String, Option<Pixels>), Trouble> {
    let mut names: Vec<String> = Vec::new();
    let mut first = None;
    for &(at, empty) in picks {
        let picture = everything.get(at).ok_or_else(|| Trouble::other("IndexError"))?;
        let (wide, high) = written::piece_size(picture.width, picture.height);
        if wide == 0 || high == 0 {
            return Err(Trouble::other("ValueError"));
        }
        let piece = resize(picture, (wide, high), "LANCZOS", None, None)?;
        let name = format!("{}-art{}.png", named(track)?, names.len().saturating_add(1));
        match fs::create_dir(kept) {
            Err(why) if why.kind() != io::ErrorKind::AlreadyExists => return Err(why.into()),
            _ => {}
        }
        let piece = if empty { piece } else { filter::gaussian_blur(&piece, written::BLUR)? };
        write(&kept.join(&name), &encode::encode_png(&piece)?)?;
        names.push(name);
        first.get_or_insert(piece);
    }
    Ok((names.join(" "), first))
}

/// Only the colours of the artwork, for a hand that is not its own (`_keep_tone`).
fn keep_tone(kept: &Path, track: &Object, piece: &Pixels) -> Result<String, Trouble> {
    let name = format!("{}-tone.png", named(track)?);
    let (wide, high) = written::tone_size(piece.width, piece.height);
    if wide == 0 || high == 0 {
        return Err(Trouble::other("ValueError"));
    }
    let small = resize(piece, (wide, high), "BICUBIC", None, None)?;
    write(&kept.join(&name), &encode::encode_png(&filter::gaussian_blur(&small, written::BLUR / 2.0)?)?)?;
    Ok(name)
}

impl Drawing {
    /// The sheet so far, with the files of its artwork in place of their numbers (`whole`).
    async fn whole(&self, text: String) -> Result<BTreeMap<String, String>, Trouble> {
        let sheet = rules::read_sheet(&text)?;
        if sheet.usable() && self.artwork.borrow().files.is_none() {
            let kinds: Vec<_> = self.pictures.iter().map(|p| p.kind).collect();
            let mut everything: Vec<Picture> = self.pictures.iter().map(|p| Arc::clone(&p.picture)).collect();
            if self.found.official {
                everything.extend(self.found.frames.iter().map(Arc::clone));
            }
            let picks = written::artwork(&sheet, &kinds, self.found.official, self.found.frames.len())?;
            let (kept, track) = (self.house.kept.clone(), self.track.clone());
            let (files, first) = blocking(move || keep_artwork(&kept, &track, &everything, &picks)).await?;
            self.artwork.borrow_mut().files = Some(files);
            let tone = match first {
                Some(first) => {
                    let (kept, track) = (self.house.kept.clone(), self.track.clone());
                    blocking(move || keep_tone(&kept, &track, &first)).await?
                }
                None => String::new(),
            };
            self.artwork.borrow_mut().tone = Some(tone);
        }
        let has = |kind| self.found.pictures.iter().any(|p| p.kind == kind);
        let artwork = self.artwork.borrow();
        let files = artwork.files.as_deref().unwrap_or_default();
        let tone = artwork.tone.as_deref().unwrap_or_default();
        Ok(written::whole(&sheet, has, files, tone, &self.found.report()))
    }

    /// Another delta of one half: when a line is complete, whoever waits gets the sheet.
    async fn heard(&self, half: usize, said: &str) -> Result<(), Trouble> {
        if let Some(mine) = self.halves.borrow_mut().get_mut(half) {
            mine.push_str(said);
        }
        if !said.contains('\n') {
            return Ok(());
        }
        let _turn = self.turn.enter().await;
        let so_far = written::so_far(&self.halves.borrow());
        let sheet = self.whole(so_far).await?;
        if written::usable(|key| sheet.get(key).map(String::as_str)) {
            (self.grow)(sheet);
        }
        Ok(())
    }

    /// One half, asked of the model that writes and, when that one fails, of those that see (`ask`). Whether it is there.
    async fn ask(&self, half: usize, model: &str, system: &str) -> Result<bool, Trouble> {
        for m in line_up(&self.house, model)? {
            if let Some(mine) = self.halves.borrow_mut().get_mut(half) {
                mine.clear();
            }
            let user = self.question.clone();
            let failed = stream(&self.house, &m, system, user, SHEET_S, |said| async move { self.heard(half, &said).await }).await;
            if let Err(why) = failed {
                let title = self.track.get("title").map(velody_logic::py::value::str).unwrap_or_default();
                sys::report(format_args!("song_concept: {title}: {m} did not look at the pictures: {:.160}", why.why));
                continue;
            }
            if let Some(mine) = self.halves.borrow_mut().get_mut(half) {
                mine.push('\n');
            }
            if half > 0 || written::usable_text(self.halves.borrow().first().map_or("", String::as_str))? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The model that writes and those that see, each once.
fn line_up(house: &House, model: &str) -> Result<Vec<String>, Trouble> {
    let mut models = vec![model.to_owned()];
    for one in house.choice.pool("eyes").map_err(Trouble::other)? {
        if !models.contains(&one) {
            models.push(one);
        }
    }
    Ok(models)
}

/// What the callback of a call tells.
enum Said {
    Text(String),
    End(Option<Trouble>),
}

/// `stream_model` with a timer that stops it after `patience_s`; each delta is handled before the next is read. An error of
/// the handling ends the call, as one raised out of `on_text` does.
async fn stream<F: Future<Output = Result<(), Trouble>>>(
    house: &House,
    model: &str,
    system: &str,
    user: Value,
    patience_s: f64,
    mut heard: impl FnMut(String) -> F,
) -> Result<(), Trouble> {
    let queue = Queue::<Said>::unbounded(); // the lines of an answer, as `for raw in r` holds them
    let stop = Cancel::new();
    let request = Request { model, system, user, max_tokens: MOST_TOKENS, effort: None, hurried: false };
    let (put, last) = (queue.clone(), queue.clone());
    let call = house.models.stream(request, stop.clone(), move |event| {
        if let StreamEvent::Delta(text) = event {
            drop(put.put(Said::Text(text), WhenFull::Refuse));
        }
    });
    let call = async move {
        let ended = call.await;
        drop(last.put(Said::End(ended.err().map(Trouble::other)), WhenFull::Refuse));
        std::future::pending::<Infallible>().await
    };
    let late = house.clock.sleep(patience_s);
    tokio::pin!(call, late);
    loop {
        tokio::select! {
            biased;
            said = queue.get() => match said {
                Said::Text(text) => heard(text).await?,
                Said::End(Some(why)) => return Err(why),
                Said::End(None) => return Ok(()),
            },
            () = &mut late, if !stop.is_cancelled() => stop.cancel(),
            never = &mut call => match never {},
        }
    }
}

/// `draw_up`: one look of a model at everything that was found. `grow` gets the sheet whenever another line of it is
/// complete. Empty when nobody could write the look.
pub(crate) async fn draw_up(
    house: Rc<House>,
    track: Object,
    found: Rc<Evidence>,
    model: String,
    grow: Grow,
) -> Result<BTreeMap<String, String>, Trouble> {
    let pictures = chosen(&house, &found.pictures).await?;
    let question = Value::Array(question(&house, &track, &found, &pictures).await?);
    let prompts = written::prompts(&house.outside.genres_asked());
    let drawing = Drawing {
        house,
        track,
        found,
        pictures,
        question,
        halves: RefCell::default(),
        artwork: RefCell::default(),
        turn: Turnstile::default(),
        grow,
    };
    // asked side by side: that is twice as fast
    let (look, meaning) = tokio::join!(drawing.ask(0, &model, &prompts[0]), drawing.ask(1, &model, &prompts[1]));
    let look = look?;
    meaning?;
    if !look {
        return Ok(BTreeMap::new());
    }
    let halves = drawing.halves.borrow().join("\n");
    drawing.whole(halves).await
}

// ---- what the official video does with light

/// `{"scenes": {number: what the video does there}, "turn", "chapters", "times"}`, or none when there is no official video.
pub(crate) async fn course(house: Rc<House>, asked: Course) -> Result<Option<Object>, Trouble> {
    let Course { track, scenes, palette, model, found } = asked;
    let (stills, length) = match found.as_ref().filter(|found| !found.stills.is_empty()) {
        None => {
            let title = music::clean_title(&told(&track, "title")?)?;
            let artist = artist_of(&track);
            let search = ["--flat-playlist".to_owned(), "--dump-single-json".to_owned(), sources::video_search(&title, &artist)];
            let listed = look_up::run_ytdlp(&house, &search).await?;
            let Some(video) = sources::official_of(&listed, &title, &artist)? else { return Ok(None) };
            if rules::other_video(&video.title)? || !video.published_by(&artist)? {
                return Ok(None);
            }
            let (stills, length) = look_up::stills(&house, &video.id).await?;
            (Rc::new(stills), length)
        }
        Some(found) if !found.official => return Ok(None),
        Some(found) => (Rc::clone(&found.stills), found.length),
    };
    if stills.len() < scenes.len().saturating_mul(2) {
        return Ok(None);
    }
    let parts = scenes.iter().map(light::Part::of).collect::<Result<Vec<_>, _>>()?;
    let timed: Vec<(f64, Picture)> = stills.iter().map(|(t, picture)| (*t, Arc::clone(picture))).collect();
    let (jpeg, parts, timed) = blocking(move || Ok((rows(&timed, &parts)?, parts, timed))).await?;
    let user = json!([url(&jpeg), {"type": "text", "text": format!("{} rows.", parts.len())}]);
    for m in line_up(&house, &model)? {
        let said = RefCell::new(String::new());
        let asked = stream(&house, &m, light::COURSE, user.clone(), COURSE_S, |text| {
            said.borrow_mut().push_str(&text);
            std::future::ready(Ok(()))
        })
        .await;
        if let Err(why) = asked {
            let title = told(&track, "title")?;
            sys::report(format_args!("song_concept: {title}: {m} did not see the video: {:.160}", why.why));
            continue;
        }
        let Some((told, turn)) = light::told(&said.borrow(), parts.len())? else { continue };
        let end = parts.last().map(|part| part.end).ok_or_else(|| Trouble::other("IndexError"))?;
        let chapters = blocking(move || measured(&timed, &parts, &palette)).await?;
        let round = |seconds: f64| velody_logic::py::num::round(seconds).map_err(|_overflow| Trouble::other("OverflowError"));
        let lengths = [round(length)?, round(end)?].map(|v| i64::try_from(v).map_err(Trouble::other));
        let [video_s, song_s] = lengths;
        let mut out = Object::new();
        out.insert("scenes".to_owned(), Value::Object(told));
        out.insert("turn".to_owned(), Value::from(turn));
        out.insert("chapters".to_owned(), Value::Array(chapters));
        out.insert("times".to_owned(), Value::from(light::ASSUMED));
        out.insert("lengths".to_owned(), json!([video_s?, song_s?]));
        return Ok(Some(out));
    }
    Ok(None)
}

/// The stills of the video, a row for each part of the song, each row with its number.
fn rows(stills: &[(f64, Picture)], parts: &[light::Part]) -> Result<Vec<u8>, Trouble> {
    let (w, h, each): (u32, u32, u32) = (240, 135, light::STILLS);
    let count = side(parts.len())?;
    let mut board = Pixels::zeros(Mode::RGB, w.saturating_mul(each).saturating_add(60), count.saturating_mul(h))?;
    for (k, part) in parts.iter().enumerate() {
        let top = at(side(k)?.saturating_mul(h))?;
        let index = PART_LABELS.saturating_add(k);
        label(&mut board, index, (30, top.saturating_add(at(h >> 1)?)))?;
        for j in 0..each {
            let t = part.t + (part.end - part.t) * (f64::from(j) + 0.5) / f64::from(each);
            let near = stills.iter().min_by(|one, other| (one.0 - t).abs().total_cmp(&(other.0 - t).abs()));
            let shot = near.ok_or_else(|| Trouble::other("ValueError"))?;
            let small = resize(&shot.1, (w, h), "BICUBIC", None, None)?;
            paste::paste_into(&mut board, &small, (at(j.saturating_mul(w).saturating_add(60))?, top), None)?;
        }
    }
    Ok(encode::encode_jpeg(&board, 85)?)
}

/// The hues of the video in the parts of the song.
fn measured(stills: &[(f64, Picture)], parts: &[light::Part], palette: &[String]) -> Result<Vec<Value>, Trouble> {
    let (w, h) = light::LOOKED;
    let toned = stills
        .iter()
        .map(|(t, picture)| Ok(light::Still { t: *t, tone: light::tone(&resize(picture, (w, h), "BICUBIC", None, None)?.data) }))
        .collect::<Result<Vec<_>, Trouble>>()?;
    Ok(light::chapters(&toned, parts, palette)?)
}
