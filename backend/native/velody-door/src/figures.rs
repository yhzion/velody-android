//! The door for `figures`: answers in the language of the cases, `{"got": NODE}` or
//! `{"raises": ["Wrong", "the words"]}`.

use crate::args::{Answer, Args, Asked, NotAsked};
use serde_json::{Map, Value as J, json};
use velody_logic::figures::{
    Fault,
    board::{Figure, Mark, Part, STAYS, Target, When, number, point},
    draw, place,
    shapes::{self as g, End, Num, Pt, Shape},
    value::{Value, plain},
};
use velody_logic::py::num;

type Read<T> = Result<T, NotAsked>;

fn no<T>(why: impl Into<String>) -> Read<T> {
    Err(NotAsked(why.into()))
}

fn fault(fault: Fault) -> Answer {
    Answer::RaisesTagged(match fault {
        Fault::Wrong(words) => json!(["Wrong", words]),
        Fault::Other(name, _) => json!([name]),
    })
}

fn answer<T>(result: Result<T, Fault>, encode: impl FnOnce(T) -> J) -> Answer {
    result.map_or_else(fault, |v| Answer::Got(encode(v)))
}

// ---------------------------------------------------------------- reading

fn tag<'a>(node: &'a J, tag: &str) -> Option<&'a J> {
    node.as_object().filter(|m| m.len() == 1).and_then(|m| m.get(tag))
}

/// A value of a case; a shape in it goes to `shapes`.
pub(crate) fn decode(node: &J, shapes: &mut Vec<Shape>) -> Read<Value> {
    if node.get("$shape").is_some() {
        let shape = shape(node, shapes)?;
        shapes.push(shape);
        return Ok(Value::Shape(shapes.len() - 1));
    }
    let Some((key, v)) = node.as_object().filter(|m| m.len() == 1).and_then(|m| m.iter().next()) else {
        return no(format!("cannot decode {node}"));
    };
    let float = |s: &J| s.as_str().and_then(|s| s.parse::<f64>().ok()).ok_or_else(|| NotAsked("bad float".into()));
    let items = |shapes: &mut Vec<Shape>| {
        v.as_array().map_or_else(|| no("bad list"), |all| all.iter().map(|v| decode(v, shapes)).collect::<Read<Vec<_>>>())
    };
    Ok(match (key.as_str(), v) {
        ("$none", _) => Value::None,
        ("$bool", J::Bool(b)) => Value::Bool(*b),
        ("$int", J::Number(n)) => match n.as_i64() {
            Some(i) => Value::Int(i.into()),
            None => Value::Huge(n.to_string().into()),
        },
        ("$float", _) => Value::Float(float(v)?),
        ("$str", J::String(s)) => Value::text(s.as_str()),
        ("$complex", J::Array(pair)) if pair.len() == 2 => Value::Point(Pt::new(float(&pair[0])?, float(&pair[1])?)),
        ("$list" | "$tuple" | "$set", _) => Value::list(items(shapes)?), // the language has no tuples
        _ => return no(format!("cannot decode {node}")),
    })
}

/// A value that has no shapes in it.
fn scalar(node: &J) -> Read<Value> {
    decode(node, &mut Vec::new())
}

pub(crate) fn decode_list(node: &J) -> Read<&[J]> {
    let items = tag(node, "$list").or_else(|| tag(node, "$tuple")).and_then(J::as_array);
    items.map(Vec::as_slice).ok_or_else(|| NotAsked(format!("not a list: {node}")))
}

pub(crate) fn decode_f64(node: &J) -> Read<f64> {
    scalar(node)?.as_float().ok_or_else(|| NotAsked(format!("not a number: {node}")))
}

pub(crate) fn decode_i64(node: &J) -> Read<i64> {
    match scalar(node)? {
        Value::Int(i) => i64::try_from(i).or_else(|_cause| no("integer out of range")),
        _ => no(format!("not an integer: {node}")),
    }
}

pub(crate) fn decode_str(node: &J) -> Read<String> {
    match scalar(node)? {
        Value::Str(s) => Ok(s.to_string()),
        _ => no(format!("not a string: {node}")),
    }
}

