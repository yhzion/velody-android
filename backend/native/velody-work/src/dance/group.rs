//! Everybody in a video of a group, and what the camera did meanwhile: `backend/stage/group_watch.py`, the part of the watcher
//! that follows all, not one. What is worked out is `velody_logic::group_watch`; here are the video, the way through it and the
//! file. `OpenCV` and the models are the watcher's ([`Eye`], which `dance_watch.py` provides in Python).
//!
//! Nothing is fetched: the video is a file of this machine that somebody was allowed to hand over, no link and no list of other
//! files, and only its pictures are opened. [`watch_group`] writes one compressed `.npz` without objects, for its owner alone and
//! only when it is whole, N pictures and M sights of somebody:
//! `t` float64 (N) seconds; `size` int64 (2) lines and columns; `shot` int32 (N) from 0; `flow` float32 (N, 4) what stands behind
//! the people has moved since the picture before (right and down in shares of the picture at its middle, the logarithm of the
//! growth, radians clockwise); `camera_score` float32 (N) 0 to 1; `frame` int32 (M) rising; `track` int32 (M) from 1, one number
//! one person within one shot; `xy` float32 (M, 133, 2) pixels; `z` float32 (M, 133) metres; `score` float32 (M, 133), 0 wherever
//! a point was not measured; `box` float32 (M, 4). While somebody is hidden there is no row.

use super::sync::Failed;
use rustix::fs::{AtFlags, CWD, Mode, OFlags, openat, renameat, unlinkat};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::ScopedJoinHandle;
use std::time::Instant;
use velody_logic::cv::Image;
use velody_logic::group_watch::{self as rules, Boxed, FACE, Look, MOST, POINTS, Unfit};
use velody_logic::py::num::{self, to_f32};
use velody_store::npz;

/// People are looked for in every third picture (`dance_watch.LOOK`).
const LOOK: usize = 3;
/// Corners are looked for as `goodFeaturesToTrack(…, 0.05, 8)`.
pub const QUALITY: f64 = 0.05;
pub const APART: f64 = 8.0;

/// (number, second, picture) of the pictures of a video, one after the other.
pub type Pictures<'a, P> = Box<dyn Iterator<Item = Result<(usize, f64, P), Failed>> + 'a>;
/// Points of one picture, and where each is in the next.
type Pairs = (Vec<[f64; 2]>, Vec<[f64; 2]>);

/// A gray picture and its size.
pub trait Sized2 {
    /// (lines, columns)
    fn size(&self) -> (usize, usize);
}

impl<const C: usize> Sized2 for Image<C> {
    fn size(&self) -> (usize, usize) {
        (self.high(), self.wide())
    }
}

/// The points of one body as the reader of bodies sees them.
pub struct Read {
    /// Pixels.
    pub xy: [[f64; 2]; POINTS],
    /// Metres.
    pub z: [f64; POINTS],
    pub score: [f32; POINTS],
}

/// What the watcher gives: the video, `OpenCV` and the models. Boxes are x0 y0 x1 y1 in the pixels of the picture they are of.
pub trait Eye: Sync {
    type Video: Send;
    type Picture: Send + Sync + Sized2;
    type Gray: Send + Sync + Sized2;
    /// One body cut out of a picture, ready for the reader.
    type Cut: Send;

