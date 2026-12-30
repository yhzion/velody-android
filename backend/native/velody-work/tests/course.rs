//! What Python did, played again: `tests/scripts` holds what today's `dance_judge.py` asked and answered of a made-up model
//! server, and what `group_watch.py` wrote with a made-up watcher (the video, `OpenCV` and the models). The fake watcher and the
//! fake server here are those of the recording, number for number.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::string_slice,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::integer_division,
    reason = "a test fails by panicking, also in its helpers; the numbers are the small ones of the recording"
)]

use serde_json::{Value, json};
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use velody_logic::py::raised::Raised;
use velody_store::npz;
use velody_work::dance::group::{Eye, Pictures, Read, Sized2, handed_over, watch_group};
use velody_work::dance::judge::{Judge, picture};
use velody_work::dance::sync::{Failed, learned};

fn script(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts").join(name);
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn items(of: &Value) -> &[Value] {
    of.as_array().unwrap()
}

fn number(of: &Value) -> f64 {
    of.as_f64().unwrap()
}

fn whole(of: &Value) -> usize {
    usize::try_from(of.as_u64().unwrap()).unwrap()
}

// ------------------------------------------------------------------ the model

/// One request: its first line's method and path, its content type and its body.
fn read_request(line: &mut TcpStream) -> Option<Value> {
    let mut bytes = Vec::new();
    let mut piece = [0; 8192];
    let head = loop {
        if let Some(at) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        match line.read(&mut piece).unwrap() {
            0 => return None,
            n => bytes.extend_from_slice(&piece[..n]),
        }
    };
    let text = String::from_utf8(bytes[..head].to_vec()).unwrap();
    let header = |name: &str| {
        text.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_owned())
    };
    let long: usize = header("content-length").map_or(0, |n| n.parse().unwrap());
    while bytes.len() < head + long {
        let n = line.read(&mut piece).unwrap();
        assert!(n > 0, "the body ended early");
        bytes.extend_from_slice(&piece[..n]);
    }
    let mut first = text.split_whitespace();
    Some(json!([
        first.next(),
        first.next(),
        header("content-type").unwrap_or_default(),
        String::from_utf8(bytes[head..].to_vec()).unwrap()
    ]))
}

/// Serves the replies in their order until `stop`; what was asked is kept.
fn serve(listener: &TcpListener, replies: &[Value], stop: &AtomicBool, asked: &Mutex<Vec<Value>>) {
    let mut held = Vec::new();
    let mut replies = replies.iter();
    for line in listener.incoming() {
        let mut line = line.unwrap();
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let Some(request) = read_request(&mut line) else { continue };
        asked.lock().unwrap().push(request);
        let reply = replies.next().expect("more requests than replies");
        let data = reply["body"].as_str().unwrap_or_default();
        let answer = match reply["kind"].as_str().unwrap() {
            "close" => continue,
            // never answered: the caller has to give up by itself
            "late" => {
                held.push(line);
                continue;
            }
            "moved" => "HTTP/1.1 302 Found\r\nLocation: /moved\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
            kind => {
                let long = data.len() + if kind == "cut" { 50 } else { 0 };
                let status = reply["status"].as_u64().unwrap();
                format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {long}\r\nConnection: close\r\n\r\n{data}"
                )
            }
        };
        // a caller that has read enough may be gone
        drop(line.write_all(answer.as_bytes()));
    }
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

fn raised(wrong: Raised) -> Value {
    match wrong {
        Raised::Python(name) | Raised::Ours(name, _) => json!({"raises": name}),
        Raised::Pattern(wrong) => json!({"raises": wrong.to_string()}),
    }
}

