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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;
    use tokio::task::LocalSet;
    use velody_logic::sys;
    use velody_serve::Clock;

    const DEPTH: &str = r#"import json, os, pathlib, sys
for row in sys.stdin:
    source, target = map(pathlib.Path, json.loads(row))
    assert os.environ['HF_HUB_OFFLINE'] == '1' and os.environ['CUDA_VISIBLE_DEVICES'] == ''
    assert target == source.with_suffix('.depth.webp')
    with (source.parent / 'requests').open('a') as log:
        print(os.getpid(), source.name, file=log)
    if source.read_bytes() == b'refuse':
        print('bad image', flush=True)
    else:
        target.write_bytes(b'measured')
        print(flush=True)
"#;

    #[tokio::test]
    async fn a_failed_depth_map_can_be_asked_for_again() -> Result<(), Box<dyn std::error::Error>> {
        let room = tempfile::tempdir()?;
        let root = room.path();
        let mut config = crate::Config::at(root)?;
        config.scripts = root.into();
        config.materials = root.into();
        let bin = config.comfy.join(".venv/bin");
        fs::create_dir_all(&bin)?;
        std::os::unix::fs::symlink("/usr/bin/python3", bin.join("python"))?;
        sys::replace_file(&root.join("depth.py"), 0o600, DEPTH.as_bytes())?;
        let source = root.join("pic-forest.webp");
        let depth = root.join("pic-forest.depth.webp");
        let stage = Stage::new(Arc::new(config), Clock::system());
        let studio = stage.studio();
        assert!(studio.job(&depth).is_none());
        let local = LocalSet::new();
        let survey = async {
            sys::replace_file(&source, 0o600, b"refuse")?;
            let mut first = studio.job(&depth).ok_or("no survey")?;
            assert!(first.same_channel(&studio.job(&depth).ok_or("survey went away")?));
            assert!(matches!(&*first.wait_for(Option::is_some).await?, Some(Err(_))));
            assert!(!depth.exists());
            sys::replace_file(&source, 0o600, b"picture")?;
            let mut retry = studio.job(&depth).ok_or("no retry")?;
            assert!(!first.same_channel(&retry));
            assert!(matches!(&*retry.wait_for(Option::is_some).await?, Some(Ok(()))));
            assert_eq!(fs::read(&depth)?, b"measured");
            assert!(retry.same_channel(&studio.job(&depth).ok_or("lost map")?));
            Ok::<(), Box<dyn std::error::Error>>(())
        };
        tokio::time::timeout(Duration::from_secs(6), local.run_until(survey)).await??;
        let log = fs::read_to_string(root.join("requests"))?;
        let pid: u32 = log.split_whitespace().next().ok_or("no depth pid")?.parse()?;
        assert_eq!(log, format!("{pid} pic-forest.webp\n").repeat(2));
        drop(studio);
        drop(stage);
        drop(local);
        let proc = PathBuf::from(format!("/proc/{pid}"));
        tokio::time::timeout(Duration::from_secs(3), async {
            while proc.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        Ok(())
    }
}