    /// `cv2.VideoCapture(name, cv2.CAP_FFMPEG)`; `None` when it does not open.
    fn open(&self, name: &Path) -> Option<Self::Video>;
    /// Every how many pictures of the video one is looked at (`dance_watch.pace`).
    fn pace(&self, video: &Self::Video) -> usize;
    /// (number, second, picture) of every `step`th picture between two seconds, by its own time stamp; only the wanted ones are
    /// unpacked (`dance_watch.pictures`).
    fn pictures<'a>(
        &'a self,
        video: &'a mut Self::Video,
        span: (f64, f64),
        step: usize,
        wanted: Box<dyn Fn(usize) -> bool + Send + 'a>,
    ) -> Pictures<'a, Self::Picture>;
    /// The picture for people and bodies, and how much smaller it is; `None` when it is small enough (`dance_watch.lower`).
    fn lower(&self, picture: &Self::Picture) -> Result<(Option<Self::Picture>, f64), Failed>;
    /// `cv2.resize(small, (32, 18), interpolation=cv2.INTER_AREA)`, its bytes.
    fn stamp(&self, small: &Self::Picture) -> Result<Vec<u8>, Failed>;
    /// The gray picture of `small`, `k` times as large (`cv2.INTER_AREA`).
    fn gray(&self, small: &Self::Picture, k: f64) -> Result<Self::Gray, Failed>;
    /// `cv2.cornerMinEigenVal(gray, 3)`, line by line.
    fn corners(&self, gray: &Self::Gray) -> Result<Vec<f32>, Failed>;
    /// `cv2.goodFeaturesToTrack` in the lines `top..bottom` and columns `left..right`, `most` points at most, where `mask` (of that
    /// field, 255 or 0) lets them be. The points are those of the field.
    fn features(&self, gray: &Self::Gray, field: [usize; 4], mask: &[u8], most: usize) -> Result<Vec<[f32; 2]>, Failed>;
    /// `cv2.calcOpticalFlowPyrLK(one, other, points, None, winSize=(17, 17), maxLevel=3)`: where they are, and which were found.
    fn flow(&self, one: &Self::Gray, other: &Self::Gray, points: &[[f32; 2]]) -> Result<(Vec<[f32; 2]>, Vec<bool>), Failed>;
    /// Everybody in it, clear ones only.
    fn boxes_in(&self, small: &Self::Picture) -> Result<Vec<Boxed>, Failed>;
    /// What somebody wears.
    fn colours(&self, small: &Self::Picture, at: Boxed) -> Result<Vec<f32>, Failed>;
    /// The body at `at` (`dance_watch.cut_out`, `fed`).
    fn cut(&self, small: &Self::Picture, at: Boxed) -> Result<Self::Cut, Failed>;
    /// The reader of bodies on a cut of a picture that is `k` times as large as the video's.
    fn read_body(&self, cut: Self::Cut, k: f64) -> Result<Read, Failed>;
    /// Both hands once more, from cuts of their own (`dance_watch.read_hands`).
    fn read_hands(&self, picture: &Self::Picture, body: &mut Read) -> Result<(), Failed>;
}

fn stopped() -> Failed {
    Failed { name: "RuntimeError", words: "a thread of the watcher ended".to_owned() }
}

fn joined<T>(thread: ScopedJoinHandle<'_, Result<T, Failed>>) -> Result<T, Failed> {
    thread.join().unwrap_or_else(|_panic| Err(stopped()))
}

