//! The pictures of a video, as `cv2.VideoCapture` gives them: ffprobe tells when each is shown, and ffmpeg unpacks those that are
//! wanted into blue, green and red.

use crate::ffmpeg;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{IntoIter, SyncSender, sync_channel};
use velody_logic::cv::Bgr;
use velody_logic::sys;
use velody_out::run::{CommandSpec, pieces};
use velody_work::dance::sync::Failed;

pub(super) fn failed(why: impl std::fmt::Display) -> Failed {
    Failed { name: "RuntimeError", words: why.to_string() }
}

pub(super) struct Video {
    file: PathBuf,
    /// Pictures a second, 0 when nobody knows.
    pub(super) fps: f64,
    /// Columns and lines, as it is shown.
    size: (usize, usize),
    /// Seconds of the file in which each picture is shown, and those since the first may be shown.
    shown: Vec<(f64, f64)>,
}

/// `25/1`; 0 for what is no number.
fn ratio(of: Option<&Value>) -> f64 {
    let parts = of.and_then(Value::as_str).and_then(|text| text.split_once('/'));
    let number = |text: &str| text.parse::<f64>().ok();
    match parts.and_then(|(over, under)| Some((number(over)?, number(under)?))) {
        Some((over, under)) if over != 0.0 && under != 0.0 => over / under,
        _ => 0.0,
    }
}

fn words(argv: &[&str], file: &Path) -> Vec<String> {
    argv.iter().map(|word| (*word).to_owned()).chain([file.to_string_lossy().into_owned()]).collect()
}

