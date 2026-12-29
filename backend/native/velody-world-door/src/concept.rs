//! S9: the stage's concept of a song, asked as `slices/concept.py` asks `stage/song_concept.py`. The model, the web, yt-dlp,
//! the song library and the pictures are real on each side. The finder's part (small pictures, pictures of the web, the
//! question to the eyes, the numbered sheet, the twins) and the choice of the hand are made up, the same way on both sides:
//! the finder has its own judge, and the hand is the directing's.

#[path = "../../velody-stage/src/concept/draw.rs"]
mod draw;
#[path = "../../velody-stage/src/concept/house.rs"]
mod house;
#[path = "../../velody-stage/src/concept/look_up.rs"]
mod look_up;

use crate::models::stage as models;
use draw::Course;
use house::{Asked, Darkroom, Furnished, House, Look, Outside, Picture, Sleeve, Trouble};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::LocalSet;
use velody_logic::director::Object;
use velody_logic::py::{text, value};
use velody_logic::song_library::Track;
use velody_logic::song_styles::{self, ARTWORK, GENRES, OTHER};
use velody_logic::sys;
use velody_out::model_choice;
use velody_out::music::fetch::{self, Songs};
use velody_out::net::{self, Headers, OutError, StrangerMode, StrangerReq};
use velody_serve::{Cancel, Clock, Stop};
use velody_store::songs::Library;

