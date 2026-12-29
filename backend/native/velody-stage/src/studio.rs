//! S14, what the stage is to the painter (`painter::studio`): where things are by its configuration, its shared jobs and
//! the slice's own state. Apart from `painter.rs`, which the world door includes without the stage.

use crate::painter::{self, Darkroom, Look, Patience, Places, Staged, Studio, Thing, Tile};
use crate::state::Stage;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use velody_pil::{PilError, darkroom};
use velody_store::mount::Nas;

/// The darkroom of the stage: `velody-pil`.
struct Pil;

fn told<T>(done: Result<T, PilError>) -> Result<T, String> {
    done.map_err(|why| why.to_string())
}

impl Darkroom for Pil {
    fn size(&self, picture: &Path) -> Result<(u32, u32), String> {
        told(darkroom::size(picture))
    }

    fn finish(&self, raw: &Path, look: Look) -> Result<Vec<u8>, String> {
        let look = match look {
            Look::Picture => darkroom::Look::Picture,
            Look::Cut => darkroom::Look::Cut,
            Look::Endless => darkroom::Look::Endless,
            Look::Tile { brushed } => darkroom::Look::Tile { brushed },
        };
        told(darkroom::finish(raw, look))
    }

    fn cut_already(&self, photo: &Path) -> Result<bool, String> {
        told(darkroom::cut_already(photo))
    }

    fn trim(&self, raw: &Path) -> Result<Option<Vec<u8>>, String> {
        told(darkroom::trim(raw))
    }

    fn glimpse(&self, photo: &Path) -> Result<Vec<u8>, String> {
        told(darkroom::glimpse(photo))
    }

    fn thing(&self, photo: &Path) -> Result<Thing, String> {
        Ok(match told(darkroom::thing(photo))? {
            darkroom::Thing::Ready(png) => Thing::Ready(png),
            darkroom::Thing::Whole(png) => Thing::Whole(png),
        })
    }

    fn lifted_thing(&self, raw: &Path) -> Result<Vec<u8>, String> {
        told(darkroom::lifted_thing(raw))
    }

    fn check_tile(&self, tile: &[u8]) -> Result<(), String> {
        told(darkroom::check_tile(tile))
    }

    fn map(&self, tiles: Vec<Tile>) -> Result<Vec<u8>, String> {
        told(darkroom::map(tiles.iter().map(|tile| (tile.at, tile.picture.as_slice()))))
    }
}

impl Staged for Stage {
    fn studio(&self) -> Studio {
        let config = &self.config;
        let places = self.painter.places(|| Places {
            painter: config.painter_url.clone(),
            vectors: config.vectors_url.clone(),
            solids: config.solids_url.clone(),
            materials: config.materials.clone(),
            painted: config.share.join("images"),
            input: config.comfy.join("input"),
            artwork: config.data.join("heard"),
            house: config.share.join("solids"),
            tiles: config.tiles.clone(),
            nas: config.nas.as_ref().map(|mount| Nas {
                point: mount.point.clone(),
                source: mount.source.clone(),
                table: PathBuf::from("/proc/self/mountinfo"),
            }),
            library: config.web.join("tiles"),
            surveyor: vec![config.comfy.join(".venv/bin/python").into(), config.scripts.join("depth.py").into()],
            patience: Patience::default(),
            stamp: painter::stamp,
        });
        self.painter.bring(|| Arc::new(Pil));
        Studio { places, jobs: Rc::clone(&self.painting), process: self.painter.clone() }
    }
}
