//! S18, true photographs: `finder.py` from `fetch` to `memes`, and the eyes and the pictures they look at.
#![allow(dead_code, reason = "some of it is asked by parts that are not collected here; whoever collects the last takes this away")]

use super::kit::{Kit, Staged, Wrong, blocking, raised};
use super::photo_choice;
use crate::maps::store;
use crate::solids::{Answer, Finder};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::time::{Instant, timeout, timeout_at};
use velody_logic::director::Object;
use velody_logic::finder::{self as rules, catalogue};
use velody_logic::py::value;
use velody_logic::sys;
use velody_out::net::{self, Headers, HttpReq, Method, OutError, StrangerMode, StrangerReq};
use velody_pil::open::{self, Format, Source};
use velody_pil::{Mode, PilError, convert, draw, encode, geometry, paste};
use velody_serve::{Cancel, Stop, until};

/// Pixels a stranger's picture may have, so that none fills the memory once unpacked.
const MOST_PIXELS: u64 = 50_000_000;
/// Seconds after which a question gets asked a second time: now and then one is stuck for many seconds.
const ASK_AGAIN_S: f64 = 1.6;

/// A picture as whoever looks at it takes it: `picture.convert("RGBA")`.
pub(crate) type Picture = velody_pil::Picture;

/// A small picture on its way (`helpers.submit(small, url)`).
pub(crate) type Coming = Pin<Box<dyn Future<Output = Option<Picture>>>>;

fn seconds(of: f64) -> Duration {
    Duration::try_from_secs_f64(of.max(0.0)).unwrap_or_default()
}

/// The moment so many seconds from now.
fn after(of: f64) -> Instant {
    let now = Instant::now();
    now.checked_add(seconds(of)).unwrap_or(now)
}

// ---- the public internet

/// The whole of a file from the public internet, or an error: never half of it, never longer than `patience_s`. The
/// address may come from a stranger's page: each hop of it must lead to the public internet.
pub(crate) async fn get(url: &str, patience_s: f64, limit: usize) -> Result<Vec<u8>, Wrong> {
    let address = rules::fetch_address(url);
    if !rules::has_kind(&address) {
        return Err(raised("ValueError"));
    }
    // `http.client` cannot open an address with a user in it, so nothing is asked for one.
    if rules::has_user(&address) {
        return Err(Wrong::Net(OutError::Forbidden("an address with a user in it".into())));
    }
    let request = StrangerReq {
        mode: StrangerMode::Finder,
        url: address.into(),
        headers: Headers::default(),
        body: None,
        timeout_s: patience_s,
        limit,
        into: None,
    };
    Ok(net::stranger(request).await?.body.unwrap_or_default())
}

/// `ask_json`.
pub(crate) async fn get_json(url: &str, patience_s: f64) -> Result<Value, Wrong> {
    let bytes = get(url, patience_s, rules::HEAVIEST).await?;
    let text = std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).map_err(|_wrong| raised("UnicodeDecodeError"))?;
    Ok(rules::loads(text)?)
}

/// A page as words; what is no UTF-8 is left out.
async fn get_page(url: &str) -> Result<String, Wrong> {
    let bytes = get(url, 5.0, rules::HEAVIEST).await?;
    Ok(bytes.utf8_chunks().map(|chunk| chunk.valid()).collect())
}

pub(crate) async fn fetch(
    _stage: &Rc<RefCell<impl Staged>>,
    url: String,
    patience_s: f64,
    limit: usize,
    cancel: &Cancel,
) -> Result<Vec<u8>, Stop> {
    Ok(until(cancel, get(&url, patience_s, limit)).await??)
}

/// Runs these all, `at_once` beside one another in their order; each result in its place.
pub(crate) async fn gather<T: 'static>(
    jobs: impl IntoIterator<Item = impl Future<Output = Result<T, Wrong>> + 'static>,
    at_once: usize,
) -> Vec<Result<T, Wrong>> {
    let places = Arc::new(Semaphore::new(at_once));
    let running: Vec<_> = jobs
        .into_iter()
        .map(|job| {
            let places = Arc::clone(&places);
            sys::local(async move {
                let _place = places.acquire().await.map_err(|_closed| Wrong::Gone)?;
                job.await
            })
        })
        .collect();
    let mut out = Vec::with_capacity(running.len());
    for job in running {
        out.push(job.await.unwrap_or(Err(Wrong::Gone)));
    }
    out
}

// ---- eyes: a fast vision model looks at small pictures laid out on one numbered sheet

/// One question to this model.
async fn attempt(kit: Rc<Kit>, model: String, question: Rc<str>, picture: Option<Rc<[u8]>>, patience_s: f64) -> Result<Object, Wrong> {
    let body = rules::question_body(&model, &question, picture.as_deref())?;
    let mut request = HttpReq {
        url: kit.places.chat_url.as_str().into(),
        method: Method::Post,
        body: Some(body.into_bytes()),
        timeout_s: patience_s,
        error_body: false,
        ..HttpReq::default()
    };
    request.headers.set("Content-Type", "application/json");
    request.headers.set("Authorization", "Bearer opencodex-loopback");
    let reply = net::http_bytes(request).await?;
    match rules::answer_of(&reply)? {
        Value::Object(answer) => Ok(answer),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => Err(raised("TypeError")),
    }
}

type Attempt = Option<oneshot::Receiver<Result<Object, Wrong>>>;

