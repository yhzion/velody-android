//! What the language draws: points worked out, lines and shapes, cells, boxes and bars.

use super::{
    Fault,
    board::{Figure, Look, Style, number, point},
    call::Args,
    shapes::{End, NEAR, Num, Pt, SHORT, Shape, alike, angle, area, centroid, cross, direction, dot, rect},
    value::Value,
    wrong,
};
use crate::py::num;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// `int(_number(x))`
pub(super) fn whole(value: &Value) -> Result<i64, Fault> {
    Ok(match number(value)? {
        Num::Int(i) => i,
        Num::Float(f) => num::trunc(f).ok().and_then(|i| i64::try_from(i).ok()).unwrap_or(i64::MAX),
    })
}

/// The corners of one of the equal pieces of an area with the sides `u` and `v` from `a`.
pub(super) fn piece(a: Pt, u: Pt, v: Pt, i: i64, j: i64) -> Vec<Pt> {
    [(0, 0), (1, 0), (1, 1), (0, 1)]
        .map(|(x, y)| a.plus(u.scale(i.saturating_add(x) as f64)).plus(v.scale(j.saturating_add(y) as f64)))
        .to_vec()
}

/// Where two endless lines meet.
fn crossing(a: (Pt, Pt), b: (Pt, Pt)) -> Result<Pt, Fault> {
    let (d, e) = (a.1.minus(a.0), b.1.minus(b.0));
    if cross(direction(d)?, direction(e)?).abs() < NEAR {
        return wrong("these lines are parallel, they do not meet");
    }
    let over = cross(d, e);
    if over == 0.0 {
        return Err(Fault::zero_division());
    }
    Ok(a.0.plus(d.scale(cross(b.0.minus(a.0), e)).over(over)))
}

fn foot_of(p: Pt, line: (Pt, Pt)) -> Result<Pt, Fault> {
    let d = direction(line.1.minus(line.0))?;
    Ok(line.0.plus(d.scale(dot(p.minus(line.0), d))))
}

fn circle_and_line(o: Pt, r: Num, line: (Pt, Pt)) -> Result<Vec<Pt>, Fault> {
    let (foot, d) = (foot_of(o, line)?, direction(line.1.minus(line.0))?);
    let off = foot.minus(o).abs();
    let half = r.squared() - off * off;
    if half < -NEAR {
        return wrong("the line passes the circle by");
    }
    let along = d.scale(if 0.0 > half { 0.0 } else { half }.sqrt());
    Ok(vec![foot.minus(along), foot.plus(along)])
}

fn two_circles((a, r): (Pt, Num), (b, s): (Pt, Num)) -> Result<Vec<Pt>, Fault> {
    let apart = b.minus(a).abs();
    let (near, far) = ((r.get() - s.get()).abs() - NEAR, r.get() + s.get() + NEAR);
    if !(near <= apart && apart <= far) || apart < NEAR {
        return wrong("these circles do not meet");
    }
    // Two whole radii are squared and taken apart exactly, as Python does with whole numbers.
    let squares = match (r, s) {
        (Num::Int(r), Num::Int(s)) => {
            let square = |r: i64| i128::from(r).saturating_mul(r.into());
            square(r).saturating_sub(square(s)) as f64
        }
        _ => r.squared() - s.squared(),
    };
    let along = (squares + apart * apart) / (2.0 * apart);
    let d = direction(b.minus(a))?;
    let left = r.squared() - along * along;
    let up = if 0.0 > left { 0.0 } else { left }.sqrt();
    Ok(vec![a.plus(d.times(Pt::new(along, up))), a.plus(d.times(Pt::new(along, -up)))])
}

impl Figure {
    /// `_line`: two points, or a segment or line.
    pub(super) fn line_of(&self, of: &[Value]) -> Result<(Pt, Pt, bool), Fault> {
        match of {
            [one] => {
                if let Some(&Shape::Line { a, b, endless }) = self.shape_of(one) {
                    return Ok((a, b, endless));
                }
            }
            [Value::Point(a), Value::Point(b)] => {
                direction(b.minus(*a))?;
                return Ok((*a, *b, false));
            }
            _ => {}
        }
        wrong("a line is needed: two points, or a segment or line")
    }

    fn ends(&self, of: &[Value]) -> Result<(Pt, Pt), Fault> {
        self.line_of(of).map(|(a, b, _)| (a, b))
    }

    // ---------------------------------------------------------------- points

    pub(super) fn point(&mut self, mut args: Args) -> Result<Value, Fault> {
        let x = number(&args.get(0))?.get();
        Ok(Value::Point(Pt::new(x, number(&args.get(1))?.get())))
    }

