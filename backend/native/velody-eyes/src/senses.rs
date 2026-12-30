//! Local `/sound` and `/mean` with the original models resident in one worker.

mod http;
mod mean;
mod sound;
mod torch;

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Instant;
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

/// The models on one device. What was traced for a card lies in the folder of its name, what was for the processor beside it.
fn load(folder: &Path, device: &str) -> Result<Senses, String> {
    let folder = match device {
        "cpu" => folder.to_owned(),
        card if card.strip_prefix("cuda:").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) => folder.join(card),
        other => return Err(format!("no such device: {other:?}")),
    };
    let tokenizer = Tokenizer::from_file(folder.join("tokenizer.json")).map_err(|why| why.to_string())?;
    let graphs = torch::Graphs::load(&folder)?;
    Ok(Senses { graphs, tokenizer })
}

/// On the first of the devices that has room.
fn somewhere(folder: &Path, devices: &str) -> Result<Senses, String> {
    let began = Instant::now();
    let mut rest = devices.split(',').peekable();
    loop {
        let device = rest.next().unwrap_or_default();
        match load(folder, device) {
            Err(why) if rest.peek().is_some() => {
                sys::report(format_args!("senses: not on {device}: {}", why.chars().take(160).collect::<String>()));
            }
            Ok(senses) => {
                sys::report(format_args!("senses: ready on {device} after {:.0} s", began.elapsed().as_secs_f64()));
                return Ok(senses);
            }
            why => return why,
        }
    }
}

pub(super) fn serve() -> Result<(), String> {
    let port: u16 = sys::env_var("VELODY_SENSES_PORT")
        .unwrap_or_else(|_unset| "8131".to_owned())
        .parse()
        .map_err(|why| format!("invalid senses port: {why}"))?;
    let folder =
        std::env::var_os("VELODY_SENSES_DIR").map_or_else(|| sys::home_dir().join(".local/share/velody/senses/native"), PathBuf::from);
    let devices = sys::env_var("VELODY_SENSES_DEVICE").unwrap_or_else(|_unset| "cuda:0,cpu".to_owned());
    let models = somewhere(&folder, &devices)?;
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
    fn the_last_device_says_why_and_no_name_leaves_the_folder() {
        for devices in ["", "not-a-cpu", "cpu,cuda:../x", "cuda:0,cuda:", "cpu,cuda"] {
            assert!(matches!(somewhere(Path::new("/missing"), devices), Err(why) if why.contains("no such device")), "{devices}");
        }
        assert!(matches!(somewhere(Path::new("/missing"), "cuda:0,cpu"), Err(why) if !why.contains("no such device")));
    }
}
