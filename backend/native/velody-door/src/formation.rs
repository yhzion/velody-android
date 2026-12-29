//! `formation`: arrays in and out, and the objects of the Python as the states a typed caller has.

use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use crate::arrays::Array;
use crate::lookup::numeric;
use serde_json::{Map, Value, json};
use velody_logic::formation::camera::{self, M3, V3, Z};
use velody_logic::formation::clip::{self, Clip, Data, Footage, How, Person};
use velody_logic::formation::fit::{self, Seeing};
use velody_logic::formation::stage::{self, Merged, Placed, Teller};
use velody_logic::formation::{self, Calibration, Conflict, Kind, Source, together};
use velody_logic::py::{num, value as py_value};
use velody_logic::skeleton::POINTS;

fn no(why: &str) -> NotAsked {
    NotAsked(why.to_owned())
}

fn member<'a>(of: &'a Value, name: &str) -> Result<&'a Value, NotAsked> {
    of.get(name).ok_or_else(|| NotAsked(format!("no {name}")))
}

fn arg<'a>(args: &'a Args, place: usize, name: &str) -> Result<&'a Value, NotAsked> {
    args.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing {name}")))
}

fn number(of: &Value) -> Result<f64, NotAsked> {
    match of {
        Value::Number(n) => n.as_f64().ok_or_else(|| no("no number")),
        Value::Object(map) => map.get("$float").and_then(Value::as_str).and_then(|t| t.parse().ok()).ok_or_else(|| no("no number")),
        _ => Err(no("no number")),
    }
}

fn integer(of: &Value) -> Result<i64, NotAsked> {
    of.as_i64().ok_or_else(|| no("no whole number"))
}

fn text(of: &Value) -> Result<String, NotAsked> {
    of.as_str().map(str::to_owned).ok_or_else(|| no("no text"))
}

fn array(of: &Value) -> Result<Array, NotAsked> {
    Array::read(of)
}

/// The rows of an array of shape `(n, ..tail)`.
fn rows<const N: usize>(of: &Value, tail: &[usize]) -> Result<Vec<[f64; N]>, NotAsked> {
    array(of)?.shaped::<N>(tail)
}

fn line(of: &Value) -> Result<Vec<f64>, NotAsked> {
    let a = array(of)?;
    a.line()?;
    Ok(a.data)
}

fn flags(of: &Value) -> Result<Vec<bool>, NotAsked> {
    Ok(line(of)?.into_iter().map(|x| x != 0.0).collect())
}

fn flag_rows<const N: usize>(of: &Value) -> Result<Vec<[bool; N]>, NotAsked> {
    Ok(rows::<N>(of, &[N])?.into_iter().map(|row| row.map(|x| x != 0.0)).collect())
}

fn wholes(of: &Value) -> Result<Vec<i64>, NotAsked> {
    Ok(line(of)?.into_iter().map(|x| x as i64).collect())
}

fn places(of: &Value) -> Result<Vec<usize>, NotAsked> {
    line(of)?.into_iter().map(|x| usize::try_from(x as i64).ok().ok_or_else(|| no("a negative place"))).collect()
}

fn pairs<const P: usize, const N: usize>(rows: Vec<[f64; N]>) -> Vec<[[f64; 2]; P]> {
    crate::arrays::pairs::<P, N>(rows)
}

fn matrix(row: [f64; 9]) -> M3 {
    [[row[0], row[1], row[2]], [row[3], row[4], row[5]], [row[6], row[7], row[8]]]
}

fn matrices(of: &Value) -> Result<Vec<M3>, NotAsked> {
    Ok(rows::<9>(of, &[3, 3])?.into_iter().map(matrix).collect())
}

fn square(of: &Value) -> Result<M3, NotAsked> {
    let a = array(of)?;
    if a.shape != [3, 3] {
        return Err(no("not 3 by 3"));
    }
    Ok(matrix(std::array::from_fn(|i| a.data[i])))
}

fn feet_rows(of: &Value) -> Result<Vec<[V3; 2]>, NotAsked> {
    Ok(rows::<6>(of, &[2, 3])?.into_iter().map(|r| [[r[0], r[1], r[2]], [r[3], r[4], r[5]]]).collect())
}

fn floats(shape: &[usize], data: impl IntoIterator<Item = f64>) -> Value {
    Array::floats(shape, data)
}

fn typed(dtype: &str, shape: &[usize], data: impl IntoIterator<Item = f64>) -> Value {
    Array::new(dtype, shape, data).value()
}

fn bools(v: &[bool]) -> Value {
    typed("bool", &[v.len()], v.iter().map(|&b| f64::from(u8::from(b))))
}

fn bool_rows<const N: usize>(v: &[[bool; N]]) -> Value {
    typed("bool", &[v.len(), N], v.iter().flatten().map(|&b| f64::from(u8::from(b))))
}

fn ints(v: &[i64]) -> Value {
    typed("int64", &[v.len()], v.iter().map(|&x| x as f64))
}

fn counts(v: &[usize]) -> Value {
    typed("int64", &[v.len()], v.iter().map(|&x| x as f64))
}

fn line_of(v: &[f64]) -> Value {
    floats(&[v.len()], v.iter().copied())
}

fn rows_of<const N: usize>(v: &[[f64; N]]) -> Value {
    Array::rows(v)
}

fn feet_of(v: &[[V3; 2]]) -> Value {
    floats(&[v.len(), 2, 3], v.iter().flatten().flatten().copied())
}

fn matrices_of(v: &[M3]) -> Value {
    floats(&[v.len(), 3, 3], v.iter().flatten().flatten().copied())
}

fn single<const N: usize>(rows: &[[f32; N]]) -> Value {
    typed("float32", &[rows.len(), N], rows.iter().flatten().map(|&x| f64::from(x)))
}

fn finite(rows: &[f64]) -> Result<(), NotAsked> {
    if rows.iter().all(|x| x.is_finite()) { Ok(()) } else { Err(no("a number no camera is fitted to")) }
}

/// The key of a dict of the case, whole numbers too.
fn entries(of: &Value) -> Result<Vec<(Value, &Value)>, NotAsked> {
    match of {
        Value::Object(map) => Ok(map.iter().map(|(k, v)| (Value::String(k.clone()), v)).collect()),
        Value::Array(items) => items
            .iter()
            .map(|pair| match pair.as_array().map(Vec::as_slice) {
                Some([k, v]) => Ok((k.clone(), v)),
                _ => Err(no("no pair")),
            })
            .collect(),
        _ => Err(no("no dict")),
    }
}

fn number_keys<T>(of: &Value, read: impl Fn(&Value) -> Result<T, NotAsked>) -> Result<Vec<(i64, T)>, NotAsked> {
    entries(of)?.into_iter().map(|(k, v)| Ok((integer(&k)?, read(v)?))).collect()
}

const WHY: [&str; 12] = [
    "few_points",
    "flat_points",
    "mirrored",
    "camera_residual",
    "camera_lens",
    "calibration",
    "calibration_anchor",
    "calibration_scale",
    "camera_motion",
    "short_shot",
    "few_contacts",
    "missing_calibration",
];

fn why(of: &Value) -> Result<&'static str, NotAsked> {
    WHY.into_iter().find(|w| of.as_str() == Some(w)).ok_or_else(|| no("a reason that nobody gives"))
}

fn how(of: &Value) -> Result<How, NotAsked> {
    let how = ["calibrated", "fitted"].into_iter().find(|h| member(of, "how").ok().and_then(Value::as_str) == Some(h));
    Ok(How {
        how: how.ok_or_else(|| no("how"))?,
        rms: number(member(of, "rms")?)?,
        contacts: usize::try_from(integer(member(of, "contacts")?)?).ok().ok_or_else(|| no("contacts"))?,
    })
}