    pub(super) fn mid(&mut self, args: Args) -> Result<Value, Fault> {
        let (a, b) = self.ends(&args.rest)?;
        Ok(Value::Point(a.plus(b).over(2.0)))
    }

    pub(super) fn between(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (a, b) = (point(&args.get(0))?, point(&args.get(1))?);
        Ok(Value::Point(a.plus(b.minus(a).scale(number(&args.get(2))?.get()))))
    }

    pub(super) fn foot(&mut self, mut args: Args) -> Result<Value, Fault> {
        let line = self.ends(&args.rest)?;
        direction(line.1.minus(line.0))?;
        foot_of(point(&args.get(0))?, line).map(Value::Point)
    }

    pub(super) fn on_circle(&self, circle: &Value, degrees: &Value) -> Result<Value, Fault> {
        let Some(&Shape::Circle { o, r }) = self.shape_of(circle) else { return wrong("on(circle, degrees) needs a circle") };
        Ok(Value::Point(o.plus(rect(r.get(), number(degrees)?.get().to_radians()))))
    }

    pub(super) fn on(&mut self, mut args: Args) -> Result<Value, Fault> {
        self.on_circle(&args.get(0), &args.get(1))
    }

    pub(super) fn turn(&mut self, mut args: Args) -> Result<Value, Fault> {
        let around = point(&args.get(1))?;
        let p = point(&args.get(0))?;
        let by = rect(1.0, number(&args.get(2))?.get().to_radians());
        Ok(Value::Point(around.plus(p.minus(around).times(by))))
    }

    pub(super) fn shift(&mut self, mut args: Args) -> Result<Value, Fault> {
        let p = point(&args.get(0))?;
        let dx = number(&args.get(1))?.get();
        Ok(Value::Point(p.plus(Pt::new(dx, number(&args.get(2))?.get()))))
    }

    pub(super) fn mirror(&mut self, mut args: Args) -> Result<Value, Fault> {
        let p = args.get(0);
        let line = self.ends(&args.rest)?;
        direction(line.1.minus(line.0))?;
        let p = point(&p)?;
        Ok(Value::Point(foot_of(p, line)?.scale(2.0).minus(p)))
    }

    pub(super) fn center(&mut self, mut args: Args) -> Result<Value, Fault> {
        match self.shape_of(&args.get(0)) {
            Some(Shape::Polygon { corners, .. }) => Ok(Value::Point(centroid(corners))),
            Some(&(Shape::Circle { o, .. } | Shape::Arc { o, .. })) => Ok(Value::Point(o)),
            _ => wrong("center() needs a polygon or a circle"),
        }
    }

    /// Where two lines, or a line and a circle, or two circles meet.
    pub(super) fn meet(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (a, b) = (args.get(0), args.get(1));
        let found = match (self.shape_of(&a), self.shape_of(&b)) {
            (Some(&Shape::Line { a, b, .. }), Some(&Shape::Line { a: c, b: d, .. })) => vec![crossing((a, b), (c, d))?],
            (Some(&Shape::Circle { o, r }), Some(&Shape::Line { a, b, .. }))
            | (Some(&Shape::Line { a, b, .. }), Some(&Shape::Circle { o, r })) => circle_and_line(o, r, (a, b))?,
            (Some(&Shape::Circle { o, r }), Some(&Shape::Circle { o: p, r: s })) => two_circles((o, r), (p, s))?,
            _ => return wrong("meet() needs lines or circles"),
        };
        match args.opt(2) {
            None | Some(Value::None) => {}
            Some(near) => {
                let near = point(&near)?;
                let closer = |a: Pt, b: Pt| if b.minus(near).abs() < a.minus(near).abs() { b } else { a };
                return Ok(found.iter().copied().reduce(closer).map_or(Value::None, Value::Point));
            }
        }
        Ok(match found.as_slice() {
            &[one] => Value::Point(one),
            _ => Value::list(found.into_iter().map(Value::Point).collect()),
        })
    }

    /// Where the nth corner of a shape is now, from 1.
    pub(super) fn corner(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (shape, n) = (args.get(0), args.get(1));
        if let Some(Shape::Polygon { corners, .. }) = self.shape_of(&shape) {
            let n = match n {
                Value::Bool(b) => f64::from(u8::from(b)),
                Value::Int(i) => i as f64,
                Value::Float(f) => f,
                Value::Huge(_) => f64::INFINITY,
                Value::None | Value::Str(_) | Value::Point(_) | Value::List(_) | Value::Shape(_) => return Err(Fault::not_fitting()),
            };
            if 1.0 <= n && n <= corners.len() as f64 {
                let at = num::trunc(n).ok().and_then(|n| usize::try_from(n).ok());
                if let Some(&p) = at.and_then(|n| corners.get(n.checked_sub(1)?)) {
                    return Ok(Value::Point(p));
                }
            }
        }
        wrong("there is no such corner")
    }

