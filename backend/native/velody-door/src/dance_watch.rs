//! `dance_watch`: what the watcher works out, asked with arrays as numpy has them.

use crate::args::{Args, Asked, NotAsked, got};
use crate::arrays::Array;
use serde_json::{Value, json};
use velody_logic::cv::Image;
use velody_logic::dance_watch::{self as rules, Aim, Body, FINGERS, HANDS, POINTS};
use velody_logic::np::N;
use velody_logic::py::num::to_f32;
use velody_logic::watch::{self, Place, Track};

fn no(why: &str) -> NotAsked {
    NotAsked(why.to_owned())
}

fn array(args: &Args, place: usize) -> Result<Array, NotAsked> {
    Array::read(args.arg(place, "array", None).ok_or_else(|| no("too few arguments"))?)
}

fn bytes<const C: usize>(args: &Args, place: usize) -> Result<Image<C>, NotAsked> {
    let array = array(args, place)?;
    let &[high, wide, ..] = array.shape.as_slice() else { return Err(no("no picture")) };
    Image::new(wide, high, array.data.iter().map(|&v| v as u8).collect()).ok_or_else(|| no("no picture of that size"))
}

/// The rows of an array, in its own precision.
fn places(array: &Array) -> Result<Vec<Place>, NotAsked> {
    let kind = if array.dtype == "float32" { N::single } else { N::double };
    Ok(array.shaped::<4>(&[4])?.into_iter().map(|row| row.map(kind)).collect())
}

fn singles(array: &Array) -> Vec<f32> {
    array.data.iter().copied().map(to_f32).collect()
}

/// Every look: the boxes, `float32`, and what each wears.
struct Looks {
    boxes: Vec<Vec<[f64; 4]>>,
    worn: Vec<Vec<Vec<f32>>>,
}

fn looks(args: &Args) -> Result<Looks, NotAsked> {
    let given = args.arg(0, "looks", None).and_then(Value::as_array).ok_or_else(|| no("no looks"))?;
    let (mut boxes, mut worn) = (Vec::new(), Vec::new());
    for look in given {
        let one = |n: usize| Array::read(look.get(n).ok_or_else(|| no("no look"))?);
        boxes.push(one(0)?.shaped::<4>(&[4])?);
        let clothes = one(1)?;
        worn.push(singles(&clothes).chunks(192).map(<[f32]>::to_vec).collect());
    }
    Ok(Looks { boxes, worn })
}

fn tracks(looks: &Looks) -> Vec<Track> {
    let seen: Vec<watch::Seen<'_>> = looks.boxes.iter().zip(&looks.worn).map(|(b, w)| (b.as_slice(), w.as_slice())).collect();
    watch::follow(&seen, true)
}

fn body(array: &Array, score: &Array) -> Result<Body, NotAsked> {
    let mut out = Body { xy: [[0.0; 2]; POINTS], z: [0.0; POINTS], score: [0.0; POINTS] };
    for (to, from) in out.xy.iter_mut().zip(array.shaped::<2>(&[2])?) {
        *to = from;
    }
    for (to, from) in out.score.iter_mut().zip(singles(score)) {
        *to = from;
    }
    Ok(out)
}

fn aimed(aim: &Aim) -> Value {
    json!([aim.cut.k, aim.cut.by, aim.corner, aim.k])
}

fn floats(shape: &[usize], data: impl IntoIterator<Item = f64>) -> Value {
    Array::floats(shape, data)
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "pace" => got(rules::pace(args.read(0, "fps", None)?, args.read(1, "wanted", None)?)),
        "lower" => got(rules::lower(&bytes::<3>(args, 0)?)),
        "colours" => {
            let worn = rules::colours(&bytes::<3>(args, 0)?, *places(&array(args, 1)?)?.first().ok_or_else(|| no("no box"))?);
            got(Array::new("float32", &[worn.len()], worn.into_iter().map(f64::from)).value())
        }
        "follow" => got(tracks(&looks(args)?).into_iter().map(|t| json!([t.at, t.boxes])).collect::<Vec<_>>()),
        "central" => {
            let boxed = *places(&array(args, 0)?)?.first().ok_or_else(|| no("no box"))?;
            got(rules::central(boxed, &places(&array(args, 1)?)?, args.read(2, "shape", None)?))
        }
        "centre" => {
            let looks = looks(args)?;
            let (who, boxes) = rules::centre(&tracks(&looks), &looks.boxes, args.read(1, "shape", None)?);
            got(json!([who, floats(&[boxes.len(), 4], boxes.into_iter().flatten())]))
        }
        "cut_out" => {
            let boxed = *places(&array(args, 0)?)?.first().ok_or_else(|| no("no box"))?;
            got(aimed(&rules::aim(boxed, args.read(1, "size", None)?)))
        }
        "read_body" => {
            let [x, y, z] = [array(args, 0)?, array(args, 1)?, array(args, 2)?].map(|a| singles(&a));
            let read = rules::body([&x, &y, &z], args.read(3, "corner", None)?, args.read(4, "k", None)?, args.read(5, "size", None)?);
            got(json!([
                floats(&[POINTS, 2], read.xy.into_iter().flatten()),
                floats(&[POINTS], read.z),
                floats(&[POINTS], read.score.map(f64::from))
            ]))
        }
        "read_hands" => {
            let mut read = body(&array(args, 0)?, &array(args, 1)?)?;
            let (single, size): (bool, (usize, usize)) = (args.read(4, "single", None)?, args.read(5, "size", None)?);
            let clear = if single { f64::from(0.3_f32) } else { 0.3 };
            let seen = read.score.map(|v| f64::from(v) > clear);
            let (x, y) = (singles(&array(args, 2)?), singles(&array(args, 3)?));
            let whole = read.xy;
            let mut told = Vec::new();
            for ((hand, x), y) in HANDS.into_iter().zip(x.chunks_exact(x.len() / 2)).zip(y.chunks_exact(y.len() / 2)) {
                let aim = rules::hand(&whole, &seen, hand, size);
                let points = read.xy.get_mut(hand.0..hand.0 + FINGERS).unwrap_or_default();
                told.push(json!([aimed(&aim), rules::grasp(points, [x, y], &aim)]));
            }
            got(json!([told, floats(&[POINTS, 2], read.xy.into_iter().flatten())]))
        }
        "told" => {
            let (xy, score) = (array(args, 0)?, array(args, 1)?);
            let one = |a: &Array, wide: usize, n: usize| Array {
                dtype: a.dtype.clone(),
                shape: if wide == 2 { vec![POINTS, 2] } else { vec![POINTS] },
                data: a.data.iter().skip(n * POINTS * wide).take(POINTS * wide).copied().collect(),
            };
            let bodies = (0..score.shape.first().copied().unwrap_or(0))
                .map(|n| body(&one(&xy, 2, n), &one(&score, 1, n)))
                .collect::<Result<Vec<_>, _>>()?;
            let told = rules::told(bodies.iter().map(|b| (&b.xy, &b.score)), args.read(2, "there", None)?, score.dtype == "float32");
            got(json!({"seen": told.seen, "whole": told.whole, "back": told.back}))
        }
        "moved" => got(rules::moved(&bytes(args, 0)?, &bytes(args, 1)?, &array(args, 2)?.shaped::<4>(&[4])?)),
        _ => Err(NotAsked(format!("no such function: {name}"))),
    }
}
