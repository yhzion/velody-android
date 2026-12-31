use crate::args::{Answer, Args, Asked, NotAsked, got};
use crate::arrays::{Array, array};
use serde_json::{Value, json};
use velody_logic::group_watch::{self as rules, Boxed, Look, POINTS, Unfit};
use velody_logic::py::num::to_f32;

fn arg<'a>(args: &'a Args, place: usize, name: &str) -> Result<&'a Value, NotAsked> {
    args.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))
}

fn size(args: &Args, place: usize) -> Result<(usize, usize), NotAsked> {
    args.read::<[usize; 2]>(place, "size", None).map(|[h, w]| (h, w))
}

fn rows<const N: usize>(args: &Args, place: usize, name: &str) -> Result<Vec<[f64; N]>, NotAsked> {
    let array = array(args, place, name)?.float()?;
    array.shaped::<N>(&[N])
}

fn line(args: &Args, place: usize, name: &str) -> Result<Vec<f64>, NotAsked> {
    Ok(array(args, place, name)?.float()?.line()?.to_vec())
}

fn shot(args: &Args, place: usize) -> Result<Vec<i32>, NotAsked> {
    Ok(array(args, place, "shot")?.line()?.iter().map(|&x| x as i32).collect())
}

fn floats(shape: &[usize], data: impl IntoIterator<Item = f64>) -> Value {
    Array::new("float64", shape, data).value()
}

fn boxes_of(array: Array) -> Result<Vec<Boxed>, NotAsked> {
    Ok(array.of("float32")?.shaped::<4>(&[4])?.into_iter().map(|b| b.map(to_f32)).collect())
}

/// `(frame, boxes, clothes)` of every look; the clothes of each are numbers of any length.
fn looks(args: &Args) -> Result<Vec<Look>, NotAsked> {
    let no = || NotAsked("a look is (frame, boxes, clothes)".to_owned());
    let looks = arg(args, 0, "looks")?.as_array().ok_or_else(no)?;
    looks
        .iter()
        .map(|look| {
            let [frame, boxes, worn] = look.as_array().map(Vec::as_slice).unwrap_or(&[]) else { return Err(no()) };
            let frame = frame.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(no)?;
            let boxes = boxes_of(Array::read(boxes)?)?;
            let worn = worn
                .as_array()
                .ok_or_else(no)?
                .iter()
                .map(|one| Ok(Array::read(one)?.data.iter().map(|&v| v as f32).collect()))
                .collect::<Result<_, NotAsked>>()?;
            Ok(Look { frame, boxes, worn })
        })
        .collect()
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "lens" => {
            let (a, b) = (rows::<2>(args, 0, "a")?, rows::<2>(args, 1, "b")?);
            let (flow, score) = rules::lens(&a, &b, size(args, 2)?);
            got(json!([floats(&[4], flow), score]))
        }
        "doubted" => {
            let found =
                rules::doubted(&looks(args)?, &shot(args, 1)?, &rows::<4>(args, 2, "flow")?, &line(args, 3, "score")?, size(args, 4)?);
            Ok(Answer::Got(floats(&[found.len()], found)))
        }
        "shots" => {
            let stamps = array(args, 0, "stamps")?;
            let n = stamps.shape.first().copied().unwrap_or(0);
            let bytes: Vec<u8> = stamps.data.iter().map(|&v| v as u8).collect();
            let Ok((shot, melting)) = rules::shots(&bytes, n, &line(args, 1, "sure")?) else { return Ok(Answer::Raises("ValueError")) };
            let shot = Array::new("int32", &[n], shot.into_iter().map(f64::from)).value();
            let melting = Array::new("bool", &[n], melting.into_iter().map(|m| f64::from(u8::from(m)))).value();
            got(json!([shot, melting]))
        }
        "ways" => {
            let who = rules::ways(&looks(args)?, &shot(args, 1)?, &rows::<4>(args, 2, "flow")?, &line(args, 3, "score")?, size(args, 4)?);
            got(who.into_iter().map(|(n, there)| json!([n, there])).collect::<Vec<_>>())
        }
        "measured" => {
            let xy = array(args, 0, "xy")?.float()?;
            let n = xy.shape.first().copied().unwrap_or(0);
            let xy: Vec<[[f64; 2]; POINTS]> = crate::arrays::pairs(xy.shaped::<{ 2 * POINTS }>(&[POINTS, 2])?);
            let score = array(args, 1, "score")?;
            if score.shape != [n, POINTS] {
                return Err(NotAsked("scores of another shape".to_owned()));
            }
            let score: Vec<[f32; POINTS]> = score.data.as_chunks::<POINTS>().0.iter().map(|row| row.map(|v| v as f32)).collect();
            let (score, own) = rules::measured(&xy, &score, &boxes_of(array(args, 2, "boxes")?)?, size(args, 3)?);
            let score = Array::new("float32", &[n, POINTS], score.iter().flatten().map(|&v| f64::from(v))).value();
            let own = Array::new("bool", &[n], own.into_iter().map(|m| f64::from(u8::from(m)))).value();
            got(json!([score, own]))
        }
        "contained" => {
            let bytes = args.bytes(0, "f")?;
            let size = bytes.len() as u64;
            match rules::contained(&mut std::io::Cursor::new(bytes), size) {
                Ok(()) => Ok(Answer::Got(Value::Null)),
                Err(Unfit::Told(words)) => Ok(Answer::Says("ValueError", words.to_owned())),
                Err(Unfit::Read(wrong)) => Ok(Answer::Says("OSError", wrong.to_string())),
            }
        }
        other => Err(NotAsked(format!("unknown function {other}"))),
    }
}