    // ---------------------------------------------------------------- what is drawn

    pub(super) fn dot(&mut self, mut args: Args) -> Result<Value, Fault> {
        let p = args.get(0);
        let text = args.text(1);
        self.put(Shape::Dot { p: point(&p)? }, Style::white(), args.look)?;
        if text.truthy() {
            self.name_it(&p, &text, Value::None)?;
        }
        Ok(p)
    }

    fn segment_or_line(&mut self, mut args: Args, endless: bool) -> Result<Value, Fault> {
        let (a, b) = self.ends(&[args.get(0), args.get(1)])?;
        let text = args.text(2);
        self.drawn(Shape::Line { a, b, endless }, &text, Style::white(), args.look)
    }

    pub(super) fn segment(&mut self, args: Args) -> Result<Value, Fault> {
        self.segment_or_line(args, false)
    }

    pub(super) fn line(&mut self, args: Args) -> Result<Value, Fault> {
        self.segment_or_line(args, true)
    }

    /// The line through a point along another one, turned by `by`.
    fn through(&mut self, mut args: Args, by: Option<Pt>) -> Result<Value, Fault> {
        let (from, to) = self.ends(&args.rest)?;
        let p = point(&args.get(0))?;
        let mut along = direction(to.minus(from))?.scale(SHORT);
        if let Some(by) = by {
            along = along.times(by);
        }
        self.put(Shape::Line { a: p, b: p.plus(along), endless: true }, Style::white(), args.look).map(Value::Shape)
    }

    pub(super) fn parallel(&mut self, args: Args) -> Result<Value, Fault> {
        self.through(args, None)
    }

    pub(super) fn perpendicular(&mut self, args: Args) -> Result<Value, Fault> {
        self.through(args, Some(Pt::new(0.0, 1.0)))
    }

    pub(super) fn polygon(&mut self, mut args: Args) -> Result<Value, Fault> {
        let text = args.text(0);
        let corners = match args.rest.as_slice() {
            [Value::List(l)] => l.items.as_slice(),
            all => all,
        };
        let points = if corners.len() < 3 { Vec::new() } else { corners.iter().map(point).collect::<Result<Vec<_>, _>>()? };
        if points.is_empty() || area(&points) < NEAR {
            return wrong("these corners make no area");
        }
        self.drawn(Shape::Polygon { corners: points, unfolds: false }, &text, Style::white(), args.look)
    }

    /// A regular polygon on the side from a to b, on the far side of `away`.
    fn on_side(&mut self, a: Value, b: Value, sides: &Value, away: Option<Value>, text: &Value, look: Look) -> Result<Value, Fault> {
        let n = whole(sides)?;
        if !(3..=24).contains(&n) {
            return wrong("3 to 24 sides");
        }
        let (_, to) = self.ends(&[a.clone(), b])?;
        let from = point(&a)?;
        let side = to.minus(from);
        let way = match away {
            None | Some(Value::None) => 1,
            Some(away) if cross(side, point(&away)?.minus(from)) < 0.0 => 1,
            Some(_) => -1,
        };
        let mut corners = vec![from, to];
        let mut at = to;
        for k in 1..n.saturating_sub(1) {
            at = at.plus(side.times(rect(1.0, k.saturating_mul(way) as f64 * TAU / n as f64)));
            corners.push(at);
        }
        self.drawn(Shape::Polygon { corners, unfolds: true }, text, Style::of("white", true), look)
    }

    pub(super) fn square(&mut self, mut args: Args) -> Result<Value, Fault> {
        if args.look.iter().any(|(k, _)| k == "n") {
            return Err(Fault::not_fitting());
        }
        let (a, b, away, text) = (args.get(0), args.get(1), args.opt(2), args.text(3));
        self.on_side(a, b, &Value::Int(4), away, &text, args.look)
    }

    pub(super) fn regular(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (a, b, n, away, text) = (args.get(0), args.get(1), args.get(2), args.opt(3), args.text(4));
        self.on_side(a, b, &n, away, &text, args.look)
    }

    /// By its radius, or by a point it goes through.
    pub(super) fn circle(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (o, r, text) = (args.get(0), args.get(1), args.text(2));
        let r = match r {
            Value::Point(p) => Num::Float(p.minus(point(&o)?).abs()),
            other => number(&other)?,
        };
        if r.get() < NEAR {
            return wrong("a circle needs a radius");
        }
        self.drawn(Shape::Circle { o: point(&o)?, r }, &text, Style::white(), args.look)
    }

