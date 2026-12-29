//! The place in which a song is staged as one take (`stage/song_space.py`): the course in which models write it. What only
//! reckons, the chain of the scenes with it, is `velody_logic::song_space`. It asks the stage for nothing, so that the
//! judge's door can take it in.

use super::models::{Failed, Models};
use super::stock;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::sync::Arc;
use std::task::Poll;
use tokio::sync::{Semaphore, mpsc, oneshot};
use velody_logic::director::Object;
use velody_logic::py::text;
use velody_logic::song_space::{self as rules, Fault, Look, Plan, Scene, Seen, Sheet, Told};
use velody_logic::sys;
use velody_serve::{Cancel, Clock, Queue, Stop, TaskSet, WhenFull, until};

/// For the journey, and again for the scenes: a careful model needs 85 s for the first; what takes longer comes too late
/// for most of a song.
const WRITER_S: f64 = 150.0;
/// Scenes that are written at once: a provider that is asked for more turns every call away for a while.
const SIDE_BY_SIDE: usize = 8;
/// Writes what the chosen model could not.
const SPARE: &str = "anthropic/claude-sonnet-5-6";

/// What `described` is asked.
pub(crate) struct Described {
    pub about: String,
    pub scenes: Vec<Value>,
    pub text: BTreeMap<i64, String>,
    pub sheet: BTreeMap<String, String>,
    pub ink: String,
    pub palette: Vec<String>,
    /// The course of the official video (`song_concept.course`).
    pub seen: Option<Object>,
    pub past: Vec<String>,
    pub wishes: String,
    pub model: String,
    pub first: usize,
}

/// The journey of a song, and its scenes by number.
pub(crate) type Scenes = (Object, BTreeMap<i64, Object>);

/// One asking of a writer: what it is told, what it is asked, and of which model.
pub(crate) struct Question {
    pub system: &'static str,
    pub user: String,
    pub model: String,
}

/// Why a writer gave nothing.
#[derive(Debug)]
pub(crate) enum Unwritten {
    Model(Failed),
    /// This model answered without a word.
    Nothing(String),
}

impl fmt::Display for Unwritten {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Model(why) => write!(out, "{why}"),
            Self::Nothing(model) => write!(out, "{model} said nothing"),
        }
    }
}

/// Who asks a model (`described`'s `ask`). The asking goes on when nobody waits for it any more, as Python's thread does,
/// until it sees that `stop` is set.
pub(crate) type Ask = Rc<dyn Fn(Question, Cancel) -> oneshot::Receiver<Result<String, Unwritten>>>;
/// The textures a scene can wear, told for a story (`tile_index.catalogue`).
pub(crate) type Catalogue = Rc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<String, Stop>>>>>;

/// What the writing of a song needs.
pub(crate) struct Desk {
    pub clock: Clock,
    pub ask: Ask,
    pub catalogue: Catalogue,
}

/// One model at it, and those that stand in for it (`write`). Without an effort: the chosen model thinks three minutes
/// with one, and writes no better.
async fn write(models: &Models, asked: &Question, stop: &Cancel) -> Result<String, Unwritten> {
    let began = models.clock.mono();
    let said = models.complete(&asked.model, asked.system, &asked.user, 14000, Some("none"), stop).await.map_err(Unwritten::Model)?;
    if text::strip(&said).is_empty() {
        return Err(Unwritten::Nothing(asked.model.clone()));
    }
    let (took, long) = (models.clock.mono() - began, said.chars().count());
    sys::report(format_args!("song_space: written by {} in {took:.1}s, {long} characters", asked.model));
    Ok(said)
}

/// The writers of the stage.
pub(crate) fn writer(models: Models) -> Ask {
    Rc::new(move |asked, stop| {
        let writing = models.clone();
        models.aside(async move { write(&writing, &asked, &stop).await })
    })
}

fn missing(what: &'static str) -> Fault {
    Fault::Missing(what)
}

/// What a writer said, or the words of the log for why not.
fn heard(said: Result<Result<String, Unwritten>, oneshot::error::RecvError>) -> Result<String, String> {
    said.map_err(|why| why.to_string())?.map_err(|why| why.to_string())
}

fn report(what: fmt::Arguments<'_>, why: &str) {
    let why: String = why.chars().take(160).collect();
    sys::report(format_args!("song_space: {what}: {why}"));
}

/// `asyncio.timeout(WRITER_S)`: the time that the waits of the writing share.
struct Limit {
    clock: Clock,
    at: f64,
}

/// The time is up.
struct Late;

impl Limit {
    fn new(clock: Clock) -> Self {
        let at = clock.mono() + WRITER_S;
        Self { clock, at }
    }

