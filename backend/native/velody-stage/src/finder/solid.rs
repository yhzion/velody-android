//! S19, models in 3D: a ready public model of a named thing, found in the catalogue, made light and looked at from all sides
//! in the studio (`finder.py` from `bring` to `solid`).

use super::kit::{Kit, Staged, Wrong, blocking, raised, write};
use super::photos::{self, arrived, candidates, coming, question, sheet_later};
use crate::maps::store;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;
use velody_logic::director::Object;
use velody_logic::finder::{self as rules, model};
use velody_logic::py::{num, value};
use velody_logic::sys;
use velody_out::run::{CollectSpec, CommandSpec, OutError, ResolveSpec, collect, resolve};
use velody_pil::open;
use velody_serve::{Cancel, Stop, until};

/// Fetches of the parts of a model that stand beside one another.
const PARTS_AT_ONCE: usize = 8;

fn program(name: &str, elsewhere: &str) -> Result<PathBuf, Wrong> {
    resolve(&ResolveSpec { names: vec![name.to_owned()], home_glob: Some(elsewhere.to_owned()), ..ResolveSpec::default() })
        .map_err(|why| Wrong::Program(why.to_string()))?
        .ok_or_else(|| raised("ValueError"))
}

/// Node, from the PATH or from where nvm keeps it.
pub(crate) fn node() -> Result<PathBuf, Wrong> {
    program("node", ".nvm/versions/node/*/bin/node")
}

/// `subprocess.run(argv, stdin=DEVNULL, check=True, timeout=.., capture_output=True)`.
async fn run(argv: Vec<OsString>, limit: Duration) -> Result<(), Wrong> {
    let spec = CollectSpec { command: CommandSpec { argv, ..CommandSpec::default() }, timeout: Some(limit), ..CollectSpec::default() };
    let done = collect(&spec).await.map_err(|why| {
        let late = matches!(why.kind(), OutError::Timeout { .. });
        Wrong::Program(if late { "a program took too long".to_owned() } else { why.to_string() })
    })?;
    if done.exit.ok() { Ok(()) } else { Err(Wrong::Program(format!("a program failed with {}", done.exit.python_rc()))) }
}

/// Downloads a model as it was published into `folder`; returns the file to start from.
async fn bring(wanted: &Object, folder: &Path) -> Result<PathBuf, Wrong> {
    let url = wanted.get("url").ok_or_else(|| raised("KeyError"))?.as_str().ok_or_else(|| raised("AttributeError"))?;
    if !url.starts_with("polyhaven:") {
        let raw = folder.join("raw.glb");
        write(&raw, &photos::get(url, 12.0, rules::HEAVIEST).await?)?;
        return Ok(raw);
    }
    let asset = url.split(':').nth(1).unwrap_or_default();
    let files = photos::get_json(&format!("https://api.polyhaven.com/files/{asset}"), 10.0).await?;
    let gltf = rules::item(rules::item(rules::item(&files, "gltf")?, "1k")?, "gltf")?;
    let mut parts = Object::new();
    parts.insert("raw.gltf".to_owned(), rules::item(gltf, "url")?.clone());
    for (name, part) in rules::item(gltf, "include")?.as_object().ok_or_else(|| raised("AttributeError"))? {
        parts.insert(name.clone(), rules::item(part, "url")?.clone());
    }
    // A name of a stranger's part may lead out of the folder, as in Python. Like its `Path`, the path drops a slash at
    // the end.
    let at = |name: &str| folder.join(name).components().collect::<PathBuf>();
    for name in parts.keys() {
        let parent = at(name).parent().map(Path::to_owned).ok_or_else(|| raised("ValueError"))?;
        match std::fs::create_dir(&parent) {
            Err(why) if why.kind() != std::io::ErrorKind::AlreadyExists || !parent.is_dir() => return Err(why.into()),
            _ => {}
        }
    }
    // All of them are asked for, eight at once, before the first failure counts.
    let (names, urls): (Vec<_>, Vec<_>) = parts.into_iter().unzip();
    let fetches = urls.into_iter().map(|url| async move {
        let url = url.as_str().ok_or_else(|| raised("TypeError"))?;
        photos::get(url, 10.0, rules::HEAVIEST).await
    });
    let data = photos::gather(fetches, PARTS_AT_ONCE).await;
    for (name, data) in names.into_iter().zip(data) {
        write(&at(&name), &data?)?;
    }
    Ok(folder.join("raw.gltf"))
}

