use crate::args::{Answer, Args, Asked, NotAsked, got};
use crate::arrays::{Array, array, field, floats, pairs};
use crate::skeleton::{fault, lengths_of, rotations, turns, unit, vectors_of};
use serde_json::{Value, json};
use velody_logic::motion::{self, Dance, Points, Pose, SIZE, Unread};
use velody_logic::series::V3;
use velody_logic::skeleton::{Posture, Turns};

fn vectors(args: &Args, place: usize, name: &str) -> Result<Vec<V3>, NotAsked> {
    floats(args, place, name)?.shaped::<3>(&[3])
}

fn vector_rows(a: &Value) -> Result<Vec<V3>, NotAsked> {
    Array::read(a)?.float()?.shaped::<3>(&[3])
}

/// A dict of joints as `places` answers it, the ones `poses` reads.
fn joints(of: &Value) -> Result<Vec<Posture>, NotAsked> {
    let read = |name: &str| vector_rows(of.get(name).ok_or_else(|| NotAsked(format!("no joint {name}")))?);
    let waist = read("waist")?;
    let n = waist.len();
    let mut out = vec![Posture::default(); n];
    let mut put = |name: &str, set: fn(&mut Posture, V3)| -> Result<(), NotAsked> {
        let rows = read(name)?;
        if rows.len() != n {
            return Err(NotAsked("joints that are not as many".to_owned()));
        }
        out.iter_mut().zip(rows).for_each(|(p, v)| set(p, v));
        Ok(())
    };
    put("waist", |p, v| p.waist = v)?;
    put("hips", |p, v| p.hips = v)?;
    put("neck", |p, v| p.neck = v)?;
    put("head", |p, v| p.head = v)?;
    put("shoulderL", |p, v| p.side[0].shoulder = v)?;
    put("shoulderR", |p, v| p.side[1].shoulder = v)?;
    put("hipL", |p, v| p.side[0].hip = v)?;
    put("hipR", |p, v| p.side[1].hip = v)?;
    put("elbowL", |p, v| p.side[0].elbow = v)?;
    put("elbowR", |p, v| p.side[1].elbow = v)?;
    put("wristL", |p, v| p.side[0].wrist = v)?;
    put("wristR", |p, v| p.side[1].wrist = v)?;
    put("kneeL", |p, v| p.side[0].knee = v)?;
    put("kneeR", |p, v| p.side[1].knee = v)?;
    put("ankleL", |p, v| p.side[0].ankle = v)?;
    put("ankleR", |p, v| p.side[1].ankle = v)?;
    put("tipL", |p, v| p.side[0].tip = v)?;
    put("tipR", |p, v| p.side[1].tip = v)?;
    Ok(out)
}

fn rows_value<const N: usize>(rows: Result<Vec<[f64; N]>, velody_logic::series::Fault>) -> Asked {
    match rows {
        Ok(rows) => got(Array::rows(&rows)),
        Err(wrong) => Ok(fault(wrong)),
    }
}

fn poses(args: &Args) -> Asked {
    let joint = joints(args.arg(0, "joint", None).ok_or_else(|| NotAsked("no joints".to_owned()))?)?;
    let (face, crown) = (vectors(args, 1, "face")?, vectors(args, 2, "crown")?);
    let feet = args.arg(3, "feet", None).ok_or_else(|| NotAsked("no feet".to_owned()))?;
    let foot = |s: &str| vector_rows(feet.get(s).ok_or_else(|| NotAsked(format!("no foot {s}")))?);
    let (left, right) = (foot("L")?, foot("R")?);
    if [face.len(), crown.len(), left.len(), right.len()] != [joint.len(); 4] {
        return Err(NotAsked("rows that are not as many".to_owned()));
    }
    let feet: Vec<[V3; 2]> = left.into_iter().zip(right).map(|(l, r)| [l, r]).collect();
    let floor = match args.arg(4, "floor", None) {
        None | Some(Value::Null) => None,
        Some(_) => Some(args.number(4, "floor")?),
    };
    rows_value(motion::poses(&joint, &face, &crown, &feet, floor))
}