/// `urllib.parse.quote(url, safe="%/:=&?~#+!$,;'@()*[]")`, as `finder.fetch` asks for an address.
fn quoted(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        if b.is_ascii_alphanumeric() || b"_.-~%/:=&?#+!$,;'@()*[]".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

async fn get(url: String, patience_s: f64, limit: usize) -> Result<Vec<u8>, Trouble> {
    let request = StrangerReq {
        mode: StrangerMode::Finder,
        url: quoted(&url).into(),
        headers: Headers::default(),
        body: None,
        timeout_s: patience_s,
        limit,
        into: None,
    };
    match net::stranger(request).await {
        Ok(answer) => Ok(answer.body.unwrap_or_default()),
        Err(why @ OutError::TooLarge(_)) => Err(Trouble::other(why)),
        Err(why) => Err(Trouble::os(why)),
    }
}

fn opened(data: &[u8]) -> Result<velody_pil::Picture, Trouble> {
    let head = velody_pil::open::header(data).map_err(Trouble::os)?;
    if u64::from(head.width).saturating_mul(u64::from(head.height)) > 50_000_000 {
        return Err(Trouble::other("too many pixels"));
    }
    velody_pil::open::open(data).map_err(Trouble::os)?.into_rgb().map_err(Trouble::os)
}

fn digest(picture: &velody_pil::Picture) -> String {
    let sha: String = Sha256::digest(&picture.data).iter().take(8).map(|byte| format!("{byte:02x}")).collect();
    format!("{}x{}:{sha}", picture.width, picture.height)
}

fn sheet(pictures: &[Picture], columns: u32, cell: u32) -> Result<Vec<u8>, Trouble> {
    let shown: Vec<String> = pictures.iter().map(|p| digest(p)).collect();
    Ok(format!("SHEET {columns} {cell} {}", shown.join(" ")).into_bytes())
}

fn same(pictures: &[Picture]) -> Box<dyn Fn(usize, usize) -> bool> {
    let shown: Vec<String> = pictures.iter().map(|p| digest(p)).collect();
    Box::new(move |one, other| shown.get(one).is_some_and(|one| shown.get(other) == Some(one)))
}

struct MadeUp;

async fn small(url: String) -> Option<velody_pil::Picture> {
    let data = get(url, 2.5, 8_000_000).await.ok()?;
    opened(&data).ok()
}

async fn answer(url: String, patience_s: f64) -> Result<Value, Trouble> {
    let data = get(url, patience_s, 1_000_000).await?;
    serde_json::from_slice(&data).map_err(|_wrong| Trouble::other("JSONDecodeError"))
}

impl Outside for MadeUp {
    fn fetch(&self, url: String, patience_s: f64, limit: usize) -> Asked<Vec<u8>> {
        Box::pin(get(url, patience_s, limit))
    }

    fn small(&self, urls: Vec<String>) -> Asked<Vec<Option<velody_pil::Picture>>> {
        Box::pin(async move {
            let running: Vec<_> = urls.into_iter().map(|url| sys::local(small(url))).collect();
            let mut out = Vec::with_capacity(running.len());
            for one in running {
                out.push(one.await.map_err(Trouble::other)?);
            }
            Ok(out)
        })
    }

    fn web(&self, name: String, query: String) -> Asked<Vec<Value>> {
        let url = format!("https://web.test/web?name={}&query={}", text::quote_plus(&name), text::quote_plus(&query));
        Box::pin(async move {
            match answer(url, 5.0).await? {
                Value::Array(found) => Ok(found),
                Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => Err(Trouble::other("TypeError")),
            }
        })
    }

    fn ask(&self, question: String, picture: Vec<u8>, patience_s: f64) -> Asked<Value> {
        let sha: String = Sha256::digest(&picture).iter().take(8).map(|byte| format!("{byte:02x}")).collect();
        let url = format!("https://eyes.test/ask?q={}&picture={sha}", text::quote_plus(&question));
        Box::pin(answer(url, patience_s))
    }

    fn choose_style(&self, genre: &str, _song: &str, looks: &[String]) -> Result<String, Stop> {
        let (want, against) = song_styles::wished(looks)?;
        let styles = GENRES.iter().find(|one| one.name == genre).or_else(|| GENRES.iter().find(|one| one.name == OTHER));
        let mut row = std::iter::once(ARTWORK).chain(styles.into_iter().flat_map(|one| one.styles.iter().copied()));
        let first = row.find(|name| !against.contains(name)).unwrap_or(ARTWORK);
        Ok(want.unwrap_or(first).to_owned())
    }

    fn genres_asked(&self) -> String {
        let named = |one: &song_styles::Genre| match one.meant.is_empty() {
            true => one.name.to_owned(),
            false => format!("{} ({})", one.name, one.meant),
        };
        GENRES.iter().map(named).collect::<Vec<_>>().join(", ")
    }
}

struct Play {
    look: Rc<RefCell<Look>>,
    track: Rc<RefCell<Object>>,
}

pub(crate) struct State {
    house: Rc<House>,
    local: LocalSet,
    plays: Vec<Play>,
    covers: Vec<Sleeve>,
}

impl State {
    pub(crate) fn new() -> io::Result<Self> {
        let home = sys::home_dir();
        let data = home.join(".local/share/velody/stage");
        fs::create_dir_all(&data)?;
        let house = House::new(Furnished {
            clock: Clock::system(),
            outside: Rc::new(MadeUp),
            darkroom: Darkroom { opened, sheet, same },
            models: models::Models::new(models::Process::default(), Clock::system(), "http://127.0.0.1:10100/v1/chat/completions"),
            choice: model_choice::Models::new(model_choice::BASE_URL, home.join(".config/velody/models.json")),
            songs: Arc::new(Songs::new(fetch::Config::new(home.clone(), Vec::new()))),
            library: data.with_file_name("stage-library.sqlite3"),
            kept: data.join("heard"),
        });
        Ok(Self { house, local: LocalSet::new(), plays: Vec::new(), covers: Vec::new() })
    }

    /// Waits for what goes on after the answers of a case.
    async fn settle(&self) {
        self.local.run_until(self.house.behind.join()).await;
        self.house.songs.settle().await;
        self.house.choice.settle().await;
        self.local.run_until(self.house.models.tables.settle()).await;
    }
}

fn shown(play: &Play) -> Value {
    let concept = Rc::clone(&play.look.borrow().concept);
    let concept = concept.borrow();
    let found = concept.found.as_ref().map(|found| {
        let pictures: Vec<Value> = found
            .pictures
            .iter()
            .map(|p| {
                let kind = match p.kind {
                    velody_logic::song_concept::Kind::Song => "song",
                    velody_logic::song_concept::Kind::Album => "album",
                    velody_logic::song_concept::Kind::Artist => "artist",
                    velody_logic::song_concept::Kind::Video => "video",
                };
                json!([kind, p.caption, p.source, p.released, p.entry, digest(&p.picture)])
            })
            .collect();
        let ends = [found.stills.first(), found.stills.last()]
            .map(|still| still.map(|(t, picture)| json!([(t * 1000.0).round() / 1000.0, digest(picture)])));
        json!({
            "report": found.report(),
            "video": found.video,
            "official": found.official,
            "frames": found.frames.iter().map(|f| digest(f)).collect::<Vec<_>>(),
            "texts": found.texts,
            "stills": found.stills.len(),
            "ends": ends,
            "length": found.length,
            "pictures": pictures,
        })
    });
    json!({
        "covered": concept.covered.is_cancelled(),
        "seen": concept.seen.is_cancelled(),
        "known": concept.known.is_cancelled(),
        "done": concept.task.as_ref().is_some_and(velody_serve::Task::is_done),
        "sheet": concept.sheet,
        "sleeve": concept.sleeve,
        "found": found,
    })
}

async fn cover(mut job: Sleeve) -> Result<Value, Trouble> {
    let found = job.wait_for(Option::is_some).await.map_err(|_gone| Trouble::other("gone"))?.clone();
    match found {
        Some(Ok(file)) => Ok(json!(file.as_ref().and_then(|file: &PathBuf| file.file_name()).map(|name| name.to_string_lossy()))),
        Some(Err(why)) => Err(Trouble::other(why)),
        None => Err(Trouble::other("gone")),
    }
}

fn words(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).map(|all| all.iter().map(value::str).collect()).unwrap_or_default()
}

