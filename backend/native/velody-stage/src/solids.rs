//! S15, things in 3D from one photo (`solids.py`): the thing in a picture, cut free from what is behind it, becomes the
//! thing itself. A service of its own does it, a second painter with Pixal3D. The page shows the cut-out at once and lets
//! it take shape when the thing has arrived. Pictures of real people are never made into anything.
#![allow(dead_code, reason = "some of it is asked by parts that are not collected here; whoever collects the last takes this away")]

use crate::maps::store;
use crate::painter::{Fault, Jobs, Painting, Studio, Thing, aside, ask_json, finished, prompt_id, span, unlink};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::cell::RefCell;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::{Instant, sleep};
use velody_logic::py::num;
use velody_logic::{solids, sys};
use velody_out::net::{Decode, Headers, HttpReq, HttpValue, Method, OutError, http};
use velody_out::run::{CollectSpec, CommandSpec, OutputData, collect};
use velody_serve::{Turnstile, until};

/// Part of every key: a better way of making makes everything anew.
const RECIPE: &str = "pixal3d-1";
/// How long the quick maker may take; its first run compiles kernels.
const QUICK_PATIENCE: f64 = 120.0;
const PERSON: &str = "Does this picture show a real human being, living or dead: a photograph, painting or portrait of an actual person, the face, the body or a large part of it? Statues, figurines, dolls, mannequins and invented or cartoon characters are not. JSON only: {\"person\": true} or {\"person\": false}";

const PIXAL: (&str, &str) = ("Comfy-Org/Pixal3D", "18e1dedea2294d98e81a74897e6e760fb268ac07");
const TRELLIS: (&str, &str) = ("Comfy-Org/TRELLIS.2", "430a9d09b2416687018c8fe8edced2ad4858a439");
/// What the service needs: folder of ComfyUI -> (repository, revision), file.
const MODELS: [(&str, (&str, &str), &str); 6] = [
    (
        "background_removal/birefnet.safetensors",
        ("Comfy-Org/BiRefNet", "884af709e9b795d89dafbf97f29c8d6a2386f5c6"),
        "background_removal/birefnet.safetensors",
    ),
    ("diffusion_models/pixal3d_int8_convrot.safetensors", PIXAL, "diffusion_models/pixal3d_int8_convrot.safetensors"),
    ("clip_vision/dino_v3_L_naf_fp32.safetensors", PIXAL, "clip_vision/dino_v3_L_naf_fp32.safetensors"),
    ("vae/trellis_2_shape_vae_bf16.safetensors", TRELLIS, "vae/trellis_2_shape_vae_bf16.safetensors"),
    ("vae/trellis_2_texture_vae_bf16.safetensors", TRELLIS, "vae/trellis_2_texture_vae_bf16.safetensors"),
    (
        "geometry_estimation/moge_2_vitl_normal_fp16.safetensors",
        ("Comfy-Org/MoGe", "1484985258ba7ef45c314144fcf0e90924ffbf44"),
        "geometry_estimation/moge_2_vitl_normal_fp16.safetensors",
    ),
];

pub(crate) type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + 'a>>;

/// What the maker asks of the finder (`finder.py`).
pub(crate) trait Finder {
    /// `finder.ask`: one question about a picture to the fast model.
    fn ask<'a>(&'a self, question: &'a str, jpeg: &'a [u8]) -> Answer<'a, Value>;
    /// `finder.lighten`: the model in the file `raw`, made fit for the phone.
    fn lighten(&self, raw: PathBuf) -> Answer<'_, Vec<u8>>;
}

/// What tells whoever waits for a job how it ended.
type Done = watch::Sender<Option<Result<(), Arc<str>>>>;

/// `solids.maker` and `solids.making`. A clone is the same.
#[derive(Clone, Default)]
pub(crate) struct Process {
    /// One at a time: it takes a good part of a card.
    maker: Turnstile,
    /// File name -> the work that produces it, while it is under way.
    making: Jobs,
    /// Jobs that Python never ends: when the answer of `/free` is cut off, its thread dies before it says anything.
    stuck: Rc<RefCell<Vec<Done>>>,
}

