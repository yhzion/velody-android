//! The surface library, `backend/stage/tile_index.py`: only the tiles and their descriptions live here, never the song or the
//! plan. The WebP files are what counts; `index.db` says what each shows.

use crate::{Error, Result, db};
use rusqlite::{Connection, OptionalExtension, Row, params};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use velody_logic::sys;
use velody_logic::tile_index::{self as rules, CHOSEN, Labels, PREFIX, SHOWN_QUALITY, SHOWN_SIDE, Story, WEEK};
use velody_pil::open;
use velody_pil::{Mode as Colours, PilError};

/// Where the resident vision server is asked: straight, without a proxy, redirects or a pool of substitutes.
pub const CLASSIFIER_URL: &str = "http://127.0.0.1:8103/v1/chat/completions";
pub const CLASSIFIER_WAIT: Duration = Duration::from_secs(25);

const SCHEMA: &str = r"CREATE TABLE IF NOT EXISTS tiles (
    name TEXT PRIMARY KEY, source TEXT NOT NULL, modified INTEGER NOT NULL,
    material TEXT NOT NULL DEFAULT '', motif TEXT NOT NULL DEFAULT '', color TEXT NOT NULL DEFAULT '',
    roles TEXT NOT NULL DEFAULT '', classified INTEGER NOT NULL DEFAULT 0, attempted INTEGER NOT NULL DEFAULT 0
)";
const REGISTER: &str = r"INSERT INTO tiles(name, source, modified) VALUES(?, ?, ?)
    ON CONFLICT(name) DO UPDATE SET source=excluded.source, modified=excluded.modified, classified=0, attempted=0
    WHERE tiles.modified != excluded.modified OR tiles.source != excluded.source";

/// Opens the folder of the textures on the shared disk, after making sure that it is the disk (`texture_directory`).
pub type Shared = Box<dyn Fn() -> io::Result<OwnedFd> + Send + Sync>;

/// Sends a body to [`CLASSIFIER_URL`] and gives the status and the body of the answer; it follows no redirect and waits
/// [`CLASSIFIER_WAIT`]. An error is a server that was not reached.
pub type Ask<'a> = &'a mut dyn FnMut(&str) -> std::result::Result<(u16, Vec<u8>), String>;

/// Why the classifier's description of a tile was not taken.
#[derive(Debug)]
pub enum Unclassified {
    /// The server or the picture could not be reached or read: the rest is left for another night.
    Unreached(String),
    /// An answer that is no description: the previous one is kept, and the next tile is asked about.
    Unfit(&'static str),
}

impl fmt::Display for Unclassified {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreached(why) => out.write_str(why),
            Self::Unfit(why) => out.write_str(why),
        }
    }
}

struct Found {
    name: String,
    source: &'static str,
    modified: i64,
}

pub struct Tiles {
    database: PathBuf,
    /// The patterns that come with the app.
    library: PathBuf,
    /// The painted ones.
    tiles: PathBuf,
    /// Set when the painted tiles lie on the shared disk.
    shared: Option<Shared>,
}

fn nanos(seconds: i64, part: i64) -> i64 {
    seconds.saturating_mul(1_000_000_000).saturating_add(part)
}

/// `Path.is_file() and not Path.is_symlink()`, with the time it was last written.
fn own_file(path: &Path) -> Option<fs::Metadata> {
    fs::symlink_metadata(path).ok().filter(fs::Metadata::is_file)
}

/// `folder.glob("{prefix}*.webp")`: the name between, and the path.
fn webps(folder: &Path, prefix: &str) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    entries
        .filter_map(std::result::Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let stem = name.strip_prefix(prefix)?.strip_suffix(".webp")?;
            Some((stem.to_owned(), entry.path()))
        })
        .collect()
}

impl Tiles {
    /// `database`: `index.db`; `library`: the app's `web/tiles`; `tiles`: the folder of the painted ones, and `shared` when
    /// that folder is on the shared disk.
    pub fn new(database: PathBuf, library: PathBuf, tiles: PathBuf, shared: Option<Shared>) -> Self {
        Self { database, library, tiles, shared }
    }

    fn open(&self) -> rusqlite::Result<Connection> {
        let db = db::connect(&self.database)?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute(SCHEMA, [])?;
        Ok(db)
    }

    fn painted(&self, name: &str) -> PathBuf {
        self.tiles.join(format!("{PREFIX}{name}.webp"))
    }

    fn folder(&self) -> io::Result<OwnedFd> {
        match &self.shared {
            Some(open) => open(),
            None => Ok(openat(rustix::fs::CWD, &self.tiles, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())?),
        }
    }

