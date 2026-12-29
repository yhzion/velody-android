//! What can be measured on the board, what is worked out from numbers, and what is told about it all.

use super::{
    Fault,
    act::RUN,
    board::{Figure, Mark, Target, When, number, point},
    call::Args,
    shapes::{End, Pt, Shape, alike, angle, area, cross, direction, edges, extent, on, rect, shared},
    value::Value,
    wrong,
};
use crate::py::{num, text};
use std::f64::consts::{PI, TAU};

const NOT_PIECES: &str = "fills(whole, piece, ...) needs polygons, tiles, sectors or angles";

fn missing() -> Fault {
    Fault::Other("AttributeError", String::new())
}

fn float(x: f64) -> Result<Value, Fault> {
    Ok(Value::Float(x))
}

fn area_of(shape: Option<&Shape>) -> Result<Value, Fault> {
    match shape {
        Some(Shape::Polygon { corners, .. }) => float(area(corners)),
        Some(&Shape::Circle { r, .. }) => float(PI * r.squared()),
        Some(&Shape::Arc { r, turn, ref sector, .. }) if sector.truthy() => float(r.squared() * turn / 2.0),
        Some(Shape::Tiles { pieces, .. }) => float(num::sum(pieces.iter().map(|p| area(p)))),
        _ => wrong("this has no area"),
    }
}

fn around_of(shape: Option<&Shape>) -> Result<Value, Fault> {
    match shape {
        Some(Shape::Polygon { corners, .. }) => float(num::sum(edges(corners).map(|(a, b)| b.minus(a).abs()))),
        Some(&Shape::Circle { r, .. }) => float(TAU * r.get()),
        _ => wrong("around() needs a polygon or a circle"),
    }
}

fn radius_of(shape: Option<&Shape>) -> Result<Value, Fault> {
    match shape {
        Some(&(Shape::Circle { r, .. } | Shape::Arc { r, .. })) => Ok(r.into()),
        _ => wrong("radius() needs a circle"),
    }
}

fn height_of(shape: Option<&Shape>) -> Result<Value, Fault> {
    match shape {
        Some(&Shape::Bar { value, .. }) => Ok(value.into()),
        _ => Err(missing()),
    }
}

fn count_of(shape: Option<&Shape>) -> Result<Value, Fault> {
    let count = match shape {
        Some(Shape::Tiles { pieces, .. }) => pieces.len(),
        Some(Shape::Cells { texts }) => texts.len(),
        _ => return Err(missing()),
    };
    Ok(Value::Int(count as i128))
}

/// A slice of a circle as points, a corner every two degrees.
fn slice(o: Pt, r: f64, start: f64, turn: f64) -> Vec<Pt> {
    let steps = (turn.abs() / 2.0_f64.to_radians()).ceil();
    let n = num::trunc(steps).ok().and_then(|n| u32::try_from(n).ok()).unwrap_or_default().max(2);
    std::iter::once(o).chain((0..=n).map(|i| o.plus(rect(r, start + turn * f64::from(i) / f64::from(n))))).collect()
}

/// `n.nnn` or `n,nnn`: what Python's `[\d,]*\d(?:\.\d+)?` matches.
fn is_number_text(t: &str) -> bool {
    let digit = |c: char| text::decimal_digit(c).is_some();
    let (whole, part) = t.split_once('.').map_or((t, None), |(whole, part)| (whole, Some(part)));
    whole.ends_with(digit) && whole.chars().all(|c| c == ',' || digit(c)) && part.is_none_or(text::isdecimal)
}

impl Figure {
    /// `line` or two points: how long; `arc`: along it.
    fn length_of(&self, of: &[Value]) -> Result<Value, Fault> {
        if let [one] = of
            && let Some(&Shape::Arc { r, turn, .. }) = self.shape_of(one)
        {
            return float(r.get() * turn);
        }
        if let [a, b] = of {
            let b = point(b)?;
            return float(b.minus(point(a)?).abs());
        }
        let (a, b, endless) = self.line_of(of)?;
        if endless {
            return wrong("an endless line has no length");
        }
        float(b.minus(a).abs())
    }

