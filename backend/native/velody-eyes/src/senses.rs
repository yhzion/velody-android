//! Local `/sound` and `/mean` with the original models resident in one worker.

mod http;
mod mean;
mod sound;
mod torch;

use crate::local;
use std::path::{Path, PathBuf};
use tokenizers::Tokenizer;
use velody_logic::sys;

const SOUNDS: [&str; 9] = ["speech", "singing", "music", "hymn", "sermon", "meeting", "chat", "crowd", "car"];

#[derive(Debug)]
enum Error {
    Bad(String),
    Model,
    NoMemory,
}

trait Models: Send + 'static {
    fn sound(&mut self, pcm: &[u8]) -> Result<[f64; 9], Error>;
    fn mean(&mut self, texts: &[String], question: bool) -> Result<Vec<f32>, Error>;
}

struct Senses {
    graphs: torch::Graphs,
    tokenizer: Tokenizer,
}

impl Models for Senses {
    fn sound(&mut self, pcm: &[u8]) -> Result<[f64; 9], Error> {
        sound::sound(&mut self.graphs, pcm)
    }

    fn mean(&mut self, texts: &[String], question: bool) -> Result<Vec<f32>, Error> {
        mean::mean(&mut self.graphs, &self.tokenizer, texts, question)
    }
}

fn load(folder: &Path) -> Result<Senses, String> {
    let tokenizer = Tokenizer::from_file(folder.join("tokenizer.json")).map_err(|why| why.to_string())?;
    let graphs = torch::Graphs::load(folder)?;
    Ok(Senses { graphs, tokenizer })
}

pub(super) fn serve() -> Result<(), String> {
    let port = local::port("VELODY_SENSES_PORT", 8131)?;
    let folder =
        std::env::var_os("VELODY_SENSES_DIR").map_or_else(|| sys::home_dir().join(".local/share/velody/senses/native"), PathBuf::from);
    let devices = sys::env_var("VELODY_SENSES_DEVICE").unwrap_or_else(|_unset| "cuda:0,cpu".to_owned());
    local::run(vec![http::Both(local::somewhere("senses", &folder, &devices, load)?)], port)
}
