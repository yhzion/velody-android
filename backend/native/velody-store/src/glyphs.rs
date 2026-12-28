//! Letters as shapes, `backend/stage/glyphs.py` and what `type_direction.py` asks of it: the outlines of the stage's own
//! typefaces, cut into the parts a syllable is built of, and kept in `glyphs.db` once they are cut. All typefaces of the stage are
//! under the SIL Open Font License, which allows their outlines to be used in any work.

mod font;
mod woff2;

use crate::{Error, db};
pub use font::Broken;
use font::Font;
use rusqlite::{Connection, params, params_from_iter};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use velody_logic::glyphs::{self as shapes, CssError, Faces, MAKE, NothingLeft, Shape};
use velody_logic::py::text;
use velody_logic::type_direction::{self, TypeError};

/// Noto too, for the Japanese and Chinese letters that the Korean cut of it leaves out.
pub const SPARE: &str = "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc";
/// So many typefaces that have been read stay at hand.
const KEPT_FONTS: usize = 160;

/// Why letters could not be had, by the class Python raises.
#[derive(Debug)]
pub enum Failed {
    Store(Error),
    Typeface(Broken),
    /// A face of `fonts.css` without a file.
    Css,
    /// A cut that leaves no stroke of a syllable.
    NothingLeft,
    Cue(TypeError),
}

impl Failed {
    pub fn as_python(&self) -> (&'static str, String) {
        match self {
            Self::Store(error) => error.as_python(),
            Self::Typeface(broken) => ("TTLibError", broken.0.to_owned()),
            Self::Css => ("TypeError", "'NoneType' object is not subscriptable".to_owned()),
            Self::NothingLeft => ("ValueError", "min() iterable argument is empty".to_owned()),
            Self::Cue(error) => (error.py_exception(), "a cue that cannot be read".to_owned()),
        }
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (class, words) = self.as_python();
        write!(out, "{class}: {words}")
    }
}

impl std::error::Error for Failed {}

macro_rules! from {
    ($($variant:ident($of:ty)),*) => {$(
        impl From<$of> for Failed {
            fn from(error: $of) -> Self {
                Self::$variant(error.into())
            }
        }
    )*};
}
from!(Store(Error), Store(rusqlite::Error), Store(io::Error), Store(serde_json::Error), Typeface(Broken), Cue(TypeError));

impl From<NothingLeft> for Failed {
    fn from(_: NothingLeft) -> Self {
        Self::NothingLeft
    }
}

type Result<T, E = Failed> = std::result::Result<T, E>;

#[derive(Default)]
struct Read {
    /// `fonts.css` as it was when it had that time.
    faces: Option<((i64, i64), Arc<Faces>)>,
    /// The latest used last.
    fonts: Vec<(String, Arc<Font>)>,
    spare: Option<Arc<Font>>,
}

pub struct Glyphs {
    /// The folder of `fonts.css` and the files it names.
    fonts: PathBuf,
    spare: PathBuf,
    kept: PathBuf,
    /// What has been read of the typefaces: a font that is being read is no thing for two threads.
    read: Mutex<Read>,
}

impl Glyphs {
    /// `fonts`: the folder of the stage's typefaces; `spare`: see [`SPARE`]; `kept`: `glyphs.db`.
    pub fn new(fonts: PathBuf, spare: PathBuf, kept: PathBuf) -> Self {
        Self { fonts, spare, kept, read: Mutex::default() }
    }