/// The answer of whichever attempt is over first.
async fn first_of(one: &mut Attempt, other: &mut Attempt) -> Result<Object, Wrong> {
    async fn heard(attempt: &mut Attempt) -> Result<Object, Wrong> {
        let said = match attempt.as_mut() {
            Some(hear) => hear.await.unwrap_or(Err(Wrong::Gone)),
            None => Err(Wrong::Gone),
        };
        *attempt = None;
        said
    }
    let (first, second) = (one.is_some(), other.is_some());
    tokio::select! {
        biased;
        said = heard(one), if first => said,
        said = heard(other), if second => said,
        else => Err(Wrong::Gone),
    }
}

/// One question to the fast model, about a picture or not; the same question asked again while the first is stuck. When it
/// fails, the next model that stands in for it is asked. Each attempt goes on to its end, as the threads of `askers` do.
pub(crate) async fn question(kit: &Rc<Kit>, question: String, picture: Option<Vec<u8>>, patience_s: f64) -> Result<Object, Wrong> {
    let question: Rc<str> = question.into();
    let picture: Option<Rc<[u8]>> = picture.map(Into::into);
    let ask = |model: &str, patience_s: f64| {
        let work = attempt(Rc::clone(kit), model.to_owned(), Rc::clone(&question), picture.clone(), patience_s);
        Some(kit.submit(Some(&kit.askers), work))
    };
    let end = after(patience_s);
    let mut line = kit.models.pool("eyes")?.into_iter();
    let mut model = line.next().ok_or(Wrong::Gone)?;
    let (mut first, mut second): (Attempt, Attempt) = (ask(&model, patience_s), None);
    let (mut again, mut failure) = (false, None);
    loop {
        let rest = end.saturating_duration_since(Instant::now());
        let wait = if again { rest } else { rest.min(seconds(ASK_AGAIN_S)) };
        if let Ok(said) = timeout(wait, first_of(&mut first, &mut second)).await {
            match said {
                Ok(said) => return Ok(said),
                Err(why) => failure = Some(why),
            }
            // What is over at once counts before anything else, as one `wait` gives all of them.
            while let Ok(said) = timeout(Duration::ZERO, first_of(&mut first, &mut second)).await {
                match said {
                    Ok(said) => return Ok(said),
                    Err(Wrong::Gone) if first.is_none() && second.is_none() => break,
                    Err(why) => failure = Some(why),
                }
            }
        }
        if first.is_none() && second.is_none() {
            // It has failed, not stalled: whoever stands in for it is asked.
            let next = if rest > seconds(0.5) { line.next() } else { None };
            let Some(next) = next else { return Err(failure.unwrap_or(Wrong::Gone)) };
            model = next;
            first = ask(&model, rest.as_secs_f64());
            again = false;
        } else if !again && rest > seconds(0.5) {
            second = ask(&model, rest.as_secs_f64());
            again = true;
        } else if Instant::now() >= end {
            return Err(Wrong::Late);
        }
    }
}

pub(crate) async fn ask(
    stage: &Rc<RefCell<impl Staged>>,
    words: String,
    picture: Option<Vec<u8>>,
    patience_s: f64,
    cancel: &Cancel,
) -> Result<Object, Stop> {
    let kit = Staged::kit(stage);
    Ok(until(cancel, question(&kit, words, picture, patience_s)).await??)
}

/// What the maker of 3D things asks of the finder.
pub(crate) fn for_solids(stage: &Rc<RefCell<impl Staged>>) -> Rc<dyn Finder> {
    Rc::new(ForSolids(Staged::kit(stage)))
}

struct ForSolids(Rc<Kit>);

impl Finder for ForSolids {
    fn ask<'a>(&'a self, words: &'a str, jpeg: &'a [u8]) -> Answer<'a, Value> {
        Box::pin(async move {
            let said = question(&self.0, words.to_owned(), Some(jpeg.to_vec()), 5.0).await;
            said.map(Value::Object).map_err(|why| why.to_string())
        })
    }

    fn lighten(&self, raw: PathBuf) -> Answer<'_, Vec<u8>> {
        Box::pin(async move { super::solid::lighten(&self.0, raw).await.map_err(|why| why.to_string()) })
    }
}

// ---- pictures

pub(crate) fn words_of(text: &str) -> Vec<String> {
    rules::words_of(text)
}

/// `Image.open(.., formats=("JPEG", "PNG", "WEBP"))`, and no picture that would fill the memory once unpacked.
fn header(data: &[u8]) -> Result<Source, Wrong> {
    match open::header(data) {
        Ok(head) if u64::from(head.width).saturating_mul(u64::from(head.height)) <= MOST_PIXELS => Ok(head),
        // `DecompressionBombError` is no `OSError`, as the `ValueError` here is none.
        Ok(_) | Err(PilError::TooLarge) => Err(raised("ValueError")),
        Err(why) => Err(why.into()),
    }
}

/// A picture from a stranger: only the usual kinds. It decodes the whole picture, so call it off the loop.
pub(crate) fn opened(data: &[u8]) -> Result<Source, Stop> {
    header(data)?;
    Ok(open::open(data).map_err(Wrong::from)?)
}

/// The small picture at an address; a picture that does not arrive is no candidate.
async fn shrunk(kit: Rc<Kit>, url: String) -> Option<Picture> {
    let _place = kit.helpers.acquire().await.ok()?;
    let data = get(&url, 2.5, 8_000_000).await.ok()?;
    let small = blocking(move || {
        header(&data)?;
        Ok(open::open_drafted(&data, (480, 480))?.thumbnail(480, 480, "BICUBIC")?.into_rgba()?)
    });
    small.await.ok()
}

pub(crate) async fn small(stage: &Rc<RefCell<impl Staged>>, url: String, cancel: &Cancel) -> Option<Picture> {
    until(cancel, shrunk(Staged::kit(stage), url)).await.ok().flatten()
}