/// A list of the case with what a method has added to it, and the people of a clip with the fields it has changed.
fn people_after(of: &Value, people: &[Person], fields: &[&str]) -> Result<Value, NotAsked> {
    let mut out = Map::new();
    for (name, told) in entries(member(of, "people")?)? {
        let name = text(&name)?;
        let p = people.iter().find(|p| p.member == name).ok_or_else(|| no("a person who is not there"))?;
        let new = person_value(p);
        let mut all = told.as_object().cloned().unwrap_or_default();
        for &field in fields {
            let value = if field == "suspect" { bools(&p.suspect) } else { new[field].clone() };
            all.insert(field.to_owned(), value);
        }
        out.insert(name, Value::Object(all));
    }
    Ok(Value::Object(out))
}

/// The state of a clip in which its people are followed. The turn and the shift of the camera are complex numbers in Python, which
/// no case can hold: here they are the real ones, a camera that zooms and does not roll.
fn followed(of: &Value) -> Result<Clip, NotAsked> {
    let mut clip = clip_of(of)?;
    let n = clip.n;
    let real = |name: &str| -> Result<Vec<Z>, NotAsked> { Ok(line(member(of, name)?)?.into_iter().map(|re| Z { re, im: 0.0 }).collect()) };
    (clip.turn, clip.back) = (real("turn")?, real("back")?);
    people_of(&mut clip, of, n)?;
    if [clip.turn.len(), clip.back.len(), clip.link.len()] != [n; 3] {
        return Err(no("a state that no clip is in"));
    }
    Ok(clip)
}

fn untangle(args: &Args) -> Result<Answer, NotAsked> {
    let of = arg(args, 0, "self")?;
    let mut clip = followed(of)?;
    let mut log = Vec::new();
    clip.untangle(&mut log);
    Ok(after(Value::Null, json!({"people": people_after(of, &clip.people, &["hidden", "touch", "doubt"])?, "log": logged(of, log)?})))
}

fn settle(args: &Args) -> Result<Answer, NotAsked> {
    let of = arg(args, 0, "self")?;
    let mut clip = followed(of)?;
    let size = [number(member(of, "h")?)?, number(member(of, "w")?)?];
    clip.data.size = size;
    clip.settle();
    let fields = ["suspect", "runs", "piece", "body", "tall", "foot", "sees", "still"];
    Ok(after(Value::Null, json!({"people": people_after(of, &clip.people, &fields)?})))
}

/// What a video shows of somebody: who, whether the name is in doubt, and where.
type Shown = (String, Vec<bool>, Placed);

fn quarrels(args: &Args) -> Result<Answer, NotAsked> {
    let name = text(arg(args, 0, "member")?)?;
    let many = arg(args, 1, "many")?.as_array().ok_or_else(|| no("no list"))?;
    let places = arg(args, 2, "places")?;
    let merged = arg(args, 3, "merged")?;
    let outvoted = array(member(merged, "outvoted")?)?;
    let split = flags(member(merged, "split")?)?;
    let n = split.len();
    if n == 0 || outvoted.shape != [many.len(), n] {
        return Err(no("rows that are not as many as the frames"));
    }
    let merged = Merged {
        ok: split.clone(),
        outvoted: outvoted.data.chunks(n).map(|row| row.iter().map(|x| *x != 0.0).collect()).collect(),
        split,
        ..Merged::default()
    };
    let place = |of: &Value| -> Result<Placed, NotAsked> {
        let placed = Placed { ok: flags(member(of, "ok")?)?, root: rows::<2>(member(of, "root")?, &[2])?, ..Placed::default() };
        if [placed.ok.len(), placed.root.len()] != [n; 2] { Err(no("rows that are not as many")) } else { Ok(placed) }
    };
    // everybody every video shows, the member as the list of the videos has them
    let mut shown: Vec<(String, Vec<Shown>)> = Vec::new();
    for pair in many {
        let [clip, mine] = pair.as_array().map(Vec::as_slice).ok_or_else(|| no("no pair"))? else { return Err(no("no pair")) };
        let id = text(member(clip, "id")?)?;
        let mut placed = Vec::new();
        for (who, told) in entries(member(places, &id)?)? {
            let who = text(&who)?;
            if who == name && ["ok", "root"].iter().any(|field| told.get(field) != mine.get(field)) {
                return Err(no("two places of one member in one video"));
            }
            let told = if who == name { mine } else { told };
            let doubt = if who == name { flags(member(told, "doubt")?)? } else { vec![false; n] };
            placed.push((who, doubt, place(told)?));
        }
        if !placed.iter().any(|(who, ..)| *who == name) || placed.iter().any(|(_, doubt, _)| doubt.len() != n) {
            return Err(no("a video that does not show the member"));
        }
        shown.push((id, placed));
    }
    let views: Vec<together::View> = shown
        .iter()
        .map(|(id, placed)| together::View {
            id,
            placed: placed.iter().map(|(who, doubt, p)| (who.as_str(), doubt.as_slice(), p)).collect(),
        })
        .collect();
    let mut log = Vec::new();
    together::quarrels(&name, &views, &merged, &mut log);
    let mut answer = Map::new();
    answer.insert("4".to_owned(), logged(&json!({"log": args.arg(4, "log", None)}), log)?);
    Ok(Answer::After(Value::Null, answer))
}

fn in_time(args: &Args) -> Result<Answer, NotAsked> {
    let list = arg(args, 0, "clips")?.as_array().ok_or_else(|| no("no list"))?;
    let mut clips = Vec::new();
    for of in list {
        let n = frames_of(member(of, "n")?)?;
        clips.push(staged(of, n)?);
    }
    if clips.iter().any(|c| c.people.iter().any(|p| p.have.len() != c.n) || Some(c.n) != clips.first().map(|c| c.n) || c.n == 0) {
        return Err(no("videos of another length"));
    }
    let mut report = Vec::new();
    let told = entries(arg(args, 1, "report")?)?;
    if clips.iter().any(|c| !told.iter().any(|(id, _)| id.as_str() == Some(c.id.as_str()))) {
        return Err(no("a report that does not name every video"));
    }
    for (id, entry) in told {
        let id = text(&id)?;
        let kind = clips.iter().find(|c| c.id == id).map(|c| ["wide", "broadcast", "individual"][c.kind as usize]);
        let new = json!({"id": id, "kind": kind.or(entry.get("kind").and_then(Value::as_str)), "used": true, "why": null,
            "late_ms": null, "against": null, "geometry": []});
        if *entry != new {
            return Err(no("a report that somebody has written in"));
        }
        report.push(formation::SourceReport {
            id,
            kind: entry.get("kind").and_then(Value::as_str).map(str::to_owned),
            used: true,
            why: None,
            late_ms: None,
            against: None,
            geometry: Vec::new(),
        });
    }
    let mut log = Vec::new();
    let used = stage::in_time(&clips, &mut report, &mut log);
    let kept: Vec<&Value> = used.iter().filter_map(|&i| list.get(i)).collect();
    let mut told = Map::new();
    for entry in &report {
        told.insert(entry.id.clone(), value(entry)?);
    }
    let mut answer = Map::new();
    answer.insert("1".to_owned(), Value::Object(told));
    if !log.is_empty() {
        answer.insert("2".to_owned(), logged(&json!({"log": args.arg(2, "log", None)}), log)?);
    }
    Ok(Answer::After(json!(kept), answer))
}