fn small(args: &Args, place: usize, name: &str, limit: i64) -> Result<i64, NotAsked> {
    let value = args.integer(place, name, None)?;
    if value.unsigned_abs() > limit.unsigned_abs() {
        return Err(NotAsked(format!("{name} beyond {limit}")));
    }
    Ok(value)
}

fn frames_of(args: &Args, place: usize, name: &str) -> Result<f64, NotAsked> {
    let frames = args.number(place, name)?;
    if frames.abs() > 1e4 {
        return Err(NotAsked("a bell of more than ten thousand frames".to_owned()));
    }
    Ok(frames)
}

fn smooth(args: &Args) -> Asked {
    let rows = floats(args, 0, "rows")?;
    let frames = frames_of(args, 1, "frames")?;
    let &[_, width] = rows.shape.as_slice() else { return Err(NotAsked("rows are not a table".to_owned())) };
    macro_rules! widths {
        ($($n:literal),*) => {
            match width {
                $($n => rows_value(motion::smooth::<$n>(&rows.chunks::<$n>()?, frames)),)*
                _ => Err(NotAsked(format!("rows of {width}"))),
            }
        };
    }
    widths!(1, 2, 3, 4, 6, 12, 58)
}

fn poses_of(args: &Args, place: usize, name: &str) -> Result<Vec<Pose>, NotAsked> {
    floats(args, place, name)?.shaped::<SIZE>(&[SIZE])
}

/// `at`, the seconds of the counts, which only rise.
fn times(args: &Args, place: usize, name: &str) -> Result<Vec<f64>, NotAsked> {
    let at = array(args, place, name)?;
    let at = at.line()?.to_vec();
    rising(&at)?;
    Ok(at)
}

fn rising(at: &[f64]) -> Result<(), NotAsked> {
    if at.iter().any(|t| t.is_nan()) || at.windows(2).any(|w| w[0] > w[1]) {
        return Err(NotAsked("times that do not rise".to_owned()));
    }
    Ok(())
}

/// The fields of a body that `her`, `whole` and `fingers` read; what is not there is empty.
struct Held {
    t: Vec<f64>,
    way: Vec<V3>,
    turns: Vec<Turns>,
    sure: Vec<f64>,
    hands: Vec<[f64; 12]>,
}

impl Held {
    fn read(args: &Args) -> Result<Held, NotAsked> {
        let body = args.arg(0, "body", None).ok_or_else(|| NotAsked("no body".to_owned()))?;
        let line = |name: &str| -> Result<Vec<f64>, NotAsked> {
            let a = field(body, name)?.float()?;
            Ok(a.line()?.to_vec())
        };
        let optional = |name: &str| body.get(name).is_some();
        let t = line("t")?;
        rising(&t)?;
        let way = if optional("way") { field(body, "way")?.float()?.shaped::<3>(&[3])? } else { Vec::new() };
        let turned = if optional("turns") { turns(&field(body, "turns")?.float()?)? } else { Vec::new() };
        let sure = if optional("sure") { line("sure")? } else { Vec::new() };
        let hands = if optional("hands") { field(body, "hands")?.float()?.shaped::<12>(&[12])? } else { Vec::new() };
        Ok(Held { t, way, turns: turned, sure, hands })
    }

    fn dance(&self) -> Dance<'_> {
        Dance { t: &self.t, way: &self.way, turns: &self.turns, sure: &self.sure, hands: &self.hands }
    }
}

fn her(args: &Args) -> Asked {
    let body = Held::read(args)?;
    let lengths = lengths_of(args, 1)?;
    let at = times(args, 2, "at")?;
    let (one, counts) = (small(args, 3, "one", 10_000_000)?, small(args, 4, "counts", 5_000)?);
    if body.way.len() != body.turns.len() || body.way.is_empty() && !body.t.is_empty() {
        return Err(NotAsked("a way that is not as long as the turns".to_owned()));
    }
    rows_value(motion::her(&body.dance(), &lengths, &at, one, counts))
}

