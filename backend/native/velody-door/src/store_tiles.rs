//! `tile_index` among the stores: beside the database's folder lie `library` and `tiles`. The files a script lays there are part of
//! it. A file `shared` says the tiles lie on the shared disk, `unmounted` that the disk is away.

use crate::args::value;
use crate::store::Said;
use rustix::fs::{CWD, Mode, OFlags, openat};
use serde::Deserialize;
use serde_json::json;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use velody_store::tiles::{Shared, Tiles};
use velody_store::{Error, Result};

pub(crate) struct Room {
    root: PathBuf,
}

#[derive(Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub(crate) enum Call {
    Put {
        path: String,
        data: String,
        mtime: u64,
    },
    Remove {
        path: String,
    },
    Link {
        path: String,
        target: String,
    },
    Folder {
        path: String,
    },
    Remember {
        name: String,
        path: String,
    },
    Stamp {
        path: String,
    },
    Catalogue {
        #[serde(default)]
        context: String,
    },
    Review {
        now: i64,
        #[serde(default = "ninety_six")]
        limit: i64,
        /// What the classifier says, one after another: a status and a body, or status 0 for a server that is not there.
        answers: Vec<(u16, String)>,
    },
}

fn ninety_six() -> i64 {
    96
}

pub(crate) fn make(path: &Path) -> Result<Room> {
    let root = path.parent().and_then(Path::parent).ok_or_else(|| Error::Files(io::Error::other("no folder")))?;
    for folder in ["velody", "library", "tiles"] {
        fs::create_dir_all(root.join(folder))?;
    }
    Ok(Room { root: root.to_owned() })
}

fn tiles(root: &Path) -> Tiles {
    let folder = root.join("tiles");
    let shared: Option<Shared> = root.join("shared").exists().then(|| {
        let (folder, away) = (folder.clone(), root.join("unmounted"));
        Box::new(move || {
            if away.exists() {
                return Err(io::Error::other("expected writable CIFS asset mount is unavailable"));
            }
            Ok(openat(CWD, &folder, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW, Mode::empty())?)
        }) as Shared
    });
    Tiles::new(root.join("velody/index.db"), root.join("library"), folder, shared)
}

fn unhex(data: &str) -> Vec<u8> {
    let digits: Vec<u8> = data.bytes().filter_map(|b| char::from(b).to_digit(16)).filter_map(|d| u8::try_from(d).ok()).collect();
    digits.as_chunks::<2>().0.iter().map(|&[a, b]| a.wrapping_shl(4) | b).collect()
}

#[expect(clippy::disallowed_methods, reason = "a file of the judged scene")]
fn put(path: &Path, data: &[u8], mtime: u64) -> io::Result<()> {
    fs::write(path, data)?;
    let time = UNIX_EPOCH.checked_add(Duration::from_nanos(mtime)).unwrap_or(SystemTime::UNIX_EPOCH);
    fs::File::options().write(true).open(path)?.set_times(fs::FileTimes::new().set_modified(time))
}

pub(crate) fn call(room: &mut Room, call: Call) -> Said {
    let root = &room.root;
    let at = |path: &str| root.join(path);
    // a fault of laying the scene is told as such, on both sides
    let laid = |done: io::Result<()>| Said::Got(value(done.map_or("not laid", |()| "laid")));
    match call {
        Call::Put { path, data, mtime } => laid(put(&at(&path), &unhex(&data), mtime)),
        Call::Remove { path } => laid(fs::remove_file(at(&path)).or_else(|_folder| fs::remove_dir_all(at(&path)))),
        Call::Link { path, target } => laid(std::os::unix::fs::symlink(at(&target), at(&path))),
        Call::Folder { path } => laid(fs::create_dir_all(at(&path))),
        Call::Remember { name, path } => {
            tiles(root).remember(&name, &at(&path));
            Said::Got(value(()))
        }
        Call::Stamp { path } => Said::Got(value(tiles(root).stamp(&at(&path)).map_or_else(|_why| json!("OSError"), |stamp| json!(stamp)))),
        Call::Catalogue { context } => Said::Got(value(tiles(root).catalogue(&context))),
        Call::Review { now, limit, answers } => {
            let mut left = answers.into_iter();
            let mut asked = Vec::new();
            let mut ask = |body: &str| {
                asked.push(body.to_owned());
                match left.next() {
                    Some((0, why)) => Err(why),
                    Some((status, body)) => Ok((status, body.into_bytes())),
                    None => Err("no answer".to_owned()),
                }
            };
            let done = tiles(root).review(now, limit, &mut ask);
            match done {
                Ok((done, failed)) => Said::Got(value(json!({"done": done, "failed": failed, "asked": asked}))),
                Err(Error::Files(_)) => Said::Got(value(json!({"raised": "OSError", "asked": asked}))),
                Err(error) => Said::Failed(error),
            }
        }
    }
}