    fn faces(&self, read: &mut Read) -> Result<Arc<Faces>> {
        let css = self.fonts.join("fonts.css");
        let stat = match fs::metadata(&css) {
            Ok(stat) => stat,
            // no typefaces here: the words are text
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Arc::default()),
            Err(error) => return Err(error.into()),
        };
        let changed = (stat.mtime(), stat.mtime_nsec());
        if let Some((at, faces)) = &read.faces
            && *at == changed
        {
            return Ok(Arc::clone(faces));
        }
        let written = String::from_utf8(fs::read(&css)?).map_err(|_wrong| Broken("fonts.css is no UTF-8"))?;
        let faces = Arc::new(shapes::faces(&written).map_err(|error| match error {
            CssError::NoFile => Failed::Css,
            CssError::Pattern(error) => Failed::Store(Error::Pattern(error)),
        })?);
        read.faces = Some((changed, Arc::clone(&faces)));
        Ok(faces)
    }

    fn font(&self, read: &mut Read, file: &str) -> Result<Arc<Font>> {
        let kept = match read.fonts.iter().position(|(name, _)| name == file) {
            Some(at) => read.fonts.remove(at),
            None => (file.to_owned(), Arc::new(Font::open(fs::read(self.fonts.join(file))?)?)),
        };
        let font = Arc::clone(&kept.1);
        read.fonts.push(kept);
        if read.fonts.len() > KEPT_FONTS {
            read.fonts.remove(0);
        }
        Ok(font)
    }

    /// The weight nearest to it that the typeface has.
    pub fn weight_of(&self, family: &str, wanted: i64) -> Result<i64> {
        let faces = self.faces(&mut self.read.lock().unwrap_or_else(PoisonError::into_inner))?;
        Ok(faces.iter().find(|(name, _)| name == family).map_or(400, |(_, files)| shapes::weight_of(files, wanted)))
    }

    /// A letter as shapes, or `None` where the typeface does not have it.
    #[expect(clippy::significant_drop_tightening, reason = "held for the whole letter, as Python's lock is")]
    pub fn draw(&self, family: &str, weight: i64, code: char) -> Result<Option<Shape>> {
        // a poisoned cache still holds whole typefaces: each is put in only when it has been read
        let mut read = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        let faces = self.faces(&mut read)?;
        let files = faces.iter().find(|(name, _)| name == family).map(|(_, files)| files.as_slice());
        let shape = |font: &Font, gid: u32, weight: Option<i64>| -> Result<Shape> {
            let (advance, strokes) = font.draw(gid, weight)?;
            let k = 1000.0 / font.units();
            Ok(shapes::shape(code, advance * k, shapes::flat(&strokes, k))?)
        };
        for face in files.unwrap_or_default().iter().filter(|face| face.holds(weight, code)) {
            let font = self.font(&mut read, &face.file)?;
            if let Some(gid) = font.gid(code)? {
                return shape(&font, gid, Some(weight)).map(Some);
            }
        }
        if family.starts_with("Noto") && self.spare.is_file() {
            let spare = match &read.spare {
                Some(spare) => Arc::clone(spare),
                None => {
                    let spare = Arc::new(Font::open(fs::read(&self.spare)?)?);
                    read.spare = Some(Arc::clone(&spare));
                    spare
                }
            };
            if let Some(gid) = spare.gid(code)? {
                return shape(&spare, gid, None).map(Some);
            }
        }
        Ok(None)
    }

    fn open(&self) -> rusqlite::Result<Connection> {
        let db = db::connect(&self.kept)?;
        db.execute(
            "CREATE TABLE IF NOT EXISTS glyphs (font TEXT, char TEXT, made INTEGER, shape TEXT, PRIMARY KEY (font, char, made))",
            [],
        )?;
        Ok(db)
    }

    /// All letters of a text as shapes, `{"font": name, "glyphs": {letter: shape}}`. `None` when one of them cannot be drawn in
    /// this typeface: a word half in another one is no word.
    pub fn letters(&self, family: &str, weight: i64, written: &str) -> Result<Option<Value>> {
        let weight = self.weight_of(family, weight)?;
        let font = format!("{family}|{weight}");
        let composed = text::normalize("NFC", written).map_err(|_unknown| Broken("no such form"))?;
        let chars: BTreeSet<char> = composed.chars().filter(|&c| !text::is_space(c)).collect();
        let db = self.open()?;
        let marks = vec!["?"; chars.len()].join(",");
        let sql = format!("SELECT char, shape FROM glyphs WHERE font = ? AND made = ? AND char IN ({marks})");
        let asked: Vec<rusqlite::types::Value> =
            [font.clone().into(), MAKE.into()].into_iter().chain(chars.iter().map(|c| c.to_string().into())).collect();
        let held = db::rows(&db, &sql, params_from_iter(asked), |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        let mut glyphs = Map::new();
        for (c, shape) in held {
            glyphs.insert(c, serde_json::from_str(&shape)?);
        }
        let mut fresh = Vec::new();
        for c in chars {
            let name = c.to_string();
            if glyphs.contains_key(&name) {
                continue;
            }
            let Some(shape) = self.draw(family, weight, c)? else { return Ok(None) };
            fresh.push((name.clone(), serde_json::to_string(&shape)?));
            glyphs.insert(name, serde_json::to_value(shape)?);
        }
        if !fresh.is_empty() {
            let transaction = db.unchecked_transaction()?;
            for (c, shape) in fresh {
                transaction.execute("INSERT OR REPLACE INTO glyphs VALUES (?, ?, ?, ?)", params![font, c, MAKE, shape])?;
            }
            transaction.commit()?;
        }
        Ok(Some(json!({"font": font, "glyphs": glyphs})))
    }

    /// The cue with a typeface that can draw all of it, and those outlines; `None` when no typeface can.
    pub fn outlines(&self, cue: String) -> Result<(String, Option<Value>)> {
        let asked = type_direction::lettering(&cue)?;
        for (family, weight) in asked.families() {
            if let Some(found) = self.letters(family, weight, &asked.words)? {
                let name = found.get("font").and_then(Value::as_str).unwrap_or_default();
                return Ok((type_direction::set_in(&cue, name)?, Some(found)));
            }
        }
        Ok((cue, None))
    }

    /// A cue as the page can use it, and the message with the shapes of its letters that has to go before it.
    pub fn ready(&self, cue: &str) -> Result<(String, Option<Value>)> {
        if !type_direction::wants_shapes(cue)? {
            return Ok((cue.to_owned(), None));
        }
        let (cue, shapes) = self.outlines(type_direction::typed(cue)?)?;
        Ok(match shapes {
            Some(shapes) => {
                let message = json!({"type": "data", "key": type_direction::shapes_key(&cue)?, "value": shapes});
                (cue, Some(message))
            }
            None => (type_direction::as_text(&cue)?, None),
        })
    }
}
