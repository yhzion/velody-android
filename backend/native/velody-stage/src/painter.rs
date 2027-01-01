//! S14, pictures painted and drawings (`painter.py`, `vectors.py`). A picture is ordered from the resident image model, and
//! whoever wants the same one meanwhile waits for the same job ([`Jobs`]). What reads or changes pixels is the
//! [`Darkroom`]'s; files are written beside and renamed. All of it runs on the loop thread, inside a `LocalSet`; what
//! blocks goes to `sys::blocking`. Nothing is cleaned up by a destructor: a server that stops leaves what Python would.
#![allow(
    dead_code,
    reason = "the stage has no darkroom yet and S2 and S4 do not order pictures; whoever collects the last of them takes this line away"
)]

use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::time::{Instant, sleep, timeout};
use velody_logic::py::re::{Flags, Re, ReError};
use velody_logic::py::{num, text, value};
use velody_logic::solids::node;
use velody_logic::{sys, vectors};
use velody_out::net::{Decode, Headers, HttpReq, HttpValue, Method, OutError, http};
use velody_out::run::{CommandSpec, EnvSpec, HelperAsk, HelperSpec, JsonHelper, OnTimeout, ReplyFraming};
use velody_serve::{Cancel, Task, TaskSet, Turnstile, until};
use velody_store::mount;

/// A picture, drawing or thing in 3D that is being made (`painter.painting` and its like): `None` until it is over, then
/// why it was not made. It leaves the loop: the files' side waits on it.
pub(crate) type Painting = watch::Receiver<Option<Result<(), Arc<str>>>>;
/// The jobs by the name of the file each one makes.
pub(crate) type Jobs = Rc<RefCell<HashMap<String, Painting>>>;

const PICTURE_AREA: f64 = (800 * 1280) as f64;
/// How long one request of the painter may stay silent.
const PATIENCE: f64 = 15.0;
/// How long a job waits for the picture that it starts from.
const SOURCE: f64 = 60.0;

// What the image model needs to hear every time, so that nobody who describes a picture has to know it.
const WHOLE: &str = ", rich in detail, filling the whole frame from edge to edge, purely visual, without any lettering, captions or logos";
const ALONE: &str = ", one single subject, whole and uncropped with free space around it, isolated on a seamless plain mid-grey background, even light, no cast shadow, no ground";
const SAME: &str = " Everything else stays exactly in place: the same composition, the same camera.";
const EDGES: &str = ". The image fills the whole frame from edge to edge, no paper border, no margin, no lettering, no logo";

/// Why a picture, drawing or thing was not made.
#[derive(Debug)]
pub(crate) enum Fault {
    /// The painter, the maker or the drawing service did not answer, or not as it should.
    Service(String),
    /// A file could not be read or written.
    File(io::Error),
    /// What reads and changes pixels refused.
    Picture(String),
    /// It took too long.
    Late(&'static str),
    /// A real person is in the picture (`solids.Person`).
    Person,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Service(why) | Self::Picture(why) => f.write_str(why),
            Self::File(why) => write!(f, "{why}"),
            Self::Late(who) => f.write_str(who),
            Self::Person => f.write_str("a real person is in the picture"),
        }
    }
}

impl std::error::Error for Fault {}

impl From<io::Error> for Fault {
    fn from(why: io::Error) -> Self {
        Self::File(why)
    }
}

impl From<OutError> for Fault {
    fn from(why: OutError) -> Self {
        Self::Service(why.to_string())
    }
}

impl From<ReError> for Fault {
    fn from(why: ReError) -> Self {
        Self::Picture(why.to_string())
    }
}

fn odd(what: &str) -> Fault {
    Fault::Service(format!("an answer without its {what}"))
}

/// The shapes a picture is asked for in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Tall,
    Wide,
    Square,
}

impl Shape {
    fn named(name: &str) -> Option<Self> {
        match name {
            "tall" => Some(Self::Tall),
            "wide" => Some(Self::Wide),
            "square" => Some(Self::Square),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Tall => "tall",
            Self::Wide => "wide",
            Self::Square => "square",
        }
    }

    fn size(self, cut: bool) -> (u32, u32) {
        match (self, cut) {
            (Self::Tall, false) => (800, 1280),
            (Self::Wide, false) => (1280, 800),
            (Self::Square, false) => (1024, 1024),
            (Self::Tall, true) => (400, 640),
            (Self::Wide, true) => (640, 400),
            (Self::Square, true) => (512, 512),
        }
    }
}

/// What is done to a painted picture before it is published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    /// As it was painted.
    Picture,
    /// The thing lifted off its grey ground (`painter.lift`).
    Cut,
    /// Without its edge, so that a landscape goes on beyond every side of the screen (`postcard.endless`).
    Endless,
    /// A surface that repeats without a seam (`surfaces.seamless`), published among the textures.
    Tile { brushed: bool },
}

/// What `solids.cut_out` finds in a photo.
pub(crate) enum Thing {
    /// Cut out already: the finished PNG of it.
    Ready(Vec<u8>),
    /// Still in its picture: the PNG that the maker is to cut.
    Whole(Vec<u8>),
}

/// One tile of a map and where its corner lies on the board.
pub(crate) struct Tile {
    pub at: (i64, i64),
    pub picture: Vec<u8>,
}