/// `helpers.submit(small, thumb)`; what is no address brings no picture.
pub(crate) fn coming(kit: &Rc<Kit>, thumb: &Value) -> Coming {
    let Some(url) = thumb.as_str().map(str::to_owned) else { return Box::pin(async { None }) };
    let work = kit.submit(None, shrunk(Rc::clone(kit), url));
    Box::pin(async move { work.await.ok().flatten() })
}

/// The small pictures that are here in time; nobody waits for the slowest server, and none is broken off.
pub(crate) async fn arrived(coming: Vec<Coming>, patience_s: f64) -> Vec<Option<Picture>> {
    let running: Vec<_> = coming
        .into_iter()
        .map(|one| {
            let (tell, hear) = oneshot::channel();
            drop(sys::local(async move { drop(tell.send(one.await)) }));
            hear
        })
        .collect();
    let end = after(patience_s);
    let mut out = Vec::with_capacity(running.len());
    for hear in running {
        out.push(timeout_at(end, hear).await.ok().and_then(Result::ok).flatten());
    }
    out
}

/// Numbered pictures on one board, as JPEG.
pub(crate) fn sheet(pictures: &[velody_pil::Picture], columns: u32, cell: u32) -> Result<Vec<u8>, Wrong> {
    let count = u32::try_from(pictures.len()).map_err(|_many| raised("ValueError"))?;
    let rows = count.div_ceil(columns.max(1));
    let (wide, high) = (columns.saturating_mul(cell), rows.saturating_mul(cell));
    let mut board = velody_pil::Picture::zeros(Mode::RGB, wide, high)?;
    draw::rectangle(&mut board, (0, 0, i64::from(wide), i64::from(high)), &[0x8a, 0x8f, 0x98]);
    let room = i32::try_from(cell.saturating_sub(6)).map_err(|_large| raised("ValueError"))?;
    let columns = columns.max(1);
    for (i, picture) in (0u32..).zip(pictures) {
        let x = i64::from(i.checked_rem(columns).unwrap_or(0).saturating_mul(cell));
        let y = i64::from(i.checked_div(columns).unwrap_or(0).saturating_mul(cell));
        let small = velody_pil::contain(picture, (room, room))?;
        let spare = |side: u32| i64::from(cell.saturating_sub(side).checked_div(2).unwrap_or(0));
        let at = |from: i64, by: i64| from.saturating_add(by);
        // `board.paste(small, at, small)`: its alpha is the mask.
        let place = |at: i64| i32::try_from(at).map_err(|_large| raised("ValueError"));
        let (left, top) = (place(at(x, spare(small.width)))?, place(at(y, spare(small.height)))?);
        let mask = convert::band(&small, 3)?;
        paste::paste_into(&mut board, &convert::convert(&small, Mode::RGB)?, (left, top), Some(&mask))?;
        draw::rectangle(&mut board, (x, y, at(x, 34), at(y, 26)), &[0, 0, 0]);
        let number = usize::try_from(i.saturating_add(1)).map_err(|_many| raised("ValueError"))?;
        draw::number(&mut board, number, (at(x, 17), at(y, 13)))?;
    }
    Ok(encode::encode_jpeg(&board, 85)?)
}

/// The same sheet, made off the loop.
pub(crate) async fn sheet_later(pictures: Vec<velody_pil::Picture>, columns: u32, cell: u32) -> Result<Vec<u8>, Wrong> {
    blocking(move || sheet(&pictures, columns, cell)).await
}

/// A picture on white, gray, cut to what differs from its corner, as 16 by 16.
fn print(picture: &velody_pil::Picture) -> Result<Vec<u8>, Wrong> {
    let mut white = velody_pil::Picture::zeros(Mode::RGBA, picture.width, picture.height)?;
    white.data.fill(255);
    let flat = convert::convert(&paste::alpha_composite(&white, picture)?, Mode::L)?;
    let corner = *flat.data.first().ok_or_else(|| raised("IndexError"))?;
    let wide = usize::try_from(flat.width).map_err(|_large| raised("ValueError"))?;
    let (mut left, mut top, mut right, mut bottom) = (flat.width, flat.height, 0, 0);
    for (y, row) in (0u32..).zip(flat.data.chunks(wide.max(1))) {
        for (x, &v) in (0u32..).zip(row) {
            if v.abs_diff(corner) > 24 {
                (left, top) = (left.min(x), top.min(y));
                (right, bottom) = (right.max(x.saturating_add(1)), bottom.max(y.saturating_add(1)));
            }
        }
    }
    let cut = if right == 0 {
        flat
    } else {
        let side = |v: u32| i32::try_from(v).map_err(|_large| raised("ValueError"));
        geometry::crop(&flat, (side(left)?, side(top)?, side(right)?, side(bottom)?))?
    };
    Ok(velody_pil::resize(&cut, (16, 16), "BICUBIC", None, None)?.data)
}

/// `statistics.correlation` of two prints; their values are whole numbers, so the sums are exact as Python's.
fn correlation(one: &[u8], other: &[u8]) -> f64 {
    let mean = |values: &[u8]| values.iter().map(|&v| f64::from(v)).sum::<f64>() / values.len() as f64;
    let (x_mean, y_mean) = (mean(one), mean(other));
    let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
    for (&x, &y) in one.iter().zip(other) {
        let (x, y) = (f64::from(x) - x_mean, f64::from(y) - y_mean);
        xy += x * y;
        xx += x * x;
        yy += y * y;
    }
    // `_sqrtprod`: the root with its differential correction.
    let root = (xx * yy).sqrt();
    let (product, square) = (xx * yy, root * root);
    let off = (product - square) + (xx.mul_add(yy, -product) - root.mul_add(root, -square));
    xy / (root + off / (2.0 * root))
}