    /// A tile's file: in the folder of the painted ones only a regular file that is no link.
    pub fn opened(&self, path: &Path) -> io::Result<File> {
        if path.parent() != Some(self.tiles.as_path()) {
            let file = File::open(path)?;
            if file.metadata()?.is_dir() {
                return Err(io::ErrorKind::IsADirectory.into());
            }
            return Ok(file);
        }
        let name = path.file_name().ok_or(io::ErrorKind::NotFound)?;
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = File::from(openat(self.folder()?, name, flags, Mode::empty())?);
        if !file.metadata()?.is_file() {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(file)
    }

    /// When the file was last written, in nanoseconds.
    pub fn stamp(&self, path: &Path) -> io::Result<i64> {
        let stat = self.opened(path)?.metadata()?;
        Ok(nanos(stat.mtime(), stat.mtime_nsec()))
    }

    /// The WebP is authoritative. The nightly scan also picks up files published before a crash.
    pub fn remember(&self, name: &str, path: &Path) {
        let written = || -> Result<()> {
            let db = self.open()?;
            db.execute(REGISTER, params![name, "painted", self.stamp(path)?])?;
            Ok(())
        };
        if let Err(why) = written() {
            sys::report(format_args!("tile_index: could not index {name}: {why}"));
        }
    }

    fn bundled(&self) -> io::Result<Vec<Found>> {
        let mut found = Vec::new();
        for (name, path) in webps(&self.library, "") {
            if rules::is_name(&name)
                && let Some(stat) = own_file(&path)
            {
                found.push(Found { name, source: "bundled", modified: nanos(stat.mtime(), stat.mtime_nsec()) });
            }
        }
        Ok(found)
    }

    fn files(&self) -> io::Result<Vec<Found>> {
        let mut found = self.bundled()?;
        if self.shared.is_none() {
            for (name, path) in webps(&self.tiles, PREFIX) {
                if rules::is_name(&name)
                    && let Some(stat) = own_file(&path)
                {
                    found.push(Found { name, source: "painted", modified: nanos(stat.mtime(), stat.mtime_nsec()) });
                }
            }
            return Ok(found);
        }
        let folder = self.folder()?;
        for entry in Dir::read_from(&folder)? {
            let entry = entry?;
            let Ok(key) = entry.file_name().to_str() else { continue };
            let Some(name) = key.strip_prefix(PREFIX).and_then(|rest| rest.strip_suffix(".webp")) else { continue };
            if !rules::is_name(name) {
                continue;
            }
            let stat = statat(&folder, key, AtFlags::SYMLINK_NOFOLLOW)?;
            if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile {
                let modified = nanos(stat.st_mtime, i64::try_from(stat.st_mtime_nsec).unwrap_or(0));
                found.push(Found { name: name.to_owned(), source: "painted", modified });
            }
        }
        Ok(found)
    }

    /// Writes down what is there; without the shared disk, forgets what is gone.
    fn inventory(&self, db: &Connection) -> Result<()> {
        // a name of two sources keeps the place of the first and takes the second's
        let mut files: Vec<Found> = Vec::new();
        let mut places: HashMap<String, usize> = HashMap::new();
        for file in self.files()? {
            match places.get(&file.name).and_then(|&at| files.get_mut(at)) {
                Some(held) => *held = file,
                None => {
                    places.insert(file.name.clone(), files.len());
                    files.push(file);
                }
            }
        }
        let mut transaction = None;
        if !files.is_empty() {
            transaction = Some(db.unchecked_transaction()?);
            register(db, &files)?;
        }
        if self.shared.is_none() {
            let held = db::rows(db, "SELECT name FROM tiles", [], |row| row.get::<_, String>(0))?;
            for name in held.iter().filter(|name| !places.contains_key(*name)) {
                if !self.painted(name).is_file() {
                    if transaction.is_none() {
                        transaction = Some(db.unchecked_transaction()?);
                    }
                    db.execute("DELETE FROM tiles WHERE name=?", [name])?;
                }
            }
        }
        transaction.map_or(Ok(()), |transaction| Ok(transaction.commit()?))
    }

    fn described(&self, context: &str) -> Result<String> {
        let db = self.open()?;
        if db.query_row("SELECT 1 FROM tiles WHERE source='bundled' LIMIT 1", [], |_| Ok(())).optional()?.is_none() {
            if self.shared.is_some() {
                let files = self.bundled()?;
                let transaction = db.unchecked_transaction()?;
                register(&db, &files)?;
                transaction.commit()?;
            } else {
                self.inventory(&db)?;
            }
        }
        const FIELDS: &str = "SELECT name, source, material, motif, color, roles, modified FROM tiles WHERE source=?";
        let story = Story::new(context);
        let entry = |row: &Row<'_>| {
            let [name, material, motif, color, roles] = [0, 2, 3, 4, 5].map(|at| row.get::<_, String>(at));
            let (name, material, motif, color, roles) = (name?, material?, motif?, color?, roles?);
            let meets = story.meets(&name, &material, &motif, &color, &roles);
            let told = rules::told(&name, &material, &motif, &color, &roles);
            Ok(((meets, row.get::<_, i64>(6)?, name), told))
        };
        let mut chosen = db::rows(&db, &format!("{FIELDS} ORDER BY name"), ["bundled"], entry)?;
        let mut painted = db::rows(&db, FIELDS, ["painted"], entry)?;
        painted.sort_by(|a, b| Reverse(&a.0).cmp(&Reverse(&b.0)));
        chosen.extend(painted.into_iter().take(CHOSEN));
        Ok(chosen.into_iter().map(|(_, told)| told).collect::<Vec<_>>().join("; "))
    }