impl Process {
    /// The work that will produce this file (a thing or its flat picture), if it is under way.
    pub(crate) fn job(&self, file: &Path) -> Option<Painting> {
        self.making.borrow().get(file.file_name()?.to_str()?).cloned()
    }

    /// Starts making the thing in the picture `source` of the materials and returns the key of the 3D file to come; its
    /// flat cut-out, `<key without .glb>.png`, comes within seconds. None: it is not made. [`Fault::Person`] for a
    /// picture of a real one.
    pub(crate) async fn order(&self, studio: &Studio, finder: &Rc<dyn Finder>, source: &str) -> Result<Option<String>, Fault> {
        let photo = studio.places.materials.join(source);
        if !photo.is_file() {
            return Ok(None);
        }
        let file = photo.clone();
        let bytes = aside(move || fs::read(file)).await??;
        let mut stem = "3d-".to_owned();
        for byte in Sha1::new().chain_update(RECIPE).chain_update(&bytes).finalize().iter().take(6) {
            // Writing to a `String` cannot fail.
            let _written = write!(stem, "{byte:02x}");
        }
        let (key, poster) = (format!("{stem}.glb"), format!("{stem}.png"));
        let fast_name = format!("{stem}-fast.glb");
        if self.making.borrow().contains_key(&key) {
            return Ok(Some(key));
        }
        let materials = &studio.places.materials;
        if materials.join(&poster).is_file() && materials.join(&key).is_file() {
            return Ok(Some(key));
        }
        match ask_json(&studio.places.solids, "/system_stats", None, 2.0).await {
            Ok(_) => {}
            // An answer cut off in its middle is no error of the line to Python, and ends the order.
            Err(why) if why.body_cut() => return Err(why.into()),
            Err(why) => {
                sys::report(format_args!("no 3D maker: {:.120}", why.to_string()));
                return Ok(None);
            }
        }
        match self.person(studio, finder, photo.clone(), source).await? {
            Some(false) => {}
            seen => {
                let why = if seen.is_some() { "a person" } else { "nobody could tell" };
                sys::report(format_args!("{source} is not made into 3D: {why}"));
                return if seen.is_some() { Err(Fault::Person) } else { Ok(None) };
            }
        }
        if !self.making.borrow().contains_key(&key) {
            let (poster_done, poster_job) = watch::channel(None);
            let (thing_done, thing_job) = watch::channel(None);
            self.making.borrow_mut().insert(poster, poster_job);
            self.making.borrow_mut().insert(key.clone(), thing_job);
            // The quick model comes first when its maker is set up: it is made from the same cut-out, in seconds.
            let fast = studio.places.flito.is_some().then(|| {
                let (fast_done, fast_job) = watch::channel(None);
                self.making.borrow_mut().insert(fast_name.clone(), fast_job);
                fast_done
            });
            let (maker, turn) = (Maker { studio: studio.clone(), process: self.clone(), finder: Rc::clone(finder) }, self.maker.enter());
            studio.process.tasks.spawn("solid", move |cancel| async move {
                // What still waits for the maker when the server stops is given up.
                let _turn = until(&cancel, turn).await?;
                maker.make(photo, stem, poster_done, thing_done, fast).await;
                Ok(())
            });
        }
        Ok(Some(key))
    }

    /// Whether a real person is in the picture; None when nobody can say.
    async fn person(&self, studio: &Studio, finder: &Rc<dyn Finder>, photo: PathBuf, source: &str) -> Result<Option<bool>, Fault> {
        let jpeg = studio.darkroom(move |dark| dark.glimpse(&photo)).await?;
        match finder.ask(PERSON, &jpeg).await {
            Ok(seen) => Ok(seen.get("person").and_then(Value::as_bool)),
            Err(why) => {
                // What nobody has looked at is not made.
                sys::report(format_args!("nobody could look at {source}: {why:.160}"));
                Ok(None)
            }
        }
    }
}

struct Maker {
    studio: Studio,
    process: Process,
    finder: Rc<dyn Finder>,
}