fn alike_prints(one: &[u8], other: &[u8]) -> bool {
    let varied = |print: &[u8]| print.iter().any(|v| Some(v) != print.first());
    varied(one) && varied(other) && correlation(one, other) > 0.75
}

/// Whether two pictures are the same one, though framed, cut, sized or toned differently.
pub(crate) fn twins(one: &Picture, other: &Picture) -> bool {
    matches!((print(one), print(other)), (Ok(one), Ok(other)) if alike_prints(&one, &other))
}

// ---- sources of photographs

/// The picture that opens the encyclopedia article about exactly this thing.
pub(crate) async fn lead(lang: &str, name: &str) -> Result<Vec<Value>, Wrong> {
    for search in [false, true] {
        let answer = get_json(&rules::lead_address(lang, name, search), 3.0).await?;
        if let Some(found) = rules::lead_of(&answer, lang, name, search)? {
            return Ok(found);
        }
    }
    Ok(Vec::new())
}

pub(crate) async fn illustrations(lang: &str, name: &str) -> Result<Vec<Value>, Wrong> {
    let listing = get_json(&rules::illustrations_address(lang, name), 3.0).await?;
    Ok(rules::illustrations(&listing, lang, name)?)
}

pub(crate) async fn commons(entry: Value) -> Result<Vec<Value>, Wrong> {
    let answer = get_json(&rules::commons_address(&entry), 3.0).await?;
    Ok(rules::commons(&answer)?)
}

pub(crate) async fn pokemon(kit: Rc<Kit>, name_en: String, name_ko: String) -> Result<Vec<Value>, Wrong> {
    let models = candidates(&kit, vec![name_en.clone()], 3).await?;
    Ok(rules::pokemon(&models, &name_en, &name_ko)?)
}

/// Models of the catalogue that carry one of these names, the most fitting, best loved and lightest first.
pub(crate) async fn candidates(kit: &Rc<Kit>, names: Vec<String>, n: usize) -> Result<Vec<Object>, Wrong> {
    let at = kit.places.house.join("models.db");
    blocking(move || {
        let db = velody_store::catalogue::Catalogue::open(&at)?;
        let mut found = Vec::new();
        for name in &names {
            let want = rules::words_of(name);
            if !want.is_empty() {
                let rows = db.found(&catalogue::match_words(&want), 300, catalogue::order_key)?;
                found.push((want, rows));
            }
        }
        Ok(catalogue::best(found, n)?)
    })
    .await
}

pub(crate) async fn naver_pictures(query: &str) -> Result<Vec<Value>, Wrong> {
    let page = get_page(&rules::naver_address(query)).await?;
    Ok(rules::naver(&page)?)
}

pub(crate) async fn naver(stage: &Rc<RefCell<impl Staged>>, query: String, cancel: &Cancel) -> Result<Vec<Value>, Stop> {
    let _kit = Staged::kit(stage);
    Ok(until(cancel, naver_pictures(&query)).await??)
}

/// Pictures from all over the web whose page title carries the name, asked for by it or in other words. Bing often answers
/// this machine with pictures of something else (measured 2026-12-25), so it is asked only when Naver knows none.
pub(crate) async fn web_pictures(name: &str, query: &str) -> Result<Vec<Value>, Wrong> {
    let query = if query.is_empty() { name } else { query };
    match naver_pictures(query).await {
        Ok(found) => {
            let found = rules::naver_fit(found, name)?;
            if !found.is_empty() {
                return Ok(found);
            }
        }
        Err(Wrong::Net(_)) => {}
        Err(why) => return Err(why),
    }
    let page = get_page(&rules::bing_address(query)).await?;
    Ok(rules::bing(&page, name)?)
}

pub(crate) async fn web(_stage: &Rc<RefCell<impl Staged>>, name: String, query: String, cancel: &Cancel) -> Result<Vec<Value>, Stop> {
    Ok(until(cancel, web_pictures(&name, &query)).await??)
}

// ---- the full picture

fn address_of(photo: &Object) -> Result<&str, Wrong> {
    photo.get("url").ok_or_else(|| raised("KeyError"))?.as_str().ok_or_else(|| raised("TypeError"))
}

/// What became of one address of a photo.
enum Brought {
    /// The picture is too small to fill a screen: the photo is none, whatever its other address brings.
    Small,
    Kept(String),
}

async fn bring_photo(materials: PathBuf, url: String, key: String) -> Result<Brought, Wrong> {
    let data = get(&url, 3.0, 25_000_000).await?;
    blocking(move || {
        let head = header(&data)?;
        let longest = head.width.max(head.height);
        if longest < 420 {
            return Ok(Brought::Small);
        }
        let kind = match head.format {
            Format::Jpeg => Some(".jpg"),
            Format::Png => Some(".png"),
            Format::Webp => Some(".webp"),
            Format::Mpo => None,
        };
        let (name, data) = match kind {
            Some(kind) if longest <= 2000 && data.len() <= 2_500_000 => {
                // a file that breaks off in the middle has a sound beginning
                open::open(&data)?;
                (key + kind, data)
            }
            _ => {
                let picture = open::open_drafted(&data, (1920, 1920))?.thumbnail(1920, 1920, "BICUBIC")?;
                // `ImageOps.exif_transpose`; a turn moves whole pixels, before or after the frame is converted.
                let turn = picture.turn()?;
                let frame = picture.into_webp_frame()?;
                let frame = match turn {
                    Some(how) => geometry::transpose(&frame, how)?,
                    None => frame,
                };
                (key + ".webp", encode::encode_webp(&frame, 88.0)?)
            }
        };
        store(&materials, &name, &data)?;
        Ok(Brought::Kept(name))
    })
    .await
}