// ------------------------------------------------------------------ what a video holds

/// The arrays of a video; `None` where the Python would refuse them for a missing name or a wrong shape.
fn footage(data: &Value) -> Result<Option<Footage>, NotAsked> {
    const NAMES: [&str; 11] = ["t", "shot", "flow", "camera_score", "frame", "track", "xy", "z", "score", "box", "size"];
    if !data.is_object() || NAMES.iter().any(|name| data.get(name).is_none()) {
        return Ok(None);
    }
    let read: Vec<Array> = NAMES.iter().map(|name| array(&data[*name])).collect::<Result<_, _>>()?;
    let leading = |a: &Array| a.shape.first().copied().unwrap_or(0);
    let (n, m) = (leading(&read[0]), leading(&read[4]));
    let shapes: [&[usize]; 11] = [&[n], &[n], &[n, 4], &[n], &[m], &[m], &[m, POINTS, 2], &[m, POINTS], &[m, POINTS], &[m, 4], &[2]];
    if read.iter().zip(shapes).any(|(a, shape)| a.shape != shape) {
        return Ok(None);
    }
    let [t, shot, flow, camera_score, frame, track, xy, z, score, boxes, size]: [Array; 11] =
        read.try_into().ok().ok_or_else(|| no("data"))?;
    let whole = |a: &Array| a.data.chunks(POINTS).map(|row| std::array::from_fn(|i| row[i])).collect::<Vec<[f64; POINTS]>>();
    let four = |a: &Array| a.data.chunks(4).map(|row| std::array::from_fn(|i| row[i])).collect::<Vec<[f64; 4]>>();
    Ok(Some(Footage {
        flow: four(&flow),
        boxes: four(&boxes),
        xy: xy.data.chunks(POINTS * 2).map(|row| std::array::from_fn(|i| [row[2 * i], row[2 * i + 1]])).collect(),
        z: whole(&z),
        score: whole(&score),
        size: [size.data[0], size.data[1]],
        t: t.data,
        shot: shot.data,
        camera_score: camera_score.data,
        frame: frame.data,
        track: track.data,
    }))
}

fn data_value(d: &Data) -> Value {
    let m = d.frame.len();
    json!({
        "t": line_of(&d.t),
        "shot": ints(&d.shot),
        "flow": rows_of(&d.flow),
        "camera_score": line_of(&d.camera_score),
        "frame": counts(&d.frame),
        "track": ints(&d.track),
        "xy": floats(&[m, POINTS, 2], d.xy.iter().flatten().flatten().copied()),
        "z": rows_of(&d.z),
        "score": rows_of(&d.score),
        "box": floats(&[m, 4], d.boxes.iter().flatten().copied()),
        "size": line_of(&d.size),
    })
}

// ------------------------------------------------------------------ the states of a clip

fn of_field<T>(clip: &Value, name: &str, read: impl Fn(&Value) -> Result<T, NotAsked>) -> Result<T, NotAsked>
where
    T: Default,
{
    clip.get(name).map_or_else(|| Ok(T::default()), read)
}

/// A `_Clip` with what the case gives of it.
fn clip_of(of: &Value) -> Result<Clip, NotAsked> {
    let mut clip = Clip {
        id: of_field(of, "id", text)?,
        kind: match of.get("kind") {
            Some(kind) => Kind::of(kind.as_str().unwrap_or("")).ok_or_else(|| no("kind"))?,
            None => Kind::default(),
        },
        mirrored: of_field(of, "mirrored", |v| Ok(py_value::truthy(v)))?,
        n: of_field(of, "n", |v| usize::try_from(integer(v)?).ok().ok_or_else(|| no("n")))?,
        time: of_field(of, "time", line)?,
        named: of_field(of, "named", |v| number_keys(v, text))?,
        row_shot: of_field(of, "row_shot", wholes)?,
        row_link: of_field(of, "row_link", wholes)?,
        row_moves: of_field(of, "_move", |v| rows::<4>(v, &[4]))?,
        row_known: of_field(of, "_known", flags)?,
        valid: of_field(of, "valid", flags)?,
        low: of_field(of, "low", places)?,
        part: of_field(of, "part", line)?,
        link: of_field(of, "link", wholes)?,
        shot: of_field(of, "shot", wholes)?,
        moves: of_field(of, "moves", |v| rows::<4>(v, &[4]))?,
        known: of_field(of, "known", flags)?,
        stray: of_field(of, "stray", flags)?,
        links: of_field(of, "links", |v| {
            number_keys(v, |span| match span.as_array().map(Vec::as_slice) {
                Some([a, b]) => Ok((integer(a)?, integer(b)?)),
                _ => Err(no("a span")),
            })?
            .into_iter()
            .map(|(link, (a, b))| {
                Ok((link, usize::try_from(a).ok().ok_or_else(|| no("a span"))?, usize::try_from(b).ok().ok_or_else(|| no("a span"))?))
            })
            .collect()
        })?,
        f: of_field(of, "f", line)?,
        r: of_field(of, "R", matrices)?,
        c: of_field(of, "C", |v| rows::<3>(v, &[3]))?,
        rms: of_field(of, "rms", line)?,
        why: of_field(of, "why", |v| number_keys(v, why))?,
        how: of_field(of, "how", |v| number_keys(v, how))?,
        ..Clip::default()
    };
    if let Some(doubtful) = of.get("doubtful") {
        for (track, row) in number_keys(doubtful, integer)? {
            clip.doubtful.insert(track, usize::try_from(row).ok().ok_or_else(|| no("a row"))?);
        }
    }
    let [w, h] = [of.get("w"), of.get("h")];
    if let Some(data) = of.get("data") {
        let footage = footage(data)?.ok_or_else(|| no("data that is not in order"))?;
        let read = footage.xy.iter().flatten().flatten().chain(footage.z.iter().flatten()).chain(footage.score.iter().flatten());
        if !read.chain(footage.flow.iter().flatten()).chain(&footage.camera_score).all(|x| x.is_finite()) {
            return Err(no("data that nobody has checked"));
        }
        clip.data = clip::checked(footage, false).ok_or_else(|| no("data that is not in order"))?;
    }
    // the Python keeps the size apart, and reads it there
    if let (Some(w), Some(h)) = (w, h) {
        clip.data.size = [number(h)?, number(w)?];
    }
    Ok(clip)
}

