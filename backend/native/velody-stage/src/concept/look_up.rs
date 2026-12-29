//! Where a song has pictures and is talked about: every source at once, for as long as it may take, and somewhat longer for
//! what every song has to have (`look_up` and the sources of `song_concept.py`).

use super::house::{House, Picture, Trouble, artist_of, blocking, told};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::Semaphore;
use velody_logic::director::Object;
use velody_logic::music::names as music;
use velody_logic::py::{text, value};
use velody_logic::song_concept::{self as rules, Kind, sheet as written, sources};
use velody_logic::song_library::{self, About};
use velody_logic::sys;
use velody_pil::{Mode, convert, geometry};
use velody_serve::Cancel;

/// What has not been found by then is not waited for.
const SOURCES_S: f64 = 4.5;
/// So long at most, when one of the pictures that are looked for every time is missing.
const MUST_S: f64 = 7.0;
const MUST: [Kind; 3] = [Kind::Song, Kind::Album, Kind::Artist];
/// Frames of the video that are fetched at once.
const AT_ONCE: usize = 16;

/// A picture that was found.
pub(crate) struct Seen {
    pub kind: Kind,
    pub caption: String,
    pub source: String,
    pub picture: Picture,
    pub released: String,
    /// Of the shop; none for what comes from elsewhere.
    pub entry: Option<About>,
}

/// Every picture with its second in the video.
type Stills = Rc<Vec<(f64, Picture)>>;

/// What the sources have found, in the order in which it came; they go on adding until nobody waits any more.
#[derive(Default)]
struct Gathering {
    pictures: Vec<Rc<Seen>>,
    frames: Vec<Picture>,
    texts: Vec<(String, String)>,
    video: String,
    official: bool,
    /// Of the artist, as the catalogues write them.
    names: Vec<String>,
    stills: Stills,
    /// Of the video.
    length: f64,
    album: String,
    /// Words with which the artist was looked for.
    tried: Vec<String>,
}

/// What the sources share while they run.
#[derive(Default)]
pub(crate) struct Hunt {
    found: RefCell<Gathering>,
    /// A catalogue has said how artist and album are called.
    named: Cancel,
}

impl Hunt {
    fn add(&self, kind: Kind, caption: String, source: &str, picture: Picture, released: String, entry: Option<About>) {
        let seen = Seen { kind, caption, source: source.to_owned(), picture, released, entry };
        self.found.borrow_mut().pictures.push(Rc::new(seen));
    }

    fn text(&self, place: impl Into<String>, said: String) {
        self.found.borrow_mut().texts.push((place.into(), said));
    }

    /// What has been found by now. What comes later is not in it, save the words the artist was looked for with.
    pub(crate) fn evidence(hunt: &Rc<Self>, single: bool) -> Evidence {
        let found = hunt.found.borrow();
        Evidence {
            pictures: found.pictures.clone(),
            frames: found.frames.clone(),
            texts: found.texts.clone(),
            video: found.video.clone(),
            official: found.official,
            stills: Rc::clone(&found.stills),
            length: found.length,
            single,
            hunt: Rc::clone(hunt),
        }
    }
}

/// What a sheet was read from (`Evidence`): a performance only hands it on.
pub(crate) struct Evidence {
    pub pictures: Vec<Rc<Seen>>,
    /// Of the video, in its order.
    pub frames: Vec<Picture>,
    /// Where it was read, what it says.
    pub texts: Vec<(String, String)>,
    pub video: String,
    /// The artist or the label has published it for the song.
    pub official: bool,
    pub stills: Stills,
    pub length: f64,
    /// It is on no album.
    single: bool,
    hunt: Rc<Hunt>,
}

impl Evidence {
    /// For song, album and artist: where a picture was found, or that there is none.
    pub(crate) fn report(&self) -> String {
        let pictures = self.pictures.iter().map(|p| (p.kind, p.source.as_str()));
        rules::report(pictures, self.single, &self.hunt.found.borrow().tried)
    }
}

async fn fetch(house: &House, url: String, patience_s: f64, limit: usize) -> Result<Vec<u8>, Trouble> {
    house.outside.fetch(url, patience_s, limit).await
}

