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
            flito: config.flito_url.clone(),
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
            surveyor: match &config.native_depth {
                Some(eyes) => vec![eyes.into(), "depth".into()],
                None => vec![config.comfy.join(".venv/bin/python").into(), config.scripts.join("depth.py").into()],
            },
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

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    // Neither stand-in needs a model or a Python installation. Check the full JSON path pairs back in Rust.
    const DEPTH: &[u8] = br#"#!/bin/sh
set -eu
[ "$HF_HUB_OFFLINE" = 1 ]
[ -z "$CUDA_VISIBLE_DEVICES" ]
case "${0##*/}" in
    velody-eyes) [ "$#" -eq 1 ]; [ "$1" = depth ]; worker=native ;;
    depth.py) [ "$#" -eq 0 ]; worker=python ;;
    *) exit 2 ;;
esac
cd "${0%/*}"
printf '%s\n' "$$" >> starts
while IFS= read -r row; do
    printf '%s\n' "$row" >> requests
    case "$row" in
        *pic-forest.webp*) pic=pic-forest ;;
        *pic-lake.webp*) pic=pic-lake ;;
        *) exit 2 ;;
    esac
    IFS= read -r data < "$pic.webp"
    if [ "$data" = refuse ]; then
        printf '%s' "$worker" > refused
        printf '%s bad image\n' "$worker"
    else
        printf '%s %s' "$worker" "$data" > "$pic.depth.webp"
        printf '\n'
    fi
done
"#;

    fn depth_config(root: &Path) -> TestResult<crate::Config> {
        let mut config = crate::Config::at(root)?;
        config.native_palate = None;
        config.scripts = root.into();
        config.materials = root.into();
        let bin = config.comfy.join(".venv/bin");
        fs::create_dir_all(&bin)?;
        // Leave a working incumbent in place even when native is selected. Mark invocation before reading any request.
        sys::replace_file(&bin.join("python"), 0o700, b"#!/bin/sh\n: > \"$0.called\"\nexec /bin/sh \"$@\"\n")?;
        sys::replace_file(&root.join("depth.py"), 0o600, DEPTH)?;
        Ok(config)
    }

    #[tokio::test]
    async fn a_failed_depth_map_can_be_asked_for_again() -> TestResult {
        let room = tempfile::tempdir()?;
        let mut config = depth_config(room.path())?;
        config.native_palate = Some(room.path().join("velody-eyes"));
        config.native_depth = None;
        survey_maps(room.path(), config, "python").await
    }

    #[tokio::test]
    async fn native_depth_stays_resident_across_rejection_retry_and_another_picture() -> TestResult {
        let room = tempfile::tempdir()?;
        let mut config = depth_config(room.path())?;
        let eyes = room.path().join("velody-eyes");
        sys::replace_file(&eyes, 0o700, DEPTH)?;
        config.native_depth = Some(eyes);
        survey_maps(room.path(), config, "native").await
    }

    async fn survey_maps(root: &Path, config: crate::Config, worker: &str) -> TestResult {
        let source = root.join("pic-forest.webp");
        let depth = root.join("pic-forest.depth.webp");
        let lake = root.join("pic-lake.webp");
        let lake_depth = root.join("pic-lake.depth.webp");
        let called = config.comfy.join(".venv/bin/python.called");
        let stage = Stage::new(Arc::new(config), Clock::system());
        let studio = stage.studio();
        assert!(studio.job(&depth).is_none());
        assert!(!root.join("starts").exists());
        let local = LocalSet::new();
        let survey = async {
            sys::replace_file(&source, 0o600, b"refuse\n")?;
            let mut first = studio.job(&depth).ok_or("no survey")?;
            assert!(first.same_channel(&studio.job(&depth).ok_or("survey went away")?));
            assert!(matches!(&*first.wait_for(Option::is_some).await?, Some(Err(_))));
            assert_eq!(fs::read_to_string(root.join("refused"))?, worker);
            assert!(!depth.exists());
            sys::replace_file(&source, 0o600, b"picture\n")?;
            let mut retry = studio.job(&depth).ok_or("no retry")?;
            assert!(!first.same_channel(&retry));
            assert!(matches!(&*retry.wait_for(Option::is_some).await?, Some(Ok(()))));
            assert_eq!(fs::read_to_string(&depth)?, format!("{worker} picture"));
            assert!(retry.same_channel(&studio.job(&depth).ok_or("lost map")?));
            sys::replace_file(&lake, 0o600, b"water\n")?;
            let mut second = studio.job(&lake_depth).ok_or("no second survey")?;
            assert!(matches!(&*second.wait_for(Option::is_some).await?, Some(Ok(()))));
            assert_eq!(fs::read_to_string(&lake_depth)?, format!("{worker} water"));
            Ok::<(), Box<dyn std::error::Error>>(())
        };
        tokio::time::timeout(Duration::from_secs(6), local.run_until(survey)).await??;
        assert_eq!(called.exists(), worker == "python");
        let log = fs::read_to_string(root.join("requests"))?;
        let mut requests = log.lines().map(serde_json::from_str::<[PathBuf; 2]>);
        for pair in [[&source, &depth], [&source, &depth], [&lake, &lake_depth]] {
            let request = requests.next().ok_or("missing depth request")??;
            assert_eq!(request.each_ref(), pair);
        }
        assert!(requests.next().is_none());
        let starts = fs::read_to_string(root.join("starts"))?;
        let pid: u32 = starts.lines().next().ok_or("no depth pid")?.parse()?;
        assert_eq!(starts, format!("{pid}\n"));
        let proc = PathBuf::from(format!("/proc/{pid}"));
        assert!(proc.exists());
        drop(studio);
        drop(stage);
        drop(local);
        tokio::time::timeout(Duration::from_secs(3), async {
            while proc.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_native_depth_worker_never_runs_python() -> TestResult {
        let room = tempfile::tempdir()?;
        let root = room.path();
        let mut config = depth_config(root)?;
        config.native_depth = Some(root.join("velody-eyes"));
        let called = config.comfy.join(".venv/bin/python.called");
        let stage = Stage::new(Arc::new(config), Clock::system());
        let studio = stage.studio();
        let depth = root.join("pic-forest.depth.webp");
        sys::replace_file(&root.join("pic-forest.webp"), 0o600, b"picture\n")?;
        let survey = async {
            let mut job = studio.job(&depth).ok_or("no survey")?;
            assert!(matches!(&*job.wait_for(Option::is_some).await?, Some(Err(_))));
            Ok::<(), Box<dyn std::error::Error>>(())
        };
        tokio::time::timeout(Duration::from_secs(6), LocalSet::new().run_until(survey)).await??;
        assert!(!called.exists());
        assert!(!depth.exists());
        Ok(())
    }
}