/// What the model's tree asks of gltfpack.
struct Ready {
    textures: usize,
    faces: f64,
}

/// Takes what only viewers of old read out of the tree and writes it back, unless it is bare clay.
fn tidied(raw: &Path) -> Result<Option<Ready>, Wrong> {
    let data = std::fs::read(raw)?;
    let (mut tree, rest) = crate::solids::split_glb(&data).map_err(|why| Wrong::Program(why.to_string()))?;
    let Some(sound) = model::tidy(&mut tree)? else { return Ok(None) };
    write(raw, &crate::solids::join_glb(&tree, rest))?;
    Ok(Some(Ready { textures: sound.textures, faces: sound.faces }))
}

/// Meshopt geometry of at most about 300,000 triangles, WebP textures of at most 2048, one animation.
pub(crate) async fn lighten(kit: &Rc<Kit>, raw: PathBuf) -> Result<Vec<u8>, Wrong> {
    let bin = kit.places.house.join("bin");
    let mut ready = Ready { textures: 4, faces: 0.0 };
    if raw.extension().is_some_and(|ending| ending == "glb") {
        let data = std::fs::read(&raw)?;
        let (tree, _) = crate::solids::split_glb(&data).map_err(|why| Wrong::Program(why.to_string()))?;
        if model::packed_with_draco(&tree)? {
            let argv = vec![node()?.into(), bin.join("undraco.mjs").into(), raw.clone().into(), raw.clone().into()];
            run(argv, Duration::from_secs(20)).await?;
        }
        let at = raw.clone();
        ready = blocking(move || tidied(&at)).await?.ok_or(Wrong::Unfit("bare clay"))?;
    }
    let out = raw.with_file_name("light.glb");
    let size = if ready.textures <= 5 { "2048" } else { "1024" };
    let mut argv: Vec<OsString> = vec![bin.join("gltfpack").into(), "-i".into(), raw.into(), "-o".into(), out.clone().into()];
    argv.extend(["-cc", "-tw", "-tj", "12", "-tq", "7", "-tl", size].map(OsString::from));
    if ready.faces > 300_000.0 {
        argv.extend(["-si".into(), num::fixed(300_000.0 / ready.faces, 3).into()]);
    }
    run(argv, Duration::from_secs(30)).await?;
    Ok(std::fs::read(out)?)
}

/// Brings a model into a folder of its own and makes it light.
async fn make(kit: &Rc<Kit>, wanted: &Object) -> Result<Arc<Vec<u8>>, Wrong> {
    // `mkdtemp` makes it for this user alone.
    let folder = tempfile::Builder::new().prefix("velody-3d-").permissions(Permissions::from_mode(0o700)).tempdir()?;
    let t0 = Instant::now();
    let raw = bring(wanted, folder.path()).await?;
    let t1 = Instant::now();
    let glb = lighten(kit, raw).await?;
    let bytes = wanted.get("bytes").and_then(value::number).ok_or_else(|| raised("TypeError"))?;
    sys::report(format_args!(
        "finder: made a model: fetched {:.1}s, lightened {:.1}s, {:.0} kB -> {} kB",
        t1.duration_since(t0).as_secs_f64(),
        t1.elapsed().as_secs_f64(),
        (bytes / 1000.0).floor(),
        glb.len().checked_div(1000).unwrap_or(0)
    ));
    Ok(Arc::new(glb))
}

/// A model that passed the eyes: the finished file, the side that is its face, and how it moves.
struct Passed {
    glb: Arc<Vec<u8>>,
    side: &'static str,
    /// The side is not the one it stands on already.
    turn: bool,
    about: Value,
}

/// `said["likeness"] >= enough`.
fn at_least(likeness: &Value, enough: f64) -> Result<bool, Wrong> {
    value::number(likeness).map(|likeness| likeness >= enough).ok_or_else(|| raised("TypeError"))
}

/// The side `said["front"]` names among `count`, the first when it names none.
fn front(said: &Object, count: usize) -> Result<usize, Wrong> {
    let Some(front) = said.get("front") else { return Ok(0) };
    let number = match front {
        Value::Bool(on) => Some(f64::from(u8::from(*on))),
        Value::Number(n) => n.as_f64(),
        Value::Null | Value::String(_) | Value::Array(_) | Value::Object(_) => None,
    };
    // `front in range(1, count + 1)`, then `sides[front - 1]`, which takes no float.
    let Some(at) = number.filter(|&x| x.fract() == 0.0 && x >= 1.0 && x <= count as f64) else { return Ok(0) };
    if front.is_f64() {
        return Err(raised("TypeError"));
    }
    // a whole number from 1 to `count`
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a whole number of 1..=count, as checked above")]
    let at = at as usize;
    Ok(at.saturating_sub(1))
}

