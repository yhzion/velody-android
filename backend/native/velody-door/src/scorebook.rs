//! `scorebook.compose` and `.reference`: `recovered` is the dict of `formation.recover`, read into the Rust type.

use crate::args::{Answer, Args, Asked, NotAsked, got};
use crate::arrays::Array;
use serde_json::{Value, json};
use velody_logic::formation::{Actor, Blocker, Camera, Conflict, Gap, Geometry, Points, Recovered, SourceReport};
use velody_logic::scorebook::{Refused, compose, reference};

fn no(why: &str) -> NotAsked {
    NotAsked(why.to_owned())
}

fn member<'a>(of: &'a Value, name: &str) -> Result<&'a Value, NotAsked> {
    of.get(name).ok_or_else(|| NotAsked(format!("recovered without {name}")))
}

fn list<'a>(of: &'a Value, name: &str) -> Result<&'a Vec<Value>, NotAsked> {
    member(of, name)?.as_array().ok_or_else(|| no("no list"))
}

fn text(of: &Value, name: &str) -> Result<String, NotAsked> {
    member(of, name)?.as_str().map(str::to_owned).ok_or_else(|| no("no text"))
}

fn maybe(of: &Value, name: &str) -> Option<String> {
    of.get(name).and_then(Value::as_str).map(str::to_owned)
}

fn count(of: &Value, name: &str) -> Result<usize, NotAsked> {
    member(of, name)?.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| no("no count"))
}

/// The array of `name`, of the dtypes that `formation` writes, with `tail` after its first side.
fn array(of: &Value, name: &str, dtypes: &[&str], tail: &[usize]) -> Result<Array, NotAsked> {
    let found = Array::read(member(of, name)?)?;
    let shaped = found.shape.split_first().is_some_and(|(_, rest)| rest == tail);
    if shaped && dtypes.contains(&found.dtype.as_str()) { Ok(found) } else { Err(NotAsked(format!("{name} of another shape"))) }
}

fn floats(of: &Value, name: &str, tail: &[usize]) -> Result<Vec<f64>, NotAsked> {
    Ok(array(of, name, &["float64"], tail)?.data)
}

fn wholes(of: &Value, name: &str) -> Result<Vec<i64>, NotAsked> {
    Ok(array(of, name, &["int64", "int32"], &[])?.data.into_iter().map(|v| v as i64).collect())
}

fn flags(of: &Value, name: &str) -> Result<Vec<bool>, NotAsked> {
    Ok(array(of, name, &["bool"], &[])?.data.into_iter().map(|v| v != 0.0).collect())
}

fn rows<const N: usize>(data: &[f64]) -> Vec<[f64; N]> {
    data.as_chunks::<N>().0.to_vec()
}

fn single<const N: usize>(of: &Value, name: &str, tail: &[usize]) -> Result<Vec<[f32; N]>, NotAsked> {
    let data: Vec<f32> = array(of, name, &["float32"], tail)?.data.into_iter().map(|v| v as f32).collect();
    Ok(data.as_chunks::<N>().0.to_vec())
}

fn points(of: &Value) -> Result<Points, NotAsked> {
    let xy = single::<266>(of, "xy", &[133, 2])?;
    let size = wholes(of, "size")?;
    Ok(Points {
        t: floats(of, "t", &[])?,
        xy: xy.iter().map(|row| std::array::from_fn(|i| [row[2 * i], row[2 * i + 1]])).collect(),
        z: single::<133>(of, "z", &[133])?,
        score: single::<133>(of, "score", &[133])?,
        boxes: single::<4>(of, "box", &[4])?,
        who: wholes(of, "who")?,
        size: <[i64; 2]>::try_from(size).map_err(|_other| no("a size that is not two"))?,
    })
}

fn actor(of: &Value) -> Result<Actor, NotAsked> {
    let feet = floats(of, "feet", &[2, 3])?;
    Ok(Actor {
        track: wholes(of, "track")?,
        observed: flags(of, "observed")?,
        interpolated: flags(of, "interpolated")?,
        root: rows::<2>(&floats(of, "root", &[2])?),
        feet: rows::<6>(&feet).into_iter().map(|[a, b, c, d, e, f]| [[a, b, c], [d, e, f]]).collect(),
        eye: rows::<3>(&floats(of, "eye", &[3])?),
        lean: floats(of, "lean", &[])?,
        planted: array(of, "planted", &["bool"], &[2])?.data.as_chunks::<2>().0.iter().map(|p| p.map(|v| v != 0.0)).collect(),
        uncertainty: floats(of, "uncertainty", &[])?,
        source: wholes(of, "source")?,
        points: points(member(of, "points")?)?,
    })
}