/// Points beside the people in one gray picture, and where they are in the next; NaN for those that are lost on the way there or
/// back.
fn background<E: Eye>(eye: &E, one: &E::Gray, other: &E::Gray, boxes: &[Boxed]) -> Result<Pairs, Failed> {
    let (h, w) = one.size();
    let bare = to_f32(rules::BARE);
    let mut still: Vec<u8> = eye.corners(one)?.into_iter().map(|v| if v >= bare { 255 } else { 0 }).collect();
    // `int(max(0, x))`, clipped to the picture
    let place = |x: f32, most: usize| {
        num::round(if x > 0.0 { f64::from(x.floor()) } else { 0.0 }).ok().and_then(|x| usize::try_from(x).ok()).unwrap_or(most).min(most)
    };
    for &[x0, y0, x1, y1] in boxes {
        let more = 4.0 + 0.06 * (y1 - y0); // hair, sleeves and shadows
        let (top, bottom, left, right) = (place(y0 - more, h), place(y1 + more, h), place(x0 - more, w), place(x1 + more, w));
        for line in still.chunks_exact_mut(w.max(1)).take(bottom).skip(top) {
            line.get_mut(left..right).unwrap_or_default().fill(0);
        }
    }
    let (rows, columns) = rules::GRID;
    let share = |all: usize, i: usize, of: usize| all.saturating_mul(i).checked_div(of).unwrap_or(0);
    let mut found: Vec<[f32; 2]> = Vec::new();
    let mut mask = Vec::new();
    for r in 0..rows {
        for c in 0..columns {
            let (top, left) = (share(h, r, rows), share(w, c, columns));
            let (bottom, right) = (share(h, r.saturating_add(1), rows), share(w, c.saturating_add(1), columns));
            mask.clear();
            for line in still.chunks_exact(w.max(1)).take(bottom).skip(top) {
                mask.extend_from_slice(line.get(left..right).unwrap_or_default());
            }
            if mask.iter().all(|&v| v == 0) {
                continue;
            }
            for [x, y] in eye.features(one, [top, bottom, left, right], &mask, rules::OF_FIELD)? {
                found.push([to_f32(f64::from(x) + left as f64), to_f32(f64::from(y) + top as f64)]);
            }
        }
    }
    if found.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let (b, there) = eye.flow(one, other, &found)?;
    let (home, back) = eye.flow(other, one, &b)?;
    let wide = |p: &[f32; 2]| [f64::from(p[0]), f64::from(p[1])];
    let a: Vec<[f64; 2]> = found.iter().map(wide).collect();
    let b = b
        .iter()
        .zip(&home)
        .zip(&a)
        .zip(there.iter().zip(&back))
        .map(|(((b, home), a), (&there, &back))| {
            let home = wide(home);
            let (x, y) = (home[0] - a[0], home[1] - a[1]);
            if !there || !back || (x * x + y * y).sqrt() > 0.5 { [f64::NAN; 2] } else { wide(b) }
        })
        .collect();
    Ok((a, b))
}

/// The first way through the video.
struct Looked {
    /// Time stamps.
    t: Vec<f64>,
    /// Lines and columns.
    size: (usize, usize),
    stamps: Vec<u8>,
    /// The people at every look.
    looks: Vec<Look>,
    flow: Vec<[f64; 4]>,
    score: Vec<f64>,
    /// At how many looks there were more than [`MOST`] people.
    crowded: usize,
}

/// One picture, and what is made of it before people are looked for in it.
struct View<E: Eye> {
    n: usize,
    second: f64,
    /// Lines and columns.
    size: (usize, usize),
    /// The picture for people and bodies, and how much smaller it is.
    small: E::Picture,
    k: f64,
    gray: E::Gray,
    stamp: Vec<u8>,
}

fn view<E: Eye>(eye: &E, (n, second, picture): (usize, f64, E::Picture)) -> Result<View<E>, Failed> {
    let size = picture.size();
    let (lower, k) = eye.lower(&picture)?;
    let small = lower.unwrap_or(picture);
    let (h, w) = small.size();
    let gray = eye.gray(&small, velody_logic::series::py_min(1.0, rules::LINES / h.min(w) as f64))?;
    Ok(View { n, second, size, k, gray, stamp: eye.stamp(&small)?, small })
}

struct Job<G> {
    n: usize,
    one: Arc<G>,
    other: Arc<G>,
    boxes: Arc<Vec<Boxed>>,
}

/// Threads that work out what the camera did.
const CAMERAS: usize = 4;

type Moved = BTreeMap<usize, ([f64; 4], f64)>;

fn camera<E: Eye>(eye: &E, jobs: &Mutex<Receiver<Job<E::Gray>>>) -> Result<Moved, Failed> {
    let mut out = BTreeMap::new();
    let next = || jobs.lock().unwrap_or_else(PoisonError::into_inner).recv().ok();
    while let Some(job) = next() {
        let (a, b) = background(eye, &job.one, &job.other, &job.boxes)?;
        out.insert(job.n, rules::lens(&a, &b, job.one.size()));
    }
    Ok(out)
}

