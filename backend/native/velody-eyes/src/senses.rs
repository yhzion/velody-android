//! Local `/sound` and `/mean` with the original CPU models resident in one worker.

mod http;
mod mean;
mod sound;
mod torch;

use std::net::Ipv4Addr;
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

fn load(folder: &Path, devices: &str) -> Result<Senses, String> {
    if !devices.split(',').any(|name| name.trim() == "cpu") {
        return Err("the native senses require cpu in VELODY_SENSES_DEVICE".to_owned());
    }
    let tokenizer = Tokenizer::from_file(folder.join("tokenizer.json")).map_err(|why| why.to_string())?;
    let graphs = torch::Graphs::load(folder)?;
    Ok(Senses { graphs, tokenizer })
}

pub(super) fn serve() -> Result<(), String> {
    let port: u16 = sys::env_var("VELODY_SENSES_PORT")
        .unwrap_or_else(|_unset| "8131".to_owned())
        .parse()
        .map_err(|why| format!("invalid senses port: {why}"))?;
    let folder =
        std::env::var_os("VELODY_SENSES_DIR").map_or_else(|| sys::home_dir().join(".local/share/velody/senses/native"), PathBuf::from);
    let devices = sys::env_var("VELODY_SENSES_DEVICE").unwrap_or_else(|_unset| "cpu".to_owned());
    let models = load(&folder, &devices)?;
    let executor = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|why| why.to_string())?;
    executor.block_on(async {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).map_err(|why| why.to_string())?;
        let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).map_err(|why| why.to_string())?;
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await.map_err(|why| why.to_string())?;
        http::serve(models, listener, async move {
            tokio::select! {
                _signal = term.recv() => (),
                _signal = interrupt.recv() => (),
            }
        })
        .await
        .map_err(|why| why.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_only_request_must_not_start_the_cpu_worker() {
        for devices in ["cuda:1", "cuda:0,cuda:1", "", "not-a-cpu"] {
            assert!(matches!(load(Path::new("/missing"), devices), Err(why) if why.contains("require cpu")));
        }
    }
}