fn whole(args: &Args) -> Asked {
    let body = Held::read(args)?;
    let lengths = lengths_of(args, 1)?;
    let at = times(args, 2, "at")?;
    let n = body.t.len();
    if [body.way.len(), body.turns.len()] != [n; 2] || at.len() > 100_000 {
        return Err(NotAsked("a body with rows that are not as many".to_owned()));
    }
    match motion::whole(&body.dance(), &lengths, &at) {
        Ok((first, rows, spans)) => got((first, Array::rows(&rows), spans)),
        Err(wrong) => Ok(fault(wrong)),
    }
}

fn fingers(args: &Args) -> Asked {
    let body = Held::read(args)?;
    let at = times(args, 1, "at")?;
    let (one, counts) = (small(args, 2, "one", 10_000_000)?, small(args, 3, "counts", 5_000)?);
    match motion::fingers(&body.dance(), &at, one, counts) {
        Ok(keys) => got(Array::new("uint8", &[keys.len(), 2, 6], keys.iter().flatten().flatten().map(|&v| f64::from(v))).value()),
        Err(wrong) => Ok(fault(wrong)),
    }
}

/// Rows of a pose, or of one number each (as a test gives them).
fn hits(args: &Args) -> Asked {
    let rows = floats(args, 0, "rows")?;
    let arms = floats(args, 1, "arms")?;
    let turning = floats(args, 2, "turning")?;
    let keys = small(args, 3, "keys", 10_000)?;
    let hold = if args.arg(4, "hold", None).is_some() { args.number(4, "hold")? } else { 0.3 };
    let &[_, width] = rows.shape.as_slice() else { return Err(NotAsked("rows are not a table".to_owned())) };
    let &[_, arm] = arms.shape.as_slice() else { return Err(NotAsked("arms are not a table".to_owned())) };
    macro_rules! widths {
        ($(($n:literal, $m:literal)),*) => {
            match (width, arm) {
                $(($n, $m) => rows_value(motion::hits(&rows.chunks::<$n>()?, &arms.chunks::<$m>()?, turning.line()?, keys, hold)),)*
                _ => Err(NotAsked(format!("rows of {width}, arms of {arm}"))),
            }
        };
    }
    widths!((58, 12), (1, 12), (1, 1), (58, 1))
}

fn bytes_of(args: &Args) -> Result<Vec<u8>, NotAsked> {
    let a = array(args, 0, "a")?;
    if a.dtype != "uint8" {
        return Err(NotAsked("not bytes".to_owned()));
    }
    Ok(a.data.iter().map(|&v| v as u8).collect())
}

fn joints_of(args: &Args) -> Asked {
    let xy = pairs::<133, 266>(floats(args, 0, "xy")?.shaped::<266>(&[133, 2])?);
    let sure = floats(args, 1, "sure")?.shaped::<133>(&[133])?;
    if xy.len() != sure.len() {
        return Err(NotAsked("pictures that are not as many".to_owned()));
    }
    let (values, told): (Vec<_>, Vec<_>) = xy.iter().zip(&sure).map(|(xy, sure)| motion::joints(xy, sure)).unzip();
    let shape = [xy.len(), 2, 5, 3];
    got((
        Array::floats(&shape, values.iter().flatten().flatten().flatten().copied()),
        Array::new("bool", &shape, told.iter().flatten().flatten().flatten().map(|&v| f64::from(u8::from(v)))).value(),
    ))
}

struct Kept {
    t: Vec<f64>,
    xy: Vec<[[f64; 2]; 133]>,
    score: Vec<[f64; 133]>,
    who: Vec<f64>,
    video: Vec<f64>,
}

/// The points of a dance; `None` for none and for broken ones, of which `bends` tells nothing.
fn kept(points: &Value) -> Option<Kept> {
    let line = |name: &str| field(points, name).ok().filter(|a| a.shape.len() <= 1 || a.shape.iter().product::<usize>() == a.data.len());
    let (t, xyz, score, who, video) = (line("t")?, line("xyz")?, line("score")?, line("who")?, line("video")?);
    let n = t.data.len();
    if n == 0 || t.shape != [n] || xyz.shape != [n, 133, 3] || score.shape != [n, 133] || who.shape != [n] || video.shape != [n] {
        return None;
    }
    let xy = xyz.data.as_chunks::<399>().0.iter().map(|row| std::array::from_fn(|k| [row[3 * k], row[3 * k + 1]])).collect();
    let score = score.shaped::<133>(&[133]).ok()?;
    Some(Kept { t: t.data, xy, score, who: who.data, video: video.data })
}

