//! The door for `figures`: answers in the language of the cases,
//! `{"got": NODE}` or `{"raises": ["Wrong", "the words"]}`.

#![allow(
    clippy::arithmetic_side_effects,
    clippy::collapsible_if,
    clippy::indexing_slicing,
    reason = "translates figure test cases into pure reckoning; no service state, IO or waits"
)]

use crate::args::{Answer, Args, NotAsked};
use serde_json::{Value as J, json};
use std::rc::Rc;
use velody_logic::figures::draw;
use velody_logic::figures::figure::Figure;
use velody_logic::figures::shapes::*;

fn raises_wrong(msg: &str) -> Answer {
    Answer::RaisesTagged(json!(["Wrong", msg]))
}
fn raises_name(name: &str) -> Answer {
    Answer::RaisesTagged(json!([name]))
}
fn got(v: J) -> Answer {
    Answer::Got(v)
}
fn not_asked(msg: impl Into<String>) -> Answer {
    Answer::NotAsked(msg.into())
}

// ---------------------------------------------------------------- decoding

pub(crate) fn decode(value: &J) -> Result<Value, NotAsked> {
    if let J::Object(map) = value {
        if map.len() == 1 {
            let Some((k, v)) = map.iter().next() else {
                return Err(NotAsked("empty object".into()));
            };
            match k.as_str() {
                "$none" => return Ok(Value::None),
                "$bool" => {
                    if let J::Bool(b) = v {
                        return Ok(Value::Bool(*b));
                    }
                }
                "$int" => {
                    if let J::Number(n) = v {
                        if let Some(i) = n.as_i64() {
                            return Ok(Value::Int(i as i128));
                        }
                        if let Some(u) = n.as_u64() {
                            return Ok(Value::Int(u as i128));
                        }
                    }
                }
                "$float" => {
                    if let J::String(s) = v {
                        return s.parse::<f64>().map(Value::Float).map_err(|_error| NotAsked("bad float".into()));
                    }
                }
                "$str" => {
                    if let J::String(s) = v {
                        return Ok(Value::Str(s.clone()));
                    }
                }
                "$complex" => {
                    if let J::Array(pair) = v {
                        if pair.len() == 2 {
                            if let (J::String(a), J::String(b)) = (&pair[0], &pair[1]) {
                                return Ok(Value::Complex(Pt::new(
                                    a.parse().map_err(|_error| NotAsked("bad complex".into()))?,
                                    b.parse().map_err(|_error| NotAsked("bad complex".into()))?,
                                )));
                            }
                        }
                    }
                }
                "$list" => {
                    if let J::Array(items) = v {
                        let v: Vec<Value> = items.iter().map(decode).collect::<Result<Vec<Value>, _>>()?;
                        return Ok(Value::List(v));
                    }
                }
                "$tuple" => {
                    if let J::Array(items) = v {
                        let v: Vec<Value> = items.iter().map(decode).collect::<Result<Vec<Value>, _>>()?;
                        return Ok(Value::Tuple(v));
                    }
                }
                "$set" => {
                    if let J::Array(items) = v {
                        let v: Vec<Value> = items.iter().map(decode).collect::<Result<Vec<Value>, _>>()?;
                        return Ok(Value::List(v));
                    }
                }
                "$dict" => {
                    // Decoded as a List of [key, value] pairs (unused in args).
                    if let J::Array(items) = v {
                        let mut pairs = Vec::new();
                        for item in items {
                            if let J::Array(pair) = item {
                                if pair.len() == 2 {
                                    pairs.push(Value::List(vec![decode(&pair[0])?, decode(&pair[1])?]));
                                }
                            }
                        }
                        return Ok(Value::List(pairs));
                    }
                }
                _ => {}
            }
        }
        if map.len() == 2 && map.contains_key("$shape") {
            return decode_shape(value);
        }
        if map.len() == 1 && map.contains_key("$figure") {
            return Err(NotAsked("a Figure cannot be an argument".into()));
        }
        if map.len() == 1 && map.contains_key("$repr") {
            return Err(NotAsked("a repr value cannot be decoded".into()));
        }
    }
    Err(NotAsked(format!("cannot decode {value}")))
}

fn decode_shape(value: &J) -> Result<Value, NotAsked> {
    let map = value.as_object().ok_or_else(|| NotAsked("bad shape".into()))?;
    let name = map.get("$shape").and_then(J::as_str).unwrap_or("");
    let fields = map.get("fields").and_then(J::as_object).ok_or_else(|| NotAsked("bad shape fields".into()))?;
    let get = |k: &str| fields.get(k).cloned().ok_or_else(|| NotAsked(format!("missing field {k}")));
    let data: ShapeData = match name {
        "Line" => ShapeData::Line { a: decode_pt(&get("a")?)?, b: decode_pt(&get("b")?)?, endless: decode_bool(&get("endless")?)? },
        "Polygon" => ShapeData::Polygon { corners: decode_points(&get("corners")?)?, unfolds: decode_bool(&get("unfolds")?)? },
        "Circle" => ShapeData::Circle { o: decode_pt(&get("o")?)?, r: decode_num(&get("r")?)? },
        "Arc" => ShapeData::Arc {
            o: decode_pt(&get("o")?)?,
            r: decode_num(&get("r")?)?,
            start: decode_f64(&get("start")?)?,
            turn: decode_f64(&get("turn")?)?,
            sector: decode_bool(&get("sector")?)?,
        },
        "Corner" => ShapeData::Corner { a: decode_pt(&get("a")?)?, o: decode_pt(&get("o")?)?, b: decode_pt(&get("b")?)? },
        "Dot" => ShapeData::Dot { p: decode_pt(&get("p")?)? },
        "Tiles" => {
            let mut corners = Vec::new();
            for item in decode_list(&get("corners")?)? {
                corners.push(decode_points(&item)?);
            }
            ShapeData::Tiles { corners, across: decode_i64(&get("across")?)?, up: decode_i64(&get("up")?)? }
        }
        "Cells" => ShapeData::Cells { texts: decode_texts(&get("texts")?)? },
        "CellMark" => {
            let cells = decode(&get("cells")?)?;
            let Value::Shape(cs) = cells else { return Err(NotAsked("CellMark cells not a shape".into())) };
            ShapeData::CellMark {
                cells: cs.clone(),
                first: decode_i64(&get("first")?)?,
                last: decode_i64(&get("last")?)?,
                out: decode_bool(&get("out")?)?,
            }
        }
        "Box" => ShapeData::Box { text: decode_str(&get("text")?)? },
        "Arrow" => ShapeData::Arrow { a: decode_endpoint(&get("a")?)?, b: decode_endpoint(&get("b")?)? },
        "Bar" => ShapeData::Bar { text: decode_str(&get("text")?)?, value: decode_num(&get("value")?)? },
        _ => return Err(NotAsked(format!("unknown shape {name}"))),
    };
    Ok(Value::Shape(Rc::new(ShapeCell::new(data))))
}

