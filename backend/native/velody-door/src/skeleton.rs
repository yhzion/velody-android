use crate::args::{Answer, Args, Asked, NotAsked, got};
use crate::arrays::{Array, array, field, floats, pairs};
use serde_json::{Map, Value, json};
use velody_logic::series::{Fault, M3, V3};
use velody_logic::skeleton::{self, Body, Lengths, Posture, Seen, Turns};

pub(crate) fn fault(fault: Fault) -> Answer {
    Answer::Raises(fault.name())
}

/// Rows of an array whose last axis is 3, and the shape before it.
pub(crate) fn vectors_of(a: &Array) -> Result<(Vec<V3>, &[usize]), NotAsked> {
    match a.shape.split_last() {
        Some((&3, before)) => Ok((a.data.as_chunks::<3>().0.to_vec(), before)),
        _ => Err(NotAsked(format!("vectors of {:?}", a.shape))),
    }
}

fn matrices_value(before: &[usize], matrices: impl Iterator<Item = M3>) -> Value {
    let mut shape = before.to_vec();
    shape.extend([3, 3]);
    Array::floats(&shape, matrices.flatten().flatten())
}

/// `unit` of rows of 2 or 3 numbers.
pub(crate) fn unit(args: &Args) -> Asked {
    let v = floats(args, 0, "v")?;
    let data: Vec<f64> = match v.shape.last() {
        Some(2) => v.data.as_chunks::<2>().0.iter().flat_map(|&v| velody_logic::series::unit(v)).collect(),
        Some(3) => v.data.as_chunks::<3>().0.iter().flat_map(|&v| velody_logic::series::unit(v)).collect(),
        _ => return Err(NotAsked("rows of another width than 2 or 3".to_owned())),
    };
    got(Array::floats(&v.shape, data))
}

pub(crate) fn rotations(args: &Args, name: &str, turn: fn(V3) -> M3) -> Asked {
    let r = floats(args, 0, name)?;
    let (rows, before) = vectors_of(&r)?;
    got(matrices_value(before, rows.into_iter().map(turn)))
}

/// Two arrays of vectors that numpy would lay over each other: as long as each other, or one of them a single vector.
fn two(args: &Args, names: [&str; 2], f: fn(V3, V3) -> M3) -> Asked {
    let (a, b) = (floats(args, 0, names[0])?, floats(args, 1, names[1])?);
    let ((a, before_a), (b, before_b)) = (vectors_of(&a)?, vectors_of(&b)?);
    let before = if before_a == before_b || before_b.is_empty() {
        before_a
    } else if before_a.is_empty() {
        before_b
    } else {
        return Err(NotAsked("vectors that do not lie over each other".to_owned()));
    };
    let count = before.iter().product::<usize>();
    let at = |v: &[V3], i: usize| v[if v.len() == 1 { 0 } else { i }];
    got(matrices_value(before, (0..count).map(|i| f(at(&a, i), at(&b, i)))))
}

fn soft(args: &Args) -> Result<Answer, NotAsked> {
    let v = floats(args, 0, "v")?;
    let frames = args.number(1, "frames")?;
    if frames.abs() > 1e4 {
        return Err(NotAsked("a bell of more than ten thousand frames".to_owned()));
    }
    let n = *v.shape.first().ok_or_else(|| NotAsked("a single number".to_owned()))?;
    let columns = v.shape.iter().skip(1).product::<usize>();
    if columns == 0 {
        return Err(NotAsked("rows without numbers".to_owned()));
    }
    let mut out = vec![0.0; v.data.len()];
    let mut length = n;
    for c in 0..columns {
        let column: Vec<f64> = v.data.iter().skip(c).step_by(columns).copied().collect();
        let new = match skeleton::soft(&column, frames) {
            Ok(new) => new,
            Err(wrong) => return Ok(fault(wrong)),
        };
        length = new.len();
        out.iter_mut().skip(c).step_by(columns).zip(new).for_each(|(out, v)| *out = v);
    }
    let mut shape = v.shape.clone();
    shape[0] = length;
    got(Array::floats(&shape, out))
}

fn filled(args: &Args) -> Asked {
    let v = floats(args, 0, "v")?;
    let good = array(args, 1, "good")?;
    let &[n, points, width] = v.shape.as_slice() else { return Err(NotAsked("v is not (n, k, c)".to_owned())) };
    if good.shape != [n, points] || good.dtype != "bool" {
        return Err(NotAsked("good is not (n, k) of bool".to_owned()));
    }
    let mut out = v.data.clone();
    for k in 0..points {
        let good: Vec<bool> = good.data.iter().skip(k).step_by(points).map(|g| *g != 0.0).collect();
        for c in 0..width {
            let mut column: Vec<f64> = v.data.iter().skip(k * width + c).step_by(points * width).copied().collect();
            skeleton::filled(&mut column, &good);
            out.iter_mut().skip(k * width + c).step_by(points * width).zip(column).for_each(|(out, v)| *out = v);
        }
    }
    got(Array::floats(&v.shape, out))
}

