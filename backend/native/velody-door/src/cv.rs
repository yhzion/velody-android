//! `cv`: pictures in and out as numpy has them.

use crate::args::{Args, Asked, NotAsked, got};
use crate::arrays::Array;
use serde_json::{Value, json};
use velody_logic::cv::{Bgr, Gray, Image, colour, draw, features, flow, resize, warp};

fn no(why: &str) -> NotAsked {
    NotAsked(why.to_owned())
}

fn value<'a>(args: &'a Args, place: usize, name: &str) -> Result<&'a Value, NotAsked> {
    args.arg(place, name, None).ok_or_else(|| no("too few arguments"))
}

fn picture<const C: usize>(args: &Args, place: usize) -> Result<Image<C>, NotAsked> {
    let array = Array::read(value(args, place, "picture")?)?;
    let &[high, wide, ..] = array.shape.as_slice() else { return Err(no("no picture")) };
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a case holds bytes")]
    let bytes = array.data.iter().map(|&v| v as u8).collect();
    Image::new(wide, high, bytes).ok_or_else(|| no("no picture of that size"))
}

fn shown<const C: usize>(made: Option<Image<C>>) -> Asked {
    let made = made.ok_or_else(|| no("nothing was made"))?;
    let shape = if C == 1 { vec![made.high(), made.wide()] } else { vec![made.high(), made.wide(), C] };
    got(Array::new("uint8", &shape, made.bytes().iter().copied().map(f64::from)).value())
}

fn singles(shape: &[usize], data: impl IntoIterator<Item = f32>) -> Value {
    Array::new("float32", shape, data.into_iter().map(f64::from)).value()
}

fn cut(args: &Args) -> Result<warp::Cut, NotAsked> {
    Ok(warp::Cut {
        k: args.read(1, "k", None)?,
        by: args.read(2, "by", None)?,
        wide: args.read(3, "wide", None)?,
        high: args.read(4, "high", None)?,
    })
}

fn points(args: &Args, place: usize) -> Result<Vec<[f32; 2]>, NotAsked> {
    let rows = Array::read(value(args, place, "points")?)?.shaped::<2>(&[2])?;
    Ok(rows.into_iter().map(|row| row.map(velody_logic::py::num::to_f32)).collect())
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "linear_by" => shown(resize::linear_by(&picture::<3>(args, 0)?, args.read(1, "k", None)?)),
        "linear" => shown(resize::linear(&picture::<3>(args, 0)?, args.read(1, "wide", None)?, args.read(2, "high", None)?)),
        "area_by" => shown(resize::area_by(&picture::<3>(args, 0)?, args.read(1, "k", None)?)),
        "area_to" => shown(resize::area_to(&picture::<3>(args, 0)?, args.read(1, "wide", None)?, args.read(2, "high", None)?)),
        "warp_linear" => shown(warp::linear(&picture::<3>(args, 0)?, cut(args)?)),
        "warp_cubic" => shown(warp::cubic(&picture::<3>(args, 0)?, cut(args)?)),
        "gray" => shown(Some(colour::gray(&picture::<3>(args, 0)?))),
        "histogram" => got(singles(&[192], colour::histogram(picture::<3>(args, 0)?.rows().flatten()))),
        "sharpness" => got(json!(f64::from(colour::sharpness(&picture::<1>(args, 0)?)))),
        "corners" => {
            let gray: Gray = picture(args, 0)?;
            got(singles(&[gray.high(), gray.wide()], features::corners(&gray)))
        }
        "features" => {
            let (gray, mask): (Gray, Gray) = (picture(args, 0)?, picture(args, 4)?);
            let found = features::features(
                &gray,
                args.read(1, "most", None)?,
                args.read(2, "quality", None)?,
                args.read(3, "apart", None)?,
                mask.bytes(),
            );
            got(singles(&[found.len(), 2], found.into_flattened()))
        }
        "flow" => {
            let (one, other) = (picture(args, 0)?, picture(args, 1)?);
            let (side, levels) = (args.read(3, "side", None)?, args.read(4, "levels", None)?);
            let sizes = |gray| flow::Sizes::new(gray, side, levels);
            let seen = flow::flow(&sizes(&one), &sizes(&other), &points(args, 2)?).ok_or_else(|| no("two sizes"))?;
            let found: Vec<bool> = seen.iter().map(|(_, found)| *found).collect();
            got(json!([singles(&[seen.len(), 2], seen.into_iter().flat_map(|(at, _)| at)), found]))
        }
        "label" => {
            let mut on: Bgr = picture(args, 0)?;
            let (x, y): (usize, usize) = (args.read(2, "x", None)?, args.read(3, "y", None)?);
            draw::label(&mut on, &args.text(1, "text")?, (x, y), [0, 255, 255]);
            shown(Some(on))
        }
        "frame" => {
            let mut on: Bgr = picture(args, 0)?;
            draw::frame(&mut on, args.read(1, "box", None)?, [0, 255, 0]);
            shown(Some(on))
        }
        _ => Err(NotAsked(format!("no such function: {name}"))),
    }
}