/// A person with the fields the case gives, as many rows as `n`; what is not given is nothing.
fn person_of(name: &str, of: &Value, n: usize) -> Result<Person, NotAsked> {
    let mut p = Person { member: name.to_owned(), ..Person::default() };
    macro_rules! field {
        ($to:ident, $from:literal, $read:expr, $none:expr) => {
            p.$to = match of.get($from) {
                Some(v) => $read(v)?,
                None => vec![$none; n],
            };
            if p.$to.len() != n {
                return Err(no("rows that are not as many as the frames"));
            }
        };
    }
    field!(have, "have", flags, false);
    field!(dup, "dup", flags, false);
    field!(doubt, "doubt", flags, false);
    field!(suspect, "suspect", flags, false);
    field!(hidden, "hidden", flags, false);
    field!(touch, "touch", flags, false);
    field!(track, "track", wholes, 0);
    field!(piece, "piece", wholes, -1);
    field!(tall, "tall", line, 1.0);
    field!(still, "still", flag_rows::<2>, [false; 2]);
    field!(sees, "sees", flag_rows::<2>, [false; 2]);
    field!(body, "body", |v| rows::<46>(v, &[23, 2]).map(pairs::<23, 46>), [[0.0; 2]; 23]);
    // numpy compares a float32 with 0.3 as float32 does
    if let Some(conf) = of.get("conf") {
        let conf = array(conf)?;
        if conf.dtype == "float32" && conf.data.contains(&f64::from(0.3_f32)) {
            return Err(no("a score of 0.3 in float32, which no caller gives"));
        }
    }
    field!(conf, "conf", |v| rows::<23>(v, &[23]), [0.0; 23]);
    field!(boxes, "box", |v| rows::<4>(v, &[4]), [0.0; 4]);
    field!(deep, "deep", |v| rows::<2>(v, &[2]), [0.0; 2]);
    field!(foot, "foot", |v| rows::<4>(v, &[2, 2]).map(pairs::<2, 4>), [[0.0; 2]; 2]);
    if let Some(runs) = of.get("runs") {
        let runs: Vec<(i64, i64)> = serde_json::from_value(runs.clone()).map_err(|e| NotAsked(e.to_string()))?;
        p.runs = runs
            .into_iter()
            .map(|(a, b)| match (usize::try_from(a), usize::try_from(b)) {
                (Ok(a), Ok(b)) if a < b && b <= n => Ok((a, b)),
                _ => Err(no("a run outside the frames")),
            })
            .collect::<Result<_, _>>()?;
    }
    Ok(p)
}

/// `clip.people`, a dict of them.
fn people_of(clip: &mut Clip, of: &Value, n: usize) -> Result<(), NotAsked> {
    if let Some(people) = of.get("people") {
        for (name, p) in entries(people)? {
            clip.people.push(person_of(&text(&name)?, p, n)?);
        }
    }
    Ok(())
}

fn person_value(p: &Person) -> Value {
    let n = p.have.len();
    let or_none = |rows: &[usize]| typed("int64", &[n], rows.iter().zip(&p.have).map(|(&row, &have)| if have { row as f64 } else { -1.0 }));
    json!({
        "member": p.member,
        "a": or_none(&p.a),
        "b": or_none(&p.b),
        "track": ints(&p.track),
        "have": bools(&p.have),
        "dup": bools(&p.dup),
        "doubt": bools(&p.doubt),
        "hidden": bools(&p.hidden),
        "touch": bools(&p.touch),
        "body": floats(&[n, 23, 2], p.body.iter().flatten().flatten().copied()),
        "conf": rows_of(&p.conf),
        "box": rows_of(&p.boxes),
        "deep": rows_of(&p.deep),
        "tall": line_of(&p.tall),
        "runs": p.runs,
        "foot": floats(&[n, 2, 2], p.foot.iter().flatten().flatten().copied()),
        "still": bool_rows(&p.still),
        "sees": bool_rows(&p.sees),
        "piece": ints(&p.piece),
    })
}

fn pairs_of<T: serde::Serialize>(of: impl IntoIterator<Item = (i64, T)>) -> Result<Value, NotAsked> {
    value(of.into_iter().collect::<Vec<_>>())
}

/// The camera of every frame, and why a link has none or how it got one.
fn cameras(clip: &Clip) -> Result<Value, NotAsked> {
    let how = clip.how.iter().map(|&(link, h)| (link, json!({"how": h.how, "rms": numeric(h.rms), "contacts": h.contacts})));
    Ok(json!({
        "f": line_of(&clip.f),
        "R": matrices_of(&clip.r),
        "C": rows_of(&clip.c),
        "rms": line_of(&clip.rms),
        "why": pairs_of(clip.why.iter().copied())?,
        "how": pairs_of(how)?,
    }))
}

/// The log of the case with what a method has added to it.
fn logged(of: &Value, more: Vec<Conflict>) -> Result<Value, NotAsked> {
    let mut log = of.get("log").and_then(Value::as_array).cloned().unwrap_or_default();
    for entry in more {
        log.push(value(entry)?);
    }
    Ok(Value::Array(log))
}

fn after(answer: Value, object: Value) -> Answer {
    let mut after = Map::new();
    after.insert("0".to_owned(), object);
    Answer::After(answer, after)
}

fn cut(args: &Args) -> Result<Answer, NotAsked> {
    let of = arg(args, 0, "self")?;
    let mut clip = clip_of(of)?;
    if clip.time.len() != clip.data.t.len() {
        return Err(no("a time that is not of these pictures"));
    }
    let mut log = Vec::new();
    clip.cut(&mut log);
    Ok(after(
        Value::Null,
        json!({
            "doubtful": pairs_of(clip.doubtful.iter().map(|(&t, &r)| (t, r)))?,
            "row_shot": ints(&clip.row_shot),
            "row_link": ints(&clip.row_link),
            "_move": rows_of(&clip.row_moves),
            "_known": bools(&clip.row_known),
            "log": logged(of, log)?,
        }),
    ))
}

fn person(args: &Args) -> Result<Answer, NotAsked> {
    let of = arg(args, 0, "self")?;
    let mut clip = clip_of(of)?;
    clip.high = places(member(of, "high")?)?;
    let name = text(arg(args, 1, "member")?)?;
    let (n, pictures) = (clip.n, clip.time.len());
    if [clip.valid.len(), clip.low.len(), clip.high.len(), clip.part.len()] != [n; 4]
        || pictures != clip.data.t.len()
        || clip.low.iter().chain(&clip.high).any(|&p| p >= pictures)
    {
        return Err(no("a state that no clip is in"));
    }
    if clip.data.frame.is_empty() && !clip.doubtful.is_empty() {
        return Err(no("doubts about rows that are not there"));
    }
    let mut log = Vec::new();
    let found = clip.person(&name, &mut log);
    let answer = found.map_or(Value::Null, |p| person_value(&p));
    Ok(after(answer, json!({"log": logged(of, log)?})))
}

/// A clip whose cameras are being found.
fn camera_state(of: &Value) -> Result<Clip, NotAsked> {
    let mut clip = clip_of(of)?;
    let n = clip.n;
    let pictures = clip.data.t.len();
    let inside = clip.links.iter().all(|&(_, a, b)| a < b && b <= n);
    if [clip.f.len(), clip.r.len(), clip.c.len(), clip.rms.len(), clip.moves.len()] != [n; 5] || !inside || pictures == 0 {
        return Err(no("a state that no clip is in"));
    }
    clip.people.clear();
    if clip.links.iter().any(|(link, ..)| !clip.row_link.is_empty() && !clip.row_link.contains(link)) {
        return Err(no("a link that no picture has"));
    }
    Ok(clip)
}

fn calibrations(of: Option<&Value>) -> Result<Vec<Calibration>, NotAsked> {
    let one = |v: &Value| -> Result<Calibration, NotAsked> {
        if !v.is_object() {
            return Err(no("a calibration that is no dict"));
        }
        let t = match v.get("t") {
            None | Some(Value::Null) => None,
            Some(t) => Some(number(t)?),
        };
        Ok(Calibration { t, points: v.get("points").cloned(), homography: v.get("homography").cloned() })
    };
    match of {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(dict @ Value::Object(_)) => Ok(vec![one(dict)?]),
        Some(Value::Array(list)) => list.iter().map(one).collect(),
        Some(_) => Err(no("a calibration that is no dict")),
    }
}