fn looked<E: Eye>(eye: &E, video: &mut E::Video, span: (f64, f64), step: usize) -> Result<Looked, Failed> {
    std::thread::scope(|scope| {
        let (send, jobs) = sync_channel::<Job<E::Gray>>(24);
        let jobs = Arc::new(Mutex::new(jobs)); // gone with the last of the threads, so that nobody waits for them in vain
        let cameras: Vec<_> = std::iter::repeat_n(jobs, CAMERAS).map(|jobs| scope.spawn(move || camera(eye, &jobs))).collect();
        let mut out =
            Looked { t: Vec::new(), size: (0, 0), stamps: Vec::new(), looks: Vec::new(), flow: Vec::new(), score: Vec::new(), crowded: 0 };
        // the gray pictures since the last look, that one among them
        let mut grays: Vec<(usize, Arc<E::Gray>)> = Vec::new();
        // the movement of the camera between the gray pictures, beside `boxes`
        let tell = |grays: &mut Vec<(usize, Arc<E::Gray>)>, boxes: Vec<Boxed>, lines: usize| -> bool {
            let scale = grays.first().map_or(0.0, |(_, gray)| gray.size().0 as f64 / lines as f64);
            let boxes: Arc<Vec<Boxed>> = Arc::new(boxes.into_iter().map(|b| b.map(|v| v * to_f32(scale))).collect());
            let mut taken = true;
            for ((_, one), (n, other)) in grays.iter().zip(grays.iter().skip(1)) {
                let job = Job { n: *n, one: Arc::clone(one), other: Arc::clone(other), boxes: Arc::clone(&boxes) };
                taken &= send.send(job).is_ok();
            }
            grays.drain(..grays.len().saturating_sub(1));
            taken
        };
        let (show, views) = sync_channel(6);
        scope.spawn(move || {
            for picture in eye.pictures(video, span, step, Box::new(|_| true)) {
                let one = picture.and_then(|picture| view(eye, picture));
                let failed = one.is_err();
                if show.send(one).is_err() || failed {
                    break;
                }
            }
        });
        let walk = || -> Result<(), Failed> {
            for one in views {
                let View { n, second, size, small, k, gray, stamp } = one?;
                let small = &small;
                out.size = size;
                out.t.push(second);
                out.stamps.extend(stamp);
                grays.push((n, Arc::new(gray)));
                if n.checked_rem(LOOK) != Some(0) {
                    continue;
                }
                let mut boxes = eye.boxes_in(small)?;
                out.crowded = out.crowded.saturating_add(usize::from(boxes.len() > MOST));
                // the tallest first
                boxes.sort_by(|a, b| {
                    let (a, b) = (a[1] - a[3], b[1] - b[3]);
                    a.partial_cmp(&b).unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
                });
                boxes.truncate(MOST);
                let worn = boxes.iter().map(|&at| eye.colours(small, at)).collect::<Result<_, _>>()?;
                let boxes: Vec<Boxed> = boxes.into_iter().map(|b| b.map(|v| v / to_f32(k))).collect();
                // whoever stood in the way before or stands there now
                let mut both = out.looks.last().map_or_else(Vec::new, |look| look.boxes.clone());
                both.extend_from_slice(&boxes);
                out.looks.push(Look { frame: n, boxes, worn });
                if !tell(&mut grays, both, out.size.0) {
                    return Ok(()); // the camera has failed, and says why
                }
            }
            Ok(())
        };
        let walked = walk();
        if walked.is_ok()
            && let Some(last) = out.looks.last()
        {
            tell(&mut grays, last.boxes.clone(), out.size.0);
        }
        drop(send);
        let moved: Vec<_> = cameras.into_iter().map(joined).collect();
        walked?;
        let moved: Moved = moved.into_iter().collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect();
        if out.t.is_empty() {
            return Err(Failed { name: "ValueError", words: "there is no picture in this part of the video".to_owned() });
        }
        for n in 0..out.t.len() {
            let (flow, score) = moved.get(&n).copied().unwrap_or(([0.0; 4], 0.0));
            out.flow.push(flow);
            out.score.push(score);
        }
        Ok(out)
    })
}