    fn degrees_of(&self, of: &[Value]) -> Result<Value, Fault> {
        if let [one] = of {
            match self.shape_of(one) {
                Some(&Shape::Corner { a, o, b }) => return float(angle(a, o, b)?),
                Some(&Shape::Arc { turn, .. }) => return float(turn.to_degrees()),
                _ => {}
            }
        }
        let points = of.iter().map(point).collect::<Result<Vec<_>, _>>()?;
        let &[a, o, b] = points.as_slice() else { return Err(Fault::not_fitting()) };
        float(angle(a, o, b)?)
    }

    fn cell_of(&self, cells: &Value, n: &Value) -> Result<Value, Fault> {
        let Some(Shape::Cells { texts }) = self.shape_of(cells) else { return Err(missing()) };
        let at = num::index(whole_index(n)?, texts.len()).and_then(|i| texts.get(i));
        let Some(cell) = at else { return Err(Fault::Other("IndexError", "list index out of range".into())) };
        let read = num::float_of(&cell.replace(',', "")).map_err(|_cause| {
            Fault::Other("ValueError", format!("could not convert string to float: {}", text::repr_str(&cell.replace(',', ""))))
        })?;
        number(&Value::Float(read)).map(Value::from)
    }

    pub(super) fn length(&mut self, args: Args) -> Result<Value, Fault> {
        self.length_of(&args.rest)
    }
    pub(super) fn area_of(&mut self, mut args: Args) -> Result<Value, Fault> {
        area_of(self.shape_of(&args.get(0)))
    }
    pub(super) fn around(&mut self, mut args: Args) -> Result<Value, Fault> {
        around_of(self.shape_of(&args.get(0)))
    }
    pub(super) fn degrees(&mut self, args: Args) -> Result<Value, Fault> {
        self.degrees_of(&args.rest)
    }
    pub(super) fn radius(&mut self, mut args: Args) -> Result<Value, Fault> {
        radius_of(self.shape_of(&args.get(0)))
    }
    pub(super) fn cell(&mut self, mut args: Args) -> Result<Value, Fault> {
        self.cell_of(&args.get(0), &args.get(1))
    }
    pub(super) fn count(&mut self, mut args: Args) -> Result<Value, Fault> {
        count_of(self.shape_of(&args.get(0)))
    }
    pub(super) fn height(&mut self, mut args: Args) -> Result<Value, Fault> {
        height_of(self.shape_of(&args.get(0)))
    }

    pub(super) fn is_parallel(&mut self, mut args: Args) -> Result<Value, Fault> {
        let way = |line: Value| {
            let (a, b, _) = self.line_of(std::slice::from_ref(&line))?;
            direction(b.minus(a))
        };
        let (a, b) = (way(args.get(0))?, way(args.get(1))?);
        Ok(Value::Bool(cross(a, b).abs() < 1e-4))
    }

    pub(super) fn is_on(&mut self, mut args: Args) -> Result<Value, Fault> {
        let p = point(&args.get(0))?;
        let far = match args.get(1) {
            Value::Point(q) => p.minus(q).abs(),
            thing => match self.shape_of(&thing) {
                Some(shape) => on(p, shape)?,
                None => return wrong("this is no place a point can be on"),
            },
        };
        Ok(Value::Bool(far < 1e-4 * p.abs().max(1.0)))
    }

    /// The outline of a piece; an angle is as wide a slice as it is.
    fn outline(&self, value: &Value) -> Result<Vec<Pt>, Fault> {
        match self.shape_of(value) {
            Some(Shape::Polygon { corners, .. }) => Ok(corners.clone()),
            Some(&Shape::Corner { a, o, b }) => {
                let turn = b.minus(o).quot(a.minus(o))?.phase();
                Ok(slice(o, 1.0, a.minus(o).phase(), turn))
            }
            Some(&Shape::Circle { o, r }) => Ok(slice(o, r.get(), 0.0, TAU * 0.99999)),
            Some(&Shape::Arc { o, r, start, turn, ref sector }) if sector.truthy() => Ok(slice(o, r.get(), start, turn)),
            _ => wrong(NOT_PIECES),
        }
    }