fn decode_bool(node: &J) -> Read<bool> {
    match scalar(node)? {
        Value::Bool(b) => Ok(b),
        _ => no(format!("not a boolean: {node}")),
    }
}

pub(crate) fn decode_when(node: &J) -> Read<When> {
    let [a, b] = decode_list(node)? else { return no(format!("not a when: {node}")) };
    Ok((decode_i64(a)?, decode_i64(b)?))
}

fn pt(node: &J) -> Read<Pt> {
    match scalar(node)? {
        Value::Point(p) => Ok(p),
        _ => no(format!("not a point: {node}")),
    }
}

fn points(node: &J) -> Read<Vec<Pt>> {
    decode_list(node)?.iter().map(pt).collect()
}

fn figure_number(node: &J) -> Read<Num> {
    match scalar(node)? {
        Value::Int(i) => i64::try_from(i).map(Num::Int).or_else(|_cause| no("integer out of range")),
        Value::Float(f) => Ok(Num::Float(f)),
        _ => no(format!("not a number: {node}")),
    }
}

fn field<'a>(node: &'a J, name: &str) -> Read<&'a J> {
    node.get("fields").and_then(|f| f.get(name)).ok_or_else(|| NotAsked(format!("missing field {name}")))
}

fn shape(node: &J, shapes: &mut Vec<Shape>) -> Read<Shape> {
    let f = |name| field(node, name);
    Ok(match node.get("$shape").and_then(J::as_str).unwrap_or_default() {
        "Line" => Shape::Line { a: pt(f("a")?)?, b: pt(f("b")?)?, endless: decode_bool(f("endless")?)? },
        "Polygon" => Shape::Polygon { corners: points(f("corners")?)?, unfolds: decode_bool(f("unfolds")?)? },
        "Circle" => Shape::Circle { o: pt(f("o")?)?, r: figure_number(f("r")?)? },
        "Arc" => Shape::Arc {
            o: pt(f("o")?)?,
            r: figure_number(f("r")?)?,
            start: decode_f64(f("start")?)?,
            turn: decode_f64(f("turn")?)?,
            sector: scalar(f("sector")?)?,
        },
        "Corner" => Shape::Corner { a: pt(f("a")?)?, o: pt(f("o")?)?, b: pt(f("b")?)? },
        "Dot" => Shape::Dot { p: pt(f("p")?)? },
        "Tiles" => Shape::Tiles {
            pieces: decode_list(f("corners")?)?.iter().map(points).collect::<Read<_>>()?,
            across: decode_i64(f("across")?)?,
            up: decode_i64(f("up")?)?,
        },
        "Cells" => Shape::Cells { texts: decode_list(f("texts")?)?.iter().map(decode_str).collect::<Read<_>>()? },
        "CellMark" => {
            let Value::Shape(cells) = decode(f("cells")?, shapes)? else { return no("CellMark cells not a shape") };
            Shape::CellMark { cells, first: decode_i64(f("first")?)?, last: decode_i64(f("last")?)?, out: decode_bool(f("out")?)? }
        }
        "Box" => Shape::Box { text: decode_str(f("text")?)? },
        "Arrow" => Shape::Arrow { a: end(f("a")?, shapes)?, b: end(f("b")?, shapes)? },
        "Bar" => Shape::Bar { text: decode_str(f("text")?)?, value: figure_number(f("value")?)? },
        other => return no(format!("unknown shape {other}")),
    })
}

fn end(node: &J, shapes: &mut Vec<Shape>) -> Read<End> {
    match decode(node, shapes)? {
        Value::Point(p) => Ok(End::Point(p)),
        Value::Shape(id) if matches!(shapes.get(id), Some(Shape::Box { .. })) => Ok(End::Box(id)),
        _ => no("bad arrow endpoint"),
    }
}

/// The words and the target of a label, or nothing when the node is another shape.
fn label(node: &J, shapes: &mut Vec<Shape>) -> Read<Option<Mark>> {
    if node.get("$shape").and_then(J::as_str) != Some("Label") {
        return Ok(None);
    }
    let target = match decode(field(node, "target")?, shapes)? {
        Value::Point(p) => Target::Point(p),
        Value::Shape(id) => Target::Shape(id),
        _ => return no("bad label target"),
    };
    Ok(Some(Mark::Label { target, text: decode_str(field(node, "text")?)? }))
}

