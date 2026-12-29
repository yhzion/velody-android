//! `align.*`: the rules of the ear. `spell`, `tight`, `certainty`, `singing`, `glide`, `rise`, `finish` and `phrase` are asked by
//! the kit; what takes a tensor in Python (`place`, `follow`, `near`, `hush`, `overhear`, `words`) is asked by the trial's
//! judge with the emission as arrays.

use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use crate::arrays::Array;
use serde_json::{Map, Value};
use velody_logic::align::{self, Emission, Found, Line, Sung, Words};
use velody_logic::series::Fault;

fn fault(of: Fault) -> Asked {
    Ok(Answer::Raises(of.name()))
}

fn answered<T: serde::Serialize>(of: Result<T, Fault>) -> Asked {
    match of {
        Ok(of) => got(of),
        Err(wrong) => fault(wrong),
    }
}

/// A float32 array of one or two axes.
fn floats(of: &Value) -> Result<(Vec<f32>, Vec<usize>), NotAsked> {
    let array = Array::read(of)?;
    if array.dtype != "float32" {
        return Err(NotAsked("not float32, as the ear's".to_owned()));
    }
    Ok((array.data.iter().map(|&x| x as f32).collect(), array.shape))
}

fn envelope(args: &Args, place: usize, name: &str) -> Result<Vec<f32>, NotAsked> {
    let (env, shape) = floats(args.arg(place, name, None).ok_or_else(|| NotAsked(format!("no {name}")))?)?;
    if shape.len() != 1 {
        return Err(NotAsked("an envelope of rows".to_owned()));
    }
    Ok(env)
}

fn number(of: Option<&Value>, name: &str) -> Result<f64, NotAsked> {
    of.and_then(Value::as_f64).ok_or_else(|| NotAsked(format!("{name} is no number")))
}

fn text(of: Option<&Value>, name: &str) -> Result<String, NotAsked> {
    of.and_then(Value::as_str).map(str::to_owned).ok_or_else(|| NotAsked(format!("{name} is no text")))
}

fn list<'v>(of: Option<&'v Value>, name: &str) -> Result<&'v Vec<Value>, NotAsked> {
    of.and_then(Value::as_array).ok_or_else(|| NotAsked(format!("{name} is no list")))
}

fn times(of: Option<&Value>) -> Result<Vec<f64>, NotAsked> {
    list(of, "chars")?.iter().map(|x| number(Some(x), "a time")).collect()
}

/// `dict | None` of `place`: an empty dict counts as none.
fn found(of: &Value) -> Result<Option<Found>, NotAsked> {
    match of {
        Value::Null => Ok(None),
        Value::Object(f) if f.is_empty() => Ok(None),
        Value::Object(f) => {
            Ok(Some(Found { chars: times(f.get("chars"))?, sure: f.get("sure").map_or(Ok(0.0), |x| number(Some(x), "sure"))? }))
        }
        _ => Err(NotAsked("found is neither".to_owned())),
    }
}

fn founds(args: &Args, place: usize) -> Result<Vec<Option<Found>>, NotAsked> {
    list(args.arg(place, "found", None), "found")?.iter().map(found).collect()
}

fn lines(args: &Args, place: usize) -> Result<Vec<Line>, NotAsked> {
    list(args.arg(place, "lines", None), "lines")?
        .iter()
        .map(|l| {
            let t = match l.get("t") {
                None | Some(Value::Null) => None,
                t => Some(number(t, "t")?),
            };
            let n = l.get("n").cloned().ok_or_else(|| NotAsked("a line without n".to_owned()))?;
            Ok(Line { n, t, text: text(l.get("text"), "text")? })
        })
        .collect()
}

/// The emission of a tensor case: `p` and, where the judge gives it, the very probabilities Python took.
struct Given {
    log: Vec<f32>,
    prob: Vec<f32>,
    width: usize,
    unlikely: f32,
    cuda: bool,
}

