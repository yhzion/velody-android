//! The lane lines. Drawing them takes several pictures' time and they move slowly, so a picture is told with the last that were drawn.

use crate::onnx::{Net, Runtime};
use std::path::Path;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use velody_logic::py::num::to_f32;
use velody_logic::reading::{Line, lane_lines};
use velody_logic::sys;
use velody_pil::{Mode, Picture, PilError, geometry, paste, resize};

/// Pixels of the square the model takes.
const SIDE: u32 = 640;
const MARKED: &str = "lane_line_seg";

pub(super) struct Lanes {
    /// Taken only while nothing is drawn.
    next: SyncSender<Picture>,
    last: Arc<Mutex<Vec<Line>>>,
}

impl Lanes {
    pub(super) fn load(file: &Path) -> Result<Self, String> {
        let mut net = Runtime::load()?.net(file, 4, false)?;
        let last = Arc::new(Mutex::new(Vec::new()));
        let (next, pictures) = sync_channel::<Picture>(0);
        let lines = Arc::clone(&last);
        sys::thread_named("lanes", move || {
            for picture in pictures {
                match drawn(&mut net, &picture) {
                    Ok(drawn) => *lines.lock().unwrap_or_else(PoisonError::into_inner) = drawn,
                    // the things on the road matter more than the lines
                    Err(why) => sys::report(format_args!("road: no lane lines: {why}")),
                }
            }
        })
        .map_err(|why| why.to_string())?;
        Ok(Self { next, last })
    }

    pub(super) fn draw(&self, picture: &Picture) {
        drop(self.next.try_send(picture.clone()));
    }

    pub(super) fn last(&self) -> Vec<Line> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// A picture on the grey board the model takes: how large it is there, and where it begins.
struct Board {
    size: (u32, u32),
    corner: (u32, u32),
    values: Vec<f32>,
}

fn board(picture: &Picture) -> Result<Board, PilError> {
    const MEAN: [f64; 3] = [0.485, 0.456, 0.406];
    const SPREAD: [f64; 3] = [0.229, 0.224, 0.225];
    let scale = f64::from(SIDE) / f64::from(picture.width.max(picture.height));
    let side = |size: u32| u32::try_from(geometry::py_round(f64::from(size) * scale)).map_err(|_below| PilError::BadSize);
    let (wide, high) = (side(picture.width)?, side(picture.height)?);
    let begin = |size: u32| SIDE.saturating_sub(size) >> 1;
    let (left, top) = (begin(wide), begin(high));
    let square = u64::from(SIDE).saturating_mul(u64::from(SIDE)).saturating_mul(3);
    let gray = vec![114; usize::try_from(square).map_err(|_large| PilError::BadSize)?];
    let mut board = Picture::new(Mode::RGB, SIDE, SIDE, gray)?;
    let place = |at: u32| i32::try_from(at).map_err(|_large| PilError::BadSize);
    paste::paste_into(&mut board, &resize(picture, (wide, high), "BILINEAR", None, None)?, (place(left)?, place(top)?), None)?;
    let mut values = Vec::with_capacity(board.data.len());
    for (channel, (mean, spread)) in MEAN.into_iter().zip(SPREAD).enumerate() {
        let shares = board.data.iter().skip(channel).step_by(3).map(|&v| f64::from(f32::from(v) / 255.0));
        values.extend(shares.map(|share| to_f32((share - mean) / spread)));
    }
    Ok(Board { size: (wide, high), corner: (left, top), values })
}

fn drawn(net: &mut Net, picture: &Picture) -> Result<Vec<Line>, String> {
    let side = SIDE as usize;
    let Board { size: (wide, high), corner: (left, top), values } = board(picture).map_err(|why| why.to_string())?;
    let at = net.named(MARKED).ok_or("the model marks no lines")?;
    let marked = net.told(&[1, 3, side, side], &values, |output| {
        let marked = output.numbers::<f32>(at)?;
        let (bare, line) = marked.split_at(marked.len() >> 1);
        Ok(bare.iter().zip(line).map(|(bare, line)| u8::from(line > bare)).collect::<Vec<_>>())
    })?;
    let (left, top) = (left as usize, top as usize);
    let rows = marked.chunks_exact(side).skip(top).take(high as usize);
    let mask = rows.filter_map(|row| row.get(left..left.saturating_add(wide as usize))).flatten().copied().collect();
    let mask = Picture::new(Mode::L, wide, high, mask).map_err(|why| why.to_string())?;
    let mask = resize(&mask, (picture.width, picture.height), "NEAREST", None, None).map_err(|why| why.to_string())?;
    let mask: Vec<bool> = mask.data.iter().map(|&marked| marked != 0).collect();
    lane_lines(picture.width as usize, &mask).ok_or_else(|| "a mask of another size".to_owned())
}
