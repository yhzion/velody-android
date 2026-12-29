//! The calls of the stage's shots, the dance catalogue and the files of access in a store script. `file` lays a file beside them;
//! whatever Python takes from the computer stands in the call: the clock, Melon's answers, a new token.

use crate::args::{NotAsked, unbase64, value};
use crate::store::{Said, each};
use crate::store_stage::{Laid, lay};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs;
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::task::{Context, Poll, Waker};
use velody_logic::access::{Network, trusted};
use velody_logic::catalog::{Unasked, list_url};
use velody_logic::editions::Manifest;
use velody_logic::song_library::Track;
use velody_logic::stage_shots::{Blocker, Conflict, Link, Rail, Read, Recovered};
use velody_logic::sys;
use velody_store::access::{Wrong, load_token, trusted_nets};
use velody_store::dances;
use velody_store::shots::Shots;

#[derive(Deserialize)]
struct SaidRail {
    source: String,
    /// `null` is Python's NaN.
    rail: Vec<[Option<f64>; 4]>,
    aim: Vec<[Option<f64>; 3]>,
    observed: Vec<bool>,
}

#[derive(Deserialize)]
struct SaidLink {
    from: usize,
    till: usize,
    shot: i64,
    how: Option<String>,
    rms: Option<f64>,
    contacts: usize,
}

#[derive(Deserialize)]
struct SaidRead {
    id: String,
    kind: Option<String>,
    geometry: Vec<SaidLink>,
}

#[derive(Deserialize)]
struct SaidBlocker {
    scope: String,
    id: Option<String>,
    from: usize,
    till: usize,
    why: String,
}

#[derive(Deserialize)]
struct SaidConflict {
    kind: String,
    source: String,
    #[serde(default)]
    against: Option<String>,
    from: usize,
    till: usize,
    #[serde(default)]
    settled: Option<bool>,
}

#[derive(Deserialize)]
pub(crate) struct SaidRecovered {
    fps: f64,
    frames: usize,
    edition: Option<String>,
    camera: Option<SaidRail>,
    sources: Vec<SaidRead>,
    conflicts: Vec<SaidConflict>,
    blockers: Vec<SaidBlocker>,
}

#[derive(Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
enum Shot {
    File(Laid),
    Record { manifest: Value, recovered: Box<SaidRecovered> },
    Camera { recording: String, edition: String, every: bool },
    Framing { file: String },
    Subject { track: Value },
}

fn record(shots: &Shots, manifest: Value, said: &SaidRecovered) -> Said {
    let manifest: Manifest = match serde_json::from_value(manifest) {
        Ok(manifest) => manifest,
        Err(wrong) => return Said::Got(Err(NotAsked(format!("no manifest: {wrong}")))),
    };
    let numbers = |x: Option<f64>| x.unwrap_or(f64::NAN);
    let rail: Vec<[f64; 4]> = said.camera.iter().flat_map(|c| c.rail.iter().map(|row| row.map(numbers))).collect();
    let aim: Vec<[f64; 3]> = said.camera.iter().flat_map(|c| c.aim.iter().map(|row| row.map(numbers))).collect();
    let recovered = Recovered {
        fps: said.fps,
        frames: said.frames,
        edition: said.edition.as_deref(),
        camera: said.camera.as_ref().map(|c| Rail { source: &c.source, rail: &rail, aim: &aim, observed: &c.observed }),
        sources: said
            .sources
            .iter()
            .map(|s| Read {
                id: &s.id,
                kind: s.kind.as_deref(),
                geometry: s
                    .geometry
                    .iter()
                    .map(|g| Link { from: g.from, till: g.till, shot: g.shot, how: g.how.as_deref(), rms: g.rms, contacts: g.contacts })
                    .collect(),
            })
            .collect(),
        conflicts: said
            .conflicts
            .iter()
            .map(|c| Conflict {
                kind: &c.kind,
                source: &c.source,
                against: c.against.as_deref(),
                from: c.from,
                till: c.till,
                settled: c.settled,
            })
            .collect(),
        blockers: said
            .blockers
            .iter()
            .map(|b| Blocker { scope: &b.scope, id: b.id.as_deref(), from: b.from, till: b.till, why: &b.why })
            .collect(),
    };
    shots.record(&manifest, &recovered).into()
}

fn shot(shots: &Shots, folder: &Path, call: Shot) -> Said {
    match call {
        Shot::File(file) => lay(folder, &file),
        Shot::Record { manifest, recovered } => record(shots, manifest, &recovered),
        Shot::Camera { recording, edition, every } => shots.camera(&recording, &edition, every).into(),
        Shot::Framing { file } => shots.framing(&folder.join(file)).into(),
        Shot::Subject { track } => match Track::of(&track) {
            Some(track) => shots.subject(&track).into(),
            None => Said::Refused("AttributeError", String::new()),
        },
    }
}

/// What Melon answers to one request.
#[derive(Deserialize)]
struct Answered {
    #[serde(default)]
    b64: Option<String>,
    #[serde(default)]
    code: Option<u16>,
}

#[derive(Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
enum Dances {
    File(Entry),
    Wanted { now: f64, shop: VecDeque<Answered> },
}

/// A future that never has to wait: the script's answers are there.
fn at_once<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(done) = future.as_mut().poll(&mut context) {
            return done;
        }
    }
}