impl Maker {
    async fn make(&self, photo: PathBuf, stem: String, poster: Done, thing: Done, fast: Option<Done>) {
        let began = Instant::now();
        let name = format!("{stem}-{}", (self.studio.places.stamp)());
        let given = self.studio.places.house.join("in").join(format!("{name}.png"));
        let made = self.shape(&photo, &stem, &name, &given, &poster, fast.as_ref()).await;
        if let Err(why) = unlink(vec![given]).await {
            sys::report(format_args!("the maker's copy stays: {why}"));
        }
        let free = json!({"unload_models": true, "free_memory": true}); // the card has other work
        if ask_json(&self.studio.places.solids, "/free", Some(&free), 15.0).await.is_err_and(|why| why.body_cut()) {
            self.process.stuck.borrow_mut().extend([poster, thing].into_iter().chain(fast));
            return;
        }
        // Before anybody hears of the end, so that whoever asks again then starts anew.
        for file in [format!("{stem}.png"), format!("{stem}.glb"), format!("{stem}-fast.glb")] {
            self.process.making.borrow_mut().remove(&file);
        }
        // A quick model that never came is told so, so that whoever waits for it stops waiting.
        if let Some(fast) = &fast
            && fast.borrow().is_none()
        {
            fast.send_replace(Some(Err(Arc::from("no quick model"))));
        }
        let source = photo.file_name().map(|name| name.display().to_string()).unwrap_or_default();
        match made {
            Ok(size) => {
                sys::report(format_args!("{stem} from {source} after {:.1}s, {:.1} MB", began.elapsed().as_secs_f64(), size as f64 / 1e6));
                thing.send_replace(Some(Ok(())));
            }
            Err(why) => {
                sys::report(format_args!("{stem} from {source} failed: {:.200}", why.to_string()));
                let why: Arc<str> = why.to_string().into();
                for done in [poster, thing] {
                    if done.borrow().is_none() {
                        done.send_replace(Some(Err(Arc::clone(&why))));
                    }
                }
            }
        }
    }

    /// Makes the flat picture and then the thing, and says how large the thing is.
    async fn shape(&self, photo: &Path, stem: &str, name: &str, given: &Path, poster: &Done, fast: Option<&Done>) -> Result<usize, Fault> {
        let folder = given.parent().map(Path::to_owned).unwrap_or_default();
        aside(move || fs::create_dir_all(folder)).await??;
        let picture = self.cut_out(photo, given, name).await?;
        let (materials, flat) = (self.studio.places.materials.clone(), format!("{stem}.png"));
        let picture = aside(move || store(&materials, &flat, &picture).map(|()| picture)).await??;
        poster.send_replace(Some(Ok(())));
        if let (Some(flito), Some(fast)) = (self.studio.places.flito.as_deref(), fast) {
            match self.quick(flito, picture.clone(), name, stem).await {
                Ok(size) => {
                    sys::report(format_args!("{stem} quick model, {:.1} MB", size as f64 / 1e6));
                    fast.send_replace(Some(Ok(())));
                }
                Err(why) => {
                    sys::report(format_args!("{stem} quick model failed: {:.200}", why.to_string()));
                    fast.send_replace(Some(Err(why.to_string().into())));
                }
            }
        }
        write_to(given.to_owned(), picture).await?;
        let file = given.file_name().map(|name| name.display().to_string()).unwrap_or_default();
        let raw = self.run(solids::shaping(&file, name)).await?;
        let light = self.lightened(raw.clone()).await;
        unlink(vec![raw]).await?;
        let (mut tree, rest) = light?;
        // Yaw and pitch from which the photograph saw it (web/solids.js); the graph stays at home.
        posed(&mut tree)?;
        let glb = join_glb(&tree, &rest);
        let size = glb.len();
        let (materials, thing) = (self.studio.places.materials.clone(), format!("{stem}.glb"));
        aside(move || store(&materials, &thing, &glb)).await??;
        Ok(size)
    }