    pub(super) fn circumcircle(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (a, b) = (point(&args.get(0))?, point(&args.get(1))?);
        let c = point(&args.get(2))?;
        // Where the middle perpendiculars of two sides meet.
        let bisector = |from: Pt, to: Pt| {
            let middle = from.plus(to).over(2.0);
            (middle, middle.plus(to.minus(from).times(Pt::new(0.0, 1.0))))
        };
        let o = crossing(bisector(a, b), bisector(b, c))?;
        self.put(Shape::Circle { o, r: Num::Float(a.minus(o).abs()) }, Style::white(), args.look).map(Value::Shape)
    }

    /// Around o, counterclockwise from a to the direction of b.
    fn around_o(&self, o: &Value, a: &Value, b: &Value, sector: Value) -> Result<Shape, Fault> {
        let from = point(a)?;
        let o = point(o)?;
        let start = direction(from.minus(o))?.phase();
        let turn = num::float_divmod(direction(point(b)?.minus(o))?.phase() - start, TAU).1;
        let turn = if turn == 0.0 { TAU } else { turn };
        Ok(Shape::Arc { o, r: Num::Float(from.minus(o).abs()), start, turn, sector })
    }

    pub(super) fn arc(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (o, a, b, text) = (args.get(0), args.get(1), args.get(2), args.text(3));
        let arc = self.around_o(&o, &a, &b, args.opt(4).unwrap_or(Value::Bool(false)))?;
        self.drawn(arc, &text, Style::white(), args.look)
    }

    pub(super) fn sector(&mut self, mut args: Args) -> Result<Value, Fault> {
        if args.look.iter().any(|(k, _)| k == "sector") {
            return Err(Fault::not_fitting());
        }
        let (o, a, b, text) = (args.get(0), args.get(1), args.get(2), args.text(3));
        let arc = self.around_o(&o, &a, &b, Value::Bool(true))?;
        self.drawn(arc, &text, Style::of("white", true), args.look)
    }

    /// The half of a circle that faces a point, filled: the lit side of a ball.
    pub(super) fn half(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (circle, towards) = (args.get(0), args.get(1));
        let Some(&Shape::Circle { o, r }) = self.shape_of(&circle) else { return wrong("half(circle, towards=point) needs a circle") };
        let facing = direction(point(&towards)?.minus(o))?.phase();
        let half = Shape::Arc { o, r, start: facing - FRAC_PI_2, turn: PI, sector: Value::Bool(true) };
        self.put(half, Style::of("white", true), args.look).map(Value::Shape)
    }

    fn corner_at(a: &Value, o: &Value, b: &Value) -> Result<(Shape, f64), Fault> {
        let (a, o, b) = (point(a)?, point(o)?, point(b)?);
        Ok((Shape::Corner { a, o, b }, angle(a, o, b)?))
    }

    pub(super) fn angle_mark(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (corner, _) = Self::corner_at(&args.get(0), &args.get(1), &args.get(2))?;
        let text = args.text(3);
        self.drawn(corner, &text, Style::white(), args.look)
    }

    pub(super) fn right(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (corner, degrees) = Self::corner_at(&args.get(0), &args.get(1), &args.get(2))?;
        if !alike(degrees, 90.0) {
            return wrong(format!("this angle is {} degrees, no right angle", num::fixed(degrees, 1)));
        }
        self.put(corner, Style::white(), args.look).map(Value::Shape)
    }

    /// Cuts a shape of four corners into equal pieces: so many along its first side, so many along the next.
    pub(super) fn tiles(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (shape, across, up) = (args.get(0), args.get(1), args.opt(2));
        let up = up.filter(|v| !matches!(v, Value::None)).unwrap_or_else(|| across.clone());
        let (across, up) = (whole(&across)?, whole(&up)?);
        let four = match self.shape_of(&shape) {
            Some(Shape::Polygon { corners, .. }) if (1..=12).contains(&across) && (1..=12).contains(&up) => {
                <[Pt; 4]>::try_from(corners.as_slice()).ok()
            }
            _ => None,
        };
        let Some([a, b, c, d]) = four else {
            return wrong("tiles(shape, across, up) needs a shape of four corners and at most 12 by 12 pieces");
        };
        if a.plus(c).minus(b).minus(d).abs() > NEAR * c.minus(a).abs().max(1.0) {
            return wrong("only a square, rectangle or parallelogram can be cut into equal tiles");
        }
        let (u, v) = (b.minus(a).over(across as f64), d.minus(a).over(up as f64));
        let pieces = (0..up).flat_map(|j| (0..across).map(move |i| piece(a, u, v, i, j))).collect();
        let part = self.here(&shape)?;
        let color = self.board.parts.get(part).map_or("white", |p| p.color);
        self.put(Shape::Tiles { pieces, across, up }, Style::of(color, true), args.look).map(Value::Shape)
    }