pub(crate) fn lengths(value: Option<&Value>) -> Result<Lengths, NotAsked> {
    match value {
        None | Some(Value::Null) => Ok(Lengths::default()),
        Some(Value::Object(given)) if given.values().all(Value::is_number) => {
            serde_json::from_value(Value::Object(given.clone())).map_err(|wrong| NotAsked(wrong.to_string()))
        }
        Some(other) => Err(NotAsked(format!("lengths: {other}"))),
    }
}

pub(crate) fn lengths_of(args: &Args, place: usize) -> Result<Lengths, NotAsked> {
    lengths(args.arg(place, "lengths", None))
}

pub(crate) fn turns(a: &Array) -> Result<Vec<Turns>, NotAsked> {
    Ok(a.shaped::<51>(&[17, 3])?.into_iter().map(|row| std::array::from_fn(|j| [row[3 * j], row[3 * j + 1], row[3 * j + 2]])).collect())
}

fn body_value(t: Option<&[f64]>, b: &Body) -> Result<Value, NotAsked> {
    let n = b.way.len();
    let mut out = Map::new();
    if let Some(t) = t {
        out.insert("t".to_owned(), Array::floats(&[t.len()], t.iter().copied()));
    }
    out.insert("way".to_owned(), Array::rows(&b.way));
    out.insert("turns".to_owned(), Array::floats(&[n, 17, 3], b.turns.iter().flatten().flatten().copied()));
    out.insert("hands".to_owned(), Array::rows(&b.hands));
    out.insert("sure".to_owned(), Array::floats(&[n], b.sure.iter().copied()));
    let mut lengths = crate::args::value(b.lengths)?;
    let l = b.lengths;
    for (name, v) in [
        ("thigh", l.thigh),
        ("shin", l.shin),
        ("upper", l.upper),
        ("fore", l.fore),
        ("trunk", l.trunk),
        ("shoulders", l.shoulders),
        ("hips", l.hips),
    ] {
        if let (Some(v), Some(told)) = (v, lengths.as_object_mut()) {
            told.insert(name.to_owned(), crate::lookup::numeric(v));
        }
    }
    out.insert("lengths".to_owned(), lengths);
    Ok(Value::Object(out))
}

/// The dict of a window of the watcher's as `body` reads it.
fn body(args: &Args) -> Result<Answer, NotAsked> {
    let seen = args.arg(0, "seen", None).ok_or_else(|| NotAsked("missing seen".to_owned()))?;
    let (xy, z, score, boxes) = (field(seen, "xy")?, field(seen, "z")?, field(seen, "score")?, field(seen, "box")?);
    let (xy, z) = (pairs::<133, 266>(xy.shaped::<266>(&[133, 2])?), z.shaped::<133>(&[133])?);
    let (score, boxes) = (score.shaped::<133>(&[133])?, boxes.shaped::<4>(&[4])?);
    if [z.len(), score.len(), boxes.len()] != [xy.len(); 3] {
        return Err(NotAsked("pictures that are not as many".to_owned()));
    }
    match skeleton::body(&Seen { xy: &xy, z: &z, score: &score, boxes: &boxes }) {
        Ok(b) => got(body_value(None, &b)?),
        Err(wrong) => Ok(fault(wrong)),
    }
}