/// Brings a model and looks at it from all sides. Whoever is told what a thing should be sees just that (a destroyer passed
/// for the king it is named after), so the model is asked what it sees before it hears any name.
#[expect(clippy::significant_drop_tightening, reason = "the studio is held from taking a model to its last picture, as `studio.lock` is")]
async fn vet(kit: Rc<Kit>, wanted: Object, name_en: String, name_ko: String) -> Result<Option<Passed>, Wrong> {
    let glb = make(&kit, &wanted).await?;
    let (about, sides, views) = {
        let mut studio = kit.studio.lock().await;
        studio.open(&kit.places).await?;
        let about = studio.take(Arc::clone(&glb)).await?;
        let low = value::truthy(rules::item(&about, "low")?);
        let mut sides = rules::SIDES.to_vec();
        if low {
            sides.extend(rules::TOPS);
        }
        let mut views = Vec::with_capacity(sides.len());
        for side in &sides {
            let png = studio.shot(side, "0", "0.1", 384).await?;
            views.push(blocking(move || Ok(open::open(&png)?.into_rgba()?)).await?);
        }
        (about, sides, views)
    };
    let low = value::truthy(rules::item(&about, "low")?);
    let words = rules::look_question(views.len(), low);
    let sheet = sheet_later(views, if low { 4 } else { 2 }, 384).await?;
    let said = question(&kit, words, Some(sheet), 5.0).await?;
    let source = wanted.get("source").ok_or_else(|| raised("KeyError"))?;
    let enough = if source.as_str() == Some("Sketchfab") { 4.0 } else { 3.0 };
    let answered = |key: &str| said.get(key).ok_or_else(|| raised("KeyError"));
    let fits = answered("finished")? == &Value::Bool(true)
        && at_least(answered("likeness")?, enough)?
        && photos::same_thing(&kit, &name_en, &name_ko, answered("is")?).await?;
    let roams = value::str(rules::item(&about, "roams")?);
    sys::report(format_args!("finder: looked at a model: roams {roams}, {}", if fits { "taken" } else { "refused" }));
    if !fits {
        return Ok(None);
    }
    let at = front(&said, sides.len())?;
    let side = sides.get(at).copied().ok_or_else(|| raised("IndexError"))?;
    Ok(Some(Passed { glb, side, turn: at != 0, about }))
}

/// The same model, standing as its movement begins, with `side` to the viewer.
fn turned(passed: &Passed) -> Result<Vec<u8>, Wrong> {
    let (mut tree, rest) = crate::solids::split_glb(&passed.glb).map_err(|why| Wrong::Program(why.to_string()))?;
    let pose = rules::item(&passed.about, "pose")?;
    let still = value::number(rules::item(&passed.about, "roams")?).ok_or_else(|| raised("TypeError"))? > 1.35;
    let side = if passed.turn { Some(serde_json::from_str(passed.side)?) } else { None };
    model::turned(&mut tree, side, pose, still)?;
    Ok(crate::solids::join_glb(&tree, rest))
}

/// Puts the model and its poster among the materials.
async fn keep_solid(kit: &Rc<Kit>, wanted: &Object, name: &str, passed: Passed) -> Result<Object, Wrong> {
    let poster = {
        let mut studio = kit.studio.lock().await;
        studio.open(&kit.places).await?;
        studio.take(Arc::clone(&passed.glb)).await?;
        studio.shot(passed.side, rules::POSE.0, rules::POSE.1, 900).await?
    };
    let field = |key: &str| wanted.get(key).cloned().ok_or_else(|| raised("KeyError"));
    let url = field("url")?;
    let key = rules::solid_key(url.as_str().ok_or_else(|| raised("AttributeError"))?);
    let materials = kit.places.materials.clone();
    let (png, glb) = (format!("{key}.png"), format!("{key}.glb"));
    let file = glb.clone();
    blocking(move || {
        store(&materials, &png, &poster)?;
        let turned = turned(&passed)?;
        store(&materials, &file, &turned)?;
        Ok(())
    })
    .await?;
    let thing = json!({"key": glb, "of": name, "by": field("by")?, "license": field("license")?, "source": field("source")?,
                       "page": field("page")?});
    thing.as_object().cloned().ok_or_else(|| raised("TypeError"))
}

