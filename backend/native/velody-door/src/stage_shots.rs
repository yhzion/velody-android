//! Arrays come as `{"$array": ...}`; a shape that no caller passes is not asked.

use crate::args::{Args, Asked, NotAsked};
use crate::arrays::Array;
use crate::helpers::{answer, map};
use serde_json::{Map, Value, json};
use velody_logic::stage_shots::{self, BODY, Points};

fn array(of: Option<&Value>, name: &str) -> Result<Array, NotAsked> {
    Array::read(of.ok_or_else(|| NotAsked(format!("missing {name}")))?)
}

fn pictures<const N: usize>(rows: &Array) -> Result<Vec<[f64; N]>, NotAsked> {
    rows.chunks::<N>()
}

/// Of every picture: the points of the body and feet, and how sure each is.
type Bodies = (Vec<[[f64; 2]; BODY]>, Vec<[f64; BODY]>);

fn bodies(xy: &Array, score: &Array) -> Result<Bodies, NotAsked> {
    let xy = xy.shaped::<46>(&[BODY, 2])?;
    let xy = xy.iter().map(|row| std::array::from_fn(|i| row.as_chunks::<2>().0.get(i).copied().unwrap_or_default())).collect();
    Ok((xy, score.shaped::<BODY>(&[BODY])?))
}

fn whole(values: &Array) -> Vec<i64> {
    values.data.iter().map(|&x| x as i64).collect()
}

fn framed(args: &Args) -> Asked {
    let (xy, score) = bodies(&array(args.arg(0, "xy", None), "xy")?, &array(args.arg(1, "score", None), "score")?)?;
    let boxes = pictures::<4>(&array(args.arg(2, "box", None), "box")?)?;
    let size = array(args.arg(3, "size", None), "size")?;
    let &[high, wide] = size.line()? else { return Err(NotAsked("a size of another shape".to_owned())) };
    if xy.len() != score.len() || xy.len() != boxes.len() {
        return Err(NotAsked("arrays of different lengths".to_owned()));
    }
    answer(stage_shots::framed(&xy, &score, &boxes, [high, wide]).map(|rows| Array::rows(&rows)))
}

fn changes(args: &Args) -> Asked {
    args.json_keys()?;
    let points = args.arg(0, "points", None).and_then(Value::as_object).ok_or_else(|| NotAsked("no points".to_owned()))?;
    let of = |name| array(points.get(name), name);
    let (t, xyz, score) = (of("t")?, of("xyz")?, of("score")?);
    let (boxes, video, who, size) = (of("box")?, of("video")?, of("who")?, of("size")?);
    let n = t.data.len();
    if xyz.shape != [n, 133, 3] || score.shape != [n, 133] || boxes.shape != [n, 4] || video.shape != [n] || who.shape != [n] {
        return Err(NotAsked("arrays that are not of the same pictures".to_owned()));
    }
    let (video, who) = (whole(&video), whole(&who));
    let points = Points { t: &t.data, xyz: &xyz.data, score: &score.data, boxes: &boxes.data, video: &video, who: &who, size: &size.data };
    let phrases = args.read::<Vec<(f64, f64)>>(1, "phrases", None)?;
    let videos = args.read::<Vec<Value>>(2, "videos", None)?;
    answer(stage_shots::changes(&points, &phrases, &videos).map(|(rows, refused)| {
        let rows: Vec<Value> = rows
            .iter()
            .map(|r| {
                json!([stage_shots::SUBJECT, r.start_ms, r.end_ms, r.kind, r.video, r.begins, r.mirrored, r.before, r.after, r.confidence])
            })
            .collect();
        let refused: Map<String, Value> = refused.into_iter().map(|(why, count)| (why.to_owned(), count.into())).collect();
        (rows, refused)
    }))
}

/// Python gives a time back as it came, also a truth value; no dance holds one.
fn heard(args: &Args) -> Asked {
    let head = map(args, 0, "head")?;
    let parts = head.get("parts").and_then(Value::as_array).into_iter().flatten();
    let mut places = parts.filter_map(|part| part.get("places").and_then(Value::as_array)).flatten();
    if places.any(|place| place.get("at").is_some_and(Value::is_boolean)) {
        return Err(NotAsked("a truth value for a time".to_owned()));
    }
    answer(stage_shots::phrases(&head))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_swings" => {
            let v = array(args.arg(0, "v", None), "v")?.float()?;
            answer(stage_shots::swings(v.line()?, args.number(1, "least")?))
        }
        "_phrases" => heard(args),
        "_framed" => framed(args),
        "_changes" => changes(args),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