impl Video {
    /// Nothing for what is no video.
    pub(super) fn open(file: &Path) -> Option<Self> {
        const ASKED: &str =
            "stream=width,height,r_frame_rate,avg_frame_rate,time_base,start_pts:stream_side_data=rotation:packet=pts,dts,flags";
        if !file.is_file() {
            return None;
        }
        let argv = words(&["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", ASKED, "-of", "json"], file);
        let told: Value = serde_json::from_slice(&ffmpeg::output(&ffmpeg::runtime().ok()?, &argv).ok()?).ok()?;
        let stream = told.get("streams")?.get(0)?;
        let side = |name: &str| stream.get(name).and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok());
        let (mut wide, mut high) = (side("width")?, side("height")?);
        let turned =
            stream.get("side_data_list").and_then(Value::as_array).into_iter().flatten().find_map(|one| one.get("rotation")?.as_i64());
        if turned.is_some_and(|turned| turned.rem_euclid(180) == 90) {
            (wide, high) = (high, wide);
        }
        let (rate, average) = (ratio(stream.get("r_frame_rate")), ratio(stream.get("avg_frame_rate")));
        // `av_guess_frame_rate`: the finest step of the times is no rate when the pictures come far more slowly
        let fps = if average > 0.0 && average < 70.0 && rate > 210.0 || rate == 0.0 { average } else { rate };
        let base = ratio(stream.get("time_base"));
        let start = stream.get("start_pts").and_then(Value::as_i64).unwrap_or(0);
        let kept = |packet: &&Value| !packet.get("flags").and_then(Value::as_str).is_some_and(|flags| flags.contains('D'));
        let packets = told.get("packets").and_then(Value::as_array).into_iter().flatten().filter(kept);
        let mut at: Vec<i64> = packets.filter_map(|packet| packet.get("pts").or_else(|| packet.get("dts"))?.as_i64()).collect();
        at.sort_unstable();
        let shown = at.iter().map(|&pts| (pts as f64 * base, pts.saturating_sub(start) as f64 * base * 1000.0 / 1000.0)).collect();
        Some(Self { file: file.to_owned(), fps, size: (wide, high), shown })
    }

    /// (number, second, picture) of every `step`th picture between two seconds, by its own time stamp; only the wanted ones are
    /// unpacked.
    pub(super) fn pictures(&self, (a, b): (f64, f64), step: usize, wanted: impl Fn(usize) -> bool) -> Result<IntoIter<Shown>, Failed> {
        let first = self.shown.iter().take_while(|(_, t)| *t < a - 1e-3).count();
        let here = self.shown.get(first..).unwrap_or_default().iter().take_while(|(_, t)| *t <= b);
        let picks: Vec<(usize, usize, f64)> = here
            .enumerate()
            .filter_map(|(n, (_, t))| n.is_multiple_of(step).then_some((n, n.checked_div(step)?, *t)))
            .filter(|(_, number, _)| wanted(*number))
            .collect();
        // unpack no more than their regular distance asks for
        let from = picks.first().map_or(0, |pick| pick.0);
        let apart = |n: usize| picks.iter().all(|pick| pick.0.saturating_sub(from).is_multiple_of(n));
        let gap = picks.get(1).map_or(step, |second| second.0.saturating_sub(from));
        let stride = if gap > 0 && apart(gap) { gap } else { step.max(1) };
        let last = picks.last().map_or(0, |pick| pick.0.saturating_sub(from).checked_div(stride).unwrap_or(0));
        let mut argv = vec!["ffmpeg".to_owned(), "-v".to_owned(), "error".to_owned(), "-nostdin".to_owned()];
        let mut say = |more: &[&str]| argv.extend(more.iter().map(|word| (*word).to_owned()));
        let before = first.saturating_add(from);
        if let Some(earlier) = before.checked_sub(1)
            && let (Some((earlier, _)), Some((this, _))) = (self.shown.get(earlier), self.shown.get(before))
        {
            say(&["-seek_timestamp", "1", "-ss", &format!("{:.6}", (earlier + this) / 2.0)]);
        }
        say(&["-i", &self.file.to_string_lossy(), "-map", "0:v:0", "-fps_mode", "passthrough"]);
        if stride > 1 {
            say(&["-vf", &format!("select=not(mod(n\\,{stride}))")]);
        }
        say(&["-frames:v", &last.saturating_add(1).to_string(), "-f", "rawvideo", "-pix_fmt", "bgr24", "-"]);
        let command =
            CommandSpec { argv: argv.into_iter().map(Into::into).collect(), program_label: Some("ffmpeg"), ..CommandSpec::default() };
        let places = picks.into_iter().map(|(n, number, t)| (n.saturating_sub(from).checked_div(stride).unwrap_or(0), number, t));
        let (tell, pictures) = sync_channel(AHEAD);
        let (places, size) = (places.collect::<Vec<_>>(), self.size);
        if !places.is_empty() {
            // ffmpeg ends with the thread that has started it
            sys::thread_named("pictures", move || {
                if let Err(why) = unpacked(&command, size, places, &tell) {
                    drop(tell.send(Err(why)));
                }
            })?;
        }
        Ok(pictures.into_iter())
    }
}

/// Pictures that wait for whoever looks at them.
const AHEAD: usize = 4;

/// Number, second and picture, one after the other.
type Shown = Result<(usize, f64, Bgr), Failed>;

/// Tells the wanted ones of the pictures that `command` writes: `places` are which of them, the number and the second of each.
fn unpacked(
    command: &CommandSpec,
    (wide, high): (usize, usize),
    places: Vec<(usize, usize, f64)>,
    tell: &SyncSender<Shown>,
) -> Result<(), Failed> {
    let runtime = ffmpeg::runtime().map_err(failed)?;
    let mut source = {
        let _inside = runtime.enter();
        pieces(command).map_err(failed)?
    };
    let mut read = 0_usize;
    for (place, number, second) in places {
        let mut bytes = vec![0; wide.saturating_mul(high).saturating_mul(3)];
        while read <= place {
            if !runtime.block_on(source.fill(&mut bytes))? {
                return Ok(());
            }
            read = read.saturating_add(1);
        }
        let picture = Bgr::new(wide, high, bytes).ok_or_else(|| failed("a picture of another size"))?;
        if tell.send(Ok((number, second, picture))).is_err() {
            break;
        }
    }
    Ok(())
}