fn calibrate(args: &Args) -> Result<Answer, NotAsked> {
    let of = arg(args, 0, "self")?;
    let mut clip = camera_state(of)?;
    possible(&clip.moves)?;
    let pictures = clip.data.t.len();
    if !clip.row_link.is_sorted() || [clip.row_shot.len(), clip.row_link.len(), clip.row_moves.len(), clip.time.len()] != [pictures; 4] {
        return Err(no("a state that no clip is in"));
    }
    let told = calibrations(args.arg(1, "told", None))?;
    for (p, at) in told.iter().filter_map(|one| clip.marks(one)) {
        stage_sized(&at)?;
        if left_open(&p, &at, &vec![0; p.len()], &[[0.0; 4]], 4) {
            return Err(no(OPEN));
        }
    }
    let stays = steady(|wobble| {
        camera_state(of)
            .map(|mut other| {
                other.data.size = other.data.size.map(&mut *wobble);
                other.calibrate(&told);
                found(&other)
            })
            .unwrap_or_default()
    });
    if !stays {
        return Err(no(UNSTEADY));
    }
    clip.calibrate(&told);
    Ok(after(Value::Null, cameras(&clip)?))
}

fn merged_of(of: &Value) -> Result<Merged, NotAsked> {
    Ok(Merged {
        ok: flags(member(of, "ok")?)?,
        planted: of_field(of, "planted", flag_rows::<2>)?,
        feet: of_field(of, "feet", feet_rows)?,
        root: of_field(of, "root", |v| rows::<2>(v, &[2]))?,
        ..Merged::default()
    })
}

fn fit_links(args: &Args) -> Result<Answer, NotAsked> {
    let of = arg(args, 0, "self")?;
    let mut clip = camera_state(of)?;
    possible(&clip.moves)?;
    let (n, pictures) = (clip.n, clip.data.t.len());
    if clip.low.len() != n || clip.low.iter().any(|&p| p >= pictures) || clip.data.camera_score.len() != pictures {
        return Err(no("a state that no clip is in"));
    }
    people_of(&mut clip, of, n)?;
    let known: Vec<(String, Merged)> =
        entries(arg(args, 1, "known")?)?.into_iter().map(|(name, m)| Ok((text(&name)?, merged_of(m)?))).collect::<Result<_, NotAsked>>()?;
    if known.iter().any(|(_, m)| [m.ok.len(), m.planted.len(), m.feet.len()] != [n; 3]) {
        return Err(no("places that are not as many as the frames"));
    }
    let known = (!known.is_empty()).then_some(known.as_slice());
    let left = clip.links.iter().any(|&(_, a, b)| {
        let c = clip.contacts(known, a, b);
        c.count >= 6 && left_open(&c.px, &c.places, &c.rows, clip.moves.get(a..b).unwrap_or(&[]), 6)
    });
    if left {
        return Err(no(OPEN));
    }
    let stays = steady(|wobble| {
        let mut other = camera_state(of).and_then(|mut other| {
            people_of(&mut other, of, n)?;
            Ok(other)
        });
        if let Ok(other) = &mut other {
            for p in &mut other.people {
                p.foot.iter_mut().flatten().flatten().for_each(|x| *x = wobble(*x));
            }
            other.fit(known);
        }
        other.map(|other| found(&other)).unwrap_or_default()
    });
    if !stays {
        return Err(no(UNSTEADY));
    }
    clip.fit(known);
    Ok(after(Value::Null, cameras(&clip)?))
}

fn placed_of(of: &Value) -> Result<Placed, NotAsked> {
    Ok(Placed {
        ok: flags(member(of, "ok")?)?,
        root: rows::<2>(member(of, "root")?, &[2])?,
        u: line(member(of, "u")?)?,
        feet: feet_rows(member(of, "feet")?)?,
        planted: flag_rows::<2>(member(of, "planted")?)?,
        ..Placed::default()
    })
}

fn merged_value(m: &Merged, n: usize) -> Value {
    let k = m.outvoted.len();
    json!({
        "ok": bools(&m.ok),
        "split": bools(&m.split),
        "outvoted": typed("bool", &[k, n], m.outvoted.iter().flatten().map(|&b| f64::from(u8::from(b)))),
        "root": rows_of(&m.root),
        "u": line_of(&m.u),
        "feet": feet_of(&m.feet),
        "planted": bool_rows(&m.planted),
    })
}

fn merge(args: &Args) -> Result<Answer, NotAsked> {
    let list = arg(args, 0, "many")?.as_array().ok_or_else(|| no("no list"))?;
    let n = usize::try_from(integer(arg(args, 1, "n")?)?).ok().ok_or_else(|| no("n"))?;
    let placed: Vec<Placed> = list.iter().map(placed_of).collect::<Result<_, _>>()?;
    let mut doubts: Vec<Vec<bool>> = list.iter().map(|p| flags(member(p, "doubt")?)).collect::<Result<_, _>>()?;
    let suspects: Vec<Vec<bool>> = list.iter().map(|p| flags(member(p, "suspect")?)).collect::<Result<_, _>>()?;
    let pieces: Vec<Vec<i64>> = list.iter().map(|p| wholes(member(p, "piece")?)).collect::<Result<_, _>>()?;
    let lengths = placed.iter().flat_map(|p| [p.ok.len(), p.root.len(), p.u.len(), p.feet.len(), p.planted.len()]);
    if lengths.chain(doubts.iter().chain(&suspects).map(Vec::len)).chain(pieces.iter().map(Vec::len)).any(|l| l != n) || n == 0 {
        return Err(no("rows that are not as many as the frames"));
    }
    let mut tellers: Vec<Teller> = placed
        .iter()
        .zip(&mut doubts)
        .zip(suspects.iter().zip(&pieces))
        .map(|((placed, doubt), (suspect, piece))| Teller { placed, doubt, suspect, piece })
        .collect();
    let out = stage::merged(&mut tellers, n);
    let said: Vec<Value> = list
        .iter()
        .zip(&doubts)
        .map(|(p, doubt)| {
            let mut p = p.as_object().cloned().unwrap_or_default();
            p.insert("doubt".to_owned(), bools(doubt));
            Value::Object(p)
        })
        .collect();
    Ok(after(merged_value(&out, n), Value::Array(said)))
}

/// A clip for what stands on a stage: who is in it, and its camera.
fn staged(of: &Value, frames: usize) -> Result<Clip, NotAsked> {
    let mut clip = clip_of(of)?;
    let n = if clip.n == 0 { frames } else { clip.n };
    people_of(&mut clip, of, n)?;
    Ok(clip)
}

fn placed(args: &Args) -> Result<Answer, NotAsked> {
    let clip = clip_of(arg(args, 0, "clip")?)?;
    let of = arg(args, 1, "p")?;
    let n = clip.n;
    if [clip.f.len(), clip.r.len(), clip.c.len(), clip.rms.len()] != [n; 4] {
        return Err(no("a state that no clip is in"));
    }
    let p = person_of("", of, n)?;
    let out = stage::placed(&clip, &p);
    got(json!({
        "ok": bools(&out.ok),
        "doubt": bools(&p.doubt),
        "suspect": bools(&p.suspect),
        "piece": ints(&p.piece),
        "weak": bools(&out.weak),
        "root": rows_of(&out.root),
        "u": line_of(&out.u),
        "feet": feet_of(&out.feet),
        "planted": bool_rows(&out.planted),
        "top": line_of(&out.top),
    }))
}

fn motion(args: &Args) -> Result<Answer, NotAsked> {
    let of = arg(args, 0, "p")?;
    let n = member(of, "tall").and_then(line)?.len();
    let p = person_of("", of, n)?;
    if n == 0 {
        return Err(no("no frame"));
    }
    let (moved, there) = stage::motion(&p);
    got(json!([rows_of(&moved), bool_rows(&there)]))
}