fn leaked(of: &Value, name: &str) -> Result<&'static str, NotAsked> {
    Ok(&*text(of, name)?.leak())
}

fn whole(of: &Value, name: &str) -> Result<i64, NotAsked> {
    member(of, name)?.as_i64().ok_or_else(|| no("no whole number"))
}

fn geometry(of: &Value) -> Result<Geometry, NotAsked> {
    Ok(Geometry {
        shot: whole(of, "shot")?,
        from: count(of, "from")?,
        till: count(of, "till")?,
        how: of.get("how").and_then(Value::as_str).map(|how| &*how.to_owned().leak()),
        rms: of.get("rms").and_then(Value::as_f64),
        contacts: count(of, "contacts")?,
        why: None,
    })
}

fn recovered(of: &Value) -> Result<Recovered, NotAsked> {
    if member(of, "fps")?.as_i64() != Some(30) {
        return Err(no("a clock that formation has not"));
    }
    let actors = member(of, "actors")?.as_object().ok_or_else(|| no("no dict"))?;
    let camera = match member(of, "camera")? {
        Value::Null => None,
        camera => {
            let shot = wholes(camera, "shot")?;
            Some(Camera {
                rail: rows::<4>(&floats(camera, "rail", &[4])?),
                aim: rows::<3>(&floats(camera, "aim", &[3])?),
                shot,
                observed: flags(camera, "observed")?,
                distance: floats(camera, "distance", &[])?,
                fov: floats(camera, "fov", &[])?,
                source: text(camera, "source")?,
            })
        }
    };
    let sources = list(of, "sources")?
        .iter()
        .map(|s| {
            Ok(SourceReport {
                id: text(s, "id")?,
                kind: maybe(s, "kind"),
                used: member(s, "used")?.as_bool().ok_or_else(|| no("no flag"))?,
                why: None,
                late_ms: None,
                against: None,
                geometry: list(s, "geometry")?.iter().map(geometry).collect::<Result<_, _>>()?,
            })
        })
        .collect::<Result<_, NotAsked>>()?;
    let conflicts = list(of, "conflicts")?
        .iter()
        .map(|c| {
            Ok(Conflict {
                kind: text(c, "kind")?,
                source: text(c, "source")?,
                from: count(c, "from")?,
                till: count(c, "till")?,
                settled: c.get("settled").and_then(Value::as_bool),
                ..Conflict::default()
            })
        })
        .collect::<Result<_, NotAsked>>()?;
    let gaps = list(of, "gaps")?
        .iter()
        .map(|g| {
            Ok(Gap {
                member: text(g, "member")?,
                from: count(g, "from")?,
                till: count(g, "till")?,
                why: leaked(g, "why")?,
                filled: member(g, "filled")?.as_bool().ok_or_else(|| no("no flag"))?,
            })
        })
        .collect::<Result<_, NotAsked>>()?;
    let blockers = list(of, "blockers")?
        .iter()
        .map(|b| {
            Ok(Blocker {
                scope: leaked(b, "scope")?,
                id: maybe(b, "id"),
                from: count(b, "from")?,
                till: count(b, "till")?,
                why: leaked(b, "why")?,
            })
        })
        .collect::<Result<_, NotAsked>>()?;
    Ok(Recovered {
        frames: count(of, "frames")?,
        edition: maybe(of, "edition"),
        actors: actors.iter().map(|(who, a)| Ok((who.clone(), actor(a)?))).collect::<Result<_, NotAsked>>()?,
        camera,
        sources,
        conflicts,
        gaps,
        blockers,
    })
}

fn answered(of: Result<Value, Refused>) -> Asked {
    match of {
        Ok(value) => Ok(Answer::Got(value)),
        Err(Refused { name, words }) => Ok(Answer::Says(name, words)),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let arg = |place, name: &str| args.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")));
    // the comparison as the ledger's review takes it
    if name == "review" {
        let judged = velody_store::editions::compare(arg(0, "reference")?, arg(1, "rendered")?);
        return got(json!({"verdict": judged.verdict, "issues": judged.issues, "measures": judged.measures}));
    }
    let seen = recovered(arg(1, "recovered")?)?;
    match name {
        "compose" => answered(compose(arg(0, "manifest")?, &seen)),
        "reference" => answered(reference(arg(0, "manifest")?, &seen, arg(2, "sections")?, arg(3, "views")?)),
        other => Err(NotAsked(format!("unknown function {other}"))),
    }
}
