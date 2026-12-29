//! The concept of a song and the hand of a play (`Concept`, `Look`), and the sleeves of a playlist. What it asks of the rest
//! of the stage goes through [`Outside`] and [`Darkroom`], so that the judge's door takes these files in without the stage.
//!
//! Python runs the looking up, the pictures and the files in threads, which go on when who asked has left: here they are tasks
//! of [`House::behind`], and only the waiting for them is broken off.

use super::draw;
use super::look_up::{self, Evidence, Hunt};
use super::models::Models;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::{Semaphore, oneshot, watch};
use velody_logic::director::Object;
use velody_logic::music::names as music;
use velody_logic::py::{raised::Raised, re::ReError, value};
use velody_logic::song_concept::{self as rules, sheet as written};
use velody_logic::song_library::Track;
use velody_logic::song_styles;
use velody_logic::sys;
use velody_out::model_choice;
use velody_out::music::fetch::Songs;
use velody_serve::{Cancel, Clock, Stop, Task, TaskSet, until};
use velody_store::songs::{Library, webp_of};

/// Seconds after which nobody is held up longer by the light of a song, or by all of its concept.
const SEEN_S: f64 = 14.0;
const KNOWN_S: f64 = 20.0;
/// Covers that are remembered.
const SLEEVES: usize = 500;
/// The catalogues count how often they are asked: so many covers are looked for at once.
const SHELVES: usize = 3;

/// A picture, `RGB`.
pub(crate) type Picture = Arc<velody_pil::Picture>;

/// The cover of a song that waits in a playlist; `None` while it is looked for. The path is `None` when no catalogue has it.
pub(crate) type Sleeve = watch::Receiver<Option<Result<Option<PathBuf>, Arc<str>>>>;

/// What went wrong. `os`: what Python raises as an `OSError`, which some places go on in spite of.
#[derive(Debug, Clone)]
pub(crate) struct Trouble {
    pub os: bool,
    pub why: String,
}

impl Trouble {
    pub(crate) fn os(why: impl fmt::Display) -> Self {
        Self { os: true, why: why.to_string() }
    }

    pub(crate) fn other(why: impl fmt::Display) -> Self {
        Self { os: false, why: why.to_string() }
    }
}

impl fmt::Display for Trouble {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.why)
    }
}

impl std::error::Error for Trouble {}

impl From<Raised> for Trouble {
    fn from(why: Raised) -> Self {
        Self::other(match why {
            // What was wrong may hold his words.
            Raised::Python(name) | Raised::Ours(name, _) => name.to_owned(),
            Raised::Pattern(why) => why.to_string(),
        })
    }
}

impl From<ReError> for Trouble {
    fn from(why: ReError) -> Self {
        Self::other(why)
    }
}

impl From<io::Error> for Trouble {
    fn from(why: io::Error) -> Self {
        Self::os(why)
    }
}

impl From<velody_pil::PilError> for Trouble {
    fn from(why: velody_pil::PilError) -> Self {
        Self::other(why)
    }
}

impl From<velody_store::Error> for Trouble {
    fn from(why: velody_store::Error) -> Self {
        Self::other(why.as_python().0)
    }
}

pub(crate) type Asked<T> = Pin<Box<dyn Future<Output = Result<T, Trouble>>>>;

/// What is asked of the finder (S18) and of the directing (S10).
pub(crate) trait Outside {
    /// The whole of a file from the public internet (`finder.fetch`).
    fn fetch(&self, url: String, patience_s: f64, limit: usize) -> Asked<Vec<u8>>;
    /// The small pictures of these addresses that are here in time (`finder.arrived` of `finder.small`).
    fn small(&self, urls: Vec<String>) -> Asked<Vec<Option<velody_pil::Picture>>>;
    /// Pictures of the web with their titles (`finder.web`).
    fn web(&self, name: String, query: String) -> Asked<Vec<Value>>;
    /// One question to the fast model about a picture (`finder.ask`).
    fn ask(&self, question: String, picture: Vec<u8>, patience_s: f64) -> Asked<Value>;
    /// `song_styles.choose`.
    fn choose_style(&self, genre: &str, song: &str, looks: &[String]) -> Result<String, Stop>;
    /// The genres as a prompt names them.
    fn genres_asked(&self) -> String;
}