fn late(args: &Args) -> Result<Answer, NotAsked> {
    let mut clips = Vec::new();
    for (place, name) in [(0, "one"), (1, "other")] {
        let of = arg(args, place, name)?;
        let n =
            entries(member(of, "people")?)?.first().and_then(|(_, p)| p.get("tall")).map_or(Ok(0), |tall| line(tall).map(|t| t.len()))?;
        clips.push(staged(of, n)?);
    }
    let [one, other] = clips.as_slice() else { return Err(no("two clips")) };
    let frames = |c: &Clip| c.people.iter().map(|p| p.have.len()).collect::<Vec<_>>();
    let mut all = frames(one);
    all.extend(frames(other));
    if all.iter().any(|n| *n == 0 || Some(n) != all.first()) {
        return Err(no("videos of another length"));
    }
    got(stage::late(one, other).map(|(late, best, here, seen)| json!([numeric(late), numeric(best), numeric(here), seen])))
}

fn frames_of(of: &Value) -> Result<usize, NotAsked> {
    usize::try_from(integer(of)?).ok().ok_or_else(|| no("a negative number of frames"))
}

fn absent(args: &Args) -> Result<Answer, NotAsked> {
    let n = frames_of(arg(args, 3, "n")?)?;
    let name = text(arg(args, 1, "member")?)?;
    let place = arg(args, 2, "place")?;
    let place = Merged { ok: flags(member(place, "ok")?)?, root: rows::<2>(member(place, "root")?, &[2])?, ..Merged::default() };
    let clips: Vec<Clip> =
        arg(args, 0, "clips")?.as_array().ok_or_else(|| no("no list"))?.iter().map(|c| staged(c, n)).collect::<Result<_, _>>()?;
    let fits = |c: &Clip| c.valid.len() == n && c.f.len() == n && c.stray.len() == n;
    if place.ok.len() != n || place.root.len() != n || clips.iter().any(|c| c.kind == Kind::Wide && !fits(c)) {
        return Err(no("rows that are not as many as the frames"));
    }
    got(bools(&together::absent(&clips, &name, &place, n)))
}

fn camera_value(c: &formation::Camera) -> Value {
    json!({
        "rail": rows_of(&c.rail),
        "aim": rows_of(&c.aim),
        "shot": ints(&c.shot),
        "observed": bools(&c.observed),
        "distance": line_of(&c.distance),
        "fov": line_of(&c.fov),
        "source": c.source,
    })
}

fn camera_way(args: &Args) -> Result<Answer, NotAsked> {
    let n = frames_of(arg(args, 1, "n")?)?;
    let clips: Vec<Clip> = arg(args, 0, "clips")?.as_array().ok_or_else(|| no("no list"))?.iter().map(clip_of).collect::<Result<_, _>>()?;
    let fits = |c: &Clip| [c.valid.len(), c.f.len(), c.r.len(), c.c.len(), c.link.len(), c.known.len(), c.shot.len()] == [n; 7];
    if n == 0 || !clips.iter().all(fits) {
        return Err(no("a state that no clip is in"));
    }
    let (camera, blockers) = together::camera_way(&clips, n);
    got(json!([camera.as_ref().map(camera_value), value(blockers)?]))
}

fn points_value(p: &formation::Points) -> Value {
    let n = p.who.len();
    json!({
        "t": line_of(&p.t),
        "xy": typed("float32", &[n, POINTS, 2], p.xy.iter().flatten().flatten().map(|&x| f64::from(x))),
        "z": single(&p.z),
        "score": single(&p.score),
        "box": single(&p.boxes),
        "who": ints(&p.who),
        "size": ints(&p.size),
    })
}

fn bodies(args: &Args) -> Result<Answer, NotAsked> {
    let n = frames_of(arg(args, 3, "n")?)?;
    let name = text(arg(args, 2, "member")?)?;
    let mut order: Vec<(String, i64)> =
        entries(arg(args, 1, "order")?)?.into_iter().map(|(k, v)| Ok((text(&k)?, integer(v)?))).collect::<Result<_, NotAsked>>()?;
    order.sort_by_key(|(_, place)| *place);
    if order.iter().enumerate().any(|(i, (_, place))| i64::try_from(i) != Ok(*place)) {
        return Err(no("an order that is not one of the sources"));
    }
    let order: Vec<String> = order.into_iter().map(|(id, _)| id).collect();
    let bad: Vec<(String, Vec<bool>)> =
        entries(arg(args, 4, "bad")?)?.into_iter().map(|(k, v)| Ok((text(&k)?, flags(v)?))).collect::<Result<_, NotAsked>>()?;
    let mut clips = Vec::new();
    for of in arg(args, 0, "clips")?.as_array().ok_or_else(|| no("no list"))? {
        let mut clip = clip_of(of)?;
        people_of(&mut clip, of, n)?;
        for (p, (_, told)) in clip.people.iter_mut().zip(entries(of.get("people").unwrap_or(&Value::Null)).unwrap_or_default()) {
            let rows = |name: &str| -> Result<Vec<usize>, NotAsked> {
                let pictures = clip.data.frame.len();
                wholes(member(told, name)?)?
                    .into_iter()
                    .map(|row| {
                        // -1 is the last row, as numpy reads it
                        let row = if row < 0 { row + pictures as i64 } else { row };
                        usize::try_from(row).ok().filter(|row| *row < pictures).ok_or_else(|| no("a row that is not there"))
                    })
                    .collect()
            };
            (p.a, p.b) = (rows("a")?, rows("b")?);
        }
        if !order.contains(&clip.id) && clip.people.iter().any(|p| p.member == name) {
            return Err(no("a source that the order does not name"));
        }
        if clip.f.len() != n || clip.part.len() != n || clip.shot.len() != n || clip.people.iter().any(|p| p.a.len() != n) {
            return Err(no("rows that are not as many as the frames"));
        }
        clips.push(clip);
    }
    let (points, source) = together::bodies(&clips, &order, &name, n, &bad);
    got(json!([points_value(&points), ints(&source)]))
}

fn actor_value(a: &formation::Actor) -> Value {
    json!({
        "track": ints(&a.track),
        "observed": bools(&a.observed),
        "interpolated": bools(&a.interpolated),
        "root": rows_of(&a.root),
        "feet": feet_of(&a.feet),
        "eye": rows_of(&a.eye),
        "lean": line_of(&a.lean),
        "planted": bool_rows(&a.planted),
        "uncertainty": line_of(&a.uncertainty),
        "source": ints(&a.source),
        "points": points_value(&a.points),
    })
}

/// A source of `recover` as a typed caller has read it.
fn source(of: &Value) -> Result<Source, NotAsked> {
    if !of.is_object() {
        return Err(no("a source that is no dict"));
    }
    let word = |name: &str| match of.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(no("a name that is no text")),
    };
    let offset = match of.get("offset") {
        None | Some(Value::Null) => None,
        Some(v) => Some(number(v)?),
    };
    let tracks = match of.get("tracks") {
        Some(dict @ (Value::Object(_) | Value::Array(_))) => entries(dict)
            .ok()
            .map(|pairs| {
                pairs
                    .into_iter()
                    .map(|(k, v)| {
                        let track = match &k {
                            Value::String(s) => num::int_of(s).ok().and_then(|t| i64::try_from(t).ok()),
                            other => other.as_i64(),
                        };
                        Ok((track.ok_or_else(|| no("a track that is no number"))?, text(v)?))
                    })
                    .collect::<Result<Vec<_>, NotAsked>>()
            })
            .transpose()?,
        _ => None,
    };
    let data = match of.get("data") {
        Some(data) => footage(data)?,
        None => None,
    };
    Ok(Source {
        id: word("id")?.unwrap_or_default(),
        edition: word("edition")?,
        kind: word("kind")?,
        offset,
        tracks,
        mirrored: of.get("mirrored").is_some_and(py_value::truthy),
        data,
        calibration: calibrations(of.get("calibration"))?,
    })
}