impl Given {
    fn read(args: &Args, place: usize) -> Result<Given, NotAsked> {
        let (log, shape) = floats(args.arg(place, "p", None).ok_or_else(|| NotAsked("no p".to_owned()))?)?;
        let &[_, width] = shape.as_slice() else { return Err(NotAsked("p has no rows".to_owned())) };
        let prob = match args.named.get("prob") {
            Some(prob) => floats(prob)?.0,
            None => log.iter().map(|x| x.exp()).collect(),
        };
        let unlikely = match args.named.get("unlikely") {
            Some(x) => number(Some(x), "unlikely")? as f32,
            None => (-7.0_f32).exp(),
        };
        let cuda = args.named.get("cuda").and_then(Value::as_bool).unwrap_or(false);
        Ok(Given { log, prob, width, unlikely, cuda })
    }

    fn emission(&self) -> Result<Emission<'_>, NotAsked> {
        Emission::new(&self.log, &self.prob, self.width, self.unlikely, self.cuda)
            .map_err(|wrong| NotAsked(format!("no emission: {}", wrong.name())))
    }
}

/// Only the certainty of every find is read.
fn certainty(args: &Args) -> Asked {
    let found = list(args.arg(0, "found", None), "found")?
        .iter()
        .map(|f| match f {
            Value::Null => Ok(None),
            Value::Object(o) if o.is_empty() => Ok(None),
            f => Ok(Some(Found { chars: Vec::new(), sure: number(f.get("sure"), "sure")? })),
        })
        .collect::<Result<Vec<_>, NotAsked>>()?;
    got(align::certainty(&found))
}