async fn json(house: &House, url: String) -> Result<Value, Trouble> {
    let bytes = fetch(house, url, SOURCES_S, 4_000_000).await?;
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).map_err(|_wrong| Trouble::other("JSONDecodeError"))
}

async fn picture(house: &House, url: &str) -> Result<Picture, Trouble> {
    let bytes = fetch(house, url.to_owned(), SOURCES_S, 8_000_000).await?;
    let opened = house.darkroom.opened;
    blocking(move || Ok(Arc::new(opened(&bytes)?))).await
}

// ---- Apple's catalogue

/// The covers of the single and of the album; the shops of different countries know different names.
pub(crate) async fn shop(house: &House, hunt: &Hunt, country: &str, title: &str, artist: &str) -> Result<(), Trouble> {
    let mut fits = Vec::new();
    for by in sources::by_names(artist)? {
        let answer = json(house, sources::shop_url(&by, title, country)).await?;
        fits = sources::shop_fits(&answer, title, artist)?;
        if !fits.is_empty() {
            break;
        }
    }
    let songs = sources::shop_songs(&fits)?;
    let (alone, album) = sources::shop_releases(&songs)?;
    if let Some(first) = sources::shop_artist(&songs)? {
        hunt.found.borrow_mut().names.push(first);
        if hunt.found.borrow().album.is_empty() {
            let name = sources::shop_album_name(album)?;
            hunt.found.borrow_mut().album = name;
        }
        hunt.named.cancel();
    }
    for (kind, song) in [(Kind::Song, alone), (Kind::Album, album)] {
        let Some(song) = song else { continue };
        let (caption, art) = sources::shop_picture(kind, song)?;
        let cover = picture(house, &art).await?;
        let released = sources::shop_released(song)?;
        hunt.add(kind, caption, "Apple", cover, released, Some(song_library::entry(song)?));
    }
    Ok(())
}

// ---- Genius

async fn on_genius(house: &House, title: &str, artist: &str) -> Result<Option<Value>, Trouble> {
    for query in sources::genius_queries(title, artist)? {
        let answer = json(house, sources::genius_search(&query)).await?;
        if let Some(song) = sources::genius_song(&answer, title, artist)? {
            return Ok(Some(song));
        }
    }
    Ok(None)
}

async fn genius_cover(house: &House, hunt: &Hunt, song: &Value) -> Result<(), Trouble> {
    if let Some((caption, url)) = sources::genius_cover(song)? {
        let cover = picture(house, &url).await?;
        hunt.add(Kind::Song, caption, "Genius", cover, String::new(), None);
    }
    Ok(())
}

/// The last catalogue of a waiting song: its cover alone.
pub(crate) async fn genius_only(house: &House, hunt: &Hunt, title: &str, artist: &str) -> Result<(), Trouble> {
    if let Some(song) = on_genius(house, title, artist).await? {
        genius_cover(house, hunt, &song).await?;
    }
    Ok(())
}

async fn genius_picture(house: &House, hunt: &Hunt, kind: Kind, asked: (String, Option<String>)) -> Result<(), Trouble> {
    if let (caption, Some(url)) = asked {
        let cover = picture(house, &url).await?;
        hunt.add(kind, caption, "Genius", cover, String::new(), None);
    }
    Ok(())
}

async fn genius_page(house: &House, hunt: &Hunt, song: &Value) -> Result<(), Trouble> {
    let answer = json(house, sources::genius_page(song)?).await?;
    let (about, whole) = sources::genius_about(&answer)?;
    if hunt.found.borrow().album.is_empty() {
        let name = about.album_name()?;
        hunt.found.borrow_mut().album = name;
    }
    hunt.named.cancel();
    if let Some(said) = sources::genius_said(whole)? {
        hunt.text("Genius, about the song", said);
    }
    let album = genius_picture(house, hunt, Kind::Album, about.album_picture()?);
    // The album's picture is on its way when the artist's turns out to be asked wrongly.
    match about.artist_picture() {
        Ok(asked) => {
            let (album, artist) = tokio::join!(album, genius_picture(house, hunt, Kind::Artist, asked));
            album.and(artist)
        }
        Err(why) => {
            album.await?;
            Err(why.into())
        }
    }
}