fn recover(args: &Args) -> Result<Answer, NotAsked> {
    let sources: Vec<Source> =
        arg(args, 0, "sources")?.as_array().ok_or_else(|| no("no list"))?.iter().map(source).collect::<Result<_, _>>()?;
    for source in &sources {
        if let Some(data) = &source.data {
            possible(&data.flow)?;
        }
    }
    let members = args.texts(1, "members")?;
    let frames = integer(arg(args, 2, "frames")?)?;
    let out = match formation::recover(sources, &members, frames) {
        Ok(out) => out,
        Err(_) => return Ok(Answer::Raises("ValueError")),
    };
    let actors: Map<String, Value> = out.actors.iter().map(|(name, a)| (name.clone(), actor_value(a))).collect();
    got(json!({
        "fps": formation::FPS,
        "frames": out.frames,
        "edition": out.edition,
        "actors": actors,
        "camera": out.camera.as_ref().map(camera_value),
        "sources": value(out.sources)?,
        "conflicts": value(out.conflicts)?,
        "gaps": value(out.gaps)?,
        "blockers": value(out.blockers)?,
    }))
}

fn start(args: &Args) -> Result<Answer, NotAsked> {
    let h = square(arg(args, 0, "H")?)?;
    let at = rows::<3>(arg(args, 1, "at")?, &[3])?;
    let p = rows::<2>(arg(args, 2, "p")?, &[2])?;
    finite(h.as_flattened())?;
    finite(at.as_flattened())?;
    finite(p.as_flattened())?;
    if at.len() != p.len() {
        return Err(no("marks that do not go together"));
    }
    // where the two directions of the floor are one, the turn is made of rounding
    let stays = steady(|wobble| {
        let h = h.map(|row| row.map(&mut *wobble));
        let Seeing { f, r, c } = fit::start(h, &at, &p);
        [f].into_iter().chain(c).chain(r.into_iter().flatten()).map(rough).collect::<Vec<_>>()
    });
    if !stays {
        return Err(no(UNSTEADY));
    }
    let Seeing { f, r, c } = fit::start(h, &at, &p);
    got(json!([numeric(f), floats(&[3, 3], r.into_iter().flatten()), line_of(&c)]))
}

/// Four screens, or a zoom of e to the fourth, between two pictures: the last digit of `exp` then turns the whole camera.
fn possible(moves: &[[f64; 4]]) -> Result<(), NotAsked> {
    if moves.iter().flatten().any(|x| x.is_finite() && x.abs() > 4.0) { Err(no("a movement no video has")) } else { Ok(()) }
}

/// Whether the answer of a fit stays when every number of its marks is moved by less than a ten-billionth. Where it does not (marks
/// that leave the camera open, marks that no camera explains), Python's answer hangs on the last digits of its LAPACK and BLAS, and
/// there is nothing to compare it with.
fn steady<T: PartialEq>(run: impl Fn(&mut dyn FnMut(f64) -> f64) -> T) -> bool {
    let first = run(&mut |x| x);
    (1..=16_u64).all(|seed| {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        run(&mut |x| {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let shake = ((state >> 40) as f64 / 16_777_216.0 - 0.5) * 2e-10;
            x * (1.0 + shake) + shake
        }) == first
    })
}

/// A number as far as the judge tells it apart.
fn rough(x: f64) -> i64 {
    (x * 1e4).round() as i64
}

const OPEN: &str = "marks of fewer than four places: a whole plane of homographies, and LAPACK picks one";

/// Fewer than four different places leave a homography open.
fn open(at: &[V3]) -> bool {
    let mut places: Vec<(u64, u64)> = at.iter().map(|at| (at[0].to_bits(), at[2].to_bits())).collect();
    places.sort_unstable();
    places.dedup();
    places.len() < 4
}

/// Floors a thousand standing heights wide are no stage: the normal matrix of such marks has no digit left.
fn stage_sized(at: &[V3]) -> Result<(), NotAsked> {
    if at.iter().flatten().all(|x| x.abs() <= 1000.0) { Ok(()) } else { Err(no("marks farther apart than any stage")) }
}

/// Marks that reach the homography and leave it open.
fn left_open(p: &[[f64; 2]], at: &[V3], row: &[usize], moves: &[[f64; 4]], least: usize) -> bool {
    open(at) && !matches!(fit::fitted(p, at, row, moves, least), Err("few_points" | "flat_points"))
}

const UNSTEADY: &str = "a camera that hangs on the last digit of the marks";