/// What reads or changes pixels (PIL and numpy in the Python): `velody-pil` (`studio.rs`), and in the world's door what it
/// brings ([`Process::bring`]). All of it is called on a blocking thread.
pub(crate) trait Darkroom: Send + Sync {
    /// `painter.sized`: width and height after the turn its EXIF tag asks for.
    fn size(&self, picture: &Path) -> Result<(u32, u32), String>;
    /// `painter.paint`: what was painted, lifted or finished, as the WebP that is published (quality 88, a tile 92).
    fn finish(&self, raw: &Path, look: Look) -> Result<Vec<u8>, String>;
    /// `painter.cut`: whether a photo has a see-through ground already.
    fn cut_already(&self, photo: &Path) -> Result<bool, String>;
    /// `painter.cut`: the thing that `raw` shows, trimmed, as WebP with the colours under it; none when there is no thing,
    /// or nothing around it.
    fn trim(&self, raw: &Path) -> Result<Option<Vec<u8>>, String>;
    /// `solids.person`: the small JPEG that a model looks at.
    fn glimpse(&self, photo: &Path) -> Result<Vec<u8>, String>;
    /// `solids.cut_out`, its first half.
    fn thing(&self, photo: &Path) -> Result<Thing, String>;
    /// `solids.cut_out`, what follows the maker's cut: `raw` lifted and trimmed, as PNG.
    fn lifted_thing(&self, raw: &Path) -> Result<Vec<u8>, String>;
    /// `maps._tile`: whether these bytes are a picture that may be opened (`finder.opened`).
    fn check_tile(&self, tile: &[u8]) -> Result<(), String>;
    /// `maps.paint`: the tiles laid together with the mark in the middle, as WebP.
    fn map(&self, tiles: Vec<Tile>) -> Result<Vec<u8>, String>;
}

/// How long the long jobs may take, in seconds.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Patience {
    pub paint: f64,
    pub warm: f64,
    pub solid: f64,
}

impl Default for Patience {
    fn default() -> Self {
        Self { paint: 60.0, warm: 120.0, solid: 400.0 }
    }
}

/// Where things are and whom to ask (`common.py`, `painter.py`, `vectors.py`, `solids.py`).
pub(crate) struct Places {
    pub painter: String,
    pub vectors: String,
    pub solids: String,
    /// The quick 3D maker (`tools/flito`) on loopback, when it is set up; None: the fine maker alone.
    pub flito: Option<String>,
    pub materials: PathBuf,
    /// Where the image model leaves what it painted.
    pub painted: PathBuf,
    /// Where the image model looks for what it is given.
    pub input: PathBuf,
    /// Pieces of releases (`song_concept.py` keeps them).
    pub artwork: PathBuf,
    /// The maker's own folders: models, in, out.
    pub house: PathBuf,
    /// The textures: on the share or beside the materials.
    pub tiles: PathBuf,
    pub nas: Option<mount::Nas>,
    /// The textures that come with the page.
    pub library: PathBuf,
    /// The program that makes depth maps.
    pub surveyor: Vec<OsString>,
    pub patience: Patience,
    /// Makes names that no other file has ([`stamp`]).
    pub stamp: fn() -> u128,
}

/// `time.time_ns()`.
pub(crate) fn stamp() -> u128 {
    Duration::try_from_secs_f64(sys::wall_secs()).unwrap_or_default().as_nanos()
}

/// What the slice keeps beside the jobs: `painters`, `drawers`, `surveying`, `surfaces._worker` and `_pending`, and the
/// carriers of map tiles. A clone is the same.
#[derive(Clone)]
pub(crate) struct Process {
    painters: Arc<Semaphore>,
    drawers: Arc<Semaphore>,
    /// There is one depth process, and it is asked one thing at a time.
    surveyors: Turnstile,
    surveying: Rc<RefCell<Option<JsonHelper>>>,
    pub(crate) surfaces: Turnstile,
    pub(crate) pending: Rc<RefCell<HashSet<String>>>,
    pub(crate) carriers: Arc<Semaphore>,
    pub(crate) tasks: Rc<TaskSet>,
    /// The tasks of the jobs, for whoever gives one up before its turn ([`Studio::give_up`]).
    begun: Rc<RefCell<Vec<(Painting, Task)>>>,
    /// Who reads and changes pixels; nobody, until somebody can ([`Process::bring`]).
    dark: Rc<OnceCell<Arc<dyn Darkroom>>>,
    places: Rc<OnceCell<Rc<Places>>>,
}

impl Default for Process {
    fn default() -> Self {
        Self {
            painters: Arc::new(Semaphore::new(2)),
            drawers: Arc::new(Semaphore::new(3)),
            surveyors: Turnstile::default(),
            surveying: Rc::default(),
            surfaces: Turnstile::default(),
            pending: Rc::default(),
            carriers: Arc::new(Semaphore::new(8)),
            tasks: Rc::new(TaskSet::new(&Cancel::new(), sys::report)),
            begun: Rc::default(),
            dark: Rc::default(),
            places: Rc::default(),
        }
    }
}

impl Process {
    /// Gives the slice its darkroom; the first one stays.
    pub(crate) fn bring(&self, dark: impl FnOnce() -> Arc<dyn Darkroom>) {
        self.dark.get_or_init(dark);
    }

    /// Where things are, found out once.
    pub(crate) fn places(&self, found: impl FnOnce() -> Places) -> Rc<Places> {
        Rc::clone(self.places.get_or_init(|| Rc::new(found())))
    }
}

/// What of the stage a studio is made of (`studio.rs`; the world door makes its own).
pub(crate) trait Staged {
    fn studio(&self) -> Studio;
}

/// The painter as the slices order from it.
pub(crate) fn studio(stage: &Rc<RefCell<impl Staged>>) -> Studio {
    stage.borrow().studio()
}

/// A turn in one of the pools, for [`Studio::submit`].
pub(crate) fn turn(pool: &Arc<Semaphore>) -> impl Future<Output = Option<OwnedSemaphorePermit>> + use<> {
    let pool = Arc::clone(pool);
    // A pool that is never closed always gives a turn.
    async move { pool.acquire_owned().await.ok() }
}

/// One request of a ComfyUI, and its answer read as JSON; none for an empty one.
pub(crate) async fn ask_json(base: &str, path: &str, body: Option<&Value>, patience: f64) -> Result<Option<Value>, OutError> {
    let mut headers = Headers::default();
    headers.set("Content-Type", "application/json");
    let answer = http(HttpReq {
        url: format!("{base}{path}").into(),
        method: if body.is_some() { Method::Post } else { Method::Get },
        headers,
        body: body.map(|body| num::json_dumps(body, true, false, false).into_bytes()),
        timeout_s: patience,
        decode: Decode::Raw,
        error_body: false,
        ..HttpReq::default()
    })
    .await?;
    match answer.value {
        HttpValue::Raw(bytes) if bytes.is_empty() => Ok(None),
        HttpValue::Raw(bytes) => serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
            .map(Some)
            .map_err(|why| OutError::Decode(format!("not JSON at {}", why.column()))),
        HttpValue::Json(value) => Ok(Some(value)),
        HttpValue::Text(_) => Err(OutError::Decode("not JSON".to_owned())),
    }
}