async fn genius_notes(house: &House, hunt: &Hunt, song: &Value) -> Result<(), Trouble> {
    let answer = json(house, sources::genius_referents(song)?).await?;
    if let Some(said) = sources::genius_notes(&answer)? {
        hunt.text("Genius, readers about single lines", said);
    }
    Ok(())
}

/// Genius: covers and artist, what the song is about, and what readers make of its lines.
async fn annotated(house: &House, hunt: &Hunt, title: &str, artist: &str) -> Result<(), Trouble> {
    let Some(song) = on_genius(house, title, artist).await? else { return Ok(()) };
    let by = song.get("artist_names").map(value::str).unwrap_or_default();
    hunt.found.borrow_mut().names.push(by);
    let (cover, about, notes) =
        tokio::join!(genius_cover(house, hunt, &song), genius_page(house, hunt, &song), genius_notes(house, hunt, &song));
    // the others may be there
    for why in [cover, about, notes].into_iter().filter_map(Result::err) {
        sys::report(format_args!("song_concept: Genius did not tell all: {:.120}", why.why));
    }
    Ok(())
}

// ---- the artist

/// Pictures of the web that a model which sees them takes for official ones of this artist.
async fn looked_at(house: &House, name: &str, query: &str, title: &str, release: &str) -> Result<Vec<(String, String, Picture)>, Trouble> {
    let mut listed = Vec::new();
    for photo in house.outside.web(name.to_owned(), query.to_owned()).await? {
        let source = photo.get("source").and_then(Value::as_str).ok_or_else(|| Trouble::other("KeyError"))?;
        if sources::press(source)? {
            listed.push(photo);
        }
    }
    let thumbs = listed
        .iter()
        .map(|photo| photo.get("thumb").map(value::str).ok_or_else(|| Trouble::other("KeyError")))
        .collect::<Result<Vec<_>, _>>()?;
    let pictures = house.outside.small(thumbs).await?;
    let mut came = Vec::new();
    for (photo, small) in listed.iter().zip(pictures) {
        let Some(small) = small else { continue };
        if f64::from(small.width.max(small.height)) <= 2.2 * f64::from(small.width.min(small.height)) {
            let caption = sources::web_caption(name, photo)?;
            let source = photo.get("source").map(value::str).unwrap_or_default();
            came.push((caption, source, Arc::new(small)));
        }
    }
    if came.is_empty() {
        return Ok(came);
    }
    let captions: Vec<(String, String)> = came.iter().map(|(caption, source, _)| (caption.clone(), source.clone())).collect();
    let pictures: Vec<Picture> = came.iter().map(|(_, _, picture)| Arc::clone(picture)).collect();
    let sheet = house.darkroom.sheet;
    let board = blocking(move || sheet(&pictures, 3, 300)).await?;
    let said = house.outside.ask(sources::looked_prompt(name, release, title, &captions), board, 3.0).await?;
    let fit = sources::fit(&said, came.len())?;
    Ok(fit.into_iter().filter_map(|at| came.get(at).cloned()).collect())
}

/// The artist at the time of this release: concept, press and stage pictures.
async fn portraits(house: &House, hunt: &Hunt, title: &str, artist: &str) -> Result<(), Trouble> {
    // Neither way of the wait fails.
    drop(house.clock.timeout(2.0, hunt.named.cancelled()).await);
    let (names, release) = {
        let found = hunt.found.borrow();
        let release = if found.album.is_empty() { title.to_owned() } else { found.album.clone() };
        (sources::artist_names(artist, &found.names)?, release)
    };
    for (name, query) in sources::artist_queries(&names, &release, artist, title)? {
        hunt.found.borrow_mut().tried.push(query.clone());
        // nobody could look at them: then other words may bring some that are seen in time
        let chosen = looked_at(house, &name, &query, title, &release).await.unwrap_or_else(|why| {
            sys::report(format_args!("song_concept: went on without photos of the artist: {:.120}", why.why));
            Vec::new()
        });
        if !chosen.is_empty() {
            for (caption, source, picture) in chosen {
                hunt.add(Kind::Artist, caption, &source, picture, String::new(), None);
            }
            break;
        }
    }
    Ok(())
}

// ---- Namuwiki