/// Brings the full picture; `None` if it does not come or is too small to fill a screen.
pub(crate) async fn keep(kit: Rc<Kit>, photo: Object) -> Result<Option<String>, Wrong> {
    let original = address_of(&photo)?;
    // originals of Wikimedia can be enormous
    let smaller = rules::thumb_address(original)?;
    let mut ways = vec![smaller.as_deref().unwrap_or(original)];
    if ways.first() != Some(&original) {
        ways.push(original);
    }
    for url in ways {
        let key = rules::photo_key(url);
        for ending in [".jpg", ".png", ".webp"] {
            let ready = format!("{key}{ending}");
            if kit.places.materials.join(&ready).is_file() {
                return Ok(Some(ready));
            }
        }
        match bring_photo(kit.places.materials.clone(), url.to_owned(), key).await {
            Ok(Brought::Small) => return Ok(None),
            Ok(Brought::Kept(name)) => return Ok(Some(name)),
            // It is nothing unusual that a picture somewhere in the web fails.
            Err(why) => sys::report(format_args!("finder: went on without a photo of the web: {why}")),
        }
    }
    Ok(None)
}

pub(crate) async fn keep_photo(stage: &Rc<RefCell<impl Staged>>, photo: Object, cancel: &Cancel) -> Result<Option<String>, Stop> {
    let kit = Staged::kit(stage);
    let kept = kit.submit(None, keep(Rc::clone(&kit), photo));
    Ok(until(cancel, kept).await?.unwrap_or(Err(Wrong::Gone))?)
}

/// What the ordinary look calls marked. `strict`: an answer that is not numbers of pictures that were shown is none.
async fn asked_marks(kit: Rc<Kit>, sheet: Vec<u8>, count: usize, strict: bool) -> Result<HashSet<i64>, Wrong> {
    let said = question(&kit, rules::OVERPRINTED_QUESTION.to_owned(), Some(sheet), velody_logic::photo_choice::PATIENCE_S).await?;
    let marked = said.get("marked").ok_or_else(|| raised("KeyError"))?;
    let shown = |i: &Value| i.as_u64().is_some_and(|i| i >= 1 && usize::try_from(i).is_ok_and(|i| i <= count));
    if strict && !marked.as_array().is_some_and(|all| all.iter().all(shown)) {
        return Err(raised("ValueError"));
    }
    Ok(rules::iterate(marked)?.iter().filter_map(|i| i.as_bool().map(i64::from).or_else(|| i.as_i64())).collect())
}

/// The numbers of the pictures that carry somebody's mark; too small to be read on the first sheet. `product`: the first of
/// them is the thumbnail of something sold, which may have a second look.
pub(crate) async fn overprinted(kit: &Rc<Kit>, pictures: Vec<velody_pil::Picture>, product: bool) -> Result<HashSet<i64>, Wrong> {
    let count = pictures.len();
    let sheet = sheet_later(pictures, 3, 480).await?;
    match photo_choice::token_file().filter(|_| product) {
        Some(file) => {
            let ordinary = asked_marks(Rc::clone(kit), sheet.clone(), count, true);
            photo_choice::product_marks(kit, photo_choice::BRIDGE.to_owned(), file, sheet, count, ordinary).await
        }
        None => asked_marks(Rc::clone(kit), sheet, count, false).await,
    }
}

// ---- true photographs

/// A source of photographs on its way, and what it gave.
type Gave = Result<Vec<Value>, Wrong>;

/// Asks the sources and waits for them 2.6 s; returns what each gave, in the order in which they are read.
async fn sources(kit: &Rc<Kit>, name_en: &str, name_ko: &str) -> (Vec<Option<Gave>>, Vec<usize>) {
    let (tell, mut heard) = mpsc::channel::<(usize, Gave)>(16);
    let mut asked = 0usize;
    let ask = |work: Pin<Box<dyn Future<Output = Gave>>>, at: usize| {
        let tell = tell.clone();
        // The channel holds one of each.
        drop(kit.submit(Some(&kit.helpers), async move { drop(tell.try_send((at, work.await))) }));
    };
    ask(Box::pin(pokemon(Rc::clone(kit), name_en.to_owned(), name_ko.to_owned())), asked);
    asked = 1;
    for (lang, name) in [("en", name_en), ("ko", name_ko)] {
        if name.is_empty() {
            continue;
        }
        let owned = name.to_owned();
        ask(Box::pin(async move { lead(lang, &owned).await }), asked);
        let owned = name.to_owned();
        ask(Box::pin(async move { web_pictures(&owned, "").await }), asked.saturating_add(1));
        let owned = name.to_owned();
        ask(Box::pin(async move { illustrations(lang, &owned).await }), asked.saturating_add(2));
        asked = asked.saturating_add(3);
    }
    let mut results: Vec<Option<Gave>> = (0..asked).map(|_| None).collect();
    let mut order: Vec<usize> = (0..asked).collect();
    let (mut waiting, mut item) = (asked, false);
    let end = after(2.6);
    while waiting > 0 && Instant::now() < end {
        let Ok(Some((at, result))) = timeout_at(end, heard.recv()).await else { continue };
        waiting = waiting.saturating_sub(1);
        let entry = result
            .as_ref()
            .ok()
            .filter(|_| !item)
            .and_then(|found| found.iter().find_map(|p| p.get("item").filter(|entry| value::truthy(entry))));
        if let Some(entry) = entry.cloned() {
            item = true;
            ask(Box::pin(commons(entry)), results.len());
            order.insert(order.len().min(3), results.len());
            results.push(None);
            waiting = waiting.saturating_add(1);
        }
        if let Some(slot) = results.get_mut(at) {
            *slot = Some(result);
        }
    }
    (results, order)
}