/// The id of a job that was just ordered (`answer["prompt_id"]`). Python would go on to ask for the history of any value
/// and never find one that is no text: that is refused at once.
pub(crate) fn prompt_id(answer: Option<Value>) -> Result<String, Fault> {
    match answer.as_ref().and_then(|answer| answer.get("prompt_id")).and_then(Value::as_str) {
        Some(pid) if !pid.is_empty() => Ok(pid.to_owned()),
        _ => Err(odd("prompt_id")),
    }
}

/// The finished entry of a job in an answer of `/history/{pid}`, none while it is not there. A job that did not succeed
/// is its last message.
pub(crate) fn finished(answer: Option<Value>, pid: &str) -> Result<Option<Value>, Fault> {
    let Some(Value::Object(mut history)) = answer else { return Err(odd("history")) };
    let Some(done) = history.remove(pid).filter(value::truthy) else { return Ok(None) };
    let status = done.get("status").and_then(|status| status.get("status_str")).ok_or_else(|| odd("status"))?;
    if status.as_str() != Some("success") {
        let last = done.get("status").and_then(|status| status.get("messages")).and_then(Value::as_array).and_then(|all| all.last());
        let last = value::str(last.ok_or_else(|| odd("messages"))?);
        return Err(Fault::Service(last.chars().take(300).collect()));
    }
    Ok(Some(done))
}

/// Runs what blocks on a thread of its own.
pub(crate) async fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, Fault> {
    sys::blocking(work).await.map_err(|why| Fault::File(io::Error::other(why)))
}

/// `Path.unlink(missing_ok=True)`.
pub(crate) async fn unlink(files: Vec<PathBuf>) -> Result<(), Fault> {
    aside(move || {
        files.iter().try_for_each(|file| match fs::remove_file(file) {
            Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(()),
            done => done,
        })
    })
    .await?
    .map_err(Fault::File)
}

/// `shutil.copyfile`: the bytes alone, and nothing is made when there is no source.
async fn copy(from: PathBuf, to: PathBuf) -> Result<(), Fault> {
    aside(move || {
        let mut from = File::open(from)?;
        io::copy(&mut from, &mut File::create(to)?).map(drop)
    })
    .await?
    .map_err(Fault::File)
}