fn done(laid: io::Result<()>) -> Said {
    laid.map_err(velody_store::Error::from).map(|()| Value::Null).into()
}

fn dance(file: &Path, folder: &Path, call: Dances) -> Said {
    let (now, mut shop) = match call {
        Dances::File(laid) => return done(entry(folder, &laid)),
        Dances::Wanted { now, shop } => (now, shop),
    };
    let (mut asked, mut pauses) = (Vec::new(), 0_u64);
    let wanted = at_once(dances::wanted(
        file,
        || now,
        async |order, artist| {
            asked.push(list_url(order, artist));
            let refused = |code| Unasked { code, why: "nobody answers".to_owned() };
            match shop.pop_front() {
                Some(Answered { b64: Some(page), .. }) => unbase64(&page).ok_or_else(|| refused(None)),
                Some(Answered { code, .. }) => Err(refused(code)),
                None => Err(refused(None)),
            }
        },
        async || pauses = pauses.saturating_add(1),
    ));
    wanted.map(|wanted| json!({"wanted": wanted, "asked": asked, "slept": pauses})).into()
}

/// What the judge lays among the files of access: a file with its mode, a link, a folder, or nothing.
#[derive(Deserialize)]
struct Entry {
    path: String,
    #[serde(default)]
    b64: Option<String>,
    #[serde(default)]
    mode: Option<u32>,
    #[serde(default)]
    link: Option<String>,
    #[serde(default)]
    folder: bool,
}

#[derive(Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
enum Access {
    File(Entry),
    Load { listed: Option<String> },
    Trusted { address: String },
    Token { file: String, new: String },
}

/// Lays it whole, as a file is moved into its place: a door that is killed leaves the old one or the new one.
fn entry(folder: &Path, entry: &Entry) -> io::Result<()> {
    let at = folder.join(&entry.path);
    if let Some(parent) = at.parent() {
        fs::create_dir_all(parent)?;
    }
    let there = match fs::symlink_metadata(&at) {
        Ok(there) => Some(there.is_dir()),
        Err(gone) if gone.kind() == io::ErrorKind::NotFound => None,
        Err(why) => return Err(why),
    };
    if there == Some(true) {
        fs::remove_dir_all(&at)?;
    }
    let aside = at.with_file_name(".laid");
    if entry.folder {
        if there == Some(false) {
            fs::remove_file(&at)?;
        }
        fs::create_dir(&aside)?;
    } else if let Some(to) = &entry.link {
        symlink(to, &aside)?;
    } else if let Some(content) = &entry.b64 {
        let content = unbase64(content).ok_or_else(|| io::Error::other("not base64"))?;
        fs::File::create(&aside).and_then(|mut file| io::Write::write_all(&mut file, &content))?;
    } else {
        return match there {
            Some(false) => fs::remove_file(&at),
            Some(true) | None => Ok(()),
        };
    }
    if entry.link.is_none() {
        // said or not: what the umask of a machine leaves (0o002 on the CI runner) would change the answers
        let mode = entry.mode.unwrap_or(if entry.folder { 0o755 } else { 0o644 });
        fs::set_permissions(&aside, fs::Permissions::from_mode(mode))?;
    }
    sys::rename_file(&aside, &at)
}

fn refused(wrong: &Wrong) -> Said {
    let class = match wrong {
        Wrong::Open(_) => "PermissionError",
        Wrong::Network(_) => "ValueError",
        Wrong::File(_, why) => match why.kind() {
            io::ErrorKind::PermissionDenied => "PermissionError",
            io::ErrorKind::IsADirectory => "IsADirectoryError",
            io::ErrorKind::NotFound => "FileNotFoundError",
            io::ErrorKind::NotADirectory => "NotADirectoryError",
            io::ErrorKind::AlreadyExists => "FileExistsError",
            io::ErrorKind::InvalidData => "UnicodeDecodeError",
            _ => "OSError",
        },
    };
    Said::Refused(class, wrong.to_string())
}

/// `access` holds whom it has read, as Python's module does.
struct Door {
    folder: PathBuf,
    nets: Vec<Network>,
}

fn access(door: &mut Door, call: Access) -> Said {
    match call {
        Access::File(file) => done(entry(&door.folder, &file)),
        Access::Load { listed } => match trusted_nets(&door.folder.join("trusted-nets"), listed.as_deref()) {
            Ok(nets) => {
                door.nets = nets;
                Said::Got(Ok(Value::Null))
            }
            Err(wrong) => refused(&wrong),
        },
        Access::Trusted { address } => Said::Got(value(trusted(&address, &door.nets))),
        Access::Token { file, new } => match load_token(&door.folder.join(file), || Ok(new.into())) {
            Ok(token) => Said::Got(value(token.expose_secret())),
            Err(wrong) => refused(&wrong),
        },
    }
}

pub(crate) fn script(store: &str, folder: &Path, calls: &[Value]) -> Result<Value, NotAsked> {
    match store {
        "stage_shots" => each(calls, &folder.join("library.db"), |path| Ok(Shots::new(path)), |shots, call| shot(shots, folder, call)),
        "dances" => each(calls, &folder.join("catalog.json"), |path| Ok(path.to_path_buf()), |file, call| dance(file, folder, call)),
        _ => each(calls, folder, |folder| Ok(Door { folder: folder.to_path_buf(), nets: Vec::new() }), access),
    }
}