/// The overview of the song and, where somebody wrote it, the meaning of its words.
async fn wiki(house: &House, hunt: &Hunt, title: &str, artist: &str) -> Result<(), Trouble> {
    let mut wiki = sources::Wiki::new(title, artist)?;
    let mut at = 0;
    // grows by the page that is meant, when the first one is about something else of that name
    while let Some(page) = wiki.pages.get(at).cloned() {
        match fetch(house, sources::namu_url(&page), SOURCES_S, 6_000_000).await {
            Ok(bytes) => {
                // Both scans of a large page belong off the loop. Reading it may add a page to try next.
                let (next, read) = blocking(move || {
                    let article = sources::article(&text::utf8_ignore(&bytes))?;
                    let read = wiki.read(at, &article)?;
                    Ok((wiki, read))
                })
                .await?;
                wiki = next;
                if let sources::Read::Said(said) = read {
                    hunt.text("Namuwiki", said);
                    return Ok(());
                }
            }
            Err(why) if why.os => {}
            Err(why) => return Err(why),
        }
        at = at.saturating_add(1);
    }
    Ok(())
}

// ---- the video

pub(crate) async fn run_ytdlp(house: &House, args: &[String]) -> Result<String, Trouble> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    house.songs.run_ytdlp(&args).await.map_err(Trouble::other)
}

/// What YouTube says of a video, without looking for anything to play.
async fn about(house: &House, id: &str, extractor: &str, more: &[&str]) -> Result<Value, Trouble> {
    let printed = run_ytdlp(house, &sources::about_args(id, extractor, more)).await?;
    serde_json::from_str(&printed).map_err(|_wrong| Trouble::other("JSONDecodeError"))
}

/// What most people like to read under it.
async fn comments(house: &House, hunt: &Hunt, id: &str, about_it: &str) -> Result<(), Trouble> {
    let info = about(house, id, sources::COMMENTS_EXTRACTOR, &sources::COMMENTS_ARGS).await?;
    if let Some(said) = sources::comments(&info)? {
        hunt.text(sources::comments_where(about_it), said);
    }
    Ok(())
}

/// All the frames that YouTube shows along the time line, with their seconds, and how long the video is.
pub(crate) async fn stills(house: &Rc<House>, id: &str) -> Result<(Vec<(f64, Picture)>, f64), Trouble> {
    let said = about(house, id, "", &[]).await?;
    let Some(board) = sources::board(&said)? else { return Ok((Vec::new(), 0.0)) };
    let places = Arc::new(Semaphore::new(AT_ONCE));
    let running: Vec<_> = board
        .parts
        .iter()
        .map(|part| {
            let (house, places, url) = (Rc::clone(house), Arc::clone(&places), sources::part_url(part).map(str::to_owned));
            sys::local(async move {
                let _place = places.acquire().await.map_err(Trouble::other)?;
                picture(&house, &url?).await
            })
        })
        .collect();
    let mut sheets = Vec::with_capacity(running.len());
    for part in running {
        sheets.push(part.await.map_err(Trouble::other).and_then(|sheet| sheet));
    }
    let sheets = sheets.into_iter().collect::<Result<Vec<_>, _>>()?;
    let (wide, high) = (board.width, board.height);
    let shots = blocking(move || cut(&sheets, wide, high)).await?;
    let count = sources::shot_count(shots.len(), board.fps, board.length)?;
    let times = (0_u32..).map(|n| (f64::from(n) + 0.5) * board.length / count as f64);
    Ok((times.zip(shots.into_iter().take(count)).collect(), board.length))
}

/// The frames of sheets of them.
fn cut(sheets: &[Picture], wide: u32, high: u32) -> Result<Vec<Picture>, Trouble> {
    let side = |of: u32| i32::try_from(of).map_err(Trouble::other);
    let mut shots = Vec::new();
    for sheet in sheets {
        let rows = sheet.height.checked_div(high).ok_or_else(|| Trouble::other("ZeroDivisionError"))?;
        let columns = sheet.width.checked_div(wide).ok_or_else(|| Trouble::other("ZeroDivisionError"))?;
        for y in 0..rows {
            for x in 0..columns {
                let (left, top) = (side(x.saturating_mul(wide))?, side(y.saturating_mul(high))?);
                let corner = (left, top, left.saturating_add(side(wide)?), top.saturating_add(side(high)?));
                shots.push(Arc::new(geometry::crop(sheet, corner)?));
            }
        }
    }
    Ok(shots)
}