/// `finder.sheet` of pictures, so many in a row and each so wide and high.
pub(crate) type Sheet = fn(&[Picture], u32, u32) -> Result<Vec<u8>, Trouble>;
/// `finder.twins` of two places among these pictures.
pub(crate) type Same = fn(&[Picture]) -> Box<dyn Fn(usize, usize) -> bool>;

/// The reckoning on pictures that is the finder's; it runs off the loop.
#[derive(Clone, Copy)]
pub(crate) struct Darkroom {
    /// `finder.opened(data).convert("RGB")`.
    pub opened: fn(&[u8]) -> Result<velody_pil::Picture, Trouble>,
    /// Numbered pictures on one board, as JPEG.
    pub sheet: Sheet,
    pub same: Same,
}

/// What `song_concept.py` has of the whole process, and what it reaches.
pub(crate) struct House {
    pub clock: Clock,
    pub outside: Rc<dyn Outside>,
    pub darkroom: Darkroom,
    pub models: Models,
    pub choice: model_choice::Models,
    pub songs: Arc<Songs>,
    /// The song library.
    pub library: PathBuf,
    /// The pictures that the page and the painter need as files (`KEPT`).
    pub kept: PathBuf,
    pub behind: TaskSet,
    /// By file name, the oldest first: a list of songs is drawn again and again, and asks each time.
    sleeves: RefCell<Vec<(String, Sleeve)>>,
    shelves: Arc<Semaphore>,
}

/// Where a house is and what it reaches.
pub(crate) struct Furnished {
    pub clock: Clock,
    pub outside: Rc<dyn Outside>,
    pub darkroom: Darkroom,
    pub models: Models,
    pub choice: model_choice::Models,
    pub songs: Arc<Songs>,
    pub library: PathBuf,
    pub kept: PathBuf,
}

/// Waits for work that goes on although its asker may leave.
pub(crate) async fn joined<T>(cancel: &Cancel, work: oneshot::Receiver<T>) -> Result<T, Stop> {
    Ok(until(cancel, work).await?.map_err(|_gone| Trouble::other("the work was given up"))?)
}

/// Runs blocking work: pictures and files.
pub(crate) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, Trouble> + Send + 'static) -> Result<T, Trouble> {
    sys::blocking(work).await.map_err(Trouble::other)?
}

/// `track[key]` as a text, where Python fails without it.
pub(crate) fn told(track: &Object, key: &str) -> Result<String, Trouble> {
    Ok(track.get(key).map(value::str).ok_or(Raised::Python("KeyError"))?)
}

/// `track.get("artist", "")`
pub(crate) fn artist_of(track: &Object) -> String {
    track.get("artist").map(value::str).unwrap_or_default()
}

/// The song, whichever upload of it is played: the name of its files (`_named`).
pub(crate) fn named(track: &Object) -> Result<String, Trouble> {
    let (title, artist) = (told(track, "title")?, artist_of(track));
    // Python reads the id only when nothing of the names is left.
    let id = match music::bare(&format!("{} {artist}", music::clean_title(&title)?))?.is_empty() {
        true => told(track, "id")?,
        false => String::new(),
    };
    Ok(rules::named(&id, &title, &artist)?)
}

/// A dict of the finder or of yt-dlp, `{}` when there is none.
fn shown(cover: &str, released: &str) -> Object {
    let mut out = Object::new();
    out.insert("cover".to_owned(), Value::from(format!("/media/heard/{cover}")));
    out.insert("released".to_owned(), Value::from(released));
    out
}

fn library_track(track: &Object) -> Result<Track, Trouble> {
    Ok(Track::of(&Value::Object(track.clone())).ok_or(Raised::Python("AttributeError"))?)
}

/// Writes the cover where the page asks for it: whole or not at all (`_show_sleeve`).
fn show_sleeve(kept: &Path, track: &Object, image: &[u8], released: &str) -> Result<Object, Trouble> {
    let name = format!("{}-cover.webp", named(track)?);
    sys::replace_file(&kept.join(&name), 0o644, image)?;
    Ok(shown(&name, released))
}

impl House {
    pub(crate) fn new(furnished: Furnished) -> Rc<Self> {
        let Furnished { clock, outside, darkroom, models, choice, songs, library, kept } = furnished;
        Rc::new(Self {
            clock,
            outside,
            darkroom,
            models,
            choice,
            songs,
            library,
            kept,
            behind: TaskSet::new(&Cancel::new(), sys::report),
            sleeves: RefCell::default(),
            shelves: Arc::new(Semaphore::new(SHELVES)),
        })
    }