/// The same file has many addresses: the first entry of each stands.
fn distinct(mut results: Vec<Option<Gave>>, order: &[usize]) -> Result<Vec<Value>, Wrong> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for &at in order {
        let entries = match results.get_mut(at).and_then(Option::take) {
            Some(Ok(entries)) => entries,
            Some(Err(why)) => {
                sys::report(format_args!("finder: a photo source said nothing: {why}"));
                continue;
            }
            None => {
                sys::report(format_args!("finder: a photo source said nothing: too slow"));
                continue;
            }
        };
        for entry in entries {
            if let Some(url) = entry.get("url")
                && seen.insert(rules::file_of(url)?)
            {
                found.push(entry);
            }
        }
    }
    Ok(found)
}

/// A photo that was shown to the model.
struct Shown {
    photo: Value,
    picture: velody_pil::Picture,
}

/// What the model has chosen of the shown pictures: the best ones, no two alike, and those it would leave whole.
async fn choose(kit: &Rc<Kit>, shown: &[Shown], words: String, n: usize) -> Result<(Vec<usize>, Vec<Value>), Wrong> {
    let pictures: Vec<_> = shown.iter().map(|s| s.picture.clone()).collect();
    let sheet = sheet_later(pictures, 4, 256).await?;
    let said = question(kit, words, Some(sheet), 4.0).await?;
    let best = rules::head(said.get("best").ok_or_else(|| raised("KeyError"))?, n.saturating_add(2))?;
    let numbers: Vec<usize> = best.iter().filter_map(|i| rules::picked(i, shown.len())).map(|i| i.saturating_sub(1)).collect();
    let pictures: Vec<_> = numbers.iter().filter_map(|&i| shown.get(i)).map(|s| s.picture.clone()).collect();
    let prints = blocking(move || pictures.iter().map(print).collect::<Result<Vec<_>, _>>()).await?;
    let mut chosen: Vec<(usize, &Vec<u8>)> = Vec::new();
    for (&at, one) in numbers.iter().zip(&prints) {
        if !chosen.iter().any(|(_, other)| alike_prints(one, other)) {
            chosen.push((at, one));
        }
    }
    let chosen: Vec<usize> = chosen.into_iter().map(|(at, _)| at).collect();
    if chosen.is_empty() {
        return Ok((chosen, Vec::new()));
    }
    let whole = match said.get("whole") {
        Some(Value::Array(whole)) => whole
            .iter()
            .filter_map(|i| rules::picked(i, shown.len()))
            .filter_map(|i| shown.get(i.saturating_sub(1)))
            .map(|s| s.photo.clone())
            .collect(),
        _ => Vec::new(),
    };
    Ok((chosen, whole))
}

/// `photos`, to its end whether or not somebody waits for it: what it brings stays.
async fn look(kit: Rc<Kit>, name_en: String, name_ko: String, n: usize, free: bool, product: bool) -> Result<Vec<Value>, Wrong> {
    let t0 = Instant::now();
    let (results, order) = sources(&kit, &name_en, &name_ko).await;
    let few: Vec<Value> = distinct(results, &order)?.into_iter().take(20).collect();
    let t1 = Instant::now();
    let pictures = few.iter().map(|p| Ok(coming(&kit, rules::item(p, "thumb")?))).collect::<Result<Vec<_>, Wrong>>()?;
    let shown = few
        .into_iter()
        .zip(arrived(pictures, 1.6).await)
        .filter_map(|(photo, picture)| Some((photo, picture?)))
        .take(16)
        .map(|(photo, picture)| Shown { photo, picture })
        .collect::<Vec<_>>();
    if shown.is_empty() {
        return Ok(Vec::new());
    }
    let t2 = Instant::now();
    let photos: Vec<&Value> = shown.iter().map(|s| &s.photo).collect();
    let words = rules::photos_question(&photos, &name_en, &name_ko, n)?;
    let (best, whole) = match choose(&kit, &shown, words, n).await {
        Ok(chosen) => chosen,
        // unseen pictures are not shown
        Err(why) => {
            sys::report(format_args!("finder: nobody could look at the photos: {why}"));
            return Ok(Vec::new());
        }
    };
    if best.is_empty() {
        return Ok(Vec::new());
    }
    let best: Vec<&Shown> = best.iter().filter_map(|&at| shown.get(at)).collect();
    let t3 = Instant::now();
    let mut bringing = Vec::with_capacity(best.len());
    for one in &best {
        let photo = one.photo.as_object().cloned().ok_or_else(|| raised("TypeError"))?;
        bringing.push(kit.submit(Some(&kit.helpers), keep(Rc::clone(&kit), photo)));
    }
    let mut doubtful = Vec::new();
    for (i, one) in (1usize..).zip(&best) {
        let source = rules::item(&one.photo, "source")?;
        if !source.as_str().is_some_and(|source| rules::CLEAN.contains(&source)) {
            doubtful.push(i);
        }
    }
    let marked: HashSet<usize> = if doubtful.is_empty() {
        HashSet::new()
    } else {
        let pictures = doubtful.iter().filter_map(|&i| best.get(i.saturating_sub(1))).map(|s| s.picture.clone()).collect();
        match overprinted(&kit, pictures, product && doubtful.first() == Some(&1)).await {
            Ok(marked) => marked
                .into_iter()
                .filter_map(|i| usize::try_from(i).ok().and_then(|i| i.checked_sub(1)).and_then(|i| doubtful.get(i)).copied())
                .collect(),
            // the encyclopedia's pictures need no such look
            Err(why) => {
                sys::report(format_args!("finder: nobody could look for marks on the photos: {why}"));
                doubtful.iter().copied().collect()
            }
        }
    };
    let of = if name_ko.is_empty() { &name_en } else { &name_ko };
    let mut out: Vec<Value> = Vec::new();
    let mut loose = Vec::new();
    for ((i, one), mut brought) in (1usize..).zip(&best).zip(bringing) {
        if marked.contains(&i) || out.len() >= n {
            continue;
        }
        // one good picture now is worth more than three later
        let kept = if out.is_empty() {
            brought.await
        } else {
            let by = t3.checked_add(seconds(1.5)).unwrap_or(t3);
            let Ok(kept) = timeout_at(by, &mut brought).await else { continue };
            kept
        };
        let Some(key) = kept.unwrap_or(Err(Wrong::Gone))?.filter(|key| !key.is_empty()) else { continue };
        out.push(json!({"key": key, "of": of, "source": rules::item(&one.photo, "source")?}));
        if free && !whole.contains(&one.photo) {
            loose.push(out.len().saturating_sub(1));
        }
    }
    let t4 = Instant::now();
    let left = t0.checked_add(seconds(rules::FREED_BY)).unwrap_or(t0).saturating_duration_since(t4).as_secs_f64();
    if left > 0.0 {
        cut_out(&kit, &mut out, &loose, left).await?;
    }
    sys::report(format_args!(
        "finder: photos: sources {:.1}s, thumbnails {:.1}s, look {:.1}s, full {:.1}s, cut {:.1}s; {} found, {} chosen, {} marked, {} kept, {} to be cut",
        t1.duration_since(t0).as_secs_f64(),
        t2.duration_since(t1).as_secs_f64(),
        t3.duration_since(t2).as_secs_f64(),
        t4.duration_since(t3).as_secs_f64(),
        t4.elapsed().as_secs_f64(),
        shown.len(),
        best.len(),
        marked.len(),
        out.len(),
        loose.len()
    ));
    Ok(out)
}