/// `Path.replace`. Python writes beside and renames without syncing, and so does this.
#[expect(clippy::disallowed_methods, reason = "a material is made anew when it is lost; Python does not sync it either")]
pub(crate) fn rename(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// `part.write; part.replace(target)`, with the part gone however it ended.
async fn publish_beside(part: PathBuf, target: PathBuf, bytes: Vec<u8>) -> Result<(), Fault> {
    aside(move || {
        let written = File::create(&part).and_then(|mut file| file.write_all(&bytes)).and_then(|()| rename(&part, &target));
        match fs::remove_file(&part) {
            Err(why) if why.kind() != io::ErrorKind::NotFound => Err(why),
            _ => written,
        }
    })
    .await?
    .map_err(Fault::File)
}

/// `kind-<12 hex of what names it>.webp`.
fn named(kind: &str, what: &[&str]) -> String {
    let mut hash = Sha1::new();
    for (at, part) in what.iter().enumerate() {
        if at > 0 {
            hash.update(b"|");
        }
        hash.update(part.as_bytes());
    }
    let mut out = format!("{kind}-");
    for byte in hash.finalize().iter().take(6) {
        // Writing to a `String` cannot fail.
        let _written = write!(out, "{byte:02x}");
    }
    out.push_str(".webp");
    out
}

/// The noise a key is painted with: the same key, the same picture.
fn seed(key: &str) -> u64 {
    Sha1::digest(key.as_bytes()).iter().take(6).fold(0, |seed, byte| seed.wrapping_mul(256).wrapping_add(u64::from(*byte)))
}

/// The models of every picture, as the nodes that load them.
fn models() -> Map<String, Value> {
    let mut models = Map::new();
    for (name, model) in [
        ("klein", node("UNETLoader", json!({"unet_name": "flux-2-klein-4b-nvfp4.safetensors", "weight_dtype": "default"}))),
        ("reader", node("CLIPLoader", json!({"clip_name": "qwen_3_4b_fp4_flux2.safetensors", "type": "flux2"}))),
        ("lens", node("VAELoader", json!({"vae_name": "flux2-vae.safetensors"}))),
        ("scissors", node("LoadBackgroundRemovalModel", json!({"bg_removal_name": "birefnet_v2_dis5k_bf16.safetensors"}))),
    ] {
        models.insert(name.to_owned(), model);
    }
    models
}

fn graph_of(nodes: impl IntoIterator<Item = (&'static str, Value)>) -> Map<String, Value> {
    nodes.into_iter().map(|(name, node)| (name.to_owned(), node)).collect()
}

/// The one file that a `SaveImage` named `out` left under `painted`.
fn saved(places: &Places, outputs: &Value) -> Result<PathBuf, Fault> {
    let first = outputs.get("out").and_then(|out| out.get("images")).and_then(|images| images.get(0));
    let name = first.and_then(|image| image.get("filename")).and_then(Value::as_str).ok_or_else(|| odd("filename"))?;
    Ok(places.painted.join(name))
}

/// What a picture is painted from.
#[derive(Clone, Debug)]
pub(crate) struct Recipe {
    pub prompt: String,
    /// None: the size of the source.
    pub size: Option<(u32, u32)>,
    /// A material that is changed.
    pub source: Option<String>,
    pub look: Look,
    /// Pieces of a release it takes after.
    pub artwork: Vec<String>,
    /// The words alone, for when the artwork does not work (`paint_like`).
    pub plain: Option<String>,
}

impl Recipe {
    fn words(prompt: String, size: (u32, u32), look: Look) -> Self {
        Self { prompt, size: Some(size), source: None, look, artwork: Vec::new(), plain: None }
    }
}

fn over(job: &Painting) -> bool {
    job.borrow().is_some() || job.has_changed().is_err()
}

/// The painter as the slices order from it. A clone is the same.
#[derive(Clone)]
pub(crate) struct Studio {
    pub places: Rc<Places>,
    pub jobs: Jobs,
    pub process: Process,
}

impl Studio {
    /// Runs `work` on the darkroom, on a thread of its own.
    pub(crate) async fn darkroom<T: Send + 'static>(
        &self,
        work: impl FnOnce(&dyn Darkroom) -> Result<T, String> + Send + 'static,
    ) -> Result<T, Fault> {
        let none = || Fault::Picture("no darkroom: velody-pil cannot do this with pictures yet".to_owned());
        let dark = Arc::clone(self.process.dark.get().ok_or_else(none)?);
        aside(move || work(dark.as_ref())).await?.map_err(Fault::Picture)
    }

    /// Starts `work` once `turn` has come (`executor.submit`). The receiver tells how it ended.
    pub(crate) fn submit<T: 'static>(
        &self,
        turn: impl Future<Output = T> + 'static,
        work: impl Future<Output = Result<(), Fault>> + 'static,
    ) -> Painting {
        let (done, job) = watch::channel(None);
        let task = self.process.tasks.spawn("painting", move |cancel| async move {
            // A job that waits for its turn can be given up, as a thread pool cancels what it has not begun.
            let _turn = until(&cancel, turn).await?;
            let made = work.await;
            done.send_replace(Some(made.map_err(|why| Arc::from(why.to_string()))));
            Ok(())
        });
        let mut begun = self.process.begun.borrow_mut();
        begun.retain(|(_, task)| !task.is_done());
        begun.push((job.clone(), task));
        job
    }

    /// `Future.cancel()`, which `asyncio.wrap_future` calls when its waiter is cancelled: a job that has not had its turn is
    /// not done any more; one that has goes on.
    pub(crate) fn give_up(&self, job: &Painting) {
        for (_, task) in self.process.begun.borrow().iter().filter(|(one, _)| one.same_channel(job)) {
            task.cancel();
        }
    }

    async fn ask_painter(&self, path: &str, body: Option<&Value>, patience: f64) -> Result<Option<Value>, Fault> {
        Ok(ask_json(&self.places.painter, path, body, patience).await?)
    }

    async fn order(&self, graph: Map<String, Value>, front: bool, patience: f64) -> Result<String, Fault> {
        let mut prompt = models();
        prompt.extend(graph);
        prompt_id(self.ask_painter("/prompt", Some(&json!({"front": front, "prompt": prompt})), patience).await?)
    }

    /// The outputs of a job, asked for until it has them.
    async fn develop(&self, pid: &str, limit: f64) -> Result<Value, Fault> {
        let end = Instant::now().checked_add(span(limit)).ok_or(Fault::Late("painter"))?;
        let path = format!("/history/{pid}");
        loop {
            let left = end.saturating_duration_since(Instant::now()).as_secs_f64();
            let answer = self.ask_painter(&path, None, left.clamp(0.1, PATIENCE)).await?;
            if let Some(mut done) = finished(answer, pid)? {
                let outputs = done.get_mut("outputs").ok_or_else(|| odd("outputs"))?.take();
                if !outputs.is_null() {
                    return Ok(outputs);
                }
            }
            if Instant::now() > end {
                return Err(Fault::Late("painter"));
            }
            sleep(Duration::from_millis(40)).await;
        }
    }

    /// Reads every model into memory when the server starts, behind the pictures, so that a picture ordered in that
    /// moment does not wait for them.
    pub(crate) fn warm(&self) {
        for name in models().keys() {
            let look = graph_of([("look", node("PreviewAny", json!({"source": [name, 0]})))]);
            let studio = self.clone();
            // Nobody waits for it, and nobody hears how it ended, as today.
            self.submit(turn(&self.process.painters), async move {
                let pid = studio.order(look, false, PATIENCE).await?;
                studio.develop(&pid, studio.places.patience.warm).await.map(drop)
            });
        }
    }

    /// Waits for the job that paints `name`, if there is one.
    pub(crate) async fn painted(&self, name: &str, limit: f64) -> Result<(), Fault> {
        let Some(mut job) = self.jobs.borrow().get(name).cloned() else { return Ok(()) };
        let said = match timeout(span(limit), job.wait_for(Option::is_some)).await {
            Ok(Ok(said)) => said.clone(),
            Ok(Err(_)) => return Err(Fault::Service(format!("{name} was given up"))),
            Err(_) => return Err(Fault::Late("painter")),
        };
        match said {
            Some(Err(why)) => Err(Fault::Service(why.to_string())),
            _ => Ok(()),
        }
    }

    /// One picture from the resident model: from words alone, with others as references, or an existing picture changed
    /// by them.
    pub(crate) async fn paint(&self, key: &str, recipe: &Recipe, prompt: &str, artwork: &[String]) -> Result<(), Fault> {
        let began = Instant::now();
        let places = &self.places;
        // Copies for the image model, taken away once it has painted; a failure before leaves them, as today.
        let mut shown = Vec::new();
        let mut graph = graph_of([("text", node("CLIPTextEncode", json!({"text": prompt, "clip": ["reader", 0]})))]);
        let mut guide = json!(["text", 0]);
        let size = if let Some(source) = &recipe.source {
            self.painted(source, SOURCE).await?;
            let file = places.materials.join(source);
            let size = self.sized(file.clone(), PICTURE_AREA).await?;
            let name = format!("edit-{key}");
            shown.push(places.input.join(&name));
            copy(file, places.input.join(&name)).await?;
            graph.extend(graph_of([
                ("source", node("LoadImage", json!({"image": name}))),
                (
                    "fitted",
                    node(
                        "ImageScale",
                        json!({"image": ["source", 0], "upscale_method": "lanczos", "width": size.0, "height": size.1, "crop": "disabled"}),
                    ),
                ),
                ("seen", node("VAEEncode", json!({"pixels": ["fitted", 0], "vae": ["lens", 0]}))),
                ("guide", node("ReferenceLatent", json!({"conditioning": guide, "latent": ["seen", 0]}))),
            ]));
            guide = json!(["guide", 0]);
            size
        } else {
            recipe.size.ok_or_else(|| Fault::Picture("a picture without a size".to_owned()))?
        };
        for (n, piece) in artwork.iter().enumerate() {
            let suffix = Path::new(piece).extension().map(|suffix| format!(".{}", suffix.display())).unwrap_or_default();
            let name = format!("like{n}-{key}{suffix}");
            shown.push(places.input.join(&name));
            copy(places.artwork.join(piece), places.input.join(&name)).await?;
            graph.insert(format!("piece{n}"), node("LoadImage", json!({"image": name})));
            graph.insert(format!("seen{n}"), node("VAEEncode", json!({"pixels": [format!("piece{n}"), 0], "vae": ["lens", 0]})));
            graph.insert(format!("guide{n}"), node("ReferenceLatent", json!({"conditioning": guide, "latent": [format!("seen{n}"), 0]})));
            guide = json!([format!("guide{n}"), 0]);
        }
        let (width, height) = size;
        graph.extend(graph_of([
            ("none", node("ConditioningZeroOut", json!({"conditioning": guide}))),
            ("canvas", node("EmptyFlux2LatentImage", json!({"width": width, "height": height, "batch_size": 1}))),
            ("steps", node("Flux2Scheduler", json!({"steps": 4, "width": width, "height": height}))),
            ("sampler", node("KSamplerSelect", json!({"sampler_name": "euler"}))),
            ("noise", node("RandomNoise", json!({"noise_seed": seed(key)}))),
            ("guider", node("CFGGuider", json!({"model": ["klein", 0], "positive": guide, "negative": ["none", 0], "cfg": 1.0}))),
            ("run", node("SamplerCustomAdvanced", json!({"noise": ["noise", 0], "guider": ["guider", 0], "sampler": ["sampler", 0], "sigmas": ["steps", 0], "latent_image": ["canvas", 0]}))),
            ("picture", node("VAEDecode", json!({"samples": ["run", 0], "vae": ["lens", 0]}))),
        ]));
        let mut picture = json!(["picture", 0]);
        if recipe.look == Look::Cut {
            graph.extend(graph_of([
                ("thing", node("RemoveBackground", json!({"bg_removal_model": ["scissors", 0], "image": picture, "resolution": 1024}))),
                ("rest", node("InvertMask", json!({"mask": ["thing", 0]}))),
                ("alone", node("JoinImageWithAlpha", json!({"image": picture, "alpha": ["rest", 0]}))),
            ]));
            picture = json!(["alone", 0]);
        }
        // SaveImage can otherwise return the name of a temporary PNG removed by an earlier order.
        let prefix = format!("{key}-{}", (places.stamp)());
        graph.insert("out".to_owned(), node("SaveImage", json!({"images": picture, "filename_prefix": prefix})));
        let front = !matches!(recipe.look, Look::Tile { .. });
        let made = async {
            let pid = self.order(graph, front, PATIENCE).await?;
            saved(places, &self.develop(&pid, places.patience.paint).await?)
        }
        .await;
        unlink(shown).await?;
        let raw = made?;
        let published = self.publish(key, raw.clone(), recipe.look).await;
        unlink(vec![raw]).await?;
        published?;
        sys::report(format_args!(
            "painted {key} in {:.1}s: {}",
            began.elapsed().as_secs_f64(),
            prompt.chars().take(80).collect::<String>()
        ));
        Ok(())
    }

    async fn sized(&self, source: PathBuf, area: f64) -> Result<(u32, u32), Fault> {
        let (w, h) = self.darkroom(move |dark| dark.size(&source)).await?;
        if w == 0 || h == 0 {
            return Err(Fault::Picture("a picture without pixels".to_owned()));
        }
        // The size with this many pixels and the proportions of the source, in the steps the models can draw.
        let scale = (area / (f64::from(w) * f64::from(h))).powf(0.5);
        let step = |side: u32| {
            let steps = (f64::from(side) * scale / 16.0).round_ties_even();
            u32::try_from(velody_logic::py::num::round(steps).unwrap_or_default()).map(|steps| steps.saturating_mul(16))
        };
        match (step(w), step(h)) {
            (Ok(w), Ok(h)) => Ok((w, h)),
            _ => Err(Fault::Picture("a picture of no size that can be painted".to_owned())),
        }
    }

    async fn publish(&self, key: &str, raw: PathBuf, look: Look) -> Result<(), Fault> {
        let webp = self.darkroom(move |dark| dark.finish(&raw, look)).await?;
        let places = &self.places;
        if !matches!(look, Look::Tile { .. }) {
            return publish_beside(places.materials.join(format!("{key}.part")), places.materials.join(key), webp).await;
        }
        let Some(nas) = places.nas.clone() else {
            return publish_beside(places.tiles.join(format!("{key}.part")), places.tiles.join(key), webp).await;
        };
        if Path::new(key).file_name() != Some(key.as_ref()) || !key.starts_with("tile-") || !key.ends_with(".webp") {
            return Err(Fault::Picture("invalid tile key".to_owned()));
        }
        let part = format!(".{key}.{}.part", (places.stamp)());
        let (tiles, name) = (places.tiles.clone(), key.to_owned());
        Ok(aside(move || mount::publish(&tiles, &nas, &part, &name, &webp)).await??)
    }

    /// Paints a recipe, without its artwork when that does not work: gone from the disk, or refused by the painter.
    async fn make(&self, key: &str, recipe: Recipe) -> Result<(), Fault> {
        let Some(plain) = &recipe.plain else {
            return self.paint(key, &recipe, &recipe.prompt, &recipe.artwork).await;
        };
        let pieces: Vec<PathBuf> = recipe.artwork.iter().map(|name| self.places.artwork.join(name)).collect();
        let gone = aside(move || pieces.iter().any(|piece| !piece.is_file())).await?;
        let with = if gone {
            Err(Fault::File(io::Error::from(io::ErrorKind::NotFound)))
        } else {
            self.paint(key, &recipe, &recipe.prompt, &recipe.artwork).await
        };
        let Err(why) = with else { return Ok(()) };
        sys::report(format_args!("{key} is painted without its artwork: {:.160}", why.to_string()));
        self.paint(key, &recipe, plain, &[]).await
    }

    /// Orders `key` unless it is being painted or is there (`ask`).
    fn ask(&self, key: String, recipe: Recipe) -> String {
        let wanted = self.jobs.borrow().get(&key).is_none_or(over) && !self.places.materials.join(&key).is_file();
        if wanted {
            let (studio, name) = (self.clone(), key.clone());
            let job = self.submit(turn(&self.process.painters), async move { studio.make(&name, recipe).await });
            self.jobs.borrow_mut().insert(key.clone(), job);
        }
        key
    }

    /// Starts painting what the words describe and returns the key of the file to come. With `artwork`, files of a
    /// release, it becomes one more piece of it if `world` tells their look, and otherwise takes only their colours.
    pub(crate) fn picture(&self, words: &str, shape: Shape, world: Option<&str>, cut: bool, artwork: &[String]) -> String {
        let trimmed = text::rstrip_of(words, " .");
        let world = world.filter(|world| !world.is_empty()).map(|world| text::rstrip_of(world, " ."));
        let mut prompt = world.map_or_else(|| trimmed.to_owned(), |world| format!("{trimmed}. {world}"));
        prompt.push_str(if cut { ALONE } else { WHOLE });
        if !artwork.is_empty() && !cut {
            // With pieces of a release before his eyes. They steer him only together with the words for their look, and
            // those have to come first.
            let like = world.map_or_else(
                || format!("{trimmed}{EDGES}"),
                |look| {
                    format!(
                        "{look}. Another picture of the same release as the reference pictures: the same artwork, graphic treatment, film, colours, light and material, but another subject and another composition: {trimmed}. Purely visual, no lettering, no logo, nobody from the reference pictures"
                    )
                },
            );
            let mut what = vec![shape.name(), like.as_str()];
            what.extend(artwork.iter().map(String::as_str));
            let key = named("pic", &what);
            let recipe = Recipe { artwork: artwork.to_vec(), plain: Some(prompt), ..Recipe::words(like, shape.size(false), Look::Picture) };
            return self.ask(key, recipe);
        }
        let key = named(if cut { "cut" } else { "pic" }, &[shape.name(), &prompt]);
        self.ask(key, Recipe::words(prompt, shape.size(cut), if cut { Look::Cut } else { Look::Picture }))
    }

    /// Starts changing a picture or photo as told, with its composition kept, and returns the key of the new one.
    pub(crate) fn edit(&self, key: &str, instruction: &str) -> String {
        let new = named("pic", &[key, instruction]);
        let prompt = format!("{}.{SAME}", text::rstrip_of(instruction, " ."));
        let recipe = Recipe { prompt, size: None, source: Some(key.to_owned()), look: Look::Picture, artwork: Vec::new(), plain: None };
        self.ask(new, recipe)
    }

    /// A square painting without an edge (`postcard.py`).
    pub(crate) fn endless(&self, prompt: &str, side: u32) -> String {
        let key = named("pic", &[&format!("postcard-{side}"), prompt]);
        self.ask(key, Recipe::words(prompt.to_owned(), (side, side), Look::Endless))
    }

    /// The key of a true photo with its background taken away and nothing else changed: no pixel of the thing is painted
    /// anew. The photo's own key when there is nothing to take away or the painter cannot do it, for the photo as it is
    /// beats none.
    pub(crate) async fn cut(&self, photo: &str, patience: f64) -> Result<String, Fault> {
        let key = named("cut-real", &[photo]);
        if self.places.materials.join(&key).is_file() {
            return Ok(key);
        }
        let shown = self.places.input.join(format!("{}-{photo}", (self.places.stamp)()));
        let part = self.places.materials.join(format!("{key}.{}.part", (self.places.stamp)()));
        let mut raw = None;
        let made = self.trimmed(photo, &key, &shown, &part, patience, &mut raw).await;
        unlink([Some(shown), Some(part), raw].into_iter().flatten().collect()).await?;
        Ok(match made {
            Ok(true) => key,
            Ok(false) => photo.to_owned(),
            Err(why) => {
                // The painter is away or busy.
                sys::report(format_args!("{photo} keeps its background: {:.160}", why.to_string()));
                photo.to_owned()
            }
        })
    }

    /// Whether `key` now holds the thing of `photo` without its background.
    async fn trimmed(
        &self,
        photo: &str,
        key: &str,
        shown: &Path,
        part: &Path,
        patience: f64,
        raw: &mut Option<PathBuf>,
    ) -> Result<bool, Fault> {
        let file = self.places.materials.join(photo);
        let asked = file.clone();
        if self.darkroom(move |dark| dark.cut_already(&asked)).await? {
            return Ok(false); // whoever published it has cut it out already
        }
        copy(file, shown.to_owned()).await?;
        let name = shown.file_name().map(|name| name.display().to_string()).unwrap_or_default();
        let prefix = format!("{key}-{}", (self.places.stamp)());
        let graph = graph_of([
            ("source", node("LoadImage", json!({"image": name}))),
            ("shears", node("LoadBackgroundRemovalModel", json!({"bg_removal_name": velody_logic::solids::CUTTER}))),
            ("thing", node("RemoveBackground", json!({"bg_removal_model": ["shears", 0], "image": ["source", 0], "resolution": 1024}))),
            ("rest", node("InvertMask", json!({"mask": ["thing", 0]}))),
            ("alone", node("JoinImageWithAlpha", json!({"image": ["source", 0], "alpha": ["rest", 0]}))),
            ("out", node("SaveImage", json!({"images": ["alone", 0], "filename_prefix": prefix}))),
        ]);
        let pid = self.order(graph, true, patience).await?;
        let made = saved(&self.places, &self.develop(&pid, patience).await?)?;
        let seen = raw.insert(made).clone();
        let Some(webp) = self.darkroom(move |dark| dark.trim(&seen)).await? else { return Ok(false) };
        let (part, target) = (part.to_owned(), self.places.materials.join(key));
        aside(move || File::create(&part).and_then(|mut file| file.write_all(&webp)).and_then(|()| rename(&part, &target))).await??;
        Ok(true)
    }

    // ------------------------------------------------------------------ cues

    /// Starts the work behind every described or changed picture and leaves its key in the cue; the stage waits for the
    /// file. Without `paint` a described picture is left out; without `change` nothing is changed or redrawn either:
    /// what is there stays as it is.
    pub(crate) fn order_pictures(&self, cue: &str, paint: bool, change: bool) -> Result<String, Fault> {
        each_figure(FIGURE.as_ref(), cue, |tag| {
            let mut said = HashMap::new();
            for found in compiled(SAID.as_ref())?.finditer(tag)? {
                let value = text::html_unescape(found.group(2).unwrap_or_default());
                said.insert(text::lower(found.group(1).unwrap_or_default()), text::strip(&value).to_owned());
            }
            let moves = said.contains_key("motion");
            let said = |name: &str| said.get(name).map(String::as_str).unwrap_or_default();
            if !change || (!paint && !said("picture").is_empty()) {
                return Ok(compiled(ALL.as_ref())?.sub("", tag)?);
            }
            let mut cut = compiled(CUT.as_ref())?.search(tag)?.is_some();
            let key = if !said("picture").is_empty() {
                let shape = Shape::named(said("shape")).unwrap_or(Shape::Tall);
                let artwork: Vec<String> = compiled(PIECE.as_ref())?
                    .finditer(said("artwork"))?
                    .iter()
                    .filter_map(|piece| piece.group(0).map(str::to_owned))
                    .collect();
                self.picture(said("picture"), shape, Some(said("world")), cut, &artwork)
            } else if !said("edit").is_empty() && compiled(MATERIAL.as_ref())?.fullmatch(said("material"))?.is_some() {
                cut = false;
                self.edit(said("material"), said("edit"))
            } else {
                let motion = compiled(MOTION.as_ref())?;
                return Ok(if moves { motion.sub("", tag)? } else { tag.to_owned() });
            };
            let kept = compiled(DONE.as_ref())?.sub("", tag)?;
            let at = kept.char_indices().nth(7).map_or(kept.len(), |(at, _)| at);
            let (open, rest) = kept.split_at_checked(at).unwrap_or((&kept, ""));
            Ok(format!("{open} data-material=\"{key}\"{rest}"))
        })
    }

    // ------------------------------------------------------------------ drawings

    /// The drawing of a picture, waiting for the picture if it is still being painted. None: the picture stays a picture.
    pub(crate) async fn trace(&self, key: &str, parts: &[String]) -> Result<Option<String>, Fault> {
        let out = self.places.materials.join(vectors::drawing_key(key, parts));
        if out.is_file() {
            return Ok(Some(aside(move || fs::read_to_string(out)).await??));
        }
        match self.draw(key, parts, out).await {
            Ok(svg) => Ok(Some(svg)),
            Err(why) => {
                // Painter or service away, or no room on the disk.
                sys::report(format_args!("no drawing of {key}: {why}"));
                Ok(None)
            }
        }
    }

    async fn draw(&self, key: &str, parts: &[String], out: PathBuf) -> Result<String, Fault> {
        self.painted(key, SOURCE).await?;
        let still = key.strip_suffix(".glb").map(|stem| format!("{stem}.png"));
        let still = self.places.materials.join(still.as_deref().unwrap_or(key));
        let still = still.to_str().ok_or_else(|| Fault::Picture("a path that is no text".to_owned()))?;
        let tag = out.file_stem().map(|stem| stem.display().to_string().replace('-', "")).unwrap_or_default();
        let ask = json!({"path": still, "parts": parts, "tag": tag});
        let answer = http(HttpReq {
            url: format!("{}/trace", self.places.vectors).into(),
            method: Method::Post,
            body: Some(num::json_dumps(&ask, true, false, false).into_bytes()),
            timeout_s: 30.0,
            decode: Decode::Utf8,
            error_body: false,
            ..HttpReq::default()
        })
        .await?;
        let HttpValue::Text(svg) = answer.value else { return Err(Fault::Service("not a drawing".to_owned())) };
        if !(svg.starts_with("<svg") && svg.ends_with("</svg>")) {
            return Err(Fault::Service(format!("not a drawing: {}", text::repr_str(&svg.chars().take(80).collect::<String>()))));
        }
        let part = out.with_extension("part");
        let written = svg.clone();
        aside(move || fs::File::create(&part).and_then(|mut file| file.write_all(written.as_bytes())).and_then(|()| rename(&part, &out)))
            .await??;
        Ok(svg)
    }

    /// Starts every drawing a cue asks for and leaves its key in `data-drawing`. Runs after [`Self::order_pictures`].
    pub(crate) fn order_drawings(&self, cue: &str) -> Result<String, Fault> {
        each_figure(VECTOR.as_ref(), cue, |tag| {
            let Some(found) = compiled(DRAWN.as_ref())?.search(tag)? else { return Ok(tag.to_owned()) };
            let key = found.group(1).unwrap_or_default();
            if compiled(STILL.as_ref())?.fullmatch(key)?.is_none() {
                return Ok(tag.to_owned());
            }
            let names = compiled(PARTS.as_ref())?.search(tag)?;
            let parts = names.map(|names| vectors::named(&text::html_unescape(names.group(1).unwrap_or_default())));
            let parts = parts.unwrap_or_default();
            let out = vectors::drawing_key(key, &parts);
            if !self.jobs.borrow().contains_key(&out) && !self.places.materials.join(&out).is_file() {
                let (studio, key, jobs, name) = (self.clone(), key.to_owned(), Rc::clone(&self.jobs), out.clone());
                let job = self.submit(turn(&self.process.drawers), async move {
                    let drawn = studio.trace(&key, &parts).await;
                    // The drawing is a file now, or the next cue may try again.
                    jobs.borrow_mut().remove(&name);
                    drawn.map(drop)
                });
                self.jobs.borrow_mut().insert(out.clone(), job);
            }
            Ok(compiled(AS.as_ref())?.sub(&format!(" data-drawing=\"{out}\""), tag)?)
        })
    }

    // ------------------------------------------------------------------ depth

    /// Makes the depth map of a picture, once that is painted (see `depth.py`).
    async fn survey(&self, key: &str, source: &str) -> Result<(), Fault> {
        self.painted(source, SOURCE).await?;
        let began = Instant::now();
        let text_of =
            |file: PathBuf| file.into_os_string().into_string().map_err(|_bytes| Fault::Picture("a path that is no text".to_owned()));
        let asked = json!([text_of(self.places.materials.join(source))?, text_of(self.places.materials.join(key))?]);
        let mut helper = self.process.surveying.borrow_mut().take().unwrap_or_else(|| {
            let set = [("CUDA_VISIBLE_DEVICES", ""), ("HF_HUB_OFFLINE", "1")];
            let set = set.into_iter().map(|(key, value)| (OsString::from(key), OsString::from(value))).collect();
            JsonHelper::new(HelperSpec {
                command: CommandSpec {
                    argv: self.places.surveyor.clone(),
                    env: EnvSpec::Overlay { set, unset: Vec::new() },
                    ..CommandSpec::default()
                },
                inherit_stderr: false,
                framing: ReplyFraming::EmptyLine,
                on_timeout: OnTimeout::Kill,
                max_line_bytes: HelperSpec::DEFAULT_MAX_LINE_BYTES,
            })
        });
        let answered = helper
            .ask(&HelperAsk {
                payload: asked,
                // Python waits for ever; a survey that has not come after this is not coming.
                timeout: Duration::from_secs(600),
                until_key: None,
                answer_key: None,
                item_key: None,
                done_key: None,
            })
            .await;
        *self.process.surveying.borrow_mut() = Some(helper);
        answered.map_err(|why| Fault::Service(why.to_string()))?;
        sys::report(format_args!("depth of {source} in {:.1}s", began.elapsed().as_secs_f64()));
        Ok(())
    }

    /// The work that will produce this file (`painter.job`, `vectors.job`), or none when nothing is under way for it. A
    /// depth map is begun when it is first asked for.
    pub(crate) fn job(&self, file: &Path) -> Option<Painting> {
        let name = file.file_name()?.to_str()?;
        let depth = DEPTH.as_ref().ok().and_then(|depth| depth.fullmatch(name).ok().flatten());
        if let Some(stem) = depth.as_ref().and_then(|found| found.group(1)) {
            let source = format!("{stem}.webp");
            let known = self.jobs.borrow().contains_key(&source) || self.places.materials.join(&source).is_file();
            if known && self.jobs.borrow().get(name).is_none_or(over) && !file.is_file() {
                let (studio, key) = (self.clone(), name.to_owned());
                let job = self.submit(self.process.surveyors.enter(), async move { studio.survey(&key, &source).await });
                self.jobs.borrow_mut().insert(name.to_owned(), job);
            }
        }
        self.jobs.borrow().get(name).cloned()
    }
}