    /// Whether the pieces cover a shape exactly: none sticks out, no two overlap, nothing stays empty.
    pub(super) fn fills(&mut self, mut args: Args) -> Result<Value, Fault> {
        let whole = args.get(0);
        let pieces: Vec<&Value> =
            args.rest.iter().flat_map(|p| if let Value::List(l) = p { l.items.as_slice() } else { std::slice::from_ref(p) }).collect();
        if pieces.is_empty() {
            return wrong("fills(whole, piece, ...) needs pieces");
        }
        let mut flat = Vec::new();
        for piece in pieces {
            match self.shape_of(piece) {
                Some(Shape::Tiles { pieces, .. }) => flat.extend(pieces.iter().cloned()),
                _ => flat.push(self.outline(piece)?),
            }
        }
        let whole = self.outline(&whole)?;
        let room = area(&whole);
        for (i, a) in flat.iter().enumerate() {
            if area(a) - shared(a, &whole)? > room * 1e-4 {
                return wrong(format!("piece {} sticks out of the whole", i.saturating_add(1)));
            }
            for (j, b) in flat.iter().take(i).enumerate() {
                if shared(a, b)? > room * 1e-4 {
                    return wrong(format!("pieces {} and {} overlap", j.saturating_add(1), i.saturating_add(1)));
                }
            }
        }
        let covered = num::sum(flat.iter().map(|p| area(p)));
        if (covered - room).abs() > room * 1e-3 {
            return wrong(format!("the pieces cover {} of {}", num::general(covered, 4), num::general(room, 4)));
        }
        Ok(Value::Bool(true))
    }

    pub(super) fn round(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (x, digits) = (args.get(0), args.opt(1).unwrap_or(Value::Int(0)));
        let x = number(&x)?;
        let digits = integer(&digits)?.clamp(i64::MIN.into(), i64::MAX.into());
        let digits = i64::try_from(digits).unwrap_or_default();
        Ok(match x {
            super::shapes::Num::Int(x) => Value::Int(round_whole(x.into(), digits)),
            super::shapes::Num::Float(x) => Value::Float(
                num::round_to(x, digits).map_err(|_cause| Fault::Other("OverflowError", "rounded value too large to represent".into()))?,
            ),
        })
    }

    pub(super) fn sqrt(&mut self, mut args: Args) -> Result<Value, Fault> {
        let x = number(&args.get(0))?.get();
        if x < 0.0 {
            return Err(Fault::Other("ValueError", format!("expected a nonnegative input, got {}", num::float_str(x))));
        }
        float(x.sqrt())
    }

    pub(super) fn log2(&mut self, mut args: Args) -> Result<Value, Fault> {
        let x = number(&args.get(0))?.get();
        if x <= 0.0 {
            return Err(Fault::Other("ValueError", "expected a positive input".into()));
        }
        float(x.log2())
    }

    pub(super) fn ceil(&mut self, mut args: Args) -> Result<Value, Fault> {
        let x = number(&args.get(0))?.get();
        Ok(Value::Int(num::trunc((x - 1e-9).ceil()).unwrap_or_default()))
    }

    // ---------------------------------------------------------------- telling

    fn measures_of(&self, shape: usize) -> Vec<(&'static str, Value)> {
        let value = Value::Shape(shape);
        let one = std::slice::from_ref(&value);
        let shape = self.shape(shape);
        let mut found: Vec<(&'static str, Value)> = [
            ("length", self.length_of(one)),
            ("area", area_of(shape)),
            ("around", around_of(shape)),
            ("degrees", self.degrees_of(one)),
            ("radius", radius_of(shape)),
            ("height", height_of(shape)),
        ]
        .into_iter()
        .filter_map(|(what, measured)| Some((what, measured.ok()?)))
        .collect();
        match shape {
            Some(Shape::Tiles { .. } | Shape::Cells { .. }) => found.extend(count_of(shape).ok().map(|n| ("count", n))),
            Some(&Shape::CellMark { cells, first, last, .. }) => {
                found.push(("count", Value::Int(i128::from(last.saturating_sub(first)).saturating_add(1))));
                if first == last {
                    found.push(("place", Value::Int(first.into())));
                    let value = self.cell_of(&Value::Shape(cells), &Value::Int(first.into()));
                    found.extend(value.ok().map(|v| ("value", v)));
                }
            }
            _ => {}
        }
        found
    }

    /// Every measure of something, by what it is called.
    pub fn measures(&self, thing: &Value) -> Vec<(&'static str, Value)> {
        if let Value::Shape(id) = *thing { self.measures_of(id) } else { Vec::new() }
    }