    async fn within<F: Future>(&self, future: F) -> Result<F::Output, Late> {
        self.clock.timeout(self.at - self.clock.mono(), future).await.map_err(|_elapsed| {
            sys::report(format_args!("song_space: the place of the song is not finished in time"));
            Late
        })
    }
}

fn object(of: &impl Serialize) -> Result<Object, Stop> {
    Ok(serde_json::from_value(serde_json::to_value(of)?)?)
}

/// The course of the video as the rules read it: its scenes by number.
fn seen_of(mut course: Object) -> Seen {
    let mut words = |key: &str| course.shift_remove(key).and_then(|value| value.as_str().map(str::to_owned));
    let (times, turn) = (words("times"), words("turn"));
    let scenes = course.shift_remove("scenes").and_then(|value| {
        let Value::Object(rows) = value else { return None };
        Some(rows.into_iter().filter_map(|(k, row)| Some((k.parse().ok()?, row.as_str()?.to_owned()))).collect())
    });
    Seen { times, scenes, turn, extra: course.into_iter().collect() }
}

/// The journey of a song with all of its scenes from number `first` on as the director tells them, and then again with
/// every one that somebody has dressed more richly, side by side (`described`). The writing ends when `tell`'s receiver is
/// gone or `cancel` comes.
pub(crate) async fn course(desk: Desk, asked: Described, tell: mpsc::Sender<Result<Scenes, Stop>>, cancel: Cancel) {
    let stop = Cancel::new();
    let _finally = stop.clone().drop_guard();
    let ended = {
        let mut work = pin!(until(&cancel, written(&desk, asked, &tell, &stop)));
        let mut gone = pin!(tell.closed());
        poll_fn(|cx| if gone.as_mut().poll(cx).is_ready() { Poll::Ready(None) } else { work.as_mut().poll(cx).map(Some) }).await
    };
    let why = match ended {
        None | Some(Ok(Ok(()))) => return,
        Some(Ok(Err(why))) => why,
        Some(Err(cancelled)) => cancelled.into(),
    };
    // Nobody is told when nobody listens any more.
    drop(tell.send(Err(why)).await);
}

/// `yield`: the writing goes on when the caller has taken what it was given. Whether somebody still takes.
async fn give(tell: &mpsc::Sender<Result<Scenes, Stop>>, scenes: Scenes) -> bool {
    tell.send(Ok(scenes)).await.is_ok() && tell.reserve().await.is_ok()
}