pub(crate) fn span(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds.max(0.0)).unwrap_or(Duration::MAX)
}

type Pattern = LazyLock<Result<Re, ReError>>;

fn compiled<'a>(pattern: Result<&'a Re, &ReError>) -> Result<&'a Re, Fault> {
    pattern.map_err(|why| Fault::from(why.clone()))
}

/// `pattern.sub(one, cue)`.
fn each_figure(pattern: Result<&Re, &ReError>, cue: &str, mut one: impl FnMut(&str) -> Result<String, Fault>) -> Result<String, Fault> {
    let mut out = String::with_capacity(cue.len());
    let mut kept = 0;
    for found in compiled(pattern)?.finditer(cue)? {
        let Some((from, to)) = found.byte_span(0) else { continue };
        out.push_str(cue.get(kept..from).unwrap_or_default());
        out.push_str(&one(cue.get(from..to).unwrap_or_default())?);
        kept = to;
    }
    out.push_str(cue.get(kept..).unwrap_or_default());
    Ok(out)
}

macro_rules! patterns {
    ($($name:ident = $pattern:expr, $flags:expr;)*) => {
        $(static $name: Pattern = LazyLock::new(|| Re::new($pattern, $flags));)*
    };
}

patterns! {
    FIGURE = r#"<figure\b(?:[^>"]|"[^"]*")*>"#, Flags::IGNORECASE;
    SAID = r#"\sdata-([\w-]+)="([^"]*)""#, Flags::EMPTY;
    ALL = r#"\sdata-(?:picture|edit|world|artwork|motion|cut|as|parts)\b(?!-)(?:="[^"]*")?"#, Flags::EMPTY;
    CUT = r"\sdata-cut\b(?!-)", Flags::EMPTY;
    PIECE = r"[0-9a-f]{12}-(?:art\d|tone)\.png", Flags::EMPTY;
    MATERIAL = r"[\w-]+\.(webp|jpe?g|png)", Flags::EMPTY;
    MOTION = r#"\sdata-motion\b(?!-)(?:="[^"]*")?"#, Flags::EMPTY;
    DONE = r#"\sdata-(?:picture|edit|material|world|artwork|motion|cut)\b(?!-)(?:="[^"]*")?"#, Flags::EMPTY;
    VECTOR = r#"<figure\b[^>]*?\sdata-as="vector"[^>]*>"#, Flags::IGNORECASE;
    DRAWN = r#"\sdata-material="([^"]+)""#, Flags::EMPTY;
    PARTS = r#"\sdata-parts="([^"]*)""#, Flags::EMPTY;
    STILL = r"[\w-]+\.(?:webp|png|jpe?g|glb)", Flags::EMPTY;
    AS = r#"\sdata-as="vector""#, Flags::IGNORECASE;
    DEPTH = r"(pic-\w+)\.depth\.webp", Flags::EMPTY;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_noise_are_the_ones_python_makes() {
        assert_eq!(named("pic", &["tall", "a fox"]), "pic-ca6c72fd12a7.webp");
        assert_eq!(seed("pic-ca6c72fd12a7.webp"), 40_340_523_518_452);
    }
}