    /// Starts `work`, which runs to its end whether or not somebody waits for it.
    pub(crate) fn beside<T: 'static>(&self, work: impl Future<Output = T> + 'static) -> oneshot::Receiver<T> {
        let (tell, hear) = oneshot::channel();
        self.behind.spawn("concept", |_cancel| async move {
            // Nobody may be left to hear it.
            drop(tell.send(work.await));
            Ok(())
        });
        hear
    }

    /// The same from the library, without asking anybody; `{}` when it is not there (`kept_sleeve`).
    async fn kept_sleeve(&self, track: Object) -> Result<Object, Trouble> {
        let (library, kept) = (self.library.clone(), self.kept.clone());
        blocking(move || {
            let Some(release) = Library::new(&library).release(&library_track(&track)?)? else { return Ok(Object::new()) };
            show_sleeve(&kept, &track, &release.image, &release.about.released)
        })
        .await
    }

    /// A small display copy, never an artist photo or a video frame. When the shop has strictly this song, it is kept for
    /// good (`sleeve`).
    async fn sleeve(&self, track: Object, found: &Evidence) -> Result<Object, Trouble> {
        let choice = written::sleeve(found.pictures.iter().map(|p| (p.kind, !p.released.is_empty())));
        let Some(p) = choice.and_then(|at| found.pictures.get(at)).map(Rc::clone) else { return Ok(Object::new()) };
        let (picture, released, entry) = (Arc::clone(&p.picture), p.released.clone(), p.entry.clone());
        let (library, kept) = (self.library.clone(), self.kept.clone());
        blocking(move || {
            let image = webp_of(&picture)?;
            let shown = show_sleeve(&kept, &track, &image, &released)?;
            if let Some(entry) = entry {
                Library::new(&library).keep_release(&library_track(&track)?, &entry, &image)?;
            }
            Ok(shown)
        })
        .await
    }

    /// `_find_sleeve`: nothing else is looked up, the song may never be played.
    async fn find_sleeve(self: Rc<Self>, title: String, artist: String, file: PathBuf) -> Result<Option<PathBuf>, Trouble> {
        let mut track = Object::new();
        track.insert("title".to_owned(), Value::from(title.as_str()));
        track.insert("artist".to_owned(), Value::from(artist.as_str()));
        if file.is_file() || !self.kept_sleeve(track.clone()).await?.is_empty() {
            return Ok(Some(file));
        }
        let title = music::clean_title(&title)?;
        let hunt = Hunt::default();
        let hunt = Rc::new(hunt);
        let mut failed = None;
        for source in ["us", "kr", "jp", ""] {
            let asked = if source.is_empty() {
                look_up::genius_only(&self, &hunt, &title, &artist).await
            } else {
                look_up::shop(&self, &hunt, source, &title, &artist).await
            };
            // another catalogue may have it
            if let Err(why) = asked {
                failed = Some(why);
            }
            if !self.sleeve(track.clone(), &Hunt::evidence(&hunt, false)).await?.is_empty() {
                return Ok(Some(file));
            }
        }
        // it may be there the next time
        match failed {
            Some(why) => Err(why),
            None => Ok(None),
        }
    }

    /// The file with the cover of a song that waits in the playlist (`coming_sleeve`).
    pub(crate) fn coming_sleeve(self: &Rc<Self>, title: &str, artist: &str) -> Sleeve {
        let mut track = Object::new();
        track.insert("title".to_owned(), Value::from(title));
        track.insert("artist".to_owned(), Value::from(artist));
        let name = match named(&track) {
            Ok(name) => format!("{name}-cover.webp"),
            Err(why) => return watch::channel(Some(Err(why.why.into()))).1,
        };
        let file = self.kept.join(&name);
        if let Some((_, job)) = self.sleeves.borrow().iter().find(|(known, _)| *known == name) {
            let good = match &*job.borrow() {
                None => true,
                Some(Ok(path)) => path.is_none() || file.is_file(),
                Some(Err(_)) => false,
            };
            if good {
                return job.clone();
            }
        }
        let (tell, job) = watch::channel(None);
        let (house, shelves) = (Rc::clone(self), Arc::clone(&self.shelves));
        let (title, artist) = (title.to_owned(), artist.to_owned());
        self.behind.spawn("sleeve", |_cancel| async move {
            let _shelf = shelves.acquire_owned().await?;
            let found = house.find_sleeve(title, artist, file).await;
            drop(tell.send(Some(found.map_err(|why| why.why.into()))));
            Ok(())
        });
        let mut sleeves = self.sleeves.borrow_mut();
        while sleeves.len() >= SLEEVES {
            sleeves.remove(0);
        }
        match sleeves.iter_mut().find(|(known, _)| *known == name) {
            Some((_, old)) => *old = job.clone(),
            None => sleeves.push((name, job.clone())),
        }
        job
    }
}