    /// All that the board and the given values come to.
    pub fn numbers(&self) -> Vec<Value> {
        let mut out: Vec<Value> = Vec::new();
        let mut add = |v: Value| {
            if !out.iter().any(|o| o.same(&v)) {
                out.push(v);
            }
        };
        for (name, value) in &self.board.names {
            let x = match value {
                Value::Huge(digits) => digits.parse().ok(),
                other => other.as_float(),
            };
            if name != "pi"
                && let Some(x) = x
            {
                add(Value::Float(x));
            }
        }
        for id in self.board.parts.iter().filter_map(super::board::Part::shape) {
            self.measures_of(id).into_iter().for_each(|(_, v)| add(v));
            match self.shape(id) {
                Some(Shape::Polygon { corners, .. }) => edges(corners).for_each(|(a, b)| add(Value::Float(b.minus(a).abs()))),
                Some(&Shape::Line { a, b, endless: false }) => {
                    let long = b.minus(a).abs();
                    add(Value::Float(long * long)); // said on the way to a length
                }
                Some(&Shape::Tiles { across, up, .. }) => {
                    add(Value::Float(across as f64));
                    add(Value::Float(up as f64));
                }
                Some(Shape::Cells { texts }) => {
                    let numbers = texts.iter().filter(|t| is_number_text(t));
                    numbers.filter_map(|t| num::float_of(&t.replace(',', "")).ok()).for_each(|x| add(Value::Float(x)));
                }
                _ => {}
            }
        }
        out
    }

    /// What happens on the board in a step, in words, for a reader who cannot see it.
    pub fn told(&self, step: i64) -> Vec<String> {
        let board = &self.board;
        let mut rows: Vec<(When, String)> =
            board.scenes.iter().filter(|(n, at)| *n != 0 && at.0 == step).map(|&(_, at)| (at, "a new, empty board".to_owned())).collect();
        for p in &board.parts {
            let shape = p.shape().and_then(|id| self.shape(id));
            let measures = p.shape().map_or_else(Vec::new, |id| self.measures_of(id));
            let kind = shape.map_or("label", Shape::kind);
            let mut name = text::strip(&format!("{} {kind} {}", p.color, p.name)).to_owned();
            if let Some(&Shape::Corner { a, o, b }) = shape
                && angle(a, o, b).is_ok_and(|d| alike(d, 90.0))
            {
                name = format!("right angle {}", p.name);
            }
            if let Mark::Label { target, text } = &p.mark {
                name = format!("the words \"{text}\" at {}", self.called(*target));
            }
            let own = shape.map_or_else(String::new, |s| self.inscribed(s));
            let measured: Vec<_> = measures.iter().filter_map(|(k, v)| Some(format!("{k} {}", num::general(v.as_float()?, 4)))).collect();
            if p.first.0 == step {
                let mut row = name.clone();
                if !own.is_empty() {
                    row = format!("{row} \"{own}\"");
                }
                if !measured.is_empty() {
                    row = format!("{row} ({})", measured.join(", "));
                }
                rows.push((p.first, row));
            }
            rows.extend(p.moves.iter().filter(|(at, _)| at.0 == step).map(|&(at, _)| (at, format!("{name} moves to another place"))));
            if p.last.0 == step && !board.scenes.iter().any(|&(_, at)| at == p.last) {
                rows.push((p.last, format!("{name} goes away")));
            }
            for (at, frames) in p.runs.iter().filter(|(at, _)| at.0 == step && !p.name.is_empty()) {
                let places = |i: usize| frames.get(i).and_then(Option::as_ref).and_then(|s| extent(s).ok()).unwrap_or_default();
                if places(RUN as usize) == places(0) {
                    continue;
                }
                let frames: Vec<_> = frames.iter().map(|f| self.frame_measures(f.as_ref())).collect();
                for &(what, _) in &measures {
                    let seen: Vec<f64> = frames
                        .iter()
                        .map(|f| f.iter().find(|(k, _)| *k == what).and_then(|(_, v)| v.as_float()).unwrap_or(f64::NAN))
                        .collect();
                    let start = seen.first().copied().unwrap_or(f64::NAN);
                    let least = seen.iter().copied().fold(start, |m, x| if x < m { x } else { m });
                    let most = seen.iter().copied().fold(start, |m, x| if x > m { x } else { m });
                    let how = if most - least < 1e-6 * start.abs().max(1.0) {
                        format!("stays {}", num::general(start, 4))
                    } else {
                        format!("goes from {} to {}", num::general(least, 4), num::general(most, 4))
                    };
                    rows.push((*at, format!("while a point runs along the circle, {what} of {name} {how}")));
                }
            }
        }
        rows.sort_by_key(|r| r.0);
        rows.into_iter().map(|(_, row)| row).collect()
    }

