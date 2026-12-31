//! What the reader of a group ([`velody_work::dance::group`]) needs of the videos and the models.

use super::video::{Video, failed};
use super::{Watcher, broken, lower, single, span};
use serde_json::Value;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use velody_logic::cv::flow::Sizes;
use velody_logic::cv::{Bgr, Gray, colour, features, flow, resize};
use velody_logic::dance_watch::{self as rules, Aim, FPS};
use velody_logic::group_watch::Boxed;
use velody_logic::py::num::to_f32;
use velody_work::dance::group::{APART, Eye, Pictures, QUALITY, Read, Sized2, watch_group};
use velody_work::dance::sync::Failed;

/// A video whose file stays open: whatever lies under its name by now, ffmpeg finds this one under its number.
pub(super) struct Held {
    video: Video,
    _file: File,
}

impl Watcher {
    pub(super) fn group(&self, ask: &Value) -> Result<Value, Failed> {
        let word = |name: &str| ask.get(name).and_then(Value::as_str).ok_or_else(|| Failed { name: "KeyError", words: name.to_owned() });
        let part = ask.get("span").filter(|part| !part.is_null()).map(span).transpose()?;
        let told = watch_group(self, Path::new(word("video")?), Path::new(word("out")?), part)?;
        serde_json::to_value(told).map_err(failed)
    }
}

/// A gray picture, and what it takes to follow points into the one before and the one after it.
pub(super) struct Plain {
    gray: Gray,
    sizes: OnceLock<Sizes>,
}

impl Plain {
    fn sizes(&self) -> &Sizes {
        self.sizes.get_or_init(|| Sizes::new(&self.gray, 17, 3))
    }
}

impl Sized2 for Plain {
    fn size(&self) -> (usize, usize) {
        self.gray.size()
    }
}

impl Eye for Watcher {
    type Video = Held;
    type Picture = Bgr;
    type Gray = Plain;
    type Cut = (Vec<f32>, Aim);

    fn open(&self, name: &Path) -> Option<Held> {
        let file = File::open(name).ok()?;
        let name = PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd()));
        Some(Held { video: Video::open(&name)?, _file: file })
    }

    fn pace(&self, video: &Held) -> usize {
        rules::pace(video.video.fps, FPS)
    }

    fn pictures<'a>(
        &'a self,
        video: &'a mut Held,
        span: (f64, f64),
        step: usize,
        wanted: Box<dyn Fn(usize) -> bool + Send + 'a>,
    ) -> Pictures<'a, Bgr> {
        match video.video.pictures(span, step, wanted) {
            Ok(pictures) => Box::new(pictures),
            Err(why) => Box::new(std::iter::once(Err(why))),
        }
    }

    fn lower(&self, picture: &Bgr) -> Result<(Option<Bgr>, f64), Failed> {
        lower(picture)
    }

    fn stamp(&self, small: &Bgr) -> Result<Vec<u8>, Failed> {
        Ok(resize::area_to(small, 32, 18).ok_or_else(broken)?.into_bytes())
    }

    fn gray(&self, small: &Bgr, k: f64) -> Result<Plain, Failed> {
        let gray = resize::area_by(&colour::gray(small), k).ok_or_else(broken)?;
        Ok(Plain { gray, sizes: OnceLock::new() })
    }

    fn corners(&self, one: &Plain) -> Result<Vec<f32>, Failed> {
        Ok(features::corners(&one.gray))
    }

    fn features(&self, one: &Plain, field: [usize; 4], mask: &[u8], most: usize) -> Result<Vec<[f32; 2]>, Failed> {
        Ok(features::features(&one.gray.part(field).ok_or_else(broken)?, most, QUALITY, APART, mask))
    }

    fn flow(&self, one: &Plain, other: &Plain, points: &[[f32; 2]]) -> Result<(Vec<[f32; 2]>, Vec<bool>), Failed> {
        Ok(flow::flow(one.sizes(), other.sizes(), points).ok_or_else(broken)?.into_iter().unzip())
    }

    fn boxes_in(&self, small: &Bgr) -> Result<Vec<Boxed>, Failed> {
        self.boxes_in(small)
    }

    fn colours(&self, small: &Bgr, at: Boxed) -> Result<Vec<f32>, Failed> {
        Ok(rules::colours(small, single(at)))
    }

    fn cut(&self, small: &Bgr, at: Boxed) -> Result<Self::Cut, Failed> {
        let (_, aim, data) = self.cut_out(small, single(at))?;
        Ok((data, aim))
    }

    fn read_body(&self, (data, aim): Self::Cut, k: f64) -> Result<Read, Failed> {
        let less = |v: f64| f64::from(to_f32(v) / to_f32(k));
        let body = self.read_body(&data, aim.corner.map(less), less(aim.k))?;
        Ok(Read { xy: body.xy, z: body.z, score: body.score.map(to_f32) })
    }

    fn read_hands(&self, picture: &Bgr, body: &mut Read) -> Result<(), Failed> {
        let mut score = body.score.map(f64::from);
        self.read_hands(picture, &mut body.xy, &mut score, true)?;
        body.score = score.map(to_f32);
        Ok(())
    }
}
