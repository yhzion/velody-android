use crate::painter::{self, Painting, Places, Studio};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::rc::Rc;
use tokio::task::LocalSet;
use velody_logic::sys;

pub(crate) struct Drawings {
    tasks: LocalSet,
    studio: Studio,
    seen: HashMap<String, Painting>,
}

impl Drawings {
    pub(crate) fn new() -> io::Result<Self> {
        let home = sys::home_dir();
        let share = home.join(".local/share/velody");
        let data = share.join("stage");
        let materials = data.join("materials");
        std::fs::create_dir_all(&materials)?;
        let places = Places {
            painter: "http://127.0.0.1:8188".into(),
            vectors: "http://127.0.0.1:8192".into(),
            flito: None,
            solids: "http://127.0.0.1:8189".into(),
            materials,
            painted: share.join("images"),
            input: home.join("llms/comfyui/input"),
            artwork: data.join("heard"),
            house: share.join("solids"),
            tiles: data.join("tiles"),
            nas: None,
            library: home.join("library"),
            surveyor: Vec::new(),
            patience: painter::Patience::default(),
            stamp: painter::stamp,
        };
        let studio = Studio { places: Rc::new(places), jobs: painter::Jobs::default(), process: painter::Process::default() };
        Ok(Self { tasks: LocalSet::new(), studio, seen: HashMap::new() })
    }

    pub(crate) async fn call(&mut self, name: &str, args: &[Value]) -> Value {
        let first = args.first().and_then(Value::as_str).unwrap_or_default();
        let studio = &self.studio;
        let answer = self
            .tasks
            .run_until(async {
                match name {
                    "v.trace" => {
                        let parts: Vec<String> = serde_json::from_value(args.get(1)?.clone()).ok()?;
                        Some(studio.trace(first, &parts).await.map(Value::from))
                    }
                    "v.drawings" => {
                        let cue = studio.order_drawings(first);
                        self.seen.extend(studio.jobs.borrow().clone());
                        Some(cue.map(Value::from))
                    }
                    "v.job" => Some(Ok(json!(studio.job(Path::new(first)).is_some()))),
                    "p.wait" => {
                        let Some(job) = self.seen.get_mut(first) else { return Some(Ok(json!("none"))) };
                        let wait = painter::span(args.get(1)?.as_f64()?);
                        match tokio::time::timeout(wait, job.wait_for(Option::is_some)).await {
                            Ok(Ok(outcome)) if matches!(&*outcome, Some(Ok(()))) => Some(Ok(json!("made"))),
                            Ok(_) => None,
                            Err(_) => Some(Ok(json!("waiting"))),
                        }
                    }
                    "w.full" => {
                        let path = sys::home_dir().join(first);
                        if path.parent() != Some(studio.places.materials.as_path()) || !path.extension().is_some_and(|ext| ext == "part") {
                            return None;
                        }
                        std::os::unix::fs::symlink("/dev/full", &path).ok()?;
                        Some(Ok(Value::Null))
                    }
                    _ => None,
                }
            })
            .await;
        match answer {
            Some(Ok(row)) => json!({"got": row}),
            Some(Err(why)) => json!({"raises": why.to_string()}),
            None => json!({"not_asked": name}),
        }
    }
}