/// A shape as it once was: `None` for words.
fn former(node: &J, shapes: &mut Vec<Shape>) -> Read<Option<Shape>> {
    if tag(node, "$none").is_some() || node.get("$shape").and_then(J::as_str) == Some("Label") {
        return Ok(None);
    }
    shape(node, shapes).map(Some)
}

pub(crate) fn decode_part(node: &J, shapes: &mut Vec<Shape>) -> Read<Part> {
    let f = |name| field(node, name);
    let mark = match label(f("shape")?, shapes)? {
        Some(mark) => mark,
        None => match decode(f("shape")?, shapes)? {
            Value::Shape(id) => Mark::Shape(id),
            _ => return no("part shape not decodable"),
        },
    };
    let pair = |node| match decode_list(node)? {
        [a, b] => Ok((a, b)),
        _ => no("not a pair"),
    };
    let mut moves = Vec::new();
    for item in decode_list(f("moves")?)? {
        let (when, there) = pair(item)?;
        moves.push((decode_when(when)?, shape(there, shapes)?));
    }
    let mut runs = Vec::new();
    for item in decode_list(f("runs")?)? {
        let (when, frames) = pair(item)?;
        let frames = decode_list(frames)?.iter().map(|frame| former(frame, shapes)).collect::<Read<_>>()?;
        runs.push((decode_when(when)?, frames));
    }
    let color = decode_str(f("color")?)?;
    let Some(&(color, _)) = velody_logic::figures::board::COLORS.iter().find(|(name, _)| *name == color) else {
        return no("unknown color");
    };
    Ok(Part {
        mark,
        scene: decode_i64(f("scene")?)?,
        first: decode_when(f("first")?)?,
        name: decode_str(f("name")?)?,
        color,
        dashed: decode_bool(f("dashed")?)?,
        fill: decode_bool(f("fill")?)?,
        last: decode_when(f("last")?)?,
        drawn: former(f("drawn")?, shapes)?,
        moves,
        runs,
    })
}

// ---------------------------------------------------------------- writing

fn list(items: impl IntoIterator<Item = J>) -> J {
    json!({"$list": items.into_iter().collect::<Vec<_>>()})
}
fn tuple(items: impl IntoIterator<Item = J>) -> J {
    json!({"$tuple": items.into_iter().collect::<Vec<_>>()})
}
fn int(i: impl Into<i128>) -> J {
    let i = i.into();
    let number = i64::try_from(i).map(J::from).unwrap_or_else(|_cause| J::from(i.to_string()));
    json!({"$int": number})
}
fn float(f: f64) -> J {
    json!({"$float": num::float_str(f)})
}
fn text(s: &str) -> J {
    json!({"$str": s})
}
fn complex(p: Pt) -> J {
    json!({"$complex": [num::float_str(p.x), num::float_str(p.y)]})
}
fn truth(b: bool) -> J {
    json!({"$bool": b})
}
fn when(w: When) -> J {
    tuple([int(w.0), int(w.1)])
}
fn corners(points: &[Pt]) -> J {
    list(points.iter().map(|&p| complex(p)))
}
fn class(name: &str, fields: J) -> J {
    json!({"$shape": name, "fields": fields})
}

pub(crate) fn enc_value(figure: &Figure, value: &Value) -> J {
    match value {
        Value::None => json!({"$none": true}),
        Value::Bool(b) => truth(*b),
        Value::Int(i) => int(*i),
        Value::Huge(digits) => json!({"$int": digits.as_ref()}),
        Value::Float(f) => float(*f),
        Value::Str(s) => text(s),
        Value::Point(p) => complex(*p),
        Value::List(l) => list(l.items.iter().map(|v| enc_value(figure, v))),
        Value::Shape(id) => figure.shape(*id).map_or(J::Null, |s| enc_shape(figure, s)),
    }
}