/// Why the links of a clip have no camera, and what the found ones are, roughly.
fn found(clip: &Clip) -> (Vec<(i64, &'static str)>, Vec<i64>) {
    let numbers = clip.f.iter().chain(clip.c.iter().flatten()).chain(clip.r.iter().flatten().flatten());
    (clip.why.clone(), numbers.map(|&x| rough(x)).collect())
}

fn fitted(args: &Args) -> Result<Answer, NotAsked> {
    let p = rows::<2>(arg(args, 0, "p")?, &[2])?;
    let at = rows::<3>(arg(args, 1, "at")?, &[3])?;
    let row = places(arg(args, 2, "row")?)?;
    let moves = rows::<4>(arg(args, 3, "moves")?, &[4])?;
    let least = usize::try_from(integer(arg(args, 4, "least")?)?).ok().ok_or_else(|| no("least"))?;
    finite(p.as_flattened())?;
    finite(at.as_flattened())?;
    finite(moves.as_flattened())?;
    possible(&moves)?;
    stage_sized(&at)?;
    if p.len() != at.len() || p.len() != row.len() || row.iter().any(|&r| r >= moves.len()) || least < 2 {
        return Err(no("marks that do not go together"));
    }
    if left_open(&p, &at, &row, &moves, least) {
        return Err(no(OPEN));
    }
    let stays = steady(|wobble| {
        let p: Vec<[f64; 2]> = p.iter().map(|p| p.map(&mut *wobble)).collect();
        let at: Vec<V3> = at.iter().map(|at| at.map(&mut *wobble)).collect();
        fit::fitted(&p, &at, &row, &moves, least)
            .map(|cam| [cam.seeing.f, cam.rms].into_iter().chain(cam.seeing.c).map(rough).collect::<Vec<_>>())
    });
    if !stays {
        return Err(no(UNSTEADY));
    }
    got(match fit::fitted(&p, &at, &row, &moves, least) {
        Err(why) => json!({"why": why}),
        Ok(cam) => json!({
            "why": null,
            "g": cam.g,
            "f": numeric(cam.seeing.f),
            "R": floats(&[3, 3], cam.seeing.r.into_iter().flatten()),
            "C": line_of(&cam.seeing.c),
            "rms": numeric(cam.rms),
            "count": cam.count,
        }),
    })
}

/// `_between` of an array of any shape.
fn between(args: &Args) -> Result<Answer, NotAsked> {
    let v = array(arg(args, 0, "v")?)?;
    let (a, b) = (wholes(arg(args, 1, "a")?)?, wholes(arg(args, 2, "b")?)?);
    let part = line(arg(args, 3, "part")?)?;
    let (&rows, tail) = v.shape.split_first().ok_or_else(|| no("no rows"))?;
    let width: usize = tail.iter().product();
    let row = |i: i64| -> Result<&[f64], NotAsked> {
        let i = if i < 0 { i + rows as i64 } else { i };
        let i = usize::try_from(i).ok().filter(|i| *i < rows).ok_or_else(|| no("a row that is not there"))?;
        Ok(&v.data[i * width..(i + 1) * width])
    };
    if a.len() != b.len() || a.len() != part.len() {
        return Err(no("places that do not go together"));
    }
    let mut out = Vec::with_capacity(a.len() * width);
    for ((&a, &b), &w) in a.iter().zip(&b).zip(&part) {
        out.extend(row(a)?.iter().zip(row(b)?).map(|(&x, &y)| clip::mix(x, y, w)));
    }
    let mut shape = v.shape.clone();
    shape[0] = a.len();
    got(floats(&shape, out))
}

/// `_project`: a lens, a turn and a place for all points, or one for each.
fn project(args: &Args) -> Result<Answer, NotAsked> {
    let f = arg(args, 0, "f")?;
    let r = array(arg(args, 1, "R")?)?;
    let c = array(arg(args, 2, "C")?)?;
    let at = rows::<3>(arg(args, 3, "at")?, &[3])?;
    let n = at.len();
    let f = match f.get("$array") {
        Some(_) => line(f)?,
        None => vec![number(f)?; n],
    };
    let turns: Vec<M3> =
        if r.shape == [3, 3] { vec![matrix(std::array::from_fn(|i| r.data[i])); n] } else { matrices(arg(args, 1, "R")?)? };
    let places: Vec<V3> = if c.shape == [3] { vec![std::array::from_fn(|i| c.data[i]); n] } else { rows::<3>(arg(args, 2, "C")?, &[3])? };
    if [f.len(), turns.len(), places.len()] != [n; 3] {
        return Err(no("cameras that are not as many as the points"));
    }
    let out: Vec<[f64; 2]> = (0..n).map(|i| camera::project(f[i], &turns[i], places[i], at[i])).collect();
    got(rows_of(&out))
}

fn views(args: &Args) -> Result<Answer, NotAsked> {
    let f = number(arg(args, 0, "f")?)?;
    let r = square(arg(args, 1, "R")?)?;
    let g = integer(arg(args, 2, "g")?)?;
    let moves = rows::<4>(arg(args, 3, "moves")?, &[4])?;
    let g = usize::try_from(g).ok().ok_or_else(|| no("a picture before the first"))?;
    // the narrowest lens a fit accepts is 0.3; far below it a turn of millions of radians loses its last digits
    if f.is_nan() || f.abs() <= 0.01 {
        return Err(no("a lens no camera has"));
    }
    possible(&moves)?;
    if moves.iter().flatten().any(|x| *x != 0.0) && g >= moves.len() {
        return Err(no("a picture that is not there"));
    }
    let (lens, turn) = camera::views(f, r, g, &moves);
    got(json!([line_of(&lens), matrices_of(&turn)]))
}

fn held(args: &Args) -> Result<Answer, NotAsked> {
    let moves = rows::<4>(arg(args, 0, "moves")?, &[4])?;
    let (s, b) = camera::held(&moves);
    let complex = |v: Vec<Z>| rows_of(&v.iter().map(|z| [z.re, z.im]).collect::<Vec<_>>());
    got(json!([complex(s), complex(b)]))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_runs" => got(formation::runs(&flags(arg(args, 0, "mask")?)?)),
        "_spans" => {
            let used = flags(arg(args, 0, "use")?)?;
            let keys: Vec<Vec<f64>> = args.positional.iter().skip(1).map(line).collect::<Result<_, _>>()?;
            if keys.iter().any(|k| k.len() != used.len()) || used.is_empty() {
                return Err(no("keys that are not as long as the runs"));
            }
            got(formation::spans(&used, |i| keys.iter().any(|k| k[i] != k[i - 1])))
        }
        "_between" => between(args),
        "_share" => {
            let (a, b) = (rows::<4>(arg(args, 0, "a")?, &[4])?, rows::<4>(arg(args, 1, "b")?, &[4])?);
            if a.len() != b.len() {
                return Err(no("boxes that do not go together"));
            }
            got(line_of(&a.iter().zip(&b).map(|(&a, &b)| clip::share(a, b)).collect::<Vec<_>>()))
        }
        "_project" => project(args),
        "_rays" => {
            let f = line(arg(args, 0, "f")?)?;
            let r = matrices(arg(args, 1, "R")?)?;
            let p = rows::<2>(arg(args, 2, "p")?, &[2])?;
            if r.len() != f.len() || p.len() != f.len() {
                return Err(no("rays that do not go together"));
            }
            got(rows_of(&(0..p.len()).map(|i| camera::ray(f[i], &r[i], p[i])).collect::<Vec<_>>()))
        }
        "_floor" => {
            let (c, d) = (rows::<3>(arg(args, 0, "C")?, &[3])?, rows::<3>(arg(args, 1, "d")?, &[3])?);
            if c.len() != d.len() {
                return Err(no("rays that do not go together"));
            }
            got(rows_of(&c.iter().zip(&d).map(|(&c, &d)| camera::floor(c, d)).collect::<Vec<_>>()))
        }
        "_views" => views(args),
        "_held" => held(args),
        "_homography" => Err(no("an eigenvector, unique up to its sign: judged by _start and _fitted")),
        "_start" => start(args),
        "_fitted" => fitted(args),
        "_checked" => {
            let of = arg(args, 0, "source")?;
            let data = match of.get("data") {
                Some(data) => footage(data)?,
                None => None,
            };
            let mirrored = of.get("mirrored").is_some_and(py_value::truthy);
            match data.and_then(|data| clip::checked(data, mirrored)) {
                Some(data) => got(data_value(&data)),
                None => Ok(Answer::Says("Refused", "data".to_owned())),
            }
        }
        "_tall" => {
            let body = pairs::<23, 46>(rows::<46>(arg(args, 0, "body")?, &[23, 2])?);
            let conf = rows::<23>(arg(args, 1, "conf")?, &[23])?;
            let boxes = rows::<4>(arg(args, 2, "box")?, &[4])?;
            if conf.len() != body.len() || boxes.len() != body.len() {
                return Err(no("frames that are not as many"));
            }
            got(line_of(&body.iter().zip(&conf).zip(&boxes).map(|((body, conf), b)| clip::tall(body, conf, *b)).collect::<Vec<_>>()))
        }
        "_filled" => {
            let v = array(arg(args, 0, "v")?)?;
            let known = flags(arg(args, 1, "known")?)?;
            let on = flags(arg(args, 2, "on")?)?;
            if v.shape.first() != Some(&known.len()) || known.len() != on.len() {
                return Err(no("frames that are not as many"));
            }
            match v.shape.get(1) {
                Some(2) => got(rows_of(&together::filled(&v.shaped::<2>(&[2])?, &known, &on))),
                Some(3) => got(rows_of(&together::filled(&v.shaped::<3>(&[3])?, &known, &on))),
                _ => Err(no("rows of another width")),
            }
        }
        "_merged" => merge(args),
        "_placed" => placed(args),
        "_motion" => motion(args),
        "_late" => late(args),
        "_absent" => absent(args),
        "_camera" => camera_way(args),
        "_bodies" => bodies(args),
        "_Clip._cut" => cut(args),
        "_Clip._person" => person(args),
        "_Clip.calibrate" => calibrate(args),
        "_Clip.untangle" => untangle(args),
        "_Clip.settle" => settle(args),
        "_quarrels" => quarrels(args),
        "_in_time" => in_time(args),
        "_Clip.fit" => fit_links(args),
        "recover" => recover(args),
        _ => Err(no("judged through recover")),
    }
}