async fn call(judge: &Judge, one: &Value) -> Value {
    if one["call"] == "pick" {
        let videos: Vec<(String, String)> = serde_json::from_value(one["videos"].clone()).unwrap();
        let sheets: Vec<Vec<u8>> = items(&one["sheets"]).iter().map(|s| bytes(s.as_str().unwrap())).collect();
        match judge.pick("Ditto", &videos, &sheets).await {
            Ok(picked) => json!({"result": picked}),
            Err(wrong) => raised(wrong),
        }
    } else {
        let content = one.get("content").cloned().unwrap_or_else(|| json!([{"type": "text", "text": "what?"}, picture(&[0, 1, 2], "png")]));
        let effort = one.get("effort").and_then(Value::as_str).unwrap_or("low");
        match judge.ask("You look closely.", content, effort).await {
            Ok(said) => json!({"result": said}),
            Err(wrong) => raised(wrong),
        }
    }
}

#[test]
fn the_judge_asks_and_reads_as_python() {
    let (cases, trace) = (script("judge.json"), script("judge.trace.json"));
    assert_eq!(items(&cases).len(), items(&trace).len(), "every ask and pick needs an answer");
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for (one, want) in items(&cases).iter().zip(items(&trace)) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = if one["refused"] == true {
            TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap()
        } else {
            listener.local_addr().unwrap()
        };
        let judge = Judge { url: format!("http://{address}/v1/chat/completions"), model: "made-up".to_owned(), patience_s: 0.6 };
        let (stop, asked) = (AtomicBool::new(false), Mutex::new(Vec::new()));
        let mut got = std::thread::scope(|scope| {
            scope.spawn(|| serve(&listener, items(&one["replies"]), &stop, &asked));
            let got = runtime.block_on(call(&judge, one));
            stop.store(true, Ordering::SeqCst);
            drop(TcpStream::connect(listener.local_addr().unwrap()));
            got
        });
        got["requests"] = Value::Array(asked.into_inner().unwrap());
        assert_eq!(&got, want, "{}", one["name"]);
    }
}

// ------------------------------------------------------------------ the watcher

#[derive(Clone, Copy)]
struct Picture {
    f: usize,
    h: usize,
    w: usize,
}

impl Sized2 for Picture {
    fn size(&self) -> (usize, usize) {
        (self.h, self.w)
    }
}

struct Scene {
    h: usize,
    w: usize,
    n: usize,
    step: usize,
    cuts: Vec<usize>,
    pan: [f64; 2],
    shaky: f64,
    people: Vec<Value>,
}

impl Scene {
    fn of(s: &Value) -> Scene {
        let pan = s.get("pan").map_or([0.0, 0.0], |p| [number(&p[0]), number(&p[1])]);
        Scene {
            h: whole(&s["size"][0]),
            w: whole(&s["size"][1]),
            n: whole(&s["n"]),
            step: s.get("step").map_or(1, whole),
            cuts: s.get("cuts").map_or_else(Vec::new, |c| items(c).iter().map(whole).collect()),
            pan,
            shaky: s.get("shaky").map_or(0.0, number),
            people: items(&s["people"]).to_vec(),
        }
    }

    fn shot(&self, f: usize) -> usize {
        self.cuts.iter().filter(|&&c| c <= f).count()
    }

    fn place(person: &Value, f: usize) -> Option<[f64; 4]> {
        if items(&person["hidden"]).iter().any(|r| whole(&r[0]) <= f && f < whole(&r[1])) {
            return None;
        }
        let [x, y, w, h, vx] = ["x", "y", "w", "h", "vx"].map(|k| number(&person[k]));
        let x = x + vx * f as f64;
        Some([x, y, x + w, y + h])
    }

    fn scaled(&self, person: &Value, small: &Picture) -> Option<[f64; 4]> {
        let k = small.h as f64 / self.h as f64;
        Scene::place(person, small.f).map(|b| b.map(|v| v * k))
    }
}

fn side(v: usize, k: f64) -> usize {
    (v as f64 * k).round_ties_even() as usize
}

impl Eye for Scene {
    type Video = ();
    type Picture = Picture;
    type Gray = Picture;
    type Cut = [f32; 4];

    fn open(&self, _name: &Path) -> Option<()> {
        Some(())
    }

    fn pace(&self, (): &()) -> usize {
        self.step
    }