fn enc_shape(figure: &Figure, shape: &Shape) -> J {
    let of = |id: usize| figure.shape(id).map_or(J::Null, |s| enc_shape(figure, s));
    let end = |end: End| match end {
        End::Point(p) => complex(p),
        End::Box(id) => of(id),
    };
    let number = |n: Num| enc_value(figure, &n.into());
    match *shape {
        Shape::Line { a, b, endless } => class("Line", json!({"a": complex(a), "b": complex(b), "endless": truth(endless)})),
        Shape::Polygon { corners: ref c, unfolds } => class("Polygon", json!({"corners": corners(c), "unfolds": truth(unfolds)})),
        Shape::Circle { o, r } => class("Circle", json!({"o": complex(o), "r": number(r)})),
        Shape::Arc { o, r, start, turn, ref sector } => class(
            "Arc",
            json!({"o": complex(o), "r": number(r), "start": float(start), "turn": float(turn), "sector": enc_value(figure, sector)}),
        ),
        Shape::Corner { a, o, b } => class("Corner", json!({"a": complex(a), "o": complex(o), "b": complex(b)})),
        Shape::Dot { p } => class("Dot", json!({"p": complex(p)})),
        Shape::Tiles { ref pieces, across, up } => {
            class("Tiles", json!({"corners": list(pieces.iter().map(|p| corners(p))), "across": int(across), "up": int(up)}))
        }
        Shape::Cells { ref texts } => class("Cells", json!({"texts": list(texts.iter().map(|t| text(t)))})),
        Shape::CellMark { cells, first, last, out } => {
            class("CellMark", json!({"cells": of(cells), "first": int(first), "last": int(last), "out": truth(out)}))
        }
        Shape::Box { text: ref t } => class("Box", json!({"text": text(t)})),
        Shape::Arrow { a, b } => class("Arrow", json!({"a": end(a), "b": end(b)})),
        Shape::Bar { text: ref t, value } => class("Bar", json!({"text": text(t), "value": number(value)})),
    }
}

fn enc_part(figure: &Figure, part: &Part) -> J {
    let former = |s: &Shape| enc_shape(figure, s);
    let shape = match &part.mark {
        Mark::Shape(id) => enc_value(figure, &Value::Shape(*id)),
        Mark::Label { target, text: t } => class("Label", json!({"target": enc_value(figure, &target.value()), "text": text(t)})),
    };
    let label = matches!(part.mark, Mark::Label { .. });
    let drawn = part.drawn.as_ref().map_or_else(|| if label { shape.clone() } else { json!({"$none": true}) }, former);
    let moves = list(part.moves.iter().map(|(w, s)| tuple([when(*w), former(s)])));
    let runs = list(part.runs.iter().map(|(w, frames)| tuple([when(*w), list(frames.iter().flatten().map(former))])));
    class(
        "Part",
        json!({
            "shape": shape, "scene": int(part.scene), "first": when(part.first), "name": text(&part.name), "color": text(part.color),
            "dashed": truth(part.dashed), "fill": truth(part.fill), "last": when(part.last), "drawn": drawn, "moves": moves, "runs": runs,
        }),
    )
}

pub(crate) fn enc_figure(figure: &Figure) -> J {
    let dict = |pairs: Vec<(J, J)>| json!({"$dict": pairs});
    let board = &figure.board;
    json!({"$figure": {
        "names": dict(board.names.iter().map(|(k, v)| (text(k), enc_value(figure, v))).collect()),
        "parts": list(board.parts.iter().map(|p| enc_part(figure, p))),
        "faults": list(figure.faults.iter().map(|(step, why)| tuple([int(*step), text(why)]))),
        "made": list(figure.made.iter().map(|(said, step)| tuple([text(said), int(*step)]))),
        "scene": int(board.scene),
        "scenes": dict(board.scenes.iter().map(|&(n, at)| (int(n), when(at))).collect()),
        "now": when(figure.now),
        "riding": dict(board.riding.iter().map(|(name, id, degrees)| {
            (text(name), tuple([enc_value(figure, &Value::Shape(*id)), enc_value(figure, degrees)]))
        }).collect()),
        "moved": dict(figure.moved.iter().map(|(name, at)| (text(name), float(*at))).collect()),
    }})
}

// ---------------------------------------------------------------- the calls