/// The one or two of these models whose small pictures and titles promise the wanted thing.
async fn pick(kit: &Rc<Kit>, models: Vec<Object>, name_en: &str, name_ko: &str) -> Result<Vec<Object>, Wrong> {
    let pictures =
        models.iter().map(|m| Ok(coming(kit, m.get("thumb").ok_or_else(|| raised("KeyError"))?))).collect::<Result<Vec<_>, Wrong>>()?;
    let total = models.len();
    let shown: Vec<_> = models.into_iter().zip(arrived(pictures, 1.6).await).filter_map(|(m, picture)| Some((m, picture?))).collect();
    // a few are always gone; so many missing is the network
    if shown.len().saturating_mul(2) < total {
        return Err(Wrong::Net(velody_out::net::OutError::Network(format!("only {} of {total} pictures came", shown.len()))));
    }
    if shown.is_empty() {
        return Ok(Vec::new());
    }
    let titles: Vec<Value> = shown.iter().map(|(m, _)| Value::Object(m.clone())).collect();
    let words = rules::pick_question(&titles.iter().collect::<Vec<_>>(), name_en, name_ko)?;
    let small = shown.iter().map(|(_, picture)| picture.clone()).collect();
    let sheet = sheet_later(small, 5, 256).await?;
    let said = question(kit, words, Some(sheet), 2.8).await?;
    let best = rules::iterate(said.get("best").ok_or_else(|| raised("KeyError"))?)?;
    Ok(best
        .iter()
        .filter_map(|i| rules::picked(i, shown.len()))
        .filter_map(|i| shown.get(i.saturating_sub(1)))
        .map(|(m, _)| m.clone())
        .take(2)
        .collect())
}

/// Fails if something failed on the way, so that only a true "there is none" is remembered as one.
async fn search(kit: &Rc<Kit>, name_en: &str, name_ko: &str) -> Result<Option<Object>, Wrong> {
    let t0 = Instant::now();
    let warming = Rc::clone(kit);
    drop(kit.submit(Some(&kit.helpers), async move {
        let opened = warming.studio.lock().await.open(&warming.places).await;
        opened.unwrap_or_else(|why| sys::report(format_args!("finder: the studio does not open: {why}")));
    }));
    let calling = photos::also_called(Rc::clone(kit), name_en.to_owned(), name_ko.to_owned());
    let calling = kit.submit(Some(&kit.helpers), calling);
    let models = candidates(kit, vec![name_en.to_owned()], 20).await?;
    let had: HashSet<String> = models.iter().map(|m| value::repr(m.get("id").unwrap_or(&Value::Null))).collect();
    let mut chosen = pick(kit, models, name_en, name_ko).await?;
    if chosen.is_empty() {
        let others = calling.await.map_err(|_gone| Wrong::Gone)?;
        let mut more = candidates(kit, others.clone().unwrap_or_default(), 20).await?;
        more.retain(|m| !had.contains(&value::repr(m.get("id").unwrap_or(&Value::Null))));
        chosen = pick(kit, more, name_en, name_ko).await?;
        if chosen.is_empty() && others.is_none() {
            return Err(raised("LookupError"));
        }
    }
    sys::report(format_args!("finder: {} models chosen after {:.1}s", chosen.len(), t0.elapsed().as_secs_f64()));
    let vettings: Vec<_> = chosen
        .into_iter()
        .map(|m| {
            let work = vet(Rc::clone(kit), m.clone(), name_en.to_owned(), name_ko.to_owned());
            (m, kit.submit(Some(&kit.helpers), work))
        })
        .collect();
    let name = if name_ko.is_empty() { name_en } else { name_ko };
    let (mut thing, mut failure) = (None, None);
    for (wanted, vetting) in vettings {
        let kept = match vetting.await.unwrap_or(Err(Wrong::Gone)) {
            Ok(Some(passed)) => keep_solid(kit, &wanted, name, passed).await.map(Some),
            Ok(None) => Ok(None),
            Err(why) => Err(why),
        };
        match kept {
            Ok(Some(kept)) => {
                thing = Some(kept);
                break;
            }
            Ok(None) => {}
            Err(Wrong::Unfit(why)) => sys::report(format_args!("finder: a model is unfit: {why}")),
            // the next one may be sound
            Err(why) => {
                sys::report(format_args!("finder: a model failed: {why}"));
                failure = Some(why);
            }
        }
    }
    sys::report(format_args!("finder: solid in {:.1}s: {}", t0.elapsed().as_secs_f64(), if thing.is_some() { "found" } else { "none" }));
    match (thing, failure) {
        (None, Some(failure)) => Err(failure),
        (thing, _) => Ok(thing),
    }
}