/// One sight of somebody.
struct Row {
    frame: usize,
    track: i64,
    xy: [[f32; 2]; POINTS],
    z: [f32; POINTS],
    score: [f32; POINTS],
    at: Boxed,
}

type Who = BTreeMap<usize, Vec<(i64, Boxed)>>;

/// The rows of the people of one picture who were seen at all.
fn finish<E: Eye>(
    eye: &E,
    n: usize,
    picture: &E::Picture,
    mut read: Vec<Read>,
    who: &[(i64, Boxed)],
    size: (usize, usize),
    rows: &mut Vec<Row>,
) -> Result<(), Failed> {
    std::thread::scope(|scope| {
        let hands: Vec<_> = read.iter_mut().map(|body| scope.spawn(|| eye.read_hands(picture, body))).collect();
        hands.into_iter().try_for_each(joined)
    })?;
    let xy: Vec<[[f64; 2]; POINTS]> = read.iter().map(|body| body.xy).collect();
    let score: Vec<[f32; POINTS]> = read.iter().map(|body| body.score).collect();
    let boxes: Vec<Boxed> = who.iter().map(|(_, at)| *at).collect();
    let (score, own) = rules::measured(&xy, &score, &boxes, size);
    for ((((body, score), own), &(track, at)), _) in read.iter().zip(score).zip(own).zip(who).zip(0..) {
        if !own {
            continue;
        }
        let mut row = Row { frame: n, track, xy: [[0.0; 2]; POINTS], z: [0.0; POINTS], score, at };
        for (k, ((to, from), (z, told))) in row.xy.iter_mut().zip(&body.xy).zip(row.z.iter_mut().zip(&body.z)).enumerate() {
            if !(FACE.0..FACE.1).contains(&k) {
                *to = from.map(to_f32);
                *z = to_f32(*told);
            }
        }
        rows.push(row);
    }
    Ok(())
}

/// Everybody who was seen, picture by picture. The pictures are cut while the reader reads, and measured while it reads on.
fn bodies<E: Eye>(
    eye: &E,
    video: &mut E::Video,
    span: (f64, f64),
    step: usize,
    who: &Who,
    size: (usize, usize),
) -> Result<Vec<Row>, Failed> {
    std::thread::scope(|scope| {
        let (cut, cuts) = sync_channel::<Result<(usize, E::Picture, f64, Vec<E::Cut>), Failed>>(6);
        let (read, reads) = sync_channel::<(usize, E::Picture, Vec<Read>)>(12);
        scope.spawn(move || {
            let prepare = |n: usize, picture: E::Picture| {
                let (lower, k) = eye.lower(&picture)?;
                let small = lower.as_ref().unwrap_or(&picture);
                let boxes = who.get(&n).map_or(&[] as &[_], Vec::as_slice);
                let cuts = std::thread::scope(|scope| {
                    let cuts: Vec<_> = boxes.iter().map(|(_, at)| scope.spawn(|| eye.cut(small, at.map(|v| v * to_f32(k))))).collect();
                    cuts.into_iter().map(joined).collect::<Result<_, _>>()
                })?;
                Ok((n, picture, k, cuts))
            };
            for picture in eye.pictures(video, span, step, Box::new(|n| who.contains_key(&n))) {
                let one = picture.and_then(|(n, _, picture)| prepare(n, picture));
                let failed = one.is_err();
                if cut.send(one).is_err() || failed {
                    break;
                }
            }
        });
        let finisher = scope.spawn(move || {
            let mut rows = Vec::new();
            for (n, picture, read) in reads {
                let boxes = who.get(&n).map_or(&[] as &[_], Vec::as_slice);
                finish(eye, n, &picture, read, boxes, size, &mut rows)?;
            }
            Ok(rows)
        });
        let walk = || -> Result<(), Failed> {
            for one in &cuts {
                let (n, picture, k, cuts) = one?;
                let bodies = cuts.into_iter().map(|cut| eye.read_body(cut, k)).collect::<Result<_, _>>()?;
                if read.send((n, picture, bodies)).is_err() {
                    break; // the finisher has failed, and says why
                }
            }
            Ok(())
        };
        let walked = walk();
        drop(cuts);
        drop(read);
        let rows = joined(finisher);
        walked?;
        rows
    })
}

