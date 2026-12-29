use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use crate::arrays::Array;
use serde_json::{Map, Value, json};
use velody_logic::answer::reader::Json;
use velody_logic::dance_review::{Report, compare, score};

/// A value of a case as it is tagged, so that `1`, `1.0` and `True` stay apart, a dict keeps its order, and a number that is
/// none stays one.
fn read(of: &Value) -> Result<Json, NotAsked> {
    let no = || NotAsked(format!("no value of JSON: {:.80}", of.to_string()));
    let (tag, inner) = of.as_object().filter(|o| o.len() == 1).and_then(|o| o.iter().next()).ok_or_else(no)?;
    let list = || inner.as_array().ok_or_else(no);
    Ok(match tag.as_str() {
        "$none" => Json::Null,
        "$bool" => Json::Bool(inner.as_bool().ok_or_else(no)?),
        "$int" => inner.as_i64().map_or_else(|| Json::Big(inner.to_string()), Json::Int),
        "$float" => Json::Float(inner.as_str().and_then(|x| x.parse().ok()).ok_or_else(no)?),
        "$str" => Json::Text(inner.as_str().ok_or_else(no)?.to_owned()),
        "$list" | "$tuple" | "$set" | "$frozenset" => Json::List(list()?.iter().map(read).collect::<Result<_, _>>()?),
        "$dict" => Json::Object(
            list()?
                .iter()
                .map(|pair| {
                    let key = pair.get(0).and_then(|key| key.get("$str")).and_then(Value::as_str).ok_or_else(no)?;
                    Ok((key.to_owned(), read(pair.get(1).ok_or_else(no)?)?))
                })
                .collect::<Result<_, NotAsked>>()?,
        ),
        "$array" => {
            let array = Array::read(of)?;
            nested(&array.dtype, &array.shape, &array.data)
        }
        _ => return Err(no()),
    })
}

/// An array as the lists that a file of JSON has in its place.
fn nested(dtype: &str, shape: &[usize], data: &[f64]) -> Json {
    match shape.split_first() {
        None => {
            let x = data.first().copied().unwrap_or_default();
            match dtype {
                "bool" => Json::Bool(x != 0.0),
                "float32" | "float64" => Json::Float(x),
                _ => Json::Int(x as i64),
            }
        }
        Some((&n, rest)) => {
            let each = data.len().checked_div(n).unwrap_or(0);
            Json::List((0..n).map(|i| nested(dtype, rest, data.get(i * each..(i + 1) * each).unwrap_or_default())).collect())
        }
    }
}

fn arg(args: &Args, place: usize, name: &str) -> Result<Json, NotAsked> {
    read(args.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))?)
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "compare" => got(compare(&arg(args, 0, "reference")?, &arg(args, 1, "rendered")?)),
        "_score" => {
            let fresh = json!({"issues": {"$list": []}, "measures": {"$list": []}, "name": {"$str": ""},
                               "key": {"$bool": false}, "start": {"$int": 0}});
            if args.arg(0, "report", None).and_then(|r| r.get("fields")) != Some(&fresh) {
                return Err(NotAsked("a report that has already been written in".to_owned()));
            }
            let (reference, rendered) = (arg(args, 1, "ref")?, arg(args, 2, "made")?);
            let mut report = Report::default();
            match score(&mut report, &reference, &rendered) {
                Err(gap) => Ok(Answer::Says("Unusable", gap.0)),
                Ok(score) => {
                    let score = score.map(|s| {
                        let cuts = Array::new("int64", &[s.cuts.len()], s.cuts.iter().map(|&c| c as f64)).value();
                        json!([s.frames, s.members, cuts])
                    });
                    let mut after = Map::new();
                    after.insert("0".to_owned(), value(report)?);
                    Ok(Answer::After(value(score)?, after))
                }
            }
        }
        other => Err(NotAsked(format!("unknown function {other}"))),
    }
}