/// Takes the backgrounds of these photos away, all at once.
async fn cut_out(kit: &Rc<Kit>, out: &mut [Value], loose: &[usize], left: f64) -> Result<(), Wrong> {
    let mut cuts = Vec::with_capacity(loose.len());
    for &at in loose {
        let key = out.get(at).and_then(|photo| photo.get("key")).and_then(Value::as_str).unwrap_or_default();
        cuts.push((at, kit.submit(Some(&kit.helpers), kit.cutter.cut(key.to_owned(), left))));
    }
    for (at, cut) in cuts {
        let key = cut.await.unwrap_or(Err(Stop::Cancelled)).map_err(|why| match why {
            Stop::Cancelled => Wrong::Gone,
            Stop::Failed(why) => Wrong::Program(why.to_string()),
        })?;
        if let Some(Value::Object(photo)) = out.get_mut(at) {
            photo.insert("key".to_owned(), Value::String(key));
        }
    }
    Ok(())
}

/// True pictures of exactly this thing, the one that shows it best first. Empty rather than a guess. `free`: without their
/// background, unless that is part of what is shown. `product`: only the shopping lookup may ask a second opinion on public
/// thumbnails.
pub(crate) async fn photos(
    stage: &Rc<RefCell<impl Staged>>,
    name_en: String,
    name_ko: String,
    n: usize,
    free: bool,
    product: bool,
    cancel: &Cancel,
) -> Result<Vec<Value>, Stop> {
    let kit = Staged::kit(stage);
    let looked = kit.submit(None, look(Rc::clone(&kit), name_en, name_ko, n, free, product));
    Ok(until(cancel, looked).await?.unwrap_or(Err(Wrong::Gone))?)
}

// ---- reaction pictures

async fn reactions(kit: Rc<Kit>, name_ko: String, name_en: String, n: i64, words: String) -> Result<Vec<Value>, Wrong> {
    let words = if !words.is_empty() {
        words
    } else if !name_ko.is_empty() {
        format!("{name_ko} 짤")
    } else {
        format!("{name_en} meme")
    };
    if velody_logic::py::text::strip(&words).is_empty() || n <= 0 {
        return Ok(Vec::new());
    }
    let name = if name_ko.is_empty() { name_en } else { name_ko };
    let page = get_page(&rules::bing_address(&words)).await?;
    let found = rules::memes(&page, &name)?;
    let most = usize::try_from(n).map_err(|_negative| raised("ValueError"))?;
    let mut tries = Vec::new();
    for photo in found.into_iter().take(most.max(8)) {
        let object = photo.as_object().cloned().ok_or_else(|| raised("TypeError"))?;
        tries.push((photo, kit.submit(Some(&kit.helpers), keep(Rc::clone(&kit), object))));
    }
    let end = after(5.0);
    let mut brought = Vec::with_capacity(tries.len());
    for (photo, mut coming) in tries {
        brought.push((photo, timeout_at(end, &mut coming).await.ok()));
    }
    let mut out = Vec::new();
    for (photo, kept) in brought {
        if out.len() >= most {
            break;
        }
        match kept.map(|kept| kept.unwrap_or(Err(Wrong::Gone))) {
            Some(Ok(Some(key))) if !key.is_empty() => {
                out.push(json!({"key": key, "of": name, "source": rules::item(&photo, "source")?, "kind": "meme"}));
            }
            Some(Ok(_)) | None => {}
            Some(Err(why)) => sys::report(format_args!("finder: went on without a picture of the web: {why}")),
        }
    }
    Ok(out)
}