    /// The writer sees every built-in and the painted patterns closest to this story, not an ever growing prompt.
    pub fn catalogue(&self, context: &str) -> String {
        match self.described(context) {
            Ok(told) => told,
            Err(why) => {
                sys::report(format_args!("tile_index: no texture index: {why}"));
                let mut names: Vec<String> = webps(&self.library, "").into_iter().map(|(name, _)| name).collect();
                names.sort_unstable();
                names.join(", ")
            }
        }
    }

    /// The labels of the tile in that file.
    pub fn classify(&self, path: &Path, ask: Ask<'_>) -> std::result::Result<Labels, Unclassified> {
        let unreadable = |why: &dyn fmt::Display| Unclassified::Unreached(why.to_string());
        let mut webp = Vec::new();
        self.opened(path).and_then(|mut file| file.read_to_end(&mut webp)).map_err(|why| unreadable(&why))?;
        let small = || -> std::result::Result<Vec<u8>, PilError> {
            let picture = open::open(&webp)?;
            let picture = if picture.has_transparency() { picture.into_rgba() } else { picture.into_rgb() }?;
            let picture = velody_pil::thumbnail(&picture, (SHOWN_SIDE, SHOWN_SIDE), "BICUBIC", Some(2.0))?;
            velody_pil::encode::encode_jpeg(&velody_pil::convert::convert(&picture, Colours::RGB)?, SHOWN_QUALITY)
        };
        let jpeg = small().map_err(|why| unreadable(&why))?;
        let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
        let body = rules::request(stem, &jpeg).map_err(|why| Unclassified::Unfit(why.0))?;
        let (status, answer) = ask(&body).map_err(Unclassified::Unreached)?;
        if status != 200 {
            return Err(Unclassified::Unreached(format!("local classifier HTTP {status}")));
        }
        rules::labels(&answer).map_err(|why| Unclassified::Unfit(why.0))
    }

    /// Looks at tiles that have no description or an old one, one image at a time, without keeping a transaction open across
    /// inference; failed attempts queue behind untried ones. How many were described and how many failed.
    pub fn review(&self, now: i64, limit: i64, ask: Ask<'_>) -> Result<(u64, u64)> {
        let (mut done, mut failed) = (0_u64, 0_u64);
        let db = self.open()?;
        match self.inventory(&db) {
            Ok(()) => {}
            Err(Error::Files(why)) if self.shared.is_some() => {
                sys::report(format_args!("tile_index: skipping texture review: {why}"));
                return Ok((0, 0));
            }
            Err(error) => return Err(error),
        }
        let due = db::rows(
            &db,
            "SELECT name, source, modified FROM tiles WHERE classified < ? AND attempted < ?
                            ORDER BY attempted, classified, name LIMIT ?",
            params![now.saturating_sub(WEEK), now.saturating_sub(3600), limit],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?)),
        )?;
        for (name, source, modified) in due {
            let path = if source == "painted" { self.painted(&name) } else { self.library.join(format!("{name}.webp")) };
            if self.stamp(&path).ok() != Some(modified) {
                continue;
            }
            let taken = db.execute(
                "UPDATE tiles SET attempted=? WHERE name=? AND modified=? AND attempted < ?",
                params![now, name, modified, now.saturating_sub(3600)],
            )?;
            if taken == 0 {
                continue;
            }
            let labels = match self.classify(&path, ask) {
                Ok(labels) => labels,
                Err(why) => {
                    failed = failed.saturating_add(1);
                    sys::report(format_args!("tile_index: kept the previous classification of {name}: {why}"));
                    match why {
                        Unclassified::Unreached(_) => break,
                        Unclassified::Unfit(_) => continue,
                    }
                }
            };
            if self.stamp(&path).ok() == Some(modified) {
                let written = db.execute(
                    "UPDATE tiles SET material=?, motif=?, color=?, roles=?, classified=?
                                          WHERE name=? AND modified=?",
                    params![labels.material, labels.motif, labels.color, labels.roles, now, name, modified],
                )?;
                done = done.saturating_add(u64::try_from(written).unwrap_or(0));
            }
        }
        Ok((done, failed))
    }
}

fn register(db: &Connection, files: &[Found]) -> rusqlite::Result<()> {
    let mut statement = db.prepare(REGISTER)?;
    for file in files {
        statement.execute(params![file.name, file.source, file.modified])?;
    }
    Ok(())
}