/// `finish` changes the lines it is given: the caller sees them changed.
fn finish(args: &Args) -> Asked {
    let given = list(args.arg(0, "lines", None), "lines")?;
    let mut sung = given
        .iter()
        .map(|l| {
            let t = number(l.get("t"), "t")?;
            Ok(Sung { n: None, t, end: None, text: String::new(), chars: times(l.get("chars"))? })
        })
        .collect::<Result<Vec<_>, NotAsked>>()?;
    if let Err(wrong) = align::finish(&mut sung, &envelope(args, 1, "env")?, number(args.arg(2, "duration", None), "duration")?) {
        return fault(wrong);
    }
    let mut after = given.clone();
    for (line, sung) in after.iter_mut().zip(sung) {
        let line = line.as_object_mut().ok_or_else(|| NotAsked("a line is no dict".to_owned()))?;
        line.insert("t".to_owned(), value(sung.t)?);
        line.insert("chars".to_owned(), value(sung.chars)?);
        line.insert("end".to_owned(), value(sung.end)?);
    }
    let after = if after.is_empty() { Map::new() } else { Map::from_iter([("0".to_owned(), Value::Array(after))]) };
    Ok(Answer::After(Value::Null, after))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "spell" => {
            let ch = text(args.arg(0, "ch", None), "ch")?;
            let mut chars = ch.chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else { return Err(NotAsked("not one character".to_owned())) };
            got(align::spell(ch))
        }
        "tight" => got(align::tight(&text(args.arg(0, "text", None), "text")?)),
        "certainty" => certainty(args),
        "phrase" => answered(align::phrase(&text(args.arg(0, "text", None), "text")?, &times(args.arg(1, "chars", None))?)),
        "rise" => answered(align::rise(&envelope(args, 0, "env")?, number(args.arg(1, "t", None), "t")?)),
        "finish" => finish(args),
        "Ear.singing" => match align::singing(&envelope(args, 0, "env")?) {
            Ok(on) => got(Array::new("bool", &[on.len()], on.iter().map(|&x| f64::from(u8::from(x)))).value()),
            Err(wrong) => fault(wrong),
        },
        "Ear.glide" => {
            let (found, lines) = (founds(args, 1)?, lines(args, 2)?);
            if found.len() != lines.len() {
                return Err(NotAsked("not one find for every line".to_owned()));
            }
            answered(align::glide(&found, &lines, &envelope(args, 3, "env")?, number(args.arg(4, "duration", None), "duration")?))
        }
        "Ear.hush" => {
            let (mut p, shape) = floats(args.arg(0, "p", None).ok_or_else(|| NotAsked("no p".to_owned()))?)?;
            let &[_, width] = shape.as_slice() else { return Err(NotAsked("p has no rows".to_owned())) };
            match align::hush(&mut p, width, number(args.arg(1, "step", None), "step")?, &envelope(args, 2, "env")?) {
                Ok(()) => got(Array::new("float32", &shape, p.into_iter().map(f64::from)).value()),
                Err(wrong) => fault(wrong),
            }
        }
        "Ear.place" => {
            let given = Given::read(args, 0)?;
            let texts =
                list(args.arg(2, "texts", None), "texts")?.iter().map(|t| text(Some(t), "a text")).collect::<Result<Vec<_>, _>>()?;
            let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
            let unsung = args.arg(3, "unsung", None).and_then(Value::as_bool).unwrap_or(false);
            answered(align::place(&given.emission()?, number(args.arg(1, "step", None), "step")?, &texts, unsung))
        }
        "Ear.follow" => {
            let given = Given::read(args, 0)?;
            let bar = args.named.get("bar").map_or(Ok(align::ORDER), |x| number(Some(x), "bar"))?;
            let step = number(args.arg(1, "step", None), "step")?;
            answered(align::follow(&given.emission()?, step, &lines(args, 2)?, &envelope(args, 3, "env")?, bar))
        }
        "Ear.near" => {
            let given = Given::read(args, 0)?;
            let step = number(args.arg(1, "step", None), "step")?;
            let found = founds(args, 3)?;
            answered(align::near(&given.emission()?, step, &lines(args, 2)?, &found, &envelope(args, 4, "env")?))
        }
        "words" => words(args),
        "forced_align" => {
            let (log, shape) = floats(args.arg(0, "log", None).ok_or_else(|| NotAsked("no log".to_owned()))?)?;
            let &[frames, width] = shape.as_slice() else { return Err(NotAsked("p has no rows".to_owned())) };
            let targets = list(args.arg(1, "targets", None), "targets")?
                .iter()
                .map(|x| x.as_u64().and_then(|x| usize::try_from(x).ok()).ok_or_else(|| NotAsked("no target".to_owned())))
                .collect::<Result<Vec<_>, _>>()?;
            let cuda = args.arg(2, "cuda", None).and_then(Value::as_bool).unwrap_or(false);
            let row = |t: usize| log.get(t * width..(t + 1) * width).unwrap_or_default();
            answered(align::forced_align(frames, row, &targets, cuda))
        }
        "mean" => got(align::mean(&envelope(args, 0, "v")?)),
        "wav" => answered(align::wav_b64(&envelope(args, 0, "x")?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}

/// The second answer about a recording; `said` are the transcriptions, one for every phrase asked.
fn words(args: &Args) -> Asked {
    let given = Given::read(args, 0)?;
    let step = number(args.arg(1, "step", None), "step")?;
    let env = envelope(args, 2, "env")?;
    let request = args.arg(3, "request", None).ok_or_else(|| NotAsked("no request".to_owned()))?;
    let flag = |key: &str| request.get(key).is_some_and(velody_logic::py::value::truthy);
    let lines = match request.get("lines") {
        None | Some(Value::Null) => Vec::new(),
        lines => list(lines, "lines")?
            .iter()
            .map(|l| {
                let t = match l.get("t") {
                    None | Some(Value::Null) => None,
                    t => Some(number(t, "t")?),
                };
                Ok((text(l.get("text"), "text")?, t))
            })
            .collect::<Result<Vec<_>, NotAsked>>()?,
    };
    let asked = Words {
        lines,
        agreed: flag("agreed"),
        settle: flag("settle"),
        partial: flag("partial"),
        transcribe: request.get("transcribe") != Some(&Value::Bool(false)),
    };
    let duration = number(args.arg(4, "duration", None), "duration")?;
    let said = list(args.arg(5, "said", None), "said")?;
    let mut said = said.iter();
    let mut windows = Vec::new();
    let out: Result<Value, Fault> = align::words(&given.emission()?, step, &env, &asked, duration, |from, to| {
        windows.push([from, to]);
        said.next().and_then(Value::as_str).map(str::to_owned).ok_or(Fault::Index)
    });
    match out {
        Ok(out) => got((out, windows)),
        Err(wrong) => fault(wrong),
    }
}