/// The fields of a class in the order of its constructor, with their defaults.
fn signature(name: &str) -> Option<Vec<(&'static str, Option<J>)>> {
    let need = |names: &[&'static str]| names.iter().map(|&n| (n, None)).collect::<Vec<_>>();
    let off = || Some(truth(false));
    Some(match name {
        "Line" => [need(&["a", "b"]), vec![("endless", off())]].concat(),
        "Polygon" => [need(&["corners"]), vec![("unfolds", off())]].concat(),
        "Circle" => need(&["o", "r"]),
        "Arc" => [need(&["o", "r", "start", "turn"]), vec![("sector", off())]].concat(),
        "Corner" => need(&["a", "o", "b"]),
        "Dot" => need(&["p"]),
        "Tiles" => need(&["corners", "across", "up"]),
        "Cells" => need(&["texts"]),
        "CellMark" => need(&["cells", "first", "last", "out"]),
        "Box" => need(&["text"]),
        "Arrow" => need(&["a", "b"]),
        "Bar" => need(&["text", "value"]),
        "Label" => need(&["target", "text"]),
        "Part" => [
            need(&["shape", "scene", "first"]),
            vec![
                ("name", Some(text(""))),
                ("color", Some(text("white"))),
                ("dashed", off()),
                ("fill", off()),
                ("last", Some(when((STAYS, 0)))),
                ("drawn", Some(json!({"$none": true}))),
                ("moves", Some(list([]))),
                ("runs", Some(list([]))),
            ],
        ]
        .concat(),
        _ => return None,
    })
}

/// `figures.Line(...)` and the other classes, as the dataclasses take their arguments.
fn constructed(name: &str, fields: Vec<(&'static str, Option<J>)>, args: &Args) -> Asked {
    let mut given = Map::new();
    for (i, (field, default)) in fields.into_iter().enumerate() {
        let value = args.positional.get(i).or_else(|| args.named.get(field)).cloned().or(default);
        given.insert(field.into(), value.ok_or_else(|| NotAsked(format!("missing {field}")))?);
    }
    let node = class(name, J::Object(given));
    let mut figure = Figure::new();
    let shapes = &mut figure.board.shapes;
    let answer = if name == "Part" {
        let part = decode_part(&node, shapes)?;
        enc_part(&figure, &part)
    } else if let Some(Mark::Label { target, text: t }) = label(&node, shapes)? {
        class("Label", json!({"target": enc_value(&figure, &target.value()), "text": text(&t)}))
    } else {
        let made = shape(&node, shapes)?;
        enc_shape(&figure, &made)
    };
    Ok(Answer::Got(answer))
}

/// Of the helpers of the Python module: the arguments, read as each one takes them.
struct Given<'a> {
    args: &'a Args,
    values: Vec<Value>,
    figure: Figure, // holds the shapes among them
}

impl Given<'_> {
    fn value(&self, i: usize) -> Read<&Value> {
        self.values.get(i).ok_or_else(|| NotAsked(format!("missing argument {i}")))
    }
    fn pt(&self, i: usize) -> Read<Pt> {
        match self.value(i)? {
            Value::Point(p) => Ok(*p),
            other => no(format!("not a point: {other:?}")),
        }
    }
    fn float(&self, i: usize) -> Read<f64> {
        self.value(i)?.as_float().ok_or_else(|| NotAsked(format!("argument {i} is no number")))
    }
    fn text(&self, i: usize) -> Read<&str> {
        match self.value(i)? {
            Value::Str(s) => Ok(s),
            other => no(format!("not a text: {other:?}")),
        }
    }
    fn raw(&self, i: usize, name: &str) -> Option<&J> {
        self.args.positional.get(i).or_else(|| self.args.named.get(name))
    }
    fn points(&self, i: usize) -> Read<Vec<Pt>> {
        self.raw(i, "points").map_or_else(|| no("points are missing"), points)
    }
    fn outlines(&self, i: usize) -> Read<Vec<Vec<Pt>>> {
        self.raw(i, "others").map_or_else(|| no("outlines are missing"), |v| decode_list(v)?.iter().map(points).collect())
    }
    fn rect(&self, i: usize) -> Read<g::Rect> {
        let sides = self.raw(i, "r").map_or_else(|| no("a rectangle is missing"), decode_list)?;
        let [a, b, c, d] = sides else { return no("bad rect") };
        Ok((decode_f64(a)?, decode_f64(b)?, decode_f64(c)?, decode_f64(d)?))
    }
    fn shape(&self, i: usize) -> Read<&Shape> {
        self.figure.shape_of(self.value(i)?).ok_or_else(|| NotAsked(format!("argument {i} is no shape")))
    }
}