/// A file that nobody else may read, and that takes the place of `target` only once `write` has written it whole. No link leads it
/// elsewhere: not one in the place of its folder, of itself, or of what a killed process has left.
///
/// # Errors
/// When it cannot be written; then nothing of it is left and `target` is as it was.
pub fn handed_over(target: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let name = target.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::IsADirectory))?;
    let parent = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut part = name.to_owned();
    part.push(".part");
    let folder = openat(CWD, parent, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())?;
    match unlinkat(&folder, &part, AtFlags::empty()) {
        Err(why) if why != rustix::io::Errno::NOENT => return Err(why.into()),
        _ => {}
    }
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut file = File::from(openat(&folder, &part, flags, Mode::RUSR | Mode::WUSR)?);
    let written =
        write(&mut file).and_then(|()| file.sync_all()).and_then(|()| renameat(&folder, &part, &folder, name).map_err(io::Error::from));
    if written.is_err() {
        unlinkat(&folder, &part, AtFlags::empty())?;
    }
    written
}

/// What [`watch_group`] tells.
#[derive(Debug, Serialize)]
pub struct Told {
    pub file: String,
    pub frames: usize,
    pub shots: i64,
    pub tracks: usize,
    pub rows: usize,
    /// The share of pictures whose camera is sure.
    pub camera: f64,
    pub crowded: usize,
    pub took: f64,
}

/// Everything that goes into the file.
struct Watched {
    seen: Looked,
    shot: Vec<i32>,
    rows: Vec<Row>,
}

fn save(out: &mut File, watched: &Watched) -> io::Result<()> {
    let Watched { seen, shot, rows } = watched;
    let (n, m) = (seen.t.len(), rows.len());
    let size = [seen.size.0, seen.size.1].map(|v| i64::try_from(v).unwrap_or(i64::MAX));
    let int32 = |v: i64| i32::try_from(v).unwrap_or(i32::MAX);
    let arrays = [
        npz::Named::new("t", &[n], seen.t.iter().copied())?,
        npz::Named::new("size", &[2], size)?,
        npz::Named::new("shot", &[n], shot.iter().copied())?,
        npz::Named::new("flow", &[n, 4], seen.flow.iter().flatten().map(|&v| to_f32(v)))?,
        npz::Named::new("camera_score", &[n], seen.score.iter().map(|&v| to_f32(v)))?,
        npz::Named::new("frame", &[m], rows.iter().map(|r| int32(i64::try_from(r.frame).unwrap_or(i64::MAX))))?,
        npz::Named::new("track", &[m], rows.iter().map(|r| int32(r.track)))?,
        npz::Named::new("xy", &[m, POINTS, 2], rows.iter().flat_map(|r| r.xy.as_flattened().iter().copied()))?,
        npz::Named::new("z", &[m, POINTS], rows.iter().flat_map(|r| r.z))?,
        npz::Named::new("score", &[m, POINTS], rows.iter().flat_map(|r| r.score))?,
        npz::Named::new("box", &[m, 4], rows.iter().flat_map(|r| r.at))?,
    ];
    let mut out = BufWriter::new(out);
    npz::save(&mut out, &arrays)?;
    out.flush()
}