/// `ImageStat.Stat(picture.convert("L")).stddev[0] > 18`: neither black nor an empty place.
fn lively(picture: &velody_pil::Picture) -> Result<bool, Trouble> {
    let grey = convert::convert(picture, Mode::L)?;
    let mut counts = [0_u32; 256];
    for &value in &grey.data {
        if let Some(count) = counts.get_mut(usize::from(value)) {
            *count = count.saturating_add(1);
        }
    }
    let (mut n, mut sum, mut squares) = (0.0, 0.0, 0.0);
    for (value, &count) in (0_u32..).zip(&counts) {
        let (value, count) = (f64::from(value), f64::from(count));
        n += count;
        sum += value * count;
        squares += value * value * count;
    }
    if n == 0.0 {
        return Err(Trouble::other("ZeroDivisionError"));
    }
    Ok(((squares - sum * sum / n) / n).sqrt() > 18.0)
}

/// Pictures from all over the video.
async fn frames(house: &Rc<House>, hunt: &Hunt, id: &str) -> Result<(), Trouble> {
    let (stills, length) = stills(house, id).await?;
    let stills = Rc::new(stills);
    {
        let mut found = hunt.found.borrow_mut();
        found.stills = Rc::clone(&stills);
        found.length = length;
    }
    let pictures: Vec<Picture> = stills.iter().map(|(_, picture)| Arc::clone(picture)).collect();
    let picked = blocking(move || {
        let mut lively_ones = Vec::new();
        for picture in pictures {
            if lively(&picture)? {
                lively_ones.push(picture);
            }
        }
        Ok(rules::evenly(&lively_ones, written::FRAMES).into_iter().map(Arc::clone).collect::<Vec<_>>())
    })
    .await?;
    if !picked.is_empty() {
        hunt.found.borrow_mut().frames = picked;
    }
    Ok(())
}

async fn thumbnail(house: &House, hunt: &Hunt, still: &str, about_it: &str) -> Result<(), Trouble> {
    // old videos have no large one
    for name in ["maxresdefault", "hqdefault"] {
        match picture(house, &format!("{still}{name}.jpg")).await {
            Ok(cover) => {
                hunt.add(Kind::Video, format!("thumbnail of the video {about_it}"), "YouTube", cover, String::new(), None);
                return Ok(());
            }
            Err(why) if why.os => {}
            Err(why) => return Err(why),
        }
    }
    Ok(())
}

/// Three that YouTube has chosen; they are there long before the others.
async fn moments(house: &House, hunt: &Hunt, still: &str) -> Result<(), Trouble> {
    let mut few = Vec::with_capacity(3);
    for n in 1..=3 {
        few.push(picture(house, &format!("{still}hq{n}.jpg")).await?);
    }
    if hunt.found.borrow().frames.is_empty() {
        let cropped = blocking(move || {
            few.iter()
                .map(|f| {
                    let wide = i32::try_from(f.width).map_err(Trouble::other)?;
                    let high = i32::try_from(f.height).map_err(Trouble::other)?;
                    let bottom = high.saturating_mul(7).checked_div(8).unwrap_or(high);
                    let top = high.checked_div(8).unwrap_or(0);
                    Ok(Arc::new(geometry::crop(f, (0, top, wide, bottom))?))
                })
                .collect::<Result<Vec<_>, Trouble>>()
        })
        .await?;
        // The frames of the time line may have come meanwhile; Python reads them before it assigns.
        let mut found = hunt.found.borrow_mut();
        if found.frames.is_empty() {
            found.frames = cropped;
        }
    }
    Ok(())
}