    /// The tree and the rest of the model in `raw`, made light.
    async fn lightened(&self, raw: PathBuf) -> Result<(Value, Vec<u8>), Fault> {
        // the owner's alone, as Python's
        let folder =
            aside(|| tempfile::Builder::new().prefix("velody-3d-").permissions(fs::Permissions::from_mode(0o700)).tempdir()).await??;
        let light = folder.path().join("raw.glb");
        let to = light.clone();
        aside(move || fs::read(raw).and_then(|bytes| File::create(to)?.write_all(&bytes))).await??;
        let glb = self.finder.lighten(light).await.map_err(Fault::Picture);
        // The folder goes with all that the lightening left in it.
        aside(move || folder.close()).await??;
        let glb = glb?;
        let (tree, rest) = split_glb(&glb)?;
        Ok((tree, rest.to_vec()))
    }

    /// The quick model of the picture, from the quick maker (`tools/flito`): lightened as the fine one is, and stored as
    /// `<stem>-fast.glb`. Its failure ends nothing: the fine model still comes.
    async fn quick(&self, flito: &str, picture: Vec<u8>, name: &str, stem: &str) -> Result<usize, Fault> {
        let raw = self.studio.places.house.join("in").join(format!("{name}-quick.glb"));
        let model = quick_model(flito, picture).await?;
        write_to(raw.clone(), model).await?;
        let light = self.lightened(raw.clone()).await;
        unlink(vec![raw]).await?;
        let (mut tree, rest) = light?;
        posed(&mut tree)?;
        let glb = join_glb(&tree, &rest);
        let size = glb.len();
        let (materials, thing) = (self.studio.places.materials.clone(), format!("{stem}-fast.glb"));
        aside(move || store(&materials, &thing, &glb)).await??;
        Ok(size)
    }

    /// The thing alone, trimmed to its size, as PNG. A picture that is cut out already is taken as it is.
    async fn cut_out(&self, photo: &Path, given: &Path, name: &str) -> Result<Vec<u8>, Fault> {
        let photo = photo.to_owned();
        match self.studio.darkroom(move |dark| dark.thing(&photo)).await? {
            Thing::Ready(picture) => Ok(picture),
            Thing::Whole(picture) => {
                write_to(given.to_owned(), picture).await?;
                let file = given.file_name().map(|name| name.display().to_string()).unwrap_or_default();
                let raw = self.run(solids::cutting(&file, name)).await?;
                let seen = raw.clone();
                let lifted = self.studio.darkroom(move |dark| dark.lifted_thing(&seen)).await;
                unlink(vec![raw]).await?;
                lifted
            }
        }
    }

    /// Has the service make what the graph says, and returns the one file it gave.
    async fn run(&self, graph: Value) -> Result<PathBuf, Fault> {
        let places = &self.studio.places;
        let url = &places.solids;
        let pid = prompt_id(ask_json(url, "/prompt", Some(&json!({"prompt": graph})), 15.0).await?)?;
        let end = Instant::now().checked_add(span(places.patience.solid)).ok_or(Fault::Late("the 3D maker"))?;
        let path = format!("/history/{pid}");
        let done = loop {
            if let Some(done) = finished(ask_json(url, &path, None, 15.0).await?, &pid)? {
                break done;
            }
            if Instant::now() > end {
                ask_json(url, "/interrupt", Some(&json!({"prompt_id": pid})), 15.0).await?;
                return Err(Fault::Late("the 3D maker"));
            }
            sleep(Duration::from_millis(300)).await;
        };
        made_file(&places.house, &done)
    }
}

async fn write_to(file: PathBuf, bytes: Vec<u8>) -> Result<(), Fault> {
    Ok(aside(move || File::create(file)?.write_all(&bytes)).await??)
}

/// Its pose is the front of the photograph (web/solids.js turns the model to it), for both the quick and the fine model.
fn posed(tree: &mut Value) -> Result<(), Fault> {
    let asset =
        tree.get_mut("asset").and_then(Value::as_object_mut).ok_or_else(|| Fault::Picture("a model without an asset".to_owned()))?;
    asset.insert("extras".to_owned(), json!({"pose": [0, 0]}));
    Ok(())
}