/// The very file that was looked at, opened: whatever lies under its name by now; other readers of `OpenCV` take a name for a
/// pattern or a command.
fn opened<E: Eye>(eye: &E, video: &Path) -> Result<E::Video, Failed> {
    let not_a_file =
        || Failed { name: "ValueError", words: "a group is read from a file of this machine, and from nothing else".to_owned() };
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK; // a pipe would keep us waiting
    let mut file =
        OpenOptions::new().read(true).custom_flags(i32::try_from(flags.bits()).unwrap_or(0)).open(video).map_err(|_why| not_a_file())?;
    let about = file.metadata()?;
    if !about.is_file() {
        return Err(not_a_file());
    }
    rules::contained(&mut file, about.len()).map_err(|unfit| match unfit {
        Unfit::Told(words) => Failed { name: "ValueError", words: words.to_owned() },
        Unfit::Read(wrong) => wrong.into(),
    })?;
    let name = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
    eye.open(&name).ok_or_else(|| Failed { name: "ValueError", words: "this is no video".to_owned() })
}

/// Reads everybody in `video`, or in the seconds `span` of it, into the file `out` (see above), and says in a few numbers what is
/// there.
///
/// # Errors
/// A `ValueError` for what is no video of this machine; what the eye or the file system raises.
pub fn watch_group<E: Eye>(eye: &E, video: &Path, out: &Path, span: Option<(f64, f64)>) -> Result<Told, Failed> {
    let begun = Instant::now();
    let mut video = opened(eye, video)?;
    let step = eye.pace(&video);
    let span = span.unwrap_or((0.0, f64::INFINITY));
    let mut seen = looked(eye, &mut video, span, step)?;
    if seen.t.windows(2).any(|w| if let &[a, b] = w { b - a <= 0.0 } else { false }) {
        return Err(Failed { name: "ValueError", words: "the time stamps of the video do not rise".to_owned() });
    }
    let n = seen.t.len();
    let (shot, melting) = rules::shots(&seen.stamps, n, &seen.score)
        .map_err(|fault| Failed { name: fault.name(), words: "there is no picture to tell shots by".to_owned() })?;
    // nothing has moved from one shot into another
    let mut before = -1;
    for (((flow, score), &s), &melts) in seen.flow.iter_mut().zip(&mut seen.score).zip(&shot).zip(&melting) {
        if melts || s != before {
            (*flow, *score) = ([0.0; 4], 0.0);
        }
        before = s;
    }
    seen.score = rules::doubted(&seen.looks, &shot, &seen.flow, &seen.score, seen.size);
    let mut who = rules::ways(&seen.looks, &shot, &seen.flow, &seen.score, seen.size);
    who.retain(|&n, _| !melting.get(n).copied().unwrap_or(false));
    let rows = if who.is_empty() { Vec::new() } else { bodies(eye, &mut video, span, step, &who, seen.size)? };
    let target: PathBuf = out.components().filter(|part| *part != Component::CurDir).collect();
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let watched = Watched { seen, shot, rows };
    handed_over(&target, |file| save(file, &watched))?;
    let Watched { seen, shot, rows } = watched;
    let sure = seen.score.iter().filter(|&&s| s >= rules::SURE).count();
    let camera = sure as f64 / n as f64;
    let took = begun.elapsed().as_secs_f64();
    Ok(Told {
        file: target.to_string_lossy().into_owned(),
        frames: n,
        shots: i64::from(shot.last().copied().unwrap_or(0)).saturating_add(1),
        tracks: rows.iter().map(|r| r.track).collect::<BTreeSet<_>>().len(),
        rows: rows.len(),
        camera: num::round_to(camera, 3).unwrap_or(camera),
        crowded: seen.crowded,
        took: num::round_to(took, 1).unwrap_or(took),
    })
}