fn helper(name: &str, g: &Given) -> Asked {
    let some = |points: Vec<Pt>| {
        if points.is_empty() { Err(Fault::Other("IndexError", String::new())) } else { Ok(points) }
    };
    Ok(match name {
        "_dot" => Answer::Got(float(g::dot(g.pt(0)?, g.pt(1)?))),
        "_cross" => Answer::Got(float(g::cross(g.pt(0)?, g.pt(1)?))),
        "_area" => answer(some(g.points(0)?), |p| float(g::area(&p))),
        "_ears" => answer(some(g.points(0)?), |p| list(g::ears(&p).iter().map(|e| corners(e)))),
        "_shared" => answer(g::shared(&g.points(0)?, &g.points(1)?), float),
        "_centroid" => answer(some(g.points(0)?), |p| complex(g::centroid(&p))),
        "_angle" => answer(g::angle(g.pt(0)?, g.pt(1)?, g.pt(2)?), float),
        "_on" => match g.value(1)? {
            Value::Point(q) => Answer::Got(float(g.pt(0)?.minus(*q).abs())),
            Value::Shape(_) => answer(g::on(g.pt(0)?, g.shape(1)?), float),
            _ => fault(Fault::Wrong("this is no place a point can be on".into())),
        },
        "_inside" => Answer::Got(truth(g::inside(g.pt(0)?, &g.points(1)?))),
        "_direction" => answer(g::direction(g.pt(0)?), complex),
        "_number" => answer(number(g.value(0)?), |n| enc_value(&g.figure, &n.into())),
        "_point" => answer(point(g.value(0)?), complex),
        "_plain" if g.raw(0, "text").is_some_and(|v| tag(v, "$tuple").is_some()) => return no("the language has no tuples"),
        "_plain" => Answer::Got(text(&plain(g.value(0)?, &g.figure.board.shapes))),
        "alike" => Answer::Got(truth(g::alike(g.float(0)?, g.float(1)?))),
        "width_of" => Answer::Got(float(place::width_of(g.text(0)?, g.float(1)?))),
        "_crosses" => Answer::Got(truth(place::crosses(g.pt(0)?, g.pt(1)?, g.rect(2)?))),
        "_meets" => Answer::Got(truth(place::meets(g.rect(0)?, g.rect(1)?))),
        "_round" => Answer::Got(corners(&draw::round_arc(g.pt(0)?, g.float(1)?, g.float(2)?, g.float(3)?))),
        "_path" => {
            let digits = g.raw(1, "digits").map(decode_i64).transpose()?.map_or(Ok(2), usize::try_from);
            let digits = digits.or_else(|_cause| no("bad digits"))?;
            Answer::Got(text(&draw::path(&g.points(0)?, digits)))
        }
        "_head" => answer(draw::head(g.pt(0)?, g.pt(1)?, g.float(2)?), |p| corners(&p)),
        "_bounds" => answer(g::bounds(&g.points(0)?), |(a, b, c, d)| tuple([float(a), float(b), float(c), float(d)])),
        "_way" => answer(g::way(&g.points(0)?, &g.points(1)?, g.float(2)?), |(by, degrees)| tuple([list(by.map(float)), float(degrees)])),
        "_extent" => answer(g::extent(g.shape(0)?), |p| corners(&p)),
        "_filled" => {
            let strength = if g.values.len() > 2 { g.float(2)? } else { draw::FAINT };
            answer(draw::filled(g.text(0)?, g.text(1)?, strength), |s| text(&s))
        }
        "words" => answer(draw::words(g.text(0)?, g.pt(1)?, g.float(2)?, g.text(3)?), |s| text(&s)),
        "_lines" => Answer::Got(list(draw::lines_of(g.text(0)?, g.float(1)?, g.float(2)?).iter().map(|s| text(s)))),
        "_around" => {
            let reach: Vec<f64> =
                g.raw(3, "reach").map_or_else(|| no("reach is missing"), |v| decode_list(v)?.iter().map(decode_f64).collect())?;
            let first = if g.values.len() > 4 { g.pt(4)? } else { Pt::new(-0.0, -1.0) };
            Answer::Got(corners(&place::around(g.pt(0)?, g.float(1)?, g.float(2)?, &reach, first)))
        }
        "_beside" => answer(place::beside(g.pt(0)?, g.pt(1)?, g.float(2)?, g.float(3)?), |p| corners(&p)),
        "_within" => answer(place::within(&g.points(0)?, g.float(1)?, g.float(2)?), |p| corners(&p)),
        "_own" => Answer::Got(corners(&place::own(g.points(0)?, &g.outlines(1)?))),
        _ => return no(format!("unknown figures function: {name}")),
    })
}