/// Where the answer for this thing is kept.
fn known(kit: &Kit, name_en: &str, name_ko: &str) -> PathBuf {
    kit.places.house.join("known").join(rules::known_name(name_en, name_ko))
}

/// Searches, and keeps the answer, also "there is none".
async fn remember(kit: &Rc<Kit>, name_en: &str, name_ko: &str) -> Result<Option<Object>, Wrong> {
    let thing = search(kit, name_en, name_ko).await?;
    let note = known(kit, name_en, name_ko);
    if let Some(folder) = note.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let part = note.with_extension("part");
    let words = num::json_dumps(&thing.clone().map_or(Value::Null, Value::Object), false, false, false);
    write(&part, words.as_bytes())?;
    sys::rename_file(&part, &note)?;
    Ok(thing)
}

/// What is kept of this thing, when it still holds: a model whose file is there, or a "there is none" of the last day.
fn kept(kit: &Kit, note: &Path) -> Result<Option<Option<Object>>, Wrong> {
    if !note.is_file() {
        return Ok(None);
    }
    let thing: Value = serde_json::from_str(&std::fs::read_to_string(note)?)?;
    let holds = if value::truthy(&thing) {
        kit.places.materials.join(rules::need_str(rules::item(&thing, "key")?)?).is_file()
    } else {
        let written = std::fs::metadata(note)?.modified()?;
        let written = written.duration_since(std::time::UNIX_EPOCH).map_or(0.0, |since| since.as_secs_f64());
        kit.clock.wall() - written < 86400.0
    };
    Ok(holds.then(|| match thing {
        Value::Object(thing) => Some(thing),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => None,
    }))
}

/// A ready public 3D model of exactly this thing, light enough for the phone, with its transparent poster; or `None`.
///
/// Nobody waits longer than `PATIENCE`: a slower search goes on by itself, and its find is there the next time.
pub(crate) async fn solid(
    stage: &Rc<RefCell<impl Staged>>,
    catalog: Option<&crate::simready::Catalog>,
    name_en: String,
    name_ko: String,
    cancel: &Cancel,
) -> Result<Option<Object>, Stop> {
    if let Some(model) = catalog.and_then(|catalog| catalog.named(&name_en, &name_ko)) {
        // Do not even consult `known`: the library can now answer yesterday's negative, without a search or a local copy.
        let name = if name_ko.trim().is_empty() { name_en } else { name_ko };
        return Ok(Some(Object::from_iter([
            ("key".to_owned(), Value::from(format!("{}.glb", model.stem()))),
            ("of".to_owned(), Value::from(name)),
            ("by".to_owned(), Value::from("NVIDIA Corporation")),
            ("license".to_owned(), Value::from("CC-BY-4.0")),
            ("source".to_owned(), Value::from("SimReady Assets")),
            ("page".to_owned(), Value::from(model.page())),
        ])));
    }
    let kit = Staged::kit(stage);
    let note = known(&kit, &name_en, &name_ko);
    if let Some(thing) = kept(&kit, &note)? {
        return Ok(thing);
    }
    let name = note.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let mut coming = {
        let mut searching = kit.searching.borrow_mut();
        match searching.get(&name).filter(|search| search.borrow().is_none() && search.has_changed().is_ok()) {
            Some(search) => search.clone(),
            None => {
                let (tell, search) = watch::channel(None);
                searching.insert(name.clone(), search.clone());
                let work = Rc::clone(&kit);
                drop(kit.submit(Some(&kit.searches), async move {
                    let found = remember(&work, &name_en, &name_ko).await.map_err(|why| Arc::<str>::from(why.to_string()));
                    tell.send_replace(Some(found));
                }));
                search
            }
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs_f64(rules::PATIENCE), coming.wait_for(Option::is_some));
    let found = match until(cancel, waited).await? {
        Ok(Ok(found)) => found.clone().unwrap_or_else(|| Err("the search was given up".into())),
        Ok(Err(_gone)) => Err("the search was given up".into()),
        Err(_late) => Err("too slow".into()),
    };
    match found {
        Ok(thing) => Ok(thing),
        // a picture will do instead
        Err(why) => {
            sys::report(format_args!("finder: no solid now: {why}"));
            Ok(None)
        }
    }
}