pub(crate) fn decode_list(value: &J) -> Result<Vec<J>, NotAsked> {
    if let J::Object(map) = value {
        if let Some(J::Array(items)) = map.get("$list").or_else(|| map.get("$tuple")) {
            return Ok(items.clone());
        }
    }
    Err(NotAsked(format!("not a list: {value}")))
}
fn decode_pt(value: &J) -> Result<Pt, NotAsked> {
    match decode(value)? {
        Value::Complex(p) => Ok(p),
        _ => Err(NotAsked(format!("not a point: {value}"))),
    }
}
fn decode_points(value: &J) -> Result<Vec<Pt>, NotAsked> {
    decode_list(value)?.iter().map(decode_pt).collect()
}
fn decode_num(value: &J) -> Result<Num, NotAsked> {
    match decode(value)? {
        Value::Int(i) => Ok(Num::Int(i)),
        Value::Float(f) => Ok(Num::Float(f)),
        _ => Err(NotAsked(format!("not a number: {value}"))),
    }
}

pub(crate) fn decode_f64(value: &J) -> Result<f64, NotAsked> {
    match decode(value)? {
        Value::Int(i) => Ok(i as f64),
        Value::Float(f) => Ok(f),
        _ => Err(NotAsked(format!("not a number: {value}"))),
    }
}
pub(crate) fn decode_i64(value: &J) -> Result<i64, NotAsked> {
    match decode(value)? {
        Value::Int(i) => i64::try_from(i).map_err(|_error| NotAsked("integer out of range".into())),
        _ => Err(NotAsked(format!("not an integer: {value}"))),
    }
}
fn decode_bool(value: &J) -> Result<bool, NotAsked> {
    match decode(value)? {
        Value::Bool(b) => Ok(b),
        _ => Err(NotAsked(format!("not a boolean: {value}"))),
    }
}
pub(crate) fn decode_str(value: &J) -> Result<String, NotAsked> {
    match decode(value)? {
        Value::Str(s) => Ok(s),
        _ => Err(NotAsked(format!("not a string: {value}"))),
    }
}
fn decode_texts(value: &J) -> Result<Vec<String>, NotAsked> {
    decode_list(value)?.iter().map(decode_str).collect()
}
fn decode_endpoint(value: &J) -> Result<Endpoint, NotAsked> {
    match decode(value)? {
        Value::Complex(p) => Ok(Endpoint::Point(p)),
        Value::Shape(s) => match &*s.get() {
            ShapeData::Box { text } => Ok(Endpoint::Box(BoxData { text: text.clone(), id: s.id })),
            _ => Err(NotAsked("arrow endpoint is not a box".into())),
        },
        _ => Err(NotAsked("bad arrow endpoint".into())),
    }
}

fn decode_part_shape(value: &J) -> Result<PartShape, NotAsked> {
    if let J::Object(map) = value {
        if map.get("$shape").and_then(J::as_str) == Some("Label") {
            let fields = map.get("fields").and_then(J::as_object).ok_or_else(|| NotAsked("bad label fields".into()))?;
            let target = fields.get("target").ok_or_else(|| NotAsked("label needs target".into()))?;
            let text = match fields.get("text").map(decode).transpose() {
                Ok(Some(Value::Str(s))) => s,
                _ => return Err(NotAsked("label needs text".into())),
            };
            let lt = match decode(target)? {
                Value::Complex(p) => LabelTarget::Point(p),
                Value::Shape(s) => LabelTarget::Shape(s),
                _ => return Err(NotAsked("bad label target".into())),
            };
            return Ok(PartShape::Label(LabelData { target: lt, text }));
        }
    }
    match decode(value)? {
        Value::Shape(s) => Ok(PartShape::Shape(s)),
        _ => Err(NotAsked("part shape not decodable".into())),
    }
}

pub(crate) fn decode_part(value: &J) -> Result<Part, NotAsked> {
    let map = value.as_object().ok_or_else(|| NotAsked("bad part".into()))?;
    let fields = map.get("fields").and_then(J::as_object).ok_or_else(|| NotAsked("bad part fields".into()))?;
    let get = |k: &str| fields.get(k).cloned().ok_or_else(|| NotAsked(format!("missing part field {k}")));
    let shape = decode_part_shape(&get("shape")?)?;
    let drawn_v = get("drawn")?;
    let drawn = if drawn_v.as_object().is_some_and(|m| m.contains_key("$none")) { None } else { Some(decode_part_shape(&drawn_v)?) };
    let mut moves = Vec::new();
    for item in decode_list(&get("moves")?)? {
        let J::Array(pair) = item else { return Err(NotAsked("bad move".into())) };
        let when = decode_when(&pair[0])?;
        let m = decode(&pair[1])?;
        let Value::Shape(s) = m else { return Err(NotAsked("bad move shape".into())) };
        moves.push((when, s));
    }
    let mut runs = Vec::new();
    for item in decode_list(&get("runs")?)? {
        let J::Array(pair) = item else { return Err(NotAsked("bad run".into())) };
        let when = decode_when(&pair[0])?;
        let mut frames = Vec::new();
        for f in decode_list(&pair[1])? {
            let Value::Shape(s) = decode(&f)? else { return Err(NotAsked("bad run shape".into())) };
            frames.push(s);
        }
        runs.push((when, frames));
    }
    Ok(Part {
        shape,
        scene: decode_i64(&get("scene")?)?,
        first: decode_when(&get("first")?)?,
        name: decode_str(&get("name")?)?,
        color: decode_str(&get("color")?)?,
        dashed: decode_bool(&get("dashed")?)?,
        fill: decode_bool(&get("fill")?)?,
        last: decode_when(&get("last")?)?,
        drawn,
        moves,
        runs,
    })
}

pub(crate) fn decode_when(value: &J) -> Result<When, NotAsked> {
    let items = decode_list(value)?;
    if items.len() == 2 {
        return Ok((decode_i64(&items[0])?, decode_i64(&items[1])?));
    }
    Err(NotAsked(format!("not a when: {value}")))
}

// ---------------------------------------------------------------- encoding

fn int_json(i: i128) -> J {
    if let Ok(v) = i64::try_from(i) {
        J::Number(v.into())
    } else if let Ok(v) = u64::try_from(i) {
        J::Number(v.into())
    } else {
        J::String(i.to_string()) // more than a JSON number holds
    }
}

fn repr_f(f: f64) -> String {
    velody_logic::figures::fmt::repr_float(f)
}

pub(crate) fn enc_value(v: &Value) -> J {
    match v {
        Value::None => json!({"$none": true}),
        Value::Bool(b) => json!({"$bool": b}),
        Value::Int(i) => json!({"$int": int_json(*i)}),
        Value::Float(f) => json!({"$float": repr_f(*f)}),
        Value::Str(s) => json!({"$str": s}),
        Value::Complex(p) => json!({"$complex": [repr_f(p.x), repr_f(p.y)]}),
        Value::List(items) => json!({"$list": items.iter().map(enc_value).collect::<Vec<_>>() }),
        Value::Tuple(items) => json!({"$tuple": items.iter().map(enc_value).collect::<Vec<_>>() }),
        Value::Shape(s) => enc_shape(s),
    }
}