/// A label on a dot, which no statement can make.
fn plane_dot_label() -> Answer {
    let dot = Shape::Dot { p: Pt::new(2.0, 2.0) };
    let mut figure = Figure::new();
    figure.board.shapes.push(dot.clone());
    let part = |mark, first, name: &str, drawn| Part {
        mark,
        scene: 0,
        first,
        name: name.into(),
        color: "white",
        dashed: false,
        fill: false,
        last: (STAYS, 0),
        drawn,
        moves: Vec::new(),
        runs: Vec::new(),
    };
    let thing = part(Mark::Shape(0), (1, 0), "d", Some(dot));
    let words = part(Mark::Label { target: Target::Shape(0), text: "dot".into() }, (1, 1), "", None);
    answer(draw::plane(&figure, &[&thing], &[&words], (0.0, 0.0, 730.0, 600.0), 20.0, 1.0), |paper| {
        list([
            list(paper.shapes.iter().map(|s| text(s))),
            list(paper.texts.iter().map(|s| text(s))),
            list(paper.acts.iter().map(|(w, act)| tuple([when(*w), enc_value(&figure, act)]))),
            list(paper.lost.iter().map(|p| text(&figure.id_of(p)))),
        ])
    })
}

pub(crate) fn call(name: &str, args: &Args) -> Answer {
    asked(name, args).unwrap_or_else(|NotAsked(why)| Answer::NotAsked(why))
}

fn asked(name: &str, args: &Args) -> Asked {
    match name {
        "Figure" if args.positional.is_empty() && args.named.is_empty() => return Ok(Answer::Got(enc_figure(&Figure::new()))),
        "Figure.run" => return figure_run(args),
        "_plane_dot_label" => return Ok(plane_dot_label()),
        _ => {}
    }
    if let Some(fields) = signature(name) {
        return constructed(name, fields, args);
    }
    if name == "_look" {
        let raw = args.positional.first().or_else(|| args.named.get("part"));
        let part = decode_part(raw.ok_or_else(|| NotAsked("_look needs a part".into()))?, &mut Vec::new())?;
        let thin = args.positional.get(1).or_else(|| args.named.get("thin")).map(decode_bool).transpose()?;
        return Ok(Answer::Got(text(&draw::look(&part, thin.unwrap_or(false)))));
    }
    let mut figure = Figure::new();
    let values = args.positional.iter().map(|v| decode(v, &mut figure.board.shapes)).collect::<Read<Vec<_>>>()?;
    if let Some(turned) = name.strip_prefix("_placed_") {
        let to = |p: Pt| if turned == "shift" { p.plus(Pt::new(3.0, -1.0)) } else { p.times(Pt::new(0.0, 1.0)) };
        let shape = values.first().and_then(|v| figure.shape_of(v)).ok_or_else(|| NotAsked("_placed needs a shape".into()))?;
        return Ok(answer(g::placed(shape, &to), |s| enc_shape(&figure, &s)));
    }
    helper(name, &Given { args, values, figure })
}