/// The official video: its picture, its frames, and what people write under it.
async fn video(house: &Rc<House>, hunt: &Hunt, title: &str, artist: &str) -> Result<(), Trouble> {
    let search = ["--flat-playlist".to_owned(), "--dump-single-json".to_owned(), sources::video_search(title, artist)];
    let listed = run_ytdlp(house, &search).await?;
    let Some(video) = sources::official_of(&listed, title, artist)? else { return Ok(()) };
    let about_it = video.about();
    let still = format!("https://i.ytimg.com/vi/{}/", video.id);
    let names: BTreeSet<String> = std::iter::once(artist.to_owned()).chain(hunt.found.borrow().names.iter().cloned()).collect();
    let mut published = false;
    if !rules::other_video(&video.title)? {
        for name in &names {
            published = published || video.published_by(name)?;
        }
    }
    {
        let mut found = hunt.found.borrow_mut();
        found.video.clone_from(&video.id);
        // which names are there by now
        found.official = published;
    }
    let (thumbnail, moments, frames, comments) = tokio::join!(
        thumbnail(house, hunt, &still, &about_it),
        moments(house, hunt, &still),
        frames(house, hunt, &video.id),
        comments(house, hunt, &video.id, &about_it),
    );
    for why in [thumbnail, moments, frames, comments].into_iter().filter_map(Result::err) {
        sys::report(format_args!("song_concept: {title}: the video tells less: {:.120}", why.why));
    }
    Ok(())
}

// ---- every source at once

/// Starts a source; what it failed with is kept for the one who waits.
fn start(
    house: &House,
    failed: &Rc<RefCell<Vec<(&'static str, Trouble)>>>,
    name: &'static str,
    source: impl Future<Output = Result<(), Trouble>> + 'static,
) -> (&'static str, velody_serve::Task) {
    let failed = Rc::clone(failed);
    let task = house.behind.spawn("source", |_cancel| async move {
        if let Err(why) = source.await {
            failed.borrow_mut().push((name, why));
        }
        Ok(())
    });
    (name, task)
}

/// Every source at once. What has not come when nobody waits any more goes on and adds to what nobody reads.
pub(crate) async fn look_up(house: Rc<House>, track: Object) -> Result<Rc<Evidence>, Trouble> {
    let title: Rc<str> = music::clean_title(&told(&track, "title")?)?.into();
    let artist: Rc<str> = artist_of(&track).into();
    let hunt = Rc::new(Hunt::default());
    let failed = Rc::new(RefCell::new(Vec::new()));
    let of = || (Rc::clone(&house), Rc::clone(&hunt), Rc::clone(&title), Rc::clone(&artist));
    let mut asked = Vec::new();
    for country in ["us", "jp", "kr"] {
        let (h, found, t, a) = of();
        asked.push(start(&house, &failed, "shop", async move { shop(&h, &found, country, &t, &a).await }));
    }
    let (h, found, t, a) = of();
    asked.push(start(&house, &failed, "annotated", async move { annotated(&h, &found, &t, &a).await }));
    let (h, found, t, a) = of();
    asked.push(start(&house, &failed, "artist", async move { portraits(&h, &found, &t, &a).await }));
    let (h, found, t, a) = of();
    asked.push(start(&house, &failed, "wiki", async move { wiki(&h, &found, &t, &a).await }));
    let (h, found, t, a) = of();
    asked.push(start(&house, &failed, "video", async move { video(&h, &found, &t, &a).await }));
    let all = || async {
        for (_, task) in &asked {
            task.done().await;
        }
    };
    let late = || asked.iter().any(|(_, task)| !task.is_done());
    let end = house.clock.mono() + MUST_S;
    drop(house.clock.timeout(SOURCES_S, all()).await);
    while late() && !MUST.iter().all(|kind| hunt.found.borrow().pictures.iter().any(|p| p.kind == *kind)) {
        let left = end - house.clock.mono();
        if left <= 0.0 {
            break;
        }
        drop(house.clock.timeout(left.min(0.2), all()).await);
    }
    for (name, why) in failed.borrow().iter() {
        sys::report(format_args!("song_concept: {title}: {name} says nothing: {:.140}", why.why));
    }
    let waited: Vec<&str> = asked.iter().filter(|(_, task)| !task.is_done()).map(|(name, _)| *name).collect();
    if !waited.is_empty() {
        sys::report(format_args!("song_concept: {title}: not waited for {}", waited.join(", ")));
    }
    let single = {
        let found = hunt.found.borrow();
        found.album.is_empty() && found.pictures.iter().any(|p| p.kind == Kind::Song)
    };
    Ok(Rc::new(Hunt::evidence(&hunt, single)))
}