async fn written(desk: &Desk, asked: Described, tell: &mpsc::Sender<Result<Scenes, Stop>>, stop: &Cancel) -> Result<(), Stop> {
    let Described { about, scenes, text: lines, sheet, ink, palette, seen, past, wishes, model, first } = asked;
    let sheet: Sheet = sheet;
    let seed = rules::sha1(about.as_bytes());
    let scenes = scenes.into_iter().map(serde_json::from_value).collect::<Result<Vec<Scene>, _>>()?;
    let lines: rules::Text = lines.into_iter().collect();
    let viewed = seen.as_ref().is_some_and(|course| !course.is_empty());
    let seen = seen.map(seen_of);
    let mut looks = rules::looks_of(&scenes, seen.as_ref(), &sheet, &palette, &seed)?;
    let settled = (viewed || sheet.get("PALETTE").is_some_and(|colours| !colours.is_empty())) && wishes.is_empty();
    let shown: &[Look] = if settled { &looks } else { &[] };
    let question = rules::journey_prompt(&about, &scenes, &lines, &sheet, seen.as_ref(), &past, &wishes, shown)?;
    let genre = text::lower(sheet.get("GENRE").and_then(|genre| genre.split(' ').next()).unwrap_or(""));
    let (director, hand) = stock::words()?;

    let mut limit = Limit::new(desk.clock.clone());
    let mut journey = None;
    for writer in [model.as_str(), SPARE] {
        let said = (desk.ask)(Question { system: director, user: question.clone(), model: writer.to_owned() }, stop.clone());
        let Ok(said) = limit.within(said).await else { return Ok(()) };
        match heard(said).and_then(|said| rules::read_journey(&said, &scenes).map_err(|why| format!("{why:?}"))) {
            Ok(found) => journey = found,
            Err(why) => report(format_args!("no journey by {writer}"), &why),
        }
        if journey.is_some() {
            break;
        }
    }
    let Some(mut journey) = journey else { return Ok(()) };

    let rows = journey.scenes.as_mut().ok_or_else(|| missing("scenes"))?;
    if !settled {
        for (look, q) in looks.iter_mut().zip(rows.iter()) {
            let Some(own) = &q.look else { continue };
            let day = match q.light.as_deref() {
                Some(light) => rules::light_day(light)?,
                None => None,
            };
            look.shade.clone_from(&own.shade);
            look.light.clone_from(&own.light);
            look.other.clone_from(&own.other);
            look.day = day.or(look.day);
        }
    }
    rules::_turned(rows, &looks, &scenes)?;
    let stuff = rules::stuff_of(journey.stuff.as_deref().unwrap_or(""), Some(&genre), &seed)?;
    let mut told = rules::_from_journey(&journey, &scenes, &lines, &looks, &seed)?;
    let letters = rules::_letters(&sheet)?;
    let made_of = |k: usize, plan: &Plan| -> Result<Plan, Fault> {
        let mut plan = plan.clone();
        plan.letters = Some(letters.clone());
        let (look, one) = (looks.get(k).ok_or_else(|| missing("look"))?, scenes.get(k).ok_or_else(|| missing("scene"))?);
        let seed = seed.get(k.saturating_add(5) % 20).copied().ok_or_else(|| missing("seed"))?;
        rules::whole(&mut plan, &ink, &palette, look, &stuff, one, i64::from(seed))?;
        Ok(plan)
    };
    let mut made = BTreeMap::new();
    let mut matters = Vec::with_capacity(scenes.len().saturating_sub(first));
    for (k, plan) in told.iter().enumerate().skip(first) {
        let plan = made_of(k, plan)?;
        made.insert(i64::try_from(k)?, object(&plan)?);
        matters.push(plan.matters.unwrap_or_default());
    }
    let shown = object(&journey)?;
    if !give(tell, (shown.clone(), made.clone())).await {
        return Ok(());
    }

    let rows: &[Told] = journey.scenes.as_deref().unwrap_or_default();
    let story = rows.iter().map(|q| q.told.as_deref().unwrap_or("")).collect::<Vec<_>>().join(" ");
    let Ok(library) = limit.within((desk.catalogue)(story)).await else { return Ok(()) };
    let library = library?;
    limit.at = desk.clock.mono() + WRITER_S;

    // Dropped with the writing: whoever has not asked yet never does.
    let writing = TaskSet::new(&Cancel::new(), sys::report);
    let places = Arc::new(Semaphore::new(SIDE_BY_SIDE));
    let dressed = Queue::<(usize, Option<Plan>)>::unbounded();
    let mut asked_of = 0_usize;
    for (k, matters) in (first..scenes.len()).zip(&matters) {
        let one = scenes.get(k).ok_or_else(|| missing("scene"))?;
        let prompt =
            rules::scene_prompt(&journey, i64::try_from(k)?, one, &lines, &wishes, &library, matters).map_err(|why| format!("{why:?}"));
        let (places, dressed, ask) = (Arc::clone(&places), dressed.clone(), Rc::clone(&desk.ask));
        let (model, stop) = (model.clone(), stop.clone());
        writing.spawn("scene", move |over| async move {
            // In the order in which they are asked for: the next scene first.
            let _place = until(&over, places.acquire_owned()).await??;
            let said = match prompt {
                Ok(user) => {
                    let said = ask(Question { system: hand, user, model: model.clone() }, stop);
                    heard(until(&over, said).await?)
                }
                Err(why) => Err(why),
            };
            // What is not dressed stays as the director told it.
            let more = said
                .and_then(|said| rules::read_scene(&said).map_err(|why| format!("{why:?}")))
                .map_err(|why| report(format_args!("scene {k} was not dressed by {model}"), &why))
                .ok();
            drop(dressed.put((k, more), WhenFull::Refuse));
            Ok(())
        });
        asked_of = asked_of.saturating_add(1);
    }
    for _ in 0..asked_of {
        let Ok((k, more)) = limit.within(dressed.get()).await else { return Ok(()) };
        let Some(mut more) = more else { continue };
        if let Some(hero) = &more.hero
            && told.iter().enumerate().any(|(i, other)| i != k && other.hero.as_ref().is_some_and(|h| h.form == hero.form))
        {
            more.hero = None;
        }
        let planned = journey.scenes.as_ref().and_then(|rows| rows.get(k)).and_then(|q| q.stunt.as_deref());
        if planned.is_some_and(|stunt| !stunt.is_empty()) {
            (more.stunt, more.accent) = (None, None);
        }
        let plan = told.get_mut(k).ok_or_else(|| missing("scene"))?;
        plan.dressed_by(more);
        made.insert(i64::try_from(k)?, object(&made_of(k, plan)?)?);
        if !give(tell, (shown.clone(), made.clone())).await {
            return Ok(());
        }
    }
    Ok(())
}