fn object(value: Option<&Value>) -> Object {
    value.and_then(Value::as_object).cloned().unwrap_or_else(Map::new)
}

async fn call_in(state: &mut State, name: &str, args: &[Value]) -> Result<Value, Stop> {
    let arg = |at: usize| args.get(at);
    let text = |at: usize| arg(at).and_then(Value::as_str).unwrap_or_default().to_owned();
    let number = |at: usize| arg(at).and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
    let seconds = |at: usize| Duration::from_secs_f64(arg(at).and_then(Value::as_f64).unwrap_or(0.0));
    let play = |at: usize| state.plays.get(number(at)).ok_or_else(|| Stop::from(Trouble::other("no such play")));
    Ok(match name {
        "look" | "look_and_cancel" => {
            let track = Rc::new(RefCell::new(object(arg(0))));
            let look = Look::new(&state.house, Rc::clone(&track), text(1), words(arg(2)));
            if name == "look_and_cancel" {
                // before its task has had a turn
                if let Some(task) = &look.borrow().concept.borrow().task {
                    task.cancel();
                }
            }
            // Python's task has its first turn before the next call comes
            tokio::time::sleep(Duration::from_millis(20)).await;
            state.plays.push(Play { look, track });
            json!(state.plays.len().saturating_sub(1))
        }
        "state" => shown(play(0)?),
        "wait" => {
            tokio::time::sleep(seconds(0)).await;
            Value::Null
        }
        "until" => {
            let concept = Rc::clone(&play(0)?.look.borrow().concept);
            let event = match text(1).as_str() {
                "covered" => concept.borrow().covered.clone(),
                "seen" => concept.borrow().seen.clone(),
                _ => concept.borrow().known.clone(),
            };
            json!(tokio::time::timeout(seconds(2), event.cancelled()).await.is_ok())
        }
        "cancel" => {
            let concept = Rc::clone(&play(0)?.look.borrow().concept);
            if let Some(task) = &concept.borrow().task {
                task.cancel();
            }
            // Python's task hears it on the next turn of the loop
            tokio::time::sleep(Duration::from_millis(20)).await;
            Value::Null
        }
        "set" => {
            let value = arg(2).cloned().unwrap_or_default();
            play(0)?.track.borrow_mut().insert(text(1), value);
            Value::Null
        }
        "genre" => json!(play(0)?.look.borrow().genre()?),
        "sheet" => json!(play(0)?.look.borrow_mut().sheet()?),
        "restyle" => json!(play(0)?.look.borrow_mut().restyle(words(arg(1)))?),
        "course" => {
            let found = match arg(4).and_then(Value::as_u64) {
                Some(_) => play(4)?.look.borrow().concept.borrow().found.clone(),
                None => None,
            };
            let asked = Course {
                track: object(arg(0)),
                scenes: arg(1).and_then(Value::as_array).cloned().unwrap_or_default(),
                palette: words(arg(2)),
                model: text(3),
                found,
            };
            let work = state.house.beside(draw::course(Rc::clone(&state.house), asked));
            json!(house::joined(&Cancel::new(), work).await??)
        }
        "cover" => {
            let job = state.house.coming_sleeve(&text(0), &text(1));
            cover(job).await?
        }
        "ask_cover" => {
            state.covers.push(state.house.coming_sleeve(&text(0), &text(1)));
            Value::Null
        }
        "covers" => {
            let mut out = Vec::new();
            for job in std::mem::take(&mut state.covers) {
                out.push(cover(job).await.unwrap_or_else(|_why| json!("failed")));
            }
            Value::Array(out)
        }
        "forget" => {
            fs::remove_dir_all(&state.house.kept)?;
            Value::Null
        }
        "release" => {
            let track = Track::of(&Value::Object(object(arg(0)))).ok_or_else(|| Trouble::other("track"))?;
            let kept = Library::new(&state.house.library).release(&track)?;
            json!(kept.map(|release| {
                let sha: String = Sha256::digest(&release.image).iter().take(8).map(|byte| format!("{byte:02x}")).collect();
                json!([release.about, sha])
            }))
        }
        // the PNG files by their pixels, then taken away: how they are packed is each zlib's own
        "pictures" => {
            let mut files: Vec<PathBuf> = match fs::read_dir(&state.house.kept) {
                Ok(entries) => entries.filter_map(Result::ok).map(|entry| entry.path()).collect(),
                Err(_) => Vec::new(),
            };
            files.retain(|file| file.extension().is_some_and(|ending| ending == "png"));
            files.sort();
            let mut out = Vec::new();
            for file in files {
                let picture = velody_pil::open::open(&fs::read(&file)?).map_err(Trouble::os)?;
                let mode = if picture.kind == velody_pil::open::Kind::Rgb { "RGB" } else { "other" };
                out.push(json!([
                    file.file_name().map(|name| name.to_string_lossy()),
                    mode,
                    digest(&picture.into_rgb().map_err(Trouble::os)?)
                ]));
                fs::remove_file(&file)?;
            }
            Value::Array(out)
        }
        "drop_library" => {
            // its bytes are each SQLite's own
            json!(fs::remove_file(&state.house.library).is_ok())
        }
        _ => return Err(Trouble::other(format!("no call {name}")).into()),
    })
}

pub(crate) async fn call(state: &mut State, name: &str, args: &[Value]) -> Value {
    if name == "settle" {
        state.settle().await;
        return json!({"got": null});
    }
    let local = std::mem::take(&mut state.local);
    let said = local.run_until(call_in(state, name, args)).await;
    state.local = local;
    match said {
        Ok(value) => json!({"got": value}),
        Err(why) => {
            if let Stop::Failed(why) = &why {
                sys::report(format_args!("{name}: {why}"));
            }
            json!({"raises": "failed"})
        }
    }
}
