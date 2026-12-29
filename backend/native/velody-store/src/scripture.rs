//! The words of a passage, from a file and never from a model (`backend/scripture.py`): the 개역한글판 of 1961, which
//! `tools/senses/bible.py` puts there. What names a passage is `velody_logic::scripture`.

use std::path::PathBuf;
use std::sync::OnceLock;
use velody_logic::scripture::Bible;
use velody_logic::sys;

pub struct Scripture {
    path: PathBuf,
    read: OnceLock<Bible>,
}

impl Scripture {
    pub fn new(path: PathBuf) -> Self {
        Self { path, read: OnceLock::new() }
    }

    pub fn from_env() -> Self {
        Self::new(
            sys::env_var("VELODY_BIBLE").map_or_else(|_unset| sys::home_dir().join(".local/share/velody/bible-krv.json"), PathBuf::from),
        )
    }

    /// "43:3" -> its verses, read once. Empty when the file is not there: then no passage is shown, and nothing is made up.
    pub fn bible(&self) -> &Bible {
        self.read.get_or_init(|| {
            let read = std::fs::read_to_string(&self.path)
                .map_err(|why| why.to_string())
                .and_then(|written| serde_json::from_str(&written).map_err(|why| why.to_string()));
            read.unwrap_or_else(|why| {
                tracing::warn!(target: "velody.scripture", "no Bible at {}: {why}", self.path.display());
                Bible::new()
            })
        })
    }
}