/// The sheet of a song for one play. It grows while the song may be playing already: nobody has to wait for it, and what is
/// made from then on follows it.
pub(crate) struct Concept {
    pub sheet: BTreeMap<String, String>,
    pub sleeve: Object,
    /// What it was read from.
    pub found: Option<Rc<Evidence>>,
    pub covered: Cancel,
    /// The sheet is as good as it gets (`known`).
    pub known: Cancel,
    /// Its colours and its light are settled, or it will have none (`seen`).
    pub seen: Cancel,
    pub task: Option<Task>,
}

type Shared = Rc<RefCell<Concept>>;

fn begin_concept(house: &Rc<House>, track: Rc<RefCell<Object>>, model: String) -> Shared {
    let concept = Rc::new(RefCell::new(Concept {
        sheet: BTreeMap::new(),
        sleeve: Object::new(),
        found: None,
        covered: Cancel::new(),
        known: Cancel::new(),
        seen: Cancel::new(),
        task: None,
    }));
    let (of, shared) = (Rc::clone(house), Rc::clone(&concept));
    let task = house.behind.spawn("concept", |cancel| async move {
        let began = of.clock.mono();
        // Python reads the title before its `try`: without one nobody is ever let go.
        let title = told(&track.borrow(), "title")?;
        let (covered, known, seen) = {
            let concept = shared.borrow();
            (concept.covered.clone(), concept.known.clone(), concept.seen.clone())
        };
        {
            let work = find(&of, &shared, &track, model, &title, began, &cancel);
            let seen_at = of.clock.sleep(SEEN_S);
            let known_at = of.clock.sleep(KNOWN_S);
            tokio::pin!(work, seen_at, known_at);
            loop {
                tokio::select! {
                    biased;
                    () = &mut seen_at, if !seen.is_cancelled() => seen.cancel(),
                    () = &mut known_at, if !known.is_cancelled() => known.cancel(),
                    done = &mut work => {
                        // the song goes on without it
                        if let Err(Stop::Failed(why)) = done {
                            sys::report(format_args!("song_concept: {title}: no concept: {why}"));
                        }
                        break;
                    }
                }
            }
        }
        covered.cancel();
        seen.cancel();
        known.cancel();
        Ok(())
    });
    concept.borrow_mut().task = Some(task);
    concept
}

/// `Concept._find`, whose `finally` is what follows its call.
async fn find(
    house: &Rc<House>,
    concept: &Shared,
    track: &RefCell<Object>,
    model: String,
    title: &str,
    began: f64,
    cancel: &Cancel,
) -> Result<(), Stop> {
    {
        let track = track.borrow();
        // a song of her own has no world yet
        if !track.get("artist").is_some_and(value::truthy) || track.contains_key("_sung") || told(&track, "id")?.starts_with("velody-") {
            return Ok(());
        }
    }
    let now = || track.borrow().clone();
    let (of, asked) = (Rc::clone(house), now());
    let kept = house.beside(async move { of.kept_sleeve(asked).await });
    match joined(cancel, kept).await? {
        Ok(sleeve) => concept.borrow_mut().sleeve = sleeve,
        Err(why) if why.os => {}
        Err(why) => return Err(why.into()),
    }
    if !concept.borrow().sleeve.is_empty() {
        concept.borrow().covered.cancel();
    }
    let looking = house.beside(look_up::look_up(Rc::clone(house), now()));
    let found = joined(cancel, looking).await??;
    concept.borrow_mut().found = Some(Rc::clone(&found));
    if concept.borrow().sleeve.is_empty() {
        let (of, asked, evidence) = (Rc::clone(house), now(), Rc::clone(&found));
        let made = house.beside(async move { of.sleeve(asked, &evidence).await });
        match joined(cancel, made).await? {
            Ok(sleeve) => concept.borrow_mut().sleeve = sleeve,
            Err(why) if why.os => {}
            Err(why) => return Err(why.into()),
        }
    }
    concept.borrow().covered.cancel();
    let looked = house.clock.mono() - began;
    if found.pictures.is_empty() && found.frames.is_empty() {
        sys::report(format_args!(
            "song_concept: {title}: no picture of the song was found in {looked:.1}s, it is painted from its words alone"
        ));
        return Ok(());
    }
    let grow = grower(Rc::clone(house), Rc::clone(concept), title.to_owned(), began);
    let drawing = house.beside(draw::draw_up(Rc::clone(house), now(), Rc::clone(&found), model, grow));
    let sheet = joined(cancel, drawing).await??;
    let empty = sheet.is_empty();
    concept.borrow_mut().sheet = sheet;
    if empty {
        sys::report(format_args!("song_concept: {title}: nobody could read its pictures, it is painted from its words alone"));
        return Ok(());
    }
    sys::report(format_args!(
        "song_concept: {title}: concept after {:.1}s, sources {looked:.1}s ({}; {} frames of video {})",
        house.clock.mono() - began,
        found.report(),
        found.frames.len(),
        if found.video.is_empty() { "-" } else { &found.video },
    ));
    Ok(())
}