    /// Values side by side.
    pub(super) fn cells(&mut self, args: Args) -> Result<Value, Fault> {
        let texts = match args.rest.as_slice() {
            [Value::List(l)] => l.items.as_slice(),
            all => all,
        };
        if !(1..=16).contains(&texts.len()) {
            return wrong("1 to 16 cells");
        }
        let texts = texts.iter().map(|t| self.plain(t)).collect();
        self.put(Shape::Cells { texts }, Style::white(), args.look).map(Value::Shape)
    }

    fn marked(&mut self, cells: &Value, first: &Value, last: Option<Value>, out: bool, text: &Value, look: Look) -> Result<Value, Fault> {
        let first = whole(first)?;
        let last = match last {
            None | Some(Value::None) => first,
            Some(last) => whole(&last)?,
        };
        let count = match self.shape_of(cells) {
            Some(Shape::Cells { texts }) => i64::try_from(texts.len()).unwrap_or_default(),
            _ => 0,
        };
        let &Value::Shape(cells) = cells else { return wrong("there are no such cells; the first one is 1") };
        if !(1 <= first && first <= last && last <= count) {
            return wrong("there are no such cells; the first one is 1");
        }
        let style = Style::of(if out { "gray" } else { "yellow" }, false);
        self.drawn(Shape::CellMark { cells, first, last, out }, text, style, look)
    }

    pub(super) fn mark(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (cells, first, mut last, mut text) = (args.get(0), args.get(1), args.opt(2), args.text(3));
        if matches!(last, Some(Value::Str(_))) {
            text = last.take().unwrap_or(Value::None);
        }
        self.marked(&cells, &first, last, false, &text, args.look)
    }

    pub(super) fn cross_out(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (cells, first, last) = (args.get(0), args.get(1), args.opt(2));
        self.marked(&cells, &first, last, true, &Value::text(""), args.look)
    }

    pub(super) fn boxed(&mut self, mut args: Args) -> Result<Value, Fault> {
        let text = self.plain(&args.get(0));
        self.put(Shape::Box { text }, Style::white(), args.look).map(Value::Shape)
    }

    /// Between two points, or between two boxes.
    pub(super) fn arrow(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (a, b, text) = (args.get(0), args.get(1), args.text(2));
        let is_box = |v: &Value| matches!(self.shape_of(v), Some(Shape::Box { .. }));
        // Python refuses `a is b`; the small constants it keeps once are the same thing too.
        let same = match (&a, &b) {
            (Value::Shape(a), Value::Shape(b)) => a == b,
            (Value::Int(x), Value::Int(y)) => x == y && (-5..=256).contains(x),
            (Value::Bool(x), Value::Bool(y)) => x == y,
            (Value::None, Value::None) => true,
            _ => args.twins,
        };
        if is_box(&a) != is_box(&b) || same {
            return wrong("an arrow goes from point to point or from box to box");
        }
        let boxes = is_box(&a);
        if !boxes {
            self.line_of(&[a.clone(), b.clone()])?;
        }
        let end = |v: &Value| match *v {
            Value::Shape(id) if boxes => Ok(End::Box(id)),
            _ => point(v).map(End::Point),
        };
        let arrow = Shape::Arrow { a: end(&a)?, b: end(&b)? };
        self.drawn(arrow, &text, Style::white(), args.look)
    }

    /// One of several bars side by side, as high as its value.
    pub(super) fn bar(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (words, value, shown) = (args.get(0), args.get(1), args.text(2));
        let value = number(&value)?;
        if value.get() < 0.0 {
            return wrong("a bar cannot be less than nothing");
        }
        let shown = if shown.truthy() {
            shown
        } else {
            let rounded = num::round_to(value.get(), 1).unwrap_or_else(|_cause| value.get());
            Value::text(num::comma_general(rounded, 10))
        };
        let text = self.plain(&words);
        self.drawn(Shape::Bar { text, value }, &shown, Style::of("blue", true), args.look)
    }

    pub(super) fn label(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (target, text, color) = (args.get(0), args.get(1), args.opt(2).unwrap_or(Value::None));
        self.name_it(&target, &text, color)?;
        Ok(Value::None)
    }
}