/// One POST of the cut-out picture to the quick maker (`tools/flito/server.py`), and the binary glTF it answers with.
async fn quick_model(flito: &str, picture: Vec<u8>) -> Result<Vec<u8>, OutError> {
    let mut headers = Headers::default();
    headers.set("Content-Type", "image/png");
    let answer = http(HttpReq {
        url: format!("{flito}/solid").into(),
        method: Method::Post,
        headers,
        body: Some(picture),
        timeout_s: QUICK_PATIENCE,
        decode: Decode::Raw,
        error_body: false,
        ..HttpReq::default()
    })
    .await?;
    match answer.value {
        HttpValue::Raw(bytes) if !bytes.is_empty() => Ok(bytes.to_vec()),
        HttpValue::Raw(_) | HttpValue::Json(_) | HttpValue::Text(_) => Err(OutError::Decode("no quick model".to_owned())),
    }
}

/// The first picture or model that a finished job of the maker names.
fn made_file(house: &Path, done: &Value) -> Result<PathBuf, Fault> {
    let odd = || Fault::Service("an answer without its file".to_owned());
    for out in done.get("outputs").and_then(Value::as_object).ok_or_else(odd)?.values() {
        let out = out.as_object().ok_or_else(odd)?;
        if let Some((_, files)) = out.iter().find(|(kind, _)| matches!(kind.as_str(), "images" | "3d")) {
            let said = files.as_array().and_then(|files| files.first()).and_then(Value::as_object).ok_or_else(odd)?;
            let folder = match said.get("subfolder") {
                None => "",
                Some(folder) => folder.as_str().ok_or_else(odd)?,
            };
            let file = said.get("filename").and_then(Value::as_str).ok_or_else(odd)?;
            return Ok(house.join("out").join(folder).join(file));
        }
    }
    Err(odd())
}

/// `finder.split_glb`: the tree of a binary glTF and what follows it.
pub(crate) fn split_glb(data: &[u8]) -> Result<(Value, &[u8]), Fault> {
    let odd = || Fault::Picture("not a binary model".to_owned());
    let size = data.get(12..16).and_then(|size| size.try_into().ok()).map(u32::from_le_bytes).ok_or_else(odd)?;
    let end = usize::try_from(size).ok().and_then(|size| size.checked_add(20)).ok_or_else(odd)?.min(data.len());
    let tree = serde_json::from_slice(data.get(20..end).ok_or_else(odd)?).map_err(|_why| odd())?;
    Ok((tree, data.get(end..).unwrap_or_default()))
}

/// `finder.join_glb`.
pub(crate) fn join_glb(tree: &Value, rest: &[u8]) -> Vec<u8> {
    let mut text = num::json_dumps(tree, true, true, false).into_bytes();
    text.resize(text.len().next_multiple_of(4), b' ');
    let length = |bytes: usize| u32::try_from(bytes).unwrap_or(u32::MAX).to_le_bytes();
    let whole = 20_usize.saturating_add(text.len()).saturating_add(rest.len());
    let mut out = Vec::with_capacity(whole);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2_u32.to_le_bytes());
    out.extend_from_slice(&length(whole));
    out.extend_from_slice(&length(text.len()));
    out.extend_from_slice(&0x4E4F_534A_u32.to_le_bytes());
    out.extend_from_slice(&text);
    out.extend_from_slice(rest);
    out
}