fn enc_shape(s: &Shape) -> J {
    match &*s.get() {
        ShapeData::Line { a, b, endless } => {
            json!({"$shape": "Line", "fields": {"a": enc_value(&Value::Complex(*a)), "b": enc_value(&Value::Complex(*b)), "endless": json!({"$bool": endless})}})
        }
        ShapeData::Polygon { corners, unfolds } => {
            json!({"$shape": "Polygon", "fields": {"corners": enc_value(&Value::List(corners.iter().map(|p| Value::Complex(*p)).collect())), "unfolds": json!({"$bool": unfolds})}})
        }
        ShapeData::Circle { o, r } => {
            json!({"$shape": "Circle", "fields": {"o": enc_value(&Value::Complex(*o)), "r": enc_value(&r.to_value())}})
        }
        ShapeData::Arc { o, r, start, turn, sector } => {
            json!({"$shape": "Arc", "fields": {"o": enc_value(&Value::Complex(*o)), "r": enc_value(&r.to_value()), "start": enc_value(&Value::Float(*start)), "turn": enc_value(&Value::Float(*turn)), "sector": json!({"$bool": sector})}})
        }
        ShapeData::Corner { a, o, b } => {
            json!({"$shape": "Corner", "fields": {"a": enc_value(&Value::Complex(*a)), "o": enc_value(&Value::Complex(*o)), "b": enc_value(&Value::Complex(*b))}})
        }
        ShapeData::Dot { p } => json!({"$shape": "Dot", "fields": {"p": enc_value(&Value::Complex(*p))}}),
        ShapeData::Tiles { corners, across, up } => {
            json!({"$shape": "Tiles", "fields": {"corners": enc_value(&Value::List(corners.iter().map(|piece| Value::List(piece.iter().map(|p| Value::Complex(*p)).collect())).collect())), "across": json!({"$int": across}), "up": json!({"$int": up})}})
        }
        ShapeData::Cells { texts } => {
            json!({"$shape": "Cells", "fields": {"texts": enc_value(&Value::List(texts.iter().map(|t| Value::Str(t.clone())).collect()))}})
        }
        ShapeData::CellMark { cells, first, last, out } => {
            json!({"$shape": "CellMark", "fields": {"cells": enc_shape(cells), "first": json!({"$int": first}), "last": json!({"$int": last}), "out": json!({"$bool": out})}})
        }
        ShapeData::Box { text } => json!({"$shape": "Box", "fields": {"text": enc_value(&Value::Str(text.clone()))}}),
        ShapeData::Arrow { a, b } => json!({"$shape": "Arrow", "fields": {"a": enc_endpoint(a), "b": enc_endpoint(b)}}),
        ShapeData::Bar { text, value } => {
            json!({"$shape": "Bar", "fields": {"text": enc_value(&Value::Str(text.clone())), "value": enc_value(&value.to_value())}})
        }
    }
}

fn enc_endpoint(ep: &Endpoint) -> J {
    match ep {
        Endpoint::Point(p) => enc_value(&Value::Complex(*p)),
        Endpoint::Box(bd) => json!({"$shape": "Box", "fields": {"text": enc_value(&Value::Str(bd.text.clone()))}}),
    }
}

fn enc_part_shape(ps: &PartShape) -> J {
    match ps {
        PartShape::Shape(s) => enc_shape(s),
        PartShape::Label(l) => {
            let target = match &l.target {
                LabelTarget::Point(p) => enc_value(&Value::Complex(*p)),
                LabelTarget::Shape(s) => enc_shape(s),
            };
            json!({"$shape": "Label", "fields": {"target": target, "text": enc_value(&Value::Str(l.text.clone()))}})
        }
    }
}

fn enc_part(p: &Part) -> J {
    json!({"$shape": "Part", "fields": {
        "shape": enc_part_shape(&p.shape),
        "scene": json!({"$int": p.scene}),
        "first": enc_when(p.first),
        "name": enc_value(&Value::Str(p.name.clone())),
        "color": enc_value(&Value::Str(p.color.clone())),
        "dashed": json!({"$bool": p.dashed}),
        "fill": json!({"$bool": p.fill}),
        "last": enc_when(p.last),
        "drawn": match &p.drawn { Some(d) => enc_part_shape(d), None => json!({"$none": true}) },
        "moves": enc_value(&Value::List(p.moves.iter().map(|(w, s)| Value::Tuple(vec![Value::Tuple(vec![Value::Int(w.0 as i128), Value::Int(w.1 as i128)]), Value::Shape(s.clone())])).collect())),
        "runs": enc_value(&Value::List(p.runs.iter().map(|(w, frames)| Value::Tuple(vec![Value::Tuple(vec![Value::Int(w.0 as i128), Value::Int(w.1 as i128)]), Value::List(frames.iter().map(|f| Value::Shape(f.clone())).collect())])).collect())),
    }})
}

fn enc_when(w: When) -> J {
    enc_value(&Value::Tuple(vec![Value::Int(w.0 as i128), Value::Int(w.1 as i128)]))
}

fn enc_dict(pairs: Vec<(J, J)>) -> J {
    json!({"$dict": pairs})
}

pub(crate) fn enc_figure(fig: &Figure) -> J {
    json!({"$figure": {
        "names": enc_dict(fig.names.iter().map(|(k, v)| (enc_value(&Value::Str(k.clone())), enc_value(v))).collect()),
        "parts": json!({"$list": fig.parts.iter().map(enc_part).collect::<Vec<_>>() }),
        "faults": enc_value(&Value::List(fig.faults.iter().map(|(s, m)| Value::Tuple(vec![Value::Int(*s as i128), Value::Str(m.clone())])).collect())),
        "made": enc_value(&Value::List(fig.made.iter().map(|(s, st)| Value::Tuple(vec![Value::Str(s.clone()), Value::Int(*st as i128)])).collect())),
        "scene": json!({"$int": fig.scene}),
        "scenes": enc_dict(fig.scenes.iter().map(|(k, at)| (json!({"$int": k}), enc_when(*at))).collect()),
        "now": enc_when(fig.now),
        "riding": enc_dict(fig.riding.iter().map(|(k, (c, v))| (enc_value(&Value::Str(k.clone())), enc_value(&Value::Tuple(vec![Value::Shape(c.clone()), v.clone()])))).collect()),
        "moved": enc_dict(fig.moved.iter().map(|(k, v)| (enc_value(&Value::Str(k.clone())), enc_value(&Value::Float(*v)))).collect()),
    }})
}

// ---------------------------------------------------------------- dispatch

fn decode_args(args: &Args) -> Result<Vec<Value>, NotAsked> {
    let mut out = Vec::new();
    for v in &args.positional {
        out.push(decode(v)?);
    }
    Ok(out)
}

fn decode_kwargs(args: &Args) -> Result<Vec<(String, Value)>, NotAsked> {
    let mut out = Vec::new();
    for (k, v) in &args.named {
        out.push((k.clone(), decode(v)?));
    }
    Ok(out)
}