/// The arrays of a window, each cut to `a..b`.
fn pieces(args: &Args) -> Result<Answer, NotAsked> {
    let seen = args.arg(0, "seen", None).and_then(Value::as_object).ok_or_else(|| NotAsked("missing seen".to_owned()))?;
    let short = args.integer(1, "short", Some(20))?;
    let of = Value::Object(seen.clone());
    let (who, t) = (field(&of, "who")?, field(&of, "t")?);
    let (who, t) = (who.line()?, t.line()?);
    if who.len() != t.len() || who.iter().any(|w| w.fract() != 0.0) {
        return Err(NotAsked("who and t that do not go together".to_owned()));
    }
    let who: Vec<i64> = who.iter().map(|&w| w as i64).collect();
    let spans = match skeleton::pieces(&who, t, short) {
        Ok(spans) => spans,
        Err(wrong) => return Ok(fault(wrong)),
    };
    let mut arrays = Vec::new();
    for (name, value) in seen.iter().filter(|(name, _)| *name != "size") {
        let a = Array::read(value)?;
        if a.shape.is_empty() {
            return Err(NotAsked(format!("{name} is a single number")));
        }
        arrays.push((name, a));
    }
    let out: Vec<Value> = spans
        .into_iter()
        .map(|(a, b)| {
            let mut piece = Map::new();
            for (name, value) in seen.iter().filter(|(name, _)| *name == "size") {
                piece.insert(name.clone(), value.clone());
            }
            for (name, whole) in &arrays {
                let width = whole.shape.iter().skip(1).product::<usize>();
                let rows = whole.shape[0];
                let (a, b) = (a.min(rows), b.min(rows));
                let mut shape = whole.shape.clone();
                shape[0] = b - a;
                piece.insert((*name).clone(), Array::new(&whole.dtype, &shape, whole.data[a * width..b * width].iter().copied()).value());
            }
            Value::Object(piece)
        })
        .collect();
    got(out)
}

/// `turned` of a window: what has points by their side is swapped, x and the box are mirrored in the dtype they have.
fn turned(args: &Args) -> Result<Answer, NotAsked> {
    let seen = args.arg(0, "seen", None).and_then(Value::as_object).ok_or_else(|| NotAsked("missing seen".to_owned()))?;
    let of = Value::Object(seen.clone());
    let (mut xy, z, score, mut boxes, size) =
        (field(&of, "xy")?, field(&of, "z")?, field(&of, "score")?, field(&of, "box")?, field(&of, "size")?);
    let wide = *size.line()?.get(1).ok_or_else(|| NotAsked("a size without columns".to_owned()))?;
    let float = |a: &Array| ["float32", "float64"].contains(&a.dtype.as_str());
    if !float(&xy) || !float(&boxes) {
        return Err(NotAsked("points in whole numbers".to_owned()));
    }
    // a Python float beside an array of float32 is one, too
    let wide_of = |a: &Array| if a.dtype == "float32" { f64::from(wide as f32) } else { wide };
    let pairs = pairs::<133, 266>(xy.shaped::<266>(&[133, 2])?);
    let wide_xy = wide_of(&xy);
    xy.data = pairs.iter().flat_map(|row| skeleton::swapped(row).map(|[x, y]| [wide_xy - x, y])).flatten().collect();
    let swap = |a: &Array| -> Result<Value, NotAsked> {
        let rows = a.shaped::<133>(&[133])?;
        Ok(Array::new(&a.dtype, &a.shape, rows.iter().flat_map(skeleton::swapped)).value())
    };
    let wide_box = wide_of(&boxes);
    boxes.data = boxes.shaped::<4>(&[4])?.into_iter().flat_map(|[x0, y0, x1, y1]| [wide_box - x1, y0, wide_box - x0, y1]).collect();
    let mut out: Map<String, Value> = seen.clone();
    out.insert("z".to_owned(), swap(&z)?);
    out.insert("score".to_owned(), swap(&score)?);
    out.insert("xy".to_owned(), xy.value());
    out.insert("box".to_owned(), boxes.value());
    got(Value::Object(out))
}

fn part(value: &Value) -> Result<(Vec<f64>, Body), NotAsked> {
    let [t, b] = value.as_array().map(Vec::as_slice).unwrap_or(&[]) else { return Err(NotAsked("a part is (t, body)".to_owned())) };
    let t = Array::read(t)?.float()?;
    let t = t.line()?.to_vec();
    let way = field(b, "way")?.float()?.shaped::<3>(&[3])?;
    let turned = turns(&field(b, "turns")?.float()?)?;
    let hands = field(b, "hands")?.float()?.shaped::<12>(&[12])?;
    let sure = field(b, "sure")?.float()?;
    let sure = sure.line()?.to_vec();
    let lengths = lengths(b.get("lengths"))?;
    if [way.len(), turned.len(), hands.len(), sure.len()] != [t.len(); 4] || t.iter().any(|t| t.is_nan()) {
        return Err(NotAsked("a body with rows that are not as many".to_owned()));
    }
    Ok((t, Body { way, turns: turned, hands, sure, lengths }))
}