/// Downloads the pinned models and hangs them where the service looks (`python3 solids.py`, tools/solids/install.sh).
pub(crate) async fn fetch(house: &Path) -> Result<(), Fault> {
    for (place, (repo, revision), file) in MODELS {
        let argv = ["uvx", "--from", "huggingface_hub", "hf", "download", repo, "--revision", revision, file];
        let done = collect(&CollectSpec {
            command: CommandSpec { argv: argv.map(Into::into).into(), ..CommandSpec::default() },
            timeout: Some(Duration::from_secs(7200)),
            ..CollectSpec::default()
        })
        .await
        .map_err(|why| Fault::Service(why.to_string()))?;
        let said = match (done.exit.ok(), done.stdout) {
            (true, Some(OutputData::Text(said))) => said,
            (true, Some(OutputData::Bytes(said) | OutputData::OsBytes(said))) => String::from_utf8_lossy(&said).into_owned(),
            _ => return Err(Fault::Service(format!("{repo} was not downloaded"))),
        };
        let last = said.trim().lines().last().ok_or_else(|| Fault::Service(format!("no file of {repo}")))?;
        let said = last.strip_prefix("path=").unwrap_or(last).to_owned();
        let link = house.join("models").join(place);
        let folder = link.parent().map(Path::to_owned).unwrap_or_default();
        aside(move || fs::create_dir_all(folder)).await??;
        unlink(vec![link.clone()]).await?;
        aside(move || std::os::unix::fs::symlink(said, link)).await??;
        sys::report(format_args!("{place} <- {repo}@{revision:.8}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::painter::Staged;
    use crate::state::Stage;
    use std::io::{BufRead as _, BufReader, Read as _};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Mutex;
    use tokio::task::LocalSet;
    use velody_pil::{Mode, Picture};
    use velody_serve::Clock;

    #[test]
    fn a_model_is_taken_apart_and_put_together_again() {
        let glb = join_glb(&json!({"asset": {"version": "2.0"}}), b"BIN0");
        let (tree, rest) = split_glb(&glb).unwrap();
        assert_eq!((tree, rest), (json!({"asset": {"version": "2.0"}}), b"BIN0".as_slice()));
        assert_eq!(glb.len() % 4, 0);
    }

    type Log = Arc<Mutex<Vec<String>>>;

    /// A loopback stand-in for a service: `answer` gives the status and body of each request, and every request is logged.
    fn service(log: &Log, answer: impl Fn(&str, &str) -> (u16, Vec<u8>) + Send + 'static) -> Result<String, Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}", listener.local_addr()?);
        let log = Arc::clone(log);
        sys::thread_named("stage-test-service", move || {
            for mut stream in listener.incoming().flatten() {
                let Some((method, path)) = request(&mut stream) else { continue };
                if let Ok(mut seen) = log.lock() {
                    seen.push(format!("{method} {path}"));
                }
                let (status, body) = answer(&method, &path);
                let head = format!("HTTP/1.1 {status} -\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                if let Err(why) = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body)) {
                    sys::report(format_args!("test service: {why}"));
                }
            }
        })?;
        Ok(url)
    }

    /// The method and path of one request on a connection that is then closed; its body is read and dropped.
    fn request(stream: &mut TcpStream) -> Option<(String, String)> {
        let mut reader = BufReader::new(stream.try_clone().ok()?);
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let mut words = line.split_whitespace();
        let (method, path) = (words.next()?.to_owned(), words.next()?.to_owned());
        let mut length = 0;
        loop {
            let mut header = String::new();
            reader.read_line(&mut header).ok()?;
            if header.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = header.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse().ok()?;
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).ok()?;
        Some((method, path))
    }

    /// ComfyUI as the maker asks it: a job that finishes with `fine.glb`, or one that fails.
    fn comfy(finishes: bool) -> impl Fn(&str, &str) -> (u16, Vec<u8>) + Send + 'static {
        move |method: &str, path: &str| match (method, path) {
            ("GET", "/system_stats") => (200, b"{}".to_vec()),
            ("POST", "/prompt") => (200, br#"{"prompt_id":"job"}"#.to_vec()),
            ("POST", "/free") => (200, b"{}".to_vec()),
            ("GET", "/history/job") if finishes => (
                200,
                br#"{"job":{"status":{"status_str":"success","messages":[]},"outputs":{"9":{"3d":[{"filename":"fine.glb"}]}}}}"#.to_vec(),
            ),
            ("GET", "/history/job") => {
                (200, br#"{"job":{"status":{"status_str":"error","messages":["out of memory"]},"outputs":{}}}"#.to_vec())
            }
            _ => (404, Vec::new()),
        }
    }

    fn glb(part: &str) -> Vec<u8> {
        join_glb(&json!({"asset": {"version": "2.0"}}), part.as_bytes())
    }

    /// The tree and the rest of the model in the file `path`.
    fn part(path: &Path) -> Result<(Value, Vec<u8>), Box<dyn std::error::Error>> {
        let data = fs::read(path)?;
        let (tree, rest) = split_glb(&data).map_err(|why| why.to_string())?;
        Ok((tree, rest.to_vec()))
    }

    /// A red square in the middle of a transparent picture, as a cut-out is.
    fn cut_out() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut data = vec![0_u8; 64 * 64 * 4];
        for row in data.as_chunks_mut::<{ 64 * 4 }>().0.iter_mut().skip(16).take(32) {
            for pixel in row.as_chunks_mut::<4>().0.iter_mut().skip(16).take(32) {
                *pixel = [200, 30, 30, 255];
            }
        }
        let picture = Picture::new(Mode::RGBA, 64, 64, data).map_err(|why| why.to_string())?;
        Ok(velody_pil::encode::encode_png(&picture).map_err(|why| why.to_string())?)
    }

    /// What the fast model of the test says of a picture: a verdict on whether a real person is in it, or nothing.
    struct Looks(Result<Value, String>);

    impl Finder for Looks {
        fn ask<'a>(&'a self, _question: &'a str, _jpeg: &'a [u8]) -> Answer<'a, Value> {
            Box::pin(async move { self.0.clone() })
        }
        fn lighten(&self, raw: PathBuf) -> Answer<'_, Vec<u8>> {
            Box::pin(async move { fs::read(raw).map_err(|why| why.to_string()) })
        }
    }

    fn not_a_person() -> Looks {
        Looks(Ok(json!({"person": false})))
    }

    /// A stage of its own in `root`: ComfyUI at `solids`, and the quick maker at `flito` when it is set up.
    fn stage_at(root: &Path, solids: String, flito: Option<String>) -> Result<Stage, Box<dyn std::error::Error>> {
        let mut config = crate::Config::at(root)?;
        config.solids_url = solids;
        config.flito_url = flito;
        config.materials = root.join("materials");
        fs::create_dir_all(&config.materials)?;
        Ok(Stage::new(Arc::new(config), Clock::system()))
    }

    /// A stage with a cut-out picture and a fine model ready in its house, ComfyUI finishing or failing, and a quick maker
    /// answering `quick` (status and body) when it is set up.
    fn setup(quick: Option<(u16, Vec<u8>)>, finishes: bool) -> Result<(tempfile::TempDir, Stage, Log), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let log: Log = Arc::default();
        let solids = service(&log, comfy(finishes))?;
        let flito = match quick {
            Some((status, body)) => Some(service(&log, move |_: &str, _: &str| (status, body.clone()))?),
            None => None,
        };
        let stage = stage_at(root.path(), solids, flito)?;
        let places = stage.studio().places;
        let out = places.house.join("out");
        fs::create_dir_all(&out)?;
        store(&out, "fine.glb", &glb("fine"))?;
        store(&places.materials, "cut.png", &cut_out()?)?;
        Ok((root, stage, log))
    }

    /// Whether a job ended well: `Some(true)`, badly: `Some(false)`, or was never started: `None`.
    async fn ended(job: Option<Painting>) -> Option<bool> {
        let mut job = job?;
        let end = job.wait_for(Option::is_some).await.ok()?;
        Some(matches!(&*end, Some(Ok(()))))
    }

    /// Orders the solid of `cut.png`: its key, and whether the quick model and the fine one ended well.
    async fn made(stage: &Stage, looks: Looks) -> Result<(Option<String>, Option<bool>, Option<bool>), Fault> {
        let finder: Rc<dyn Finder> = Rc::new(looks);
        let studio = stage.studio();
        let Some(key) = stage.solids.order(&studio, &finder, "cut.png").await? else { return Ok((None, None, None)) };
        // Taken at once: a job that has ended is removed from the table.
        let quick = stage.solids.job(&studio.places.materials.join(format!("{}-fast.glb", key.trim_end_matches(".glb"))));
        let fine = stage.solids.job(&studio.places.materials.join(&key));
        Ok((Some(key.clone()), ended(quick).await, ended(fine).await))
    }

    fn posts(log: &Log) -> Vec<String> {
        log.lock().map(|seen| seen.clone()).unwrap_or_default()
    }

    #[tokio::test]
    async fn a_quick_model_is_made_before_the_fine_one() -> Result<(), Box<dyn std::error::Error>> {
        let (_root, stage, log) = setup(Some((200, glb("quick"))), true)?;
        let local = LocalSet::new();
        let (key, quick, fine) = tokio::time::timeout(Duration::from_secs(30), local.run_until(made(&stage, not_a_person()))).await??;
        assert_eq!((quick, fine), (Some(true), Some(true)));
        let materials = stage.studio().places.materials.clone();
        let key = key.ok_or("no key")?;
        let (tree, rest) = part(&materials.join(format!("{}-fast.glb", key.trim_end_matches(".glb"))))?;
        assert_eq!(rest, b"quick".as_slice());
        assert_eq!(tree["asset"]["extras"]["pose"], json!([0, 0]));
        let (_tree, rest) = part(&materials.join(&key))?;
        assert_eq!(rest, b"fine".as_slice());
        let seen = posts(&log);
        let quick_at = seen.iter().position(|row| row == "POST /solid").ok_or("no quick request")?;
        let fine_at = seen.iter().position(|row| row == "POST /prompt").ok_or("no fine request")?;
        assert!(quick_at < fine_at, "{seen:?}");
        Ok(())
    }

    #[tokio::test]
    async fn without_a_quick_maker_the_fine_model_alone_is_made() -> Result<(), Box<dyn std::error::Error>> {
        let (_root, stage, log) = setup(None, true)?;
        let local = LocalSet::new();
        let (key, quick, fine) = tokio::time::timeout(Duration::from_secs(30), local.run_until(made(&stage, not_a_person()))).await??;
        assert_eq!((quick, fine), (None, Some(true)));
        let materials = stage.studio().places.materials.clone();
        assert!(!materials.join(format!("{}-fast.glb", key.ok_or("no key")?.trim_end_matches(".glb"))).exists());
        assert!(posts(&log).iter().all(|row| row != "POST /solid"));
        Ok(())
    }

    #[tokio::test]
    async fn a_failing_quick_maker_leaves_the_fine_model_to_come() -> Result<(), Box<dyn std::error::Error>> {
        let (_root, stage, _log) = setup(Some((500, b"no model".to_vec())), true)?;
        let local = LocalSet::new();
        let (key, quick, fine) = tokio::time::timeout(Duration::from_secs(30), local.run_until(made(&stage, not_a_person()))).await??;
        assert_eq!((quick, fine), (Some(false), Some(true)));
        let materials = stage.studio().places.materials.clone();
        let key = key.ok_or("no key")?;
        assert!(!materials.join(format!("{}-fast.glb", key.trim_end_matches(".glb"))).exists());
        let (_tree, rest) = part(&materials.join(&key))?;
        assert_eq!(rest, b"fine".as_slice());
        Ok(())
    }

    #[tokio::test]
    async fn a_failing_fine_maker_keeps_the_quick_model() -> Result<(), Box<dyn std::error::Error>> {
        let (_root, stage, _log) = setup(Some((200, glb("quick"))), false)?;
        let local = LocalSet::new();
        let (key, quick, fine) = tokio::time::timeout(Duration::from_secs(30), local.run_until(made(&stage, not_a_person()))).await??;
        assert_eq!((quick, fine), (Some(true), Some(false)));
        let materials = stage.studio().places.materials.clone();
        let key = key.ok_or("no key")?;
        let (_tree, rest) = part(&materials.join(format!("{}-fast.glb", key.trim_end_matches(".glb"))))?;
        assert_eq!(rest, b"quick".as_slice());
        assert!(!materials.join(&key).exists());
        Ok(())
    }

    #[tokio::test]
    async fn a_real_person_is_sent_to_neither_maker() -> Result<(), Box<dyn std::error::Error>> {
        let (_root, stage, log) = setup(Some((200, glb("quick"))), true)?;
        let local = LocalSet::new();
        let result =
            tokio::time::timeout(Duration::from_secs(30), local.run_until(made(&stage, Looks(Ok(json!({"person": true})))))).await?;
        assert!(matches!(result, Err(Fault::Person)));
        let seen = posts(&log);
        assert!(seen.iter().all(|row| row != "POST /solid" && row != "POST /prompt"), "{seen:?}");
        let materials = stage.studio().places.materials.clone();
        assert!(fs::read_dir(materials)?.flatten().all(|entry| !entry.file_name().to_string_lossy().starts_with("3d-")));
        Ok(())
    }
}