fn bends(args: &Args) -> Asked {
    let points = args.arg(0, "points", None).ok_or_else(|| NotAsked("no points".to_owned()))?;
    let times = array(args, 1, "times")?;
    let times = times.line()?;
    let held = kept(points);
    let points = held.as_ref().map(|k| Points { t: &k.t, xy: &k.xy, score: &k.score, who: &k.who, video: &k.video });
    let keys = motion::bends(points.as_ref(), times);
    got(Array::new("uint8", &[keys.len(), 2, 5, 3], keys.iter().flatten().map(|&v| f64::from(v))).value())
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "unit" => unit(args),
        "rotations" => rotations(args, "a", motion::rotations),
        "poses" => poses(args),
        "smooth" => smooth(args),
        "cut" => {
            let rows = poses_of(args, 0, "rows")?;
            let (fps, start) = (args.number(1, "fps")?, args.number(2, "start")?);
            let counts = small(args, 3, "counts", 100_000)?;
            rows_value(motion::cut(&rows, fps, start, counts, args.number(4, "seconds")?))
        }
        "pack" => got(motion::pack(&poses_of(args, 0, "rows")?)),
        "unpack" => match motion::unpack(&args.text(0, "text")?) {
            Ok(rows) => got(Array::rows(&rows)),
            Err(Unread::Value) => Ok(Answer::Raises("ValueError")),
            Err(Unread::Base64(why)) => Ok(Answer::Says("Error", why.to_owned())),
            Err(Unread::Letters(n)) => Ok(Answer::Says(
                "Error",
                format!("Invalid base64-encoded string: number of data characters ({n}) cannot be 1 more than a multiple of 4"),
            )),
        },
        "_arm" => {
            let (hand, shoulder, elbow) = (vectors(args, 0, "hand")?, vectors(args, 1, "shoulder")?, vectors(args, 2, "elbow")?);
            let (o, wide, long) = (args.number(3, "o")?, args.number(4, "wide")?, args.number(5, "long")?);
            if [shoulder.len(), elbow.len()] != [hand.len(); 2] {
                return Err(NotAsked("rows that are not as many".to_owned()));
            }
            let (upper, fore): (Vec<V3>, Vec<V3>) =
                hand.iter().zip(&shoulder).zip(&elbow).map(|((h, s), e)| motion::arm(*h, *s, *e, o, wide, long)).unzip();
            got((Array::rows(&upper), Array::rows(&fore)))
        }
        "_facing" => {
            let ahead = floats(args, 0, "ahead")?;
            let (ahead, _) = vectors_of(&ahead)?;
            match motion::facing(&ahead, small(args, 1, "keys", 10_000)?) {
                Ok((turn, back)) => got((Array::floats(&[turn.len()], turn), Array::floats(&[back.len()], back))),
                Err(wrong) => Ok(fault(wrong)),
            }
        }
        "_louder" => {
            let v = vectors(args, 0, "v")?;
            rows_value(motion::louder(&v, args.number(1, "by")?, small(args, 2, "keys", 5_000)?))
        }
        "_hits" => hits(args),
        "her" => her(args),
        "whole" => whole(args),
        "moments" => {
            let at = times(args, 0, "at")?;
            match motion::moments(&at, small(args, 1, "one", 10_000_000)?, small(args, 2, "counts", 100_000)?) {
                Ok(t) => got(Array::floats(&[t.len()], t)),
                Err(wrong) => Ok(fault(wrong)),
            }
        }
        "fingers" => fingers(args),
        "pack_fingers" | "pack_bends" => got(json!(motion::pack_bytes(&bytes_of(args)?))),
        "_joints" => joints_of(args),
        "bends" => bends(args),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