fn joined(args: &Args) -> Result<Answer, NotAsked> {
    let parts: Vec<(Vec<f64>, Body)> = args
        .arg(0, "parts", None)
        .and_then(Value::as_array)
        .ok_or_else(|| NotAsked("no parts".to_owned()))?
        .iter()
        .map(part)
        .collect::<Result<_, _>>()?;
    let refs: Vec<(&[f64], &Body)> = parts.iter().map(|(t, b)| (t.as_slice(), b)).collect();
    match skeleton::joined(&refs) {
        Ok((t, b)) => got(body_value(Some(&t), &b)?),
        Err(wrong) => Ok(fault(wrong)),
    }
}

/// The places of the joints as the dict of Python.
pub(crate) fn places_value(places: &[Posture]) -> Value {
    let column = |of: fn(&Posture) -> V3| Array::rows(&places.iter().map(of).collect::<Vec<_>>());
    let mut out = Map::new();
    let mut put = |name: &str, value: Value| {
        out.insert(name.to_owned(), value);
    };
    put("pelvis", column(|p| p.pelvis));
    put("spine", column(|p| p.spine));
    put("chest", column(|p| p.chest));
    put("neck", column(|p| p.neck));
    put("head", column(|p| p.head));
    put("shoulderL", column(|p| p.side[0].shoulder));
    put("elbowL", column(|p| p.side[0].elbow));
    put("wristL", column(|p| p.side[0].wrist));
    put("hipL", column(|p| p.side[0].hip));
    put("kneeL", column(|p| p.side[0].knee));
    put("ankleL", column(|p| p.side[0].ankle));
    put("shoulderR", column(|p| p.side[1].shoulder));
    put("elbowR", column(|p| p.side[1].elbow));
    put("wristR", column(|p| p.side[1].wrist));
    put("hipR", column(|p| p.side[1].hip));
    put("kneeR", column(|p| p.side[1].knee));
    put("ankleR", column(|p| p.side[1].ankle));
    put("crown", column(|p| p.crown));
    put("nose", column(|p| p.nose));
    put("tipL", column(|p| p.side[0].tip));
    put("tipR", column(|p| p.side[1].tip));
    put("toeL", column(|p| p.side[0].toe));
    put("toeR", column(|p| p.side[1].toe));
    put("hips", column(|p| p.hips));
    put("waist", column(|p| p.waist));
    put("face", column(|p| p.face));
    put("up", column(|p| p.up));
    Value::Object(out)
}

fn places(args: &Args) -> Result<Answer, NotAsked> {
    let turned = turns(&floats(args, 0, "turns")?)?;
    let way = floats(args, 1, "way")?.shaped::<3>(&[3])?;
    if way.len() != turned.len() {
        return Err(NotAsked("a way that is not as long as the turns".to_owned()));
    }
    got(places_value(&skeleton::places(&turned, &way, &lengths_of(args, 2)?)))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "unit" => unit(args),
        "matrices" => rotations(args, "r", skeleton::matrices),
        "vectors" => {
            let m = floats(args, 0, "m")?;
            let Some((before, &[3, 3])) = m.shape.split_last_chunk::<2>() else { return Err(NotAsked("not matrices".to_owned())) };
            let turned: Vec<f64> = m
                .data
                .as_chunks::<9>()
                .0
                .iter()
                .flat_map(|m| skeleton::vectors([[m[0], m[1], m[2]], [m[3], m[4], m[5]], [m[6], m[7], m[8]]]))
                .collect();
            let mut shape = before.to_vec();
            shape.push(3);
            got(Array::floats(&shape, turned))
        }
        "between" => two(args, ["a", "b"], skeleton::between),
        "frame" => two(args, ["right", "up"], skeleton::frame),
        "_filled" => filled(args),
        "soft" => soft(args),
        "_sides" => {
            let (size, told) = (floats(args, 0, "size")?, floats(args, 1, "told")?);
            match skeleton::sides(size.line()?, told.line()?) {
                Ok(way) => got(Array::floats(&[way.len()], way)),
                Err(wrong) => Ok(fault(wrong)),
            }
        }
        "turned" => turned(args),
        "body" => body(args),
        "_fingers" => {
            let hand = pairs::<21, 42>(floats(args, 0, "hand")?.shaped::<42>(&[21, 2])?);
            match skeleton::fingers(&hand) {
                Ok(out) => got(Array::rows(&out)),
                Err(wrong) => Ok(fault(wrong)),
            }
        }
        "pieces" => pieces(args),
        "joined" => joined(args),
        "places" => places(args),
        "keypoints" => match skeleton::keypoints(&args.text(0, "file")?) {
            Some(path) => got(json!(path)),
            None => Ok(Answer::Raises("ValueError")),
        },
        "write" | "head_of" | "read" | "points" | "write_points" => Err(NotAsked("reaches a file".to_owned())),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