/// Reaction pictures and memes of a named thing from all over the web. Empty rather than an error. Only the tests of the
/// Python call it.
pub(crate) async fn memes(
    stage: &Rc<RefCell<impl Staged>>,
    name_ko: String,
    name_en: String,
    n: i64,
    words: String,
    cancel: &Cancel,
) -> Result<Vec<Value>, Stop> {
    let kit = Staged::kit(stage);
    let found = kit.submit(None, reactions(Rc::clone(&kit), name_ko, name_en, n, words));
    match until(cancel, found).await?.unwrap_or(Err(Wrong::Gone)) {
        Ok(found) => Ok(found),
        // a failed search is no pictures, never a broken song
        Err(why) => {
            sys::report(format_args!("finder: no memes: {why}"));
            Ok(Vec::new())
        }
    }
}

/// The names of the candidates of `also_called`, or `None` when nobody could say.
pub(crate) async fn also_called(kit: Rc<Kit>, name_en: String, name_ko: String) -> Option<Vec<String>> {
    let said = question(&kit, rules::also_called_question(&name_en, &name_ko), None, 2.5).await;
    let names = said.and_then(|said| Ok(rules::other_names(&Value::Object(said))?));
    names.inspect_err(|why| sys::report(format_args!("finder: no other names: {why}"))).ok()
}

/// Whether what somebody recognised as `seen` is the wanted thing.
pub(crate) async fn same_thing(kit: &Rc<Kit>, name_en: &str, name_ko: &str, seen: &Value) -> Result<bool, Wrong> {
    let seen_words = rules::words_of(rules::need_str(seen)?);
    if seen_words == rules::words_of(name_en) {
        return Ok(true);
    }
    let words = rules::same_thing_question(name_en, name_ko, &value::str(seen));
    let said = question(kit, words, None, 5.0).await?;
    Ok(said.get("b_can_be_a") == Some(&Value::Bool(true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finder::kit::{Cutter, Places};
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::TcpListener;
    use velody_serve::Clock;

    struct NoCutter;

    impl Cutter for NoCutter {
        fn cut(&self, photo: String, _patience_s: f64) -> Pin<Box<dyn Future<Output = Result<String, Stop>>>> {
            Box::pin(async move { Ok(photo) })
        }
    }

    /// A gateway that notes which models are asked. `answers` gets the model and how many were asked before it: `None` is a
    /// question that gets stuck, `Some(false)` a refusal.
    async fn gateway(answers: fn(&str, usize) -> Option<bool>) -> (String, Rc<RefCell<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}/v1/chat/completions", listener.local_addr().unwrap());
        let asked = Rc::<RefCell<Vec<String>>>::default();
        let noted = Rc::clone(&asked);
        drop(sys::local(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let noted = Rc::clone(&noted);
                drop(sys::local(async move {
                    let mut rows = BufReader::new(stream);
                    let (mut line, mut length) = (String::new(), 0_usize);
                    while line != "\r\n" {
                        line.clear();
                        rows.read_line(&mut line).await.unwrap();
                        if let Some(said) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                            length = said.trim().parse().unwrap();
                        }
                    }
                    let mut sent = vec![0; length];
                    rows.read_exact(&mut sent).await.unwrap();
                    let model = serde_json::from_slice::<Value>(&sent).unwrap()["model"].as_str().unwrap().to_owned();
                    let before = noted.borrow().len();
                    noted.borrow_mut().push(model.clone());
                    let (status, body) = match answers(&model, before) {
                        Some(true) => ("200 OK", json!({"choices": [{"message": {"content": "{\"best\": [1]}"}}]}).to_string()),
                        Some(false) => ("429 Too Many Requests", "{}".to_owned()),
                        None => return tokio::time::sleep(Duration::from_secs(30)).await,
                    };
                    let answer = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    // the asker may have gone
                    drop(rows.get_mut().write_all(answer.as_bytes()).await);
                }));
            }
        }));
        (at, asked)
    }

    fn asked_with(answers: fn(&str, usize) -> Option<bool>) -> (bool, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        tokio::task::LocalSet::new().block_on(&runtime, async move {
            let (chat_url, asked) = gateway(answers).await;
            let at = || dir.path().to_path_buf();
            let places = Places { materials: at(), house: at(), vendor: at(), chat_url, choice: at().join("models.json") };
            let kit = Kit::new(places, Clock::system(), Rc::new(NoCutter));
            let said = question(&kit, "Which?".into(), None, 5.0).await;
            let asked = asked.borrow().clone();
            (said.is_ok(), asked)
        })
    }

    #[test]
    fn a_model_that_fails_is_followed_by_those_that_stand_in_for_it() {
        let line = ["datamaker/bunker-flash", "zai/glm-5.4", "anthropic/claude-opus-5-6", "local/dmvm-flash", "local/dmvm-nano"];
        let (said, asked) = asked_with(|model, _| Some(model == "local/dmvm-nano"));
        assert!(said, "nobody stands in for the model that looks at pictures");
        assert_eq!(asked, line);
        let (said, asked) = asked_with(|_, _| Some(false));
        assert!(!said, "nobody answers");
        assert_eq!(asked, line, "and each was asked once");
    }

    #[test]
    fn a_stuck_question_is_asked_of_the_same_model_again() {
        let (said, asked) = asked_with(|_, before| (before > 0).then_some(true));
        assert!(said);
        assert_eq!(asked, ["datamaker/bunker-flash"; 2]);
    }
}