    fn pictures<'a>(
        &'a self,
        (): &'a mut (),
        (a, b): (f64, f64),
        step: usize,
        wanted: Box<dyn Fn(usize) -> bool + Send + 'a>,
    ) -> Pictures<'a, Picture> {
        let inside = (0..self.n).filter(move |&f| {
            let t = f as f64 / 30.0;
            t >= a - 1e-3 && t <= b
        });
        Box::new(
            inside
                .enumerate()
                .filter(move |(n, _)| n % step == 0 && wanted(n / step))
                .map(move |(n, f)| Ok((n / step, f as f64 / 30.0, Picture { f, h: self.h, w: self.w }))),
        )
    }

    fn lower(&self, p: &Picture) -> Result<(Option<Picture>, f64), Failed> {
        let k = 720.0 / p.h.min(p.w) as f64;
        Ok(if k < 1.0 { (Some(Picture { f: p.f, h: side(p.h, k), w: side(p.w, k) }), k) } else { (None, 1.0) })
    }

    fn stamp(&self, small: &Picture) -> Result<Vec<u8>, Failed> {
        let shot = self.shot(small.f);
        let at = |y: usize, x: usize, c: usize| ((x * 7 + y * 13 + c * 31) * (shot * 2 + 1) + shot * 97 + small.f % 2) % 251;
        Ok((0..18).flat_map(|y| (0..32).flat_map(move |x| (0..3).map(move |c| at(y, x, c) as u8))).collect())
    }

    fn gray(&self, small: &Picture, k: f64) -> Result<Picture, Failed> {
        Ok(Picture { f: small.f, h: side(small.h, k), w: side(small.w, k) })
    }

    fn corners(&self, gray: &Picture) -> Result<Vec<f32>, Failed> {
        Ok((0..gray.h).flat_map(|y| (0..gray.w).map(move |x| if (x + 2 * y) % 11 == 0 { 0.0 } else { 0.001 })).collect())
    }

    fn features(&self, _gray: &Picture, [top, bottom, left, right]: [usize; 4], mask: &[u8], most: usize) -> Result<Vec<[f32; 2]>, Failed> {
        let (h, w) = (bottom - top, right - left);
        assert_eq!(mask.len(), h * w);
        Ok((3..h)
            .step_by(17)
            .flat_map(|y| (5..w).step_by(23).map(move |x| (x, y)))
            .filter(|&(x, y)| mask[y * w + x] != 0)
            .take(most)
            .map(|(x, y)| [x as f32 + 0.25 * (x % 3) as f32, y as f32])
            .collect())
    }

    fn flow(&self, one: &Picture, other: &Picture, points: &[[f32; 2]]) -> Result<(Vec<[f32; 2]>, Vec<bool>), Failed> {
        let since = other.f as f64 - one.f as f64;
        let d = [since * self.pan[0] * one.w as f64, since * self.pan[1] * one.h as f64];
        let moved = points
            .iter()
            .enumerate()
            .map(|(i, p)| {
                // the way back is not the way there
                let shaky = if f64::from(p[0]) < self.shaky * one.w as f64 { 0.75 } else { 0.0 };
                let off = if one.f > other.f { shaky + if i % 13 == 12 { 1.0 } else { 0.0 } } else { 0.0 };
                [(f64::from(p[0]) + d[0] + off) as f32, (f64::from(p[1]) + d[1]) as f32]
            })
            .collect();
        let kept = self.shot(one.f) == self.shot(other.f); // a cut loses all
        Ok((moved, (0..points.len()).map(|i| i % 11 != 10 && kept).collect()))
    }

    fn boxes_in(&self, small: &Picture) -> Result<Vec<[f32; 4]>, Failed> {
        let k = small.h as f64 / self.h as f64;
        Ok(self.people.iter().filter_map(|p| Scene::place(p, small.f)).map(|b| b.map(|v| v as f32 * k as f32)).collect())
    }

    fn colours(&self, small: &Picture, at: [f32; 4]) -> Result<Vec<f32>, Failed> {
        let at = at.map(f64::from);
        let far = |b: [f64; 4]| b.iter().zip(at).fold(0.0, |sum, (a, b)| sum + (a - b).abs());
        let mut nearest: Option<(f64, usize)> = None;
        for person in &self.people {
            if let Some(b) = self.scaled(person, small)
                && nearest.is_none_or(|(least, _)| far(b) < least)
            {
                nearest = Some((far(b), whole(&person["clothes"])));
            }
        }
        let mut worn = vec![0.0; 192];
        worn[nearest.unwrap().1] = 1.0;
        Ok(worn)
    }

    fn cut(&self, _small: &Picture, at: [f32; 4]) -> Result<[f32; 4], Failed> {
        Ok(at)
    }

    fn read_body(&self, [x0, y0, x1, y1]: [f32; 4], k: f64) -> Result<Read, Failed> {
        let (corner, size) = ([x0 / k as f32, y0 / k as f32].map(f64::from), [x1 - x0, y1 - y0].map(f64::from));
        let more = f64::from(1.0 / k as f32);
        let mut body = Read { xy: [[0.0; 2]; 133], z: [0.0; 133], score: [0.0; 133] };
        for i in 0..133 {
            let u = [(i * 37 % 101) as f64 / 101.0, (i * 53 % 97) as f64 / 97.0];
            body.xy[i] = [corner[0] + u[0] * size[0] * more, corner[1] + u[1] * size[1] * more];
            body.z[i] = (i % 5) as f64 * 0.1;
            body.score[i] = (0.2 + (i * 29 % 80) as f64 / 100.0) as f32;
        }
        Ok(body)
    }

    fn read_hands(&self, _picture: &Picture, body: &mut Read) -> Result<(), Failed> {
        for i in 91..133 {
            body.xy[i] = body.xy[i].map(|v| v + 0.5);
            body.score[i] = body.score[i].min(0.7);
        }
        Ok(())
    }
}