/// `Concept._grow`: another line of the sheet is complete.
fn grower(house: Rc<House>, concept: Shared, title: String, began: f64) -> draw::Grow {
    Box::new(move |sheet| {
        let mut concept = concept.borrow_mut();
        if concept.task.as_ref().is_some_and(Task::is_done) {
            return;
        }
        if concept.sheet.is_empty() {
            sys::report(format_args!("song_concept: {title}: its light and colours after {:.1}s", house.clock.mono() - began));
        }
        let enough = sheet.contains_key(written::ENOUGH) && sheet.contains_key("TYPE");
        concept.sheet = sheet;
        concept.seen.cancel();
        if enough {
            concept.known.cancel();
        }
    })
}

/// How one play of a song is painted: the world of its sheet, by the hand that was drawn for it. One hand from the first
/// picture to the last.
pub(crate) struct Look {
    pub concept: Shared,
    house: Rc<House>,
    track: Rc<RefCell<Object>>,
    looks: Vec<String>,
    style: String,
}

fn wished(looks: &[String]) -> Result<(Option<&'static str>, BTreeSet<&'static str>), Stop> {
    Ok(song_styles::wished(looks)?)
}

impl Look {
    /// The play of `track`, whose dict the performance goes on filling.
    pub(crate) fn new(house: &Rc<House>, track: Rc<RefCell<Object>>, model: String, looks: Vec<String>) -> Rc<RefCell<Self>> {
        let concept = begin_concept(house, Rc::clone(&track), model);
        Rc::new(RefCell::new(Self { concept, house: Rc::clone(house), track, looks, style: String::new() }))
    }

    /// Empty until the genre is known, or nobody waits for it any more.
    fn style(&mut self) -> Result<&str, Stop> {
        if self.style.is_empty() && self.concept.borrow().seen.is_cancelled() {
            let genre = self.genre()?;
            let song = named(&self.track.borrow())?;
            self.style = self.house.outside.choose_style(&genre, &song, &self.looks)?;
            let title = told(&self.track.borrow(), "title")?;
            sys::report(format_args!("song_concept: {title}: {genre}, painted as {}", self.style));
        }
        Ok(&self.style)
    }

    pub(crate) fn genre(&self) -> Result<String, Stop> {
        let said = self.concept.borrow().sheet.get("GENRE").cloned();
        Ok(written::genre(&self.track.borrow(), said.as_deref()).map_err(Trouble::from)?)
    }

    /// He wants it otherwise. Whether that changes the hand; then everything that is still to come is painted anew.
    pub(crate) fn restyle(&mut self, looks: Vec<String>) -> Result<bool, Stop> {
        self.looks = looks;
        let (want, against) = wished(&self.looks)?;
        if !written::another(&self.style, want, &against) {
            return Ok(false);
        }
        self.style.clear();
        Ok(!self.style()?.is_empty())
    }

    /// What the hands read. The style holds for what they build in code as much as for the pictures.
    pub(crate) fn sheet(&mut self) -> Result<BTreeMap<String, String>, Stop> {
        self.style()?;
        let asked = wished(&self.looks)?.0.is_some();
        let mut sheet = self.concept.borrow().sheet.clone();
        let line = written::style_line(&self.style, sheet.get("PAINT").map(String::as_str), asked);
        if !line.is_empty() {
            sheet.insert("STYLE".to_owned(), line);
        }
        Ok(sheet)
    }
}