fn answer_result(r: Result<Value, Fault>) -> Answer {
    match r {
        Ok(v) => got(enc_value(&v)),
        Err(Fault::Wrong(m)) => raises_wrong(&m),
        Err(Fault::Other(name, _)) => raises_name(name),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Answer {
    match name {
        "Figure" => {
            if !args.positional.is_empty() || !args.named.is_empty() {
                return not_asked("Figure takes no arguments");
            }
            return got(enc_figure(&Figure::new()));
        }
        "Figure.run" => return figure_run(args),
        "_placed_shift" | "_placed_turn" => {
            let Ok(vals) = decode_args(args) else {
                return not_asked("bad _placed args");
            };
            let Some(Value::Shape(s)) = vals.first() else {
                return not_asked("_placed needs a shape");
            };
            let data = (*s.get()).clone();
            let placed = if name.ends_with("shift") {
                placed(&data, &|p: Pt| p.add(Pt::new(3.0, -1.0)))
            } else {
                placed(&data, &|p: Pt| p.mul(Pt::new(0.0, 1.0)))
            };
            return answer_result(placed.map(|d| Value::Shape(Rc::new(ShapeCell::new(d)))));
        }
        "_plane_dot_label" => {
            let dot_cell: Shape = Rc::new(ShapeCell::new(ShapeData::Dot { p: Pt::new(2.0, 2.0) }));
            let part = Part {
                shape: PartShape::Shape(dot_cell.clone()),
                scene: 0,
                first: (1, 0),
                name: "d".to_owned(),
                color: "white".to_owned(),
                dashed: false,
                fill: false,
                last: (1_000_000, 0),
                drawn: Some(PartShape::Shape(dot_cell.shallow_copy())),
                moves: Vec::new(),
                runs: Vec::new(),
            };
            let label = Part {
                shape: PartShape::Label(LabelData { target: LabelTarget::Shape(dot_cell), text: "dot".to_owned() }),
                scene: 0,
                first: (1, 1),
                name: String::new(),
                color: "white".to_owned(),
                dashed: false,
                fill: false,
                last: (1_000_000, 0),
                drawn: None,
                moves: Vec::new(),
                runs: Vec::new(),
            };
            return match draw::plane(&[part], &[label], (0.0, 0.0, 730.0, 600.0), 20.0, 1.0) {
                Ok(paper) => got(enc_value(&Value::List(vec![
                    Value::List(paper.shapes.iter().map(|s| Value::Str(s.clone())).collect()),
                    Value::List(paper.texts.iter().map(|s| Value::Str(s.clone())).collect()),
                    Value::List(
                        paper
                            .acts
                            .iter()
                            .map(|(w, act)| {
                                Value::Tuple(vec![Value::Tuple(vec![Value::Int(w.0 as i128), Value::Int(w.1 as i128)]), act.clone()])
                            })
                            .collect(),
                    ),
                    Value::List(paper.lost.iter().map(|p| Value::Str(p.id())).collect()),
                ]))),
                Err(Fault::Wrong(m)) => raises_wrong(&m),
                Err(Fault::Other(n, _)) => raises_name(n),
            };
        }
        _ => {}
    }
    // Constructors.
    if matches!(
        name,
        "Line"
            | "Polygon"
            | "Circle"
            | "Arc"
            | "Corner"
            | "Dot"
            | "Tiles"
            | "Cells"
            | "CellMark"
            | "Box"
            | "Arrow"
            | "Bar"
            | "Label"
            | "Part"
    ) {
        return constructor(name, args);
    }
    if name == "_look" {
        let Some(raw) = args.positional.first().cloned().or_else(|| args.named.get("part").cloned()) else {
            return not_asked("_look needs a part");
        };
        return match decode_part(&raw) {
            Ok(part) => got(enc_value(&Value::Str(draw::look(
                &part,
                args.named.get("thin").and_then(|v| decode(v).ok()).and_then(|v| v.as_bool()).unwrap_or(false),
            )))),
            Err(e) => not_asked(e.0),
        };
    }
    // Stateless functions.
    let Ok(vals) = decode_args(args) else {
        return not_asked("bad arguments");
    };
    match name {
        "_dot" => {
            let (Some(Value::Complex(a)), Some(Value::Complex(b))) = (vals.first(), vals.get(1)) else {
                return not_asked("_dot needs points");
            };
            got(enc_value(&Value::Float(dot(*a, *b))))
        }
        "_cross" => {
            let (Some(Value::Complex(a)), Some(Value::Complex(b))) = (vals.first(), vals.get(1)) else {
                return not_asked("_cross needs points");
            };
            got(enc_value(&Value::Float(cross(*a, *b))))
        }
        "_area" => {
            let Some(pts) = vals.first().and_then(|v| match v {
                Value::List(items) => items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>(),
                _ => None,
            }) else {
                return not_asked("_area needs points");
            };
            if pts.is_empty() {
                return raises_name("IndexError");
            }
            got(enc_value(&Value::Float(area(&pts))))
        }
        "_ears" => {
            let Some(pts) = vals.first().and_then(|v| match v {
                Value::List(items) => items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>(),
                _ => None,
            }) else {
                return not_asked("_ears needs points");
            };
            if pts.is_empty() {
                return raises_name("IndexError");
            }
            let ears = ears(&pts);
            got(enc_value(&Value::List(ears.iter().map(|e| Value::List(e.iter().map(|p| Value::Complex(*p)).collect())).collect())))
        }
        "_shared" => {
            let Some(a) = vals.first().and_then(|v| match v {
                Value::List(items) => items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>(),
                _ => None,
            }) else {
                return not_asked("_shared needs points");
            };
            let Some(b) = vals.get(1).and_then(|v| match v {
                Value::List(items) => items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>(),
                _ => None,
            }) else {
                return not_asked("_shared needs points");
            };
            got(enc_value(&Value::Float(shared(&a, &b))))
        }
        "_centroid" => {
            let Some(pts) = vals.first().and_then(|v| match v {
                Value::List(items) => items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>(),
                _ => None,
            }) else {
                return not_asked("_centroid needs points");
            };
            if pts.is_empty() {
                return raises_name("IndexError");
            }
            got(enc_value(&Value::Complex(centroid(&pts))))
        }
        "_angle" => {
            let (Some(Value::Complex(a)), Some(Value::Complex(o)), Some(Value::Complex(b))) = (vals.first(), vals.get(1), vals.get(2))
            else {
                return not_asked("_angle needs points");
            };
            answer_result(angle(*a, *o, *b).map(Value::Float))
        }
        "_on" => {
            let Some(Value::Complex(p)) = vals.first() else {
                return not_asked("_on needs a point");
            };
            match vals.get(1) {
                Some(Value::Complex(q)) => got(enc_value(&Value::Float(p.sub(*q).abs()))),
                Some(Value::Shape(s)) => answer_result(on(*p, &(*s.get()).clone()).map(Value::Float)),
                _ => raises_wrong("this is no place a point can be on"),
            }
        }
        "_inside" => {
            let (Some(Value::Complex(p)), Some(pts)) = (
                vals.first(),
                vals.get(1).and_then(|v| match v {
                    Value::List(items) => items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>(),
                    _ => None,
                }),
            ) else {
                return not_asked("_inside needs a point and points");
            };
            got(enc_value(&Value::Bool(inside(*p, &pts))))
        }
        "_direction" => {
            let Some(Value::Complex(z)) = vals.first() else {
                return not_asked("_direction needs a point");
            };
            answer_result(direction(*z).map(Value::Complex))
        }
        "_number" => {
            let Some(v) = vals.first() else {
                return not_asked("_number needs a value");
            };
            answer_result(py_number(v))
        }
        "_point" => {
            let Some(v) = vals.first() else {
                return not_asked("_point needs a value");
            };
            answer_result(py_point(v).map(Value::Complex))
        }
        "_plain" => {
            let Some(v) = vals.first() else {
                return not_asked("_plain needs a value");
            };
            got(enc_value(&Value::Str(plain(v))))
        }
        "alike" => {
            let (Some(a), Some(b)) = (vals.first(), vals.get(1)) else {
                return not_asked("alike needs numbers");
            };
            let (Some(x), Some(y)) = (a.as_float(), b.as_float()) else {
                return not_asked("alike needs numbers");
            };
            got(enc_value(&Value::Bool(alike(x, y))))
        }
        "width_of" => {
            let (Some(Value::Str(t)), Some(size)) = (vals.first(), vals.get(1)) else {
                return not_asked("width_of needs text and size");
            };
            let Some(size) = size.as_float() else {
                return not_asked("width_of size");
            };
            got(enc_value(&Value::Float(width_of(t, size))))
        }
        "_crosses" => {
            let (Some(Value::Complex(a)), Some(Value::Complex(b)), Some(Value::Tuple(rect))) = (vals.first(), vals.get(1), vals.get(2))
            else {
                return not_asked("_crosses needs points and a rect");
            };
            let Ok(r) = rect_to_tuple(rect) else {
                return not_asked("bad rect");
            };
            got(enc_value(&Value::Bool(crosses(*a, *b, r))))
        }
        "_meets" => {
            let (Some(Value::Tuple(a)), Some(Value::Tuple(b))) = (vals.first(), vals.get(1)) else {
                return not_asked("_meets needs rects");
            };
            let (Ok(ra), Ok(rb)) = (rect_to_tuple(a), rect_to_tuple(b)) else {
                return not_asked("bad rect");
            };
            got(enc_value(&Value::Bool(meets(ra, rb))))
        }
        "_round" => {
            let (Some(Value::Complex(o)), Some(r), Some(start), Some(turn)) = (vals.first(), vals.get(1), vals.get(2), vals.get(3)) else {
                return not_asked("_round needs point, r, start, turn");
            };
            let (Some(r), Some(start), Some(turn)) = (r.as_float(), start.as_float(), turn.as_float()) else {
                return not_asked("_round numbers");
            };
            got(enc_value(&Value::List(round_arc(*o, r, start, turn).iter().map(|p| Value::Complex(*p)).collect())))
        }
        "_path" => {
            let Some(pts) = vals.first().and_then(|v| match v {
                Value::List(items) => items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>(),
                _ => None,
            }) else {
                return not_asked("_path needs points");
            };
            let digits = vals
                .get(1)
                .and_then(|v| v.as_float())
                .map(|d| d as usize)
                .or_else(|| args.named.get("digits").and_then(|v| decode(v).ok()).and_then(|v| v.as_float()).map(|d| d as usize))
                .unwrap_or(2);
            got(enc_value(&Value::Str(path(&pts, digits))))
        }
        "_head" => {
            let (Some(Value::Complex(a)), Some(Value::Complex(b)), Some(size)) = (vals.first(), vals.get(1), vals.get(2)) else {
                return not_asked("_head needs points and size");
            };
            let Some(size) = size.as_float() else {
                return not_asked("_head size");
            };
            answer_result(head(*a, *b, size).map(|v| Value::List(v.iter().map(|p| Value::Complex(*p)).collect())))
        }
        "_bounds" => {
            let Some(pts) = vals.first().and_then(|v| match v {
                Value::List(items) => items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>(),
                _ => None,
            }) else {
                return not_asked("_bounds needs points");
            };
            let (x0, y0, x1, y1) = bounds(&pts);
            got(enc_value(&Value::Tuple(vec![Value::Float(x0), Value::Float(y0), Value::Float(x1), Value::Float(y1)])))
        }
        "_way" => {
            let Some(a) = vals.first().and_then(|v| match v {
                Value::List(items) => items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>(),
                _ => None,
            }) else {
                return not_asked("_way needs points");
            };
            let Some(b) = vals.get(1).and_then(|v| match v {
                Value::List(items) => items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>(),
                _ => None,
            }) else {
                return not_asked("_way needs points");
            };
            let Some(before) = vals.get(2).and_then(|v| v.as_float()) else {
                return not_asked("_way needs before");
            };
            answer_result(way(&a, &b, before).map(|(list, degrees)| {
                Value::Tuple(vec![Value::List(list.iter().map(|v| Value::Float(*v)).collect()), Value::Float(degrees)])
            }))
        }
        "_extent" => {
            let Some(Value::Shape(s)) = vals.first() else {
                return not_asked("_extent needs a shape");
            };
            got(enc_value(&Value::List(extent(&(*s.get()).clone()).iter().map(|p| Value::Complex(*p)).collect())))
        }
        "_look" => {
            let Some(v) = vals.first() else {
                return not_asked("_look needs a part");
            };
            // Part is decoded via decode_part in constructor path; here
            // accept a decoded Part through decode on the raw arg.
            let _ = v;
            not_asked("_look needs a Part argument")
        }
        "_filled" => {
            let (Some(Value::Str(color)), Some(Value::Str(d))) = (vals.first(), vals.get(1)) else {
                return not_asked("_filled needs color and path");
            };
            let strength = vals.get(2).and_then(|v| v.as_float()).unwrap_or(FAINT);
            got(enc_value(&Value::Str(draw::filled(color, d, strength))))
        }
        "words" => {
            let (Some(Value::Str(text)), Some(Value::Complex(at)), Some(size), Some(Value::Str(color))) =
                (vals.first(), vals.get(1), vals.get(2), vals.get(3))
            else {
                return not_asked("words needs text, point, size, color");
            };
            let Some(size) = size.as_float() else {
                return not_asked("words size");
            };
            got(enc_value(&Value::Str(draw::words(text, *at, size, color))))
        }
        "_lines" => {
            let (Some(Value::Str(text)), Some(width), Some(size)) = (vals.first(), vals.get(1), vals.get(2)) else {
                return not_asked("_lines needs text, width, size");
            };
            let (Some(width), Some(size)) = (width.as_float(), size.as_float()) else {
                return not_asked("_lines numbers");
            };
            got(enc_value(&Value::List(draw::lines_of(text, width, size).iter().map(|s| Value::Str(s.clone())).collect())))
        }
        "_around" => {
            let (Some(Value::Complex(middle)), Some(w), Some(h)) = (vals.first(), vals.get(1), vals.get(2)) else {
                return not_asked("_around needs middle, w, h");
            };
            let (Some(w), Some(h)) = (w.as_float(), h.as_float()) else {
                return not_asked("_around numbers");
            };
            let reach: Vec<f64> = vals
                .get(3)
                .and_then(|v| match v {
                    Value::List(items) | Value::Tuple(items) => items.iter().map(|x| x.as_float()).collect::<Option<Vec<_>>>(),
                    _ => None,
                })
                .unwrap_or_default();
            let first = vals.get(4).and_then(|v| v.as_point()).unwrap_or(Pt::new(0.0, -1.0));
            got(enc_value(&Value::List(around(*middle, w, h, &reach, first).iter().map(|p| Value::Complex(*p)).collect())))
        }
        "_beside" => {
            let (Some(Value::Complex(a)), Some(Value::Complex(b)), Some(w), Some(h)) =
                (vals.first(), vals.get(1), vals.get(2), vals.get(3))
            else {
                return not_asked("_beside needs points, w, h");
            };
            let (Some(w), Some(h)) = (w.as_float(), h.as_float()) else {
                return not_asked("_beside numbers");
            };
            answer_result(beside(*a, *b, w, h).map(|v| Value::List(v.iter().map(|p| Value::Complex(*p)).collect())))
        }
        "_within" => {
            let Some(pts) = vals.first().and_then(|v| match v {
                Value::List(items) => items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>(),
                _ => None,
            }) else {
                return not_asked("_within needs points");
            };
            let (Some(w), Some(h)) = (vals.get(1).and_then(|v| v.as_float()), vals.get(2).and_then(|v| v.as_float())) else {
                return not_asked("_within numbers");
            };
            got(enc_value(&Value::List(within(&pts, w, h).iter().map(|p| Value::Complex(*p)).collect())))
        }
        "_own" => {
            let Some(pts) = vals.first().and_then(|v| match v {
                Value::List(items) => items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>(),
                _ => None,
            }) else {
                return not_asked("_own needs points");
            };
            let mut others: Vec<Vec<Pt>> = Vec::new();
            if let Some(Value::List(outer)) = vals.get(1) {
                for area_v in outer {
                    if let Value::List(items) = area_v {
                        if let Some(pts2) = items.iter().map(|x| x.as_point()).collect::<Option<Vec<_>>>() {
                            others.push(pts2);
                        }
                    }
                }
            }
            got(enc_value(&Value::List(own(pts, &others).iter().map(|p| Value::Complex(*p)).collect())))
        }
        _ => not_asked(format!("unknown figures function: {name}")),
    }
}

fn rect_to_tuple(items: &[Value]) -> Result<Rect, NotAsked> {
    if items.len() == 4 {
        if let [Value::Float(a), Value::Float(b), Value::Float(c), Value::Float(d)] = items {
            return Ok((*a, *b, *c, *d));
        }
        if let (Some(a), Some(b), Some(c), Some(d)) = (items[0].as_float(), items[1].as_float(), items[2].as_float(), items[3].as_float()) {
            return Ok((a, b, c, d));
        }
    }
    Err(NotAsked("bad rect".into()))
}

fn plain_i64(v: Option<&J>) -> Option<i64> {
    v.and_then(J::as_i64)
}

fn figure_run(args: &Args) -> Answer {
    let Some(steps_raw) = args.positional.first() else {
        return not_asked("Figure.run needs steps");
    };
    let Some(query) = args.positional.get(1) else {
        return not_asked("Figure.run needs a query");
    };
    let Ok(steps_list) = decode_list(steps_raw) else {
        return not_asked("bad steps");
    };
    let mut fig = Figure::new();
    for step in &steps_list {
        let Ok(Value::List(pair)) = decode(step) else { return not_asked("bad step") };
        let Some(Value::Str(stmt)) = pair.first() else { return not_asked("bad statement") };
        let step_no = match pair.get(1) {
            Some(Value::Int(i)) => *i as i64,
            Some(Value::Float(f)) => *f as i64,
            _ => 0,
        };
        fig.add(stmt, step_no);
    }
    let J::Array(query) = query else {
        return not_asked("bad query");
    };
    let kind = query.first().and_then(J::as_str).unwrap_or("");
    match kind {
        "state" => got(enc_figure(&fig)),
        "value" => {
            let Some(expr) = query.get(1).and_then(J::as_str) else {
                return not_asked("value query needs an expression");
            };
            answer_result(fig.value(expr))
        }
        "told" => {
            let Some(step) = plain_i64(query.get(1)) else {
                return not_asked("told needs a step");
            };
            got(enc_value(&Value::List(fig.told(step).iter().map(|s| Value::Str(s.clone())).collect())))
        }
        "numbers" => {
            // Python returns a set; encode sorted by repr of the encoding,
            // as replay does.
            let mut encoded: Vec<J> = fig.numbers().iter().map(enc_value).collect();
            encoded.sort_by(|a, b| {
                let ka = serde_json::to_string(a).unwrap_or_default();
                let kb = serde_json::to_string(b).unwrap_or_default();
                ka.cmp(&kb)
            });
            got(json!({"$set": encoded}))
        }
        "seen" => {
            let (Some(name), Some(step)) = (query.get(1).and_then(J::as_str), plain_i64(query.get(2))) else {
                return not_asked("seen needs name and step");
            };
            got(json!({"$list": fig.seen(name, step).iter().map(enc_part).collect::<Vec<_>>() }))
        }
        "measures" => {
            let Some(name) = query.get(1).and_then(J::as_str) else {
                return not_asked("measures needs a name");
            };
            let Some(v) = fig.get_name(name).cloned() else {
                return raises_name("KeyError");
            };
            let pairs: Vec<(J, J)> = fig.measures(&v).iter().map(|(k, val)| (enc_value(&Value::Str(k.clone())), enc_value(val))).collect();
            got(json!({"$dict": pairs}))
        }
        "draw" => {
            let (Some(w), Some(h)) = (plain_i64(query.get(1)), plain_i64(query.get(2))) else {
                return not_asked("draw needs w and h");
            };
            match draw::draw(&fig, w, h) {
                Ok((svg, steps, lost)) => {
                    let steps_pairs: Vec<(J, J)> =
                        steps.iter().map(|(k, v)| (json!({"$int": k}), enc_value(&Value::List(v.clone())))).collect();
                    got(json!({"$list": [
                        enc_value(&Value::Str(svg)),
                        json!({"$dict": steps_pairs}),
                        enc_value(&Value::List(lost.iter().map(|(s, m)| Value::Tuple(vec![Value::Int(*s as i128), Value::Str(m.clone())])).collect())),
                    ]}))
                }
                Err(Fault::Wrong(m)) => raises_wrong(&m),
                Err(Fault::Other(n, _)) => raises_name(n),
            }
        }
        "method" => {
            let Some(mname) = query.get(1).and_then(J::as_str) else {
                return not_asked("method needs a name");
            };
            let mut margs: Vec<Value> = Vec::new();
            for a in query.iter().skip(2) {
                match decode(a) {
                    Ok(v) => margs.push(v),
                    Err(e) => return not_asked(e.0),
                }
            }
            method_call(&mut fig, mname, margs)
        }
        _ => not_asked(format!("unknown query {kind}")),
    }
}

fn method_call(fig: &mut Figure, name: &str, args: Vec<Value>) -> Answer {
    match name {
        "measures" => {
            let Some(v) = args.first() else {
                return not_asked("measures needs a thing");
            };
            let pairs: Vec<(J, J)> = fig.measures(v).iter().map(|(k, val)| (enc_value(&Value::Str(k.clone())), enc_value(val))).collect();
            got(json!({"$dict": pairs}))
        }
        "numbers" => {
            let mut encoded: Vec<J> = fig.numbers().iter().map(enc_value).collect();
            encoded.sort_by_key(|a| serde_json::to_string(a).unwrap_or_default());
            got(json!({"$set": encoded}))
        }
        "label_of" => {
            let (Some(target), step) = (args.first(), args.get(1)) else {
                return not_asked("label_of needs a target");
            };
            let step = match step {
                None => None,
                Some(Value::None) => None,
                Some(Value::Int(i)) => Some(*i as i64),
                Some(_) => return not_asked("label_of step"),
            };
            match fig.label_of(target, step) {
                Some(i) => got(enc_part(&fig.parts[i].clone())),
                None => got(enc_value(&Value::None)),
            }
        }
        "part_of" => {
            let Some(target) = args.first() else {
                return not_asked("part_of needs a target");
            };
            match fig.part_of_idx(target) {
                Some(i) => got(enc_part(&fig.parts[i].clone())),
                None => got(enc_value(&Value::None)),
            }
        }
        "_here" => {
            let Some(target) = args.first() else {
                return not_asked("_here needs a target");
            };
            match fig.here(target) {
                Ok(i) => got(enc_part(&fig.parts[i].clone())),
                Err(Fault::Wrong(m)) => raises_wrong(&m),
                Err(Fault::Other(n, _)) => raises_name(n),
            }
        }
        "seen" => {
            let (Some(Value::Str(n)), Some(Value::Int(step))) = (args.first(), args.get(1)) else {
                return not_asked("seen needs name and step");
            };
            got(json!({"$list": fig.seen(n, *step as i64).iter().map(enc_part).collect::<Vec<_>>() }))
        }
        "told" => {
            let Some(Value::Int(step)) = args.first() else {
                return not_asked("told needs a step");
            };
            got(enc_value(&Value::List(fig.told(*step as i64).iter().map(|s| Value::Str(s.clone())).collect())))
        }
        "value" => {
            let Some(Value::Str(expr)) = args.first() else {
                return not_asked("value needs an expression");
            };
            answer_result(fig.value(expr))
        }
        _ if name.starts_with("do_") => {
            let b = velody_logic::figures::figure::Bind { pos: &args, kw: &[] };
            let res: Result<Value, Fault> = match name {
                "do_point" => fig.do_point(&b),
                "do_mid" => fig.do_mid(&b),
                "do_between" => fig.do_between(&b),
                "do_foot" => fig.do_foot(&b),
                "do_on" => fig.do_on(&b),
                "do_turn" => fig.do_turn(&b),
                "do_shift" => fig.do_shift(&b),
                "do_mirror" => fig.do_mirror(&b),
                "do_center" => fig.do_center(&b),
                "do_meet" => fig.do_meet(&b),
                "do_corner" => fig.do_corner(&b),
                "do_dot" => fig.do_dot(&b),
                "do_segment" => fig.do_segment(&b),
                "do_line" => fig.do_line(&b),
                "do_parallel" => fig.do_parallel(&b),
                "do_perpendicular" => fig.do_perpendicular(&b),
                "do_polygon" => fig.do_polygon(&b),
                "do_triangle" => fig.do_polygon(&b),
                "do_square" => fig.do_square(&b),
                "do_regular" => fig.do_regular(&b),
                "do_circle" => fig.do_circle(&b),
                "do_circumcircle" => fig.do_circumcircle(&b),
                "do_arc" => fig.do_arc(&b),
                "do_sector" => fig.do_sector(&b),
                "do_half" => fig.do_half(&b),
                "do_angle" => fig.do_angle(&b),
                "do_right" => fig.do_right(&b),
                "do_tiles" => fig.do_tiles(&b),
                "do_cells" => fig.do_cells(&b),
                "do_mark" => fig.do_mark(&b),
                "do_cross" => fig.do_cross(&b),
                "do_box" => fig.do_box(&b),
                "do_arrow" => fig.do_arrow(&b),
                "do_bar" => fig.do_bar(&b),
                "do_label" => fig.do_label_value(&b),
                "do_scene" => fig.do_scene(&b),
                "do_hide" => fig.do_hide(&b),
                "do_move" => fig.do_move(&b),
                "do_copy" => fig.do_copy(&b),
                "do_repeat" => fig.do_repeat(&b),
                "do_fly" => fig.do_fly(&b),
                "do_run" => fig.do_run(&b),
                "do_length" => fig.do_length(&b),
                "do_distance" => fig.do_length(&b),
                "do_area" => fig.do_area(&b),
                "do_around" => fig.do_around(&b),
                "do_degrees" => fig.do_degrees(&b),
                "do_radius" => fig.do_radius(&b),
                "do_is_parallel" => fig.do_is_parallel(&b),
                "do_is_on" => fig.do_is_on(&b),
                "do_cell" => fig.do_cell(&b),
                "do_count" => fig.do_count(&b),
                "do_height" => fig.do_height(&b),
                "do_fills" => fig.do_fills(&b),
                "do_round" => fig.do_round(&b),
                "do_sqrt" => fig.do_sqrt(&b),
                "do_log2" => fig.do_log2(&b),
                "do_ceil" => fig.do_ceil(&b),
                _ => return not_asked(format!("unknown method {name}")),
            };
            answer_result(res)
        }
        _ => not_asked(format!("unknown method {name}")),
    }
}

fn bool_of(v: &Value) -> bool {
    matches!(v, Value::Bool(x) if *x)
}

fn mk(data: ShapeData) -> Shape {
    Rc::new(ShapeCell::new(data))
}

fn constructor(name: &str, args: &Args) -> Answer {
    // Decode positional args and named kwargs by Python signature order.
    let Ok(pos) = decode_args(args) else {
        return not_asked("bad constructor args");
    };
    let Ok(kw) = decode_kwargs(args) else {
        return not_asked("bad constructor kwargs");
    };
    let take = |idx: usize, key: &str| -> Result<Value, NotAsked> {
        if idx < pos.len() {
            return Ok(pos[idx].clone());
        }
        kw.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).ok_or_else(|| NotAsked(format!("missing {key}")))
    };
    let take_opt = |idx: usize, key: &str, default: Value| -> Value { take(idx, key).unwrap_or(default) };
    let pt = |v: &Value| -> Result<Pt, NotAsked> { v.as_point().ok_or_else(|| NotAsked("not a point".into())) };
    let num = |v: &Value| -> Result<f64, NotAsked> { v.as_float().ok_or_else(|| NotAsked("not a number".into())) };
    match name {
        "Line" => match (take(0, "a"), take(1, "b")) {
            (Ok(a), Ok(b)) => match (pt(&a), pt(&b)) {
                (Ok(a), Ok(b)) => {
                    got(enc_shape(&mk(ShapeData::Line { a, b, endless: bool_of(&take_opt(2, "endless", Value::Bool(false))) })))
                }
                _ => not_asked("Line needs points"),
            },
            _ => not_asked("Line needs a and b"),
        },
        "Polygon" => {
            let Ok(corners_v) = take(0, "corners") else {
                return not_asked("Polygon needs corners");
            };
            let Value::List(items) = corners_v else {
                return not_asked("Polygon corners not a list");
            };
            let pts: Option<Vec<Pt>> = items.iter().map(|x| x.as_point()).collect();
            match pts {
                Some(pts) => {
                    got(enc_shape(&mk(ShapeData::Polygon { corners: pts, unfolds: bool_of(&take_opt(1, "unfolds", Value::Bool(false))) })))
                }
                None => not_asked("Polygon corners not points"),
            }
        }
        "Circle" => match (take(0, "o"), take(1, "r")) {
            (Ok(o), Ok(r)) => match (pt(&o), r) {
                (Ok(o), Value::Int(i)) => got(enc_shape(&mk(ShapeData::Circle { o, r: Num::Int(i) }))),
                (Ok(o), Value::Float(f)) => got(enc_shape(&mk(ShapeData::Circle { o, r: Num::Float(f) }))),
                _ => not_asked("Circle needs point and number"),
            },
            _ => not_asked("Circle needs o and r"),
        },
        "Arc" => match (take(0, "o"), take(1, "r"), take(2, "start"), take(3, "turn")) {
            (Ok(o), Ok(r), Ok(s), Ok(tn)) => match (pt(&o), num(&s), num(&tn)) {
                (Ok(o), Ok(s), Ok(tn)) => match r {
                    Value::Int(i) => got(enc_shape(&mk(ShapeData::Arc {
                        o,
                        r: Num::Int(i),
                        start: s,
                        turn: tn,
                        sector: bool_of(&take_opt(4, "sector", Value::Bool(false))),
                    }))),
                    Value::Float(f) => got(enc_shape(&mk(ShapeData::Arc {
                        o,
                        r: Num::Float(f),
                        start: s,
                        turn: tn,
                        sector: bool_of(&take_opt(4, "sector", Value::Bool(false))),
                    }))),
                    _ => not_asked("Arc r"),
                },
                _ => not_asked("Arc needs numbers"),
            },
            _ => not_asked("Arc needs o, r, start, turn"),
        },
        "Corner" => match (take(0, "a"), take(1, "o"), take(2, "b")) {
            (Ok(a), Ok(o), Ok(b)) => match (pt(&a), pt(&o), pt(&b)) {
                (Ok(a), Ok(o), Ok(b)) => got(enc_shape(&mk(ShapeData::Corner { a, o, b }))),
                _ => not_asked("Corner needs points"),
            },
            _ => not_asked("Corner needs a, o, b"),
        },
        "Dot" => match take(0, "p") {
            Ok(v) => match pt(&v) {
                Ok(p) => got(enc_shape(&mk(ShapeData::Dot { p }))),
                _ => not_asked("Dot needs a point"),
            },
            _ => not_asked("Dot needs p"),
        },
        "Tiles" => {
            let Ok(corners_v) = take(0, "corners") else {
                return not_asked("Tiles needs corners");
            };
            let Value::List(items) = corners_v else {
                return not_asked("Tiles corners not a list");
            };
            let mut corners: Vec<Vec<Pt>> = Vec::new();
            for item in &items {
                let Value::List(sub) = item else {
                    return not_asked("Tiles piece not a list");
                };
                let pts: Option<Vec<Pt>> = sub.iter().map(|x| x.as_point()).collect();
                match pts {
                    Some(pts) => corners.push(pts),
                    None => return not_asked("Tiles piece not points"),
                }
            }
            match (take(1, "across"), take(2, "up")) {
                (Ok(a), Ok(u)) => match (a.as_float(), u.as_float()) {
                    (Some(a), Some(u)) => got(enc_shape(&mk(ShapeData::Tiles { corners, across: a as i64, up: u as i64 }))),
                    _ => not_asked("Tiles needs integers"),
                },
                _ => not_asked("Tiles needs across and up"),
            }
        }
        "Cells" => {
            let Ok(v) = take(0, "texts") else {
                return not_asked("Cells needs texts");
            };
            let Value::List(items) = v else {
                return not_asked("Cells texts not a list");
            };
            let texts: Option<Vec<String>> = items.iter().map(|x| x.as_str().map(str::to_owned)).collect();
            match texts {
                Some(texts) => got(enc_shape(&mk(ShapeData::Cells { texts }))),
                None => not_asked("Cells texts not strings"),
            }
        }
        "CellMark" => {
            let Ok(cells) = take(0, "cells") else {
                return not_asked("CellMark needs cells");
            };
            let Value::Shape(cs) = cells else {
                return not_asked("CellMark cells not a shape");
            };
            match (take(1, "first"), take(2, "last"), take(3, "out")) {
                (Ok(f), Ok(l), Ok(o)) => match (f.as_float(), l.as_float(), o.as_bool()) {
                    (Some(f), Some(l), Some(o)) => {
                        got(enc_shape(&mk(ShapeData::CellMark { cells: cs.clone(), first: f as i64, last: l as i64, out: o })))
                    }
                    _ => not_asked("CellMark needs numbers and bool"),
                },
                _ => not_asked("CellMark needs first, last, out"),
            }
        }
        "Box" => match take(0, "text") {
            Ok(Value::Str(s)) => got(enc_shape(&mk(ShapeData::Box { text: s }))),
            _ => not_asked("Box needs text"),
        },
        "Arrow" => match (take(0, "a"), take(1, "b")) {
            (Ok(a), Ok(b)) => match (decode_endpoint(&enc_value(&a)), decode_endpoint(&enc_value(&b))) {
                (Ok(a), Ok(b)) => got(enc_shape(&mk(ShapeData::Arrow { a, b }))),
                _ => not_asked("Arrow needs points or boxes"),
            },
            _ => not_asked("Arrow needs a and b"),
        },
        "Bar" => match (take(0, "text"), take(1, "value")) {
            (Ok(Value::Str(s)), Ok(v)) => match v {
                Value::Int(i) => got(enc_shape(&mk(ShapeData::Bar { text: s, value: Num::Int(i) }))),
                Value::Float(f) => got(enc_shape(&mk(ShapeData::Bar { text: s, value: Num::Float(f) }))),
                _ => not_asked("Bar needs a number"),
            },
            _ => not_asked("Bar needs text and value"),
        },
        "Label" => {
            let Ok(target) = take(0, "target") else {
                return not_asked("Label needs target");
            };
            let Ok(Value::Str(text)) = take(1, "text") else {
                return not_asked("Label needs text");
            };
            let lt = match target {
                Value::Complex(p) => LabelTarget::Point(p),
                Value::Shape(s) => LabelTarget::Shape(s),
                _ => return not_asked("Label target"),
            };
            got(enc_part_shape(&PartShape::Label(LabelData { target: lt, text })))
        }
        "Part" => {
            // Re-encode decoded positional values through the tagged form
            // is not possible here; build directly from Values.
            let Ok(shape_v) = take(0, "shape") else {
                return not_asked("Part needs shape");
            };
            let shape = match shape_v {
                Value::Shape(s) => PartShape::Shape(s),
                _ => return not_asked("Part shape"),
            };
            let scene = match take(1, "scene") {
                Ok(Value::Int(i)) => i as i64,
                _ => return not_asked("Part scene"),
            };
            let first_v = match take(2, "first") {
                Ok(Value::Tuple(items)) if items.len() == 2 => {
                    (items[0].as_float().unwrap_or(0.0) as i64, items[1].as_float().unwrap_or(0.0) as i64)
                }
                _ => return not_asked("Part first"),
            };
            let name = match take_opt(3, "name", Value::Str(String::new())) {
                Value::Str(s) => s,
                _ => return not_asked("Part name"),
            };
            let color = match take_opt(4, "color", Value::Str("white".to_owned())) {
                Value::Str(s) => s,
                _ => return not_asked("Part color"),
            };
            let dashed = matches!(take_opt(5, "dashed", Value::Bool(false)), Value::Bool(x) if x);
            let fill = matches!(take_opt(6, "fill", Value::Bool(false)), Value::Bool(x) if x);
            let last_v = match take_opt(7, "last", Value::Tuple(vec![Value::Int(1_000_000), Value::Int(0)])) {
                Value::Tuple(items) if items.len() == 2 => {
                    (items[0].as_float().unwrap_or(0.0) as i64, items[1].as_float().unwrap_or(0.0) as i64)
                }
                _ => return not_asked("Part last"),
            };
            let drawn = match take_opt(8, "drawn", Value::None) {
                Value::Shape(s) => Some(PartShape::Shape(s)),
                Value::None => None,
                _ => return not_asked("Part drawn"),
            };
            got(enc_part(&Part {
                shape,
                scene,
                first: first_v,
                name,
                color,
                dashed,
                fill,
                last: last_v,
                drawn,
                moves: Vec::new(),
                runs: Vec::new(),
            }))
        }
        _ => not_asked(format!("unknown constructor {name}")),
    }
}