fn mp4(folder: &Path) -> PathBuf {
    let mut video = Vec::new();
    for (kind, inside) in [(&b"ftyp"[..], &b"isom\0\0\0\0"[..]), (b"moov", b"")] {
        video.extend_from_slice(&u32::try_from(8 + inside.len()).unwrap().to_be_bytes());
        video.extend_from_slice(kind);
        video.extend_from_slice(inside);
    }
    let at = folder.join("clip.mp4");
    lay(&at, &video);
    at
}

fn lay(at: &Path, bytes: &[u8]) {
    fs::File::create(at).unwrap().write_all(bytes).unwrap();
}

fn fnv(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// The array of `name` in the file as the recording tells it: its numbers, or their digest.
fn told(file: &[u8], name: &str, want: &Value) -> Value {
    let array = npz::load(file, name).unwrap();
    let dtype = want["dtype"].as_str().unwrap();
    let data: Value = match dtype {
        "int32" | "int64" => json!(array.int64()),
        "float32" => json!(array.floats().iter().map(|&v| f64::from(v as f32)).collect::<Vec<_>>()),
        _ => json!(array.floats()),
    };
    if want.get("digest").is_some() {
        let bytes: Vec<u8> = array.floats().iter().flat_map(|&v| (v as f32).to_le_bytes()).collect();
        json!({"dtype": dtype, "shape": array.shape, "digest": fnv(bytes)})
    } else {
        json!({"dtype": dtype, "shape": array.shape, "data": data})
    }
}

#[test]
fn a_group_is_watched_as_python_watched_it() {
    let (scenes, trace) = (script("scenes.json"), script("group.trace.json"));
    for (s, want) in items(&scenes).iter().zip(items(&trace)) {
        let folder = tempfile::tempdir().unwrap();
        let video = mp4(folder.path());
        let out = folder.path().join("out/clip.npz");
        let span = s.get("span").map(|span| (number(&span[0]), number(&span[1])));
        let name = &s["name"];
        match watch_group(&Scene::of(s), &video, &out, span) {
            Err(failed) => assert_eq!(json!({"raises": failed.name, "words": failed.words}), *want, "{name}"),
            Ok(result) => {
                let mut said = serde_json::to_value(&result).unwrap();
                said.as_object_mut().unwrap().remove("file");
                said.as_object_mut().unwrap().remove("took");
                assert_eq!(said, want["told"], "{name}");
                assert_eq!(fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o600);
                let file = fs::read(&out).unwrap();
                for (array, want) in want["arrays"].as_object().unwrap() {
                    let got = told(&file, array, want);
                    // what the camera did is reckoned by `numpy`'s BLAS in Python: the bound written down for the module
                    if ["flow", "camera_score"].contains(&array.as_str()) {
                        assert_eq!((&got["dtype"], &got["shape"]), (&want["dtype"], &want["shape"]), "{name}: {array}");
                        let far = items(&got["data"]).iter().zip(items(&want["data"])).find(|(a, b)| (number(a) - number(b)).abs() > 1e-9);
                        assert_eq!(far, None, "{name}: {array}");
                    } else {
                        assert_eq!(&got, want, "{name}: {array}");
                    }
                }
            }
        }
    }
}

/// Opens nothing but a whole file of this machine.
#[test]
fn a_link_or_something_else_is_no_video() {
    let folder = tempfile::tempdir().unwrap();
    let scene = Scene::of(&script("scenes.json")[7]);
    let out = folder.path().join("x.npz");
    let refused = |video: &Path| watch_group(&scene, video, &out, None).unwrap_err().words;
    let not_a_file = "a group is read from a file of this machine, and from nothing else";
    let video = mp4(folder.path());
    let link = folder.path().join("link.mp4");
    symlink(&video, &link).unwrap();
    assert_eq!(refused(&link), not_a_file);
    assert_eq!(refused(folder.path()), not_a_file);
    assert_eq!(refused(Path::new("https://example.invalid/clip.mp4")), not_a_file);
    let text = folder.path().join("list.mp4");
    lay(&text, b"#EXTM3U\nhttp://example.invalid/a.ts\n");
    assert_eq!(refused(&text), "this is no video");
    assert!(!out.exists());
}

#[test]
fn a_file_is_there_whole_or_not_at_all() {
    let folder = tempfile::tempdir().unwrap();
    let target = folder.path().join("clip.npz");
    lay(&target, b"old");
    let other = folder.path().join("other");
    lay(&other, b"not mine");
    // what a killed process left, as a link to another file
    symlink(&other, folder.path().join("clip.npz.part")).unwrap();
    let failed = handed_over(&target, |file| {
        file.write_all(b"half")?;
        Err(std::io::Error::other("the disk is full"))
    });
    assert!(failed.is_err());
    assert_eq!(fs::read(&target).unwrap(), b"old");
    assert_eq!(fs::read(&other).unwrap(), b"not mine");
    assert!(!folder.path().join("clip.npz.part").exists());
    handed_over(&target, |file| file.write_all(b"new")).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"new");
    // a link in the place of its folder leads nothing elsewhere
    let away = tempfile::tempdir().unwrap();
    let link = folder.path().join("away");
    symlink(away.path(), &link).unwrap();
    assert!(handed_over(&link.join("clip.npz"), |file| file.write_all(b"x")).is_err());
    assert_eq!(fs::read_dir(away.path()).unwrap().count(), 0);
}

#[test]
fn the_learned_way_reads_as_numpy_reads_it() {
    let want = script("learned.json");
    let way = learned(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stage/dance_sync.npz")).unwrap();
    assert_eq!((way.rows(), way.width), (whole(&want["rows"]), whole(&want["width"])));
    let numbers = |of: &Value| items(of).iter().map(number).collect::<Vec<_>>();
    assert_eq!(way.row(0)[..8], numbers(&want["head"])[..]);
    assert_eq!(way.data[way.data.len() - 8..], numbers(&want["tail"])[..]);
}