    /// The measures of a shape as it was in a frame of a running point. Such a shape is one with coordinates.
    fn frame_measures(&self, shape: Option<&Shape>) -> Vec<(&'static str, Value)> {
        let Some(shape) = shape else { return Vec::new() };
        let mut alone = Self::new();
        alone.board.shapes.push(shape.clone());
        alone.measures_of(0)
    }

    /// What words call the thing they name.
    fn called(&self, target: Target) -> String {
        let own = self.part_of(&target.value()).and_then(|i| self.board.parts.get(i));
        if let Some(name) = own.map(|p| &p.name).filter(|n| !n.is_empty()) {
            return name.clone();
        }
        match target {
            Target::Point(p) => {
                let named = self.board.names.iter().find(|(_, v)| matches!(v, Value::Point(q) if *q == p));
                named.map_or_else(|| "complex".into(), |(n, _)| n.clone())
            }
            Target::Shape(id) => self.shape(id).map_or("", Shape::kind).into(),
        }
    }

    /// The words that stand in or on a shape.
    fn inscribed(&self, shape: &Shape) -> String {
        match *shape {
            Shape::Cells { ref texts } => texts.join(" "),
            Shape::Box { ref text } | Shape::Bar { ref text, .. } => text.clone(),
            Shape::Tiles { across, up, .. } => format!("{across} by {up}"),
            Shape::Arrow { a: End::Box(a), b: End::Box(b) } => {
                let text = |id| if let Some(Shape::Box { text }) = self.shape(id) { text.as_str() } else { "" };
                format!("{} -> {}", text(a), text(b))
            }
            Shape::CellMark { cells, first, last, out } => {
                let Some(Shape::Cells { texts }) = self.shape(cells) else { return String::new() };
                let from = usize::try_from(first.saturating_sub(1)).unwrap_or_default();
                let marked = texts.get(from..usize::try_from(last).unwrap_or_default()).unwrap_or_default();
                format!("{}: {}", if out { "ruled out" } else { "pointed at" }, marked.join(" "))
            }
            Shape::Line { .. }
            | Shape::Polygon { .. }
            | Shape::Circle { .. }
            | Shape::Arc { .. }
            | Shape::Corner { .. }
            | Shape::Dot { .. }
            | Shape::Arrow { .. } => String::new(),
        }
    }
}

/// `int(x)`
fn integer(x: &Value) -> Result<i128, Fault> {
    let unfit = |what: &'static str| Fault::Other(what, String::new());
    match x {
        Value::Bool(b) => Ok((*b).into()),
        Value::Int(i) => Ok(*i),
        Value::Huge(_) => Ok(i128::MAX),
        Value::Float(f) if f.is_nan() => Err(unfit("ValueError")),
        Value::Float(f) if f.is_infinite() => Err(unfit("OverflowError")),
        Value::Float(f) => Ok(num::trunc(*f).unwrap_or_default()),
        Value::Str(s) => num::int_of(s).map_err(|_cause| unfit("ValueError")),
        Value::None | Value::Point(_) | Value::List(_) | Value::Shape(_) => Err(unfit("TypeError")),
    }
}

fn whole_index(n: &Value) -> Result<i64, Fault> {
    Ok(super::make::whole(n)?.saturating_sub(1))
}

/// `round(x, digits)` of a whole number: to the even one of two that are as near.
fn round_whole(x: i128, digits: i64) -> i128 {
    let Some(places) = u32::try_from(digits.saturating_neg()).ok().filter(|&n| n > 0) else { return x };
    let Some(scale) = 10_i128.checked_pow(places) else { return 0 };
    let Some((below, rest)) = num::divmod(x, scale) else { return 0 };
    let up = rest > scale.saturating_sub(rest) || rest == scale.saturating_sub(rest) && below & 1 == 1;
    below.saturating_add(up.into()).saturating_mul(scale)
}