fn figure_run(args: &Args) -> Asked {
    let (Some(steps), Some(J::Array(query))) = (args.positional.first(), args.positional.get(1)) else {
        return no("Figure.run needs steps and a query");
    };
    let mut figure = Figure::new();
    for step in decode_list(steps)? {
        let Ok([said, at]) = decode_list(step) else { return no("bad step") };
        let at = num::round(decode_f64(at)?).ok().and_then(|n| i64::try_from(n).ok());
        figure.add(&decode_str(said)?, at.unwrap_or_default());
    }
    let kind = query.first().and_then(J::as_str).unwrap_or_default();
    let said = |i: usize| query.get(i).and_then(J::as_str).ok_or_else(|| NotAsked(format!("{kind} needs a text")));
    let whole = |i: usize| query.get(i).and_then(J::as_i64).ok_or_else(|| NotAsked(format!("{kind} needs a number")));
    Ok(match kind {
        "state" => Answer::Got(enc_figure(&figure)),
        "value" => {
            let result = figure.value(said(1)?);
            answer(result, |v| enc_value(&figure, &v))
        }
        "told" => Answer::Got(list(figure.told(whole(1)?).iter().map(|s| text(s)))),
        "numbers" => Answer::Got(numbers(&figure)),
        "seen" => Answer::Got(list(figure.seen(said(1)?, whole(2)?).into_iter().map(|p| enc_part(&figure, p)))),
        "measures" => match figure.named(said(1)?) {
            Some(value) => Answer::Got(measures(&figure, value)),
            None => Answer::RaisesTagged(json!(["KeyError"])),
        },
        "draw" => answer(draw::draw(&figure, whole(1)?, whole(2)?), |(svg, steps, lost)| {
            let steps: Vec<(J, J)> =
                steps.iter().map(|(step, acts)| (int(*step), list(acts.iter().map(|a| enc_value(&figure, a))))).collect();
            list([text(&svg), json!({"$dict": steps}), list(lost.iter().map(|(step, what)| tuple([int(*step), text(what)])))])
        }),
        "method" => {
            let name = said(1)?.to_owned();
            let given = query.iter().skip(2).map(|v| decode(v, &mut figure.board.shapes)).collect::<Read<Vec<_>>>()?;
            method(&mut figure, &name, given)?
        }
        _ => return no(format!("unknown query {kind}")),
    })
}

fn measures(figure: &Figure, value: &Value) -> J {
    let pairs: Vec<(J, J)> = figure.measures(value).iter().map(|(what, v)| (text(what), enc_value(figure, v))).collect();
    json!({"$dict": pairs})
}

fn numbers(figure: &Figure) -> J {
    // Python returns a set; it is told in the order of the written values, as the replay does.
    let mut all: Vec<J> = figure.numbers().iter().map(|v| enc_value(figure, v)).collect();
    all.sort_by_key(J::to_string);
    json!({"$set": all})
}

fn method(figure: &mut Figure, name: &str, args: Vec<Value>) -> Asked {
    let first = || args.first().ok_or_else(|| NotAsked(format!("{name} needs an argument")));
    let part = |i: Option<usize>| i.and_then(|i| figure.board.parts.get(i));
    let found = |p: Option<&Part>| Answer::Got(p.map_or_else(|| json!({"$none": true}), |p| enc_part(figure, p)));
    let step = |v: Option<&Value>| match v {
        None | Some(Value::None) => Ok(None),
        Some(Value::Int(i)) => i64::try_from(*i).map(Some).or_else(|_cause| no("bad step")),
        Some(_) => no("bad step"),
    };
    Ok(match name {
        "measures" => Answer::Got(measures(figure, first()?)),
        "numbers" => Answer::Got(numbers(figure)),
        "label_of" => found(part(figure.label_of(first()?, step(args.get(1))?))),
        "part_of" => found(part(figure.part_of(first()?))),
        "_here" => figure.here(first()?).map_or_else(fault, |i| found(part(Some(i)))),
        "seen" => {
            let (Value::Str(name), Some(step)) = (first()?, step(args.get(1))?) else { return no("seen needs name and step") };
            Answer::Got(list(figure.seen(name, step).into_iter().map(|p| enc_part(figure, p))))
        }
        "told" => {
            let step = step(args.first())?.ok_or_else(|| NotAsked("told needs a step".into()))?;
            Answer::Got(list(figure.told(step).iter().map(|s| text(s))))
        }
        "value" => {
            let Value::Str(expression) = first()? else { return no("value needs an expression") };
            let result = figure.value(expression);
            answer(result, |v| enc_value(figure, &v))
        }
        _ => {
            let called = name.strip_prefix("do_").ok_or_else(|| NotAsked(format!("unknown method {name}")))?;
            let result = figure.call(called, args.clone(), Vec::new(), false);
            answer(result, |v| enc_value(figure, &v))
        }
    })
}
