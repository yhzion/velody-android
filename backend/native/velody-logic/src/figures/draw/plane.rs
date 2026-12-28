//! Everything that has coordinates, as large as its room and its words let it be.

use super::{
    super::{
        Fault,
        board::{Figure, Mark, Part, Target},
        place::{Paper, act, around, beside, own, width_of, within},
        shapes::{Pt, Rect, Shape, alike, angle, area, bounds, centroid, direction, dot, extent, inside, rect, round2, way},
        value::Value,
    },
    FAINT, filled, head, label_of, least, most, path, round_arc, stroked,
};
use crate::py::num;
use std::{collections::BTreeMap, f64::consts::TAU};

fn unfit(what: &str) -> Fault {
    Fault::Other("AttributeError", what.into())
}

/// Where the points of the language stand on the paper (y down).
#[derive(Clone, Copy)]
struct Scale {
    middle: Pt,
    there: Pt,
    scale: f64,
    room: Rect,
}

impl Scale {
    fn at(&self, p: Pt) -> Pt {
        let scaled = p.minus(self.middle).scale(self.scale);
        Pt::new(self.there.x + scaled.x, self.there.y + -scaled.y)
    }

    /// A shape as the points of its line on the paper. `nth` moves a second mark of an angle outwards.
    fn outline(&self, shape: &Shape, nth: usize, right: bool) -> Result<Vec<Pt>, Fault> {
        let at = |p| self.at(p);
        let room = self.room;
        Ok(match *shape {
            Shape::Dot { p } => vec![at(p)],
            Shape::Corner { a, o, b } => {
                let middle = at(o);
                let (u, v) = (direction(at(a).minus(middle))?, direction(at(b).minus(middle))?);
                let reach = least(at(a).minus(middle).abs(), at(b).minus(middle).abs());
                let r = least(most(0.2 * reach, 16.0), 34.0) + 9.0 * nth as f64;
                if right {
                    [u, u.plus(v), v].map(|d| middle.plus(d.scale(r).scale(0.75))).to_vec()
                } else {
                    let turn = b.minus(o).quot(a.minus(o))?.phase();
                    round_arc(middle, r, a.minus(o).phase(), turn)
                }
            }
            // an endless line goes as far as the paper does
            Shape::Line { a, b, endless: true } => {
                let from = at(a);
                let d = direction(at(b).minus(from))?;
                let far = [(from.x, d.x, [room.0, room.2]), (from.y, d.y, [room.1, room.3])]
                    .into_iter()
                    .filter(|(_, step, _)| step.abs() > 1e-9)
                    .flat_map(|(v, step, edges)| edges.map(|edge| (edge - v) / step));
                let inside: Vec<f64> = far
                    .filter(|&t| {
                        let p = from.plus(d.scale(t));
                        room.0 - 1.0 <= p.x && p.x <= room.2 + 1.0 && room.1 - 1.0 <= p.y && p.y <= room.3 + 1.0
                    })
                    .collect();
                let (Some(near), Some(far)) = (inside.iter().copied().reduce(least), inside.iter().copied().reduce(most)) else {
                    return Err(Fault::Other("ValueError", "min() iterable argument is empty".into()));
                };
                vec![from.plus(d.scale(near)), from.plus(d.scale(far))]
            }
            Shape::Line { a, b, .. } | Shape::Arrow { a: super::End::Point(a), b: super::End::Point(b) } => vec![at(a), at(b)],
            Shape::Polygon { ref corners, .. } => corners.iter().chain(corners.first()).map(|&p| at(p)).collect(),
            Shape::Circle { o, r } => round_arc(at(o), r.get() * self.scale, 0.0, TAU),
            Shape::Arc { o, r, start, turn, ref sector } => {
                let points = round_arc(at(o), r.get() * self.scale, start, turn);
                if sector.truthy() { std::iter::once(at(o)).chain(points).chain([at(o)]).collect() } else { points }
            }
            Shape::Tiles { .. }
            | Shape::Cells { .. }
            | Shape::CellMark { .. }
            | Shape::Box { .. }
            | Shape::Arrow { .. }
            | Shape::Bar { .. } => return Err(unfit("o")),
        })
    }
}

/// The shapes a part has been: as it came, then each time it was moved, and until when.
fn stages(part: &Part) -> impl Iterator<Item = (&Shape, (i64, i64))> {
    let until = part.moves.iter().map(|(when, _)| *when).chain([part.last]);
    part.drawn.iter().chain(part.moves.iter().map(|(_, shape)| shape)).zip(until)
}

/// What the shape of a part was when a label came to it.
fn named_as(part: &Part, when: (i64, i64)) -> Option<&Shape> {
    part.moves.iter().rev().find(|(moved, _)| *moved < when).map(|(_, shape)| shape).or(part.drawn.as_ref())
}

struct Plane<'a, 'p> {
    paper: Paper<'a>,
    scale: Scale,
    places: BTreeMap<usize, Vec<Pt>>, // where the outline of a thing is when it comes
    marks: Vec<(Pt, usize)>,          // how many angles are marked at a point
    parts: &'p [&'a Part],
    labels: &'p [&'a Part],
}

impl<'a> Plane<'a, '_> {
    fn move_by(&mut self, part: &Part, when: (i64, i64), [x, y, degrees]: [f64; 3]) {
        let by = Value::list([x, y, degrees].map(Value::Float).to_vec());
        let id = Value::text(self.paper.figure.id_of(part));
        self.paper.acts.push((when, act("move", [id, by])));
    }

    /// Tiles come as one picture; each travels on its own.
    fn tiles(&mut self, part: &'a Part, pieces: &[Vec<Pt>]) -> Result<(), Fault> {
        let at = self.scale;
        let on_paper = |pieces: &[Vec<Pt>]| pieces.iter().map(|p| p.iter().map(|&p| at.at(p)).collect()).collect::<Vec<Vec<Pt>>>();
        let pieces = on_paper(pieces);
        let mut inner = String::new();
        for piece in &pieces {
            let middle = centroid(piece);
            let shrunk: Vec<Pt> = piece.iter().map(|&p| middle.plus(p.minus(middle).scale(0.94))).collect();
            inner += &filled(part.color, &path(&shrunk, 2), 0.45)?;
        }
        let mut before = vec![0.0; pieces.len()];
        let mut seen = part.first;
        for (stage, (shape, until)) in stages(part).enumerate() {
            let Shape::Tiles { pieces: now, .. } = shape else { return Err(unfit("corners")) };
            let now = on_paper(now);
            for piece in &now {
                let mut closed = piece.clone();
                closed.extend(piece.first());
                self.paper.stroke(&closed, seen, until);
            }
            if stage > 0 {
                let mut ways = Vec::new();
                for ((from, to), before) in pieces.iter().zip(&now).zip(&mut before) {
                    let (by, degrees) = way(from, to, *before)?;
                    *before = degrees;
                    ways.push(Value::list(by.map(Value::Float).to_vec()));
                }
                let id = Value::text(self.paper.figure.id_of(part));
                self.paper.acts.push((seen, act("fly", [id, Value::list(ways)])));
            }
            seen = until;
        }
        self.paper.add(part, &inner, "tiles");
        Ok(())
    }

    fn stroked_part(&mut self, part: &'a Part, id: usize, drawn: &'a Shape) -> Result<(), Fault> {
        let (mut nth, mut right) = (0, false);
        if let Shape::Corner { a, o, b } = *drawn {
            match self.marks.iter_mut().find(|(p, _)| *p == o) {
                Some((_, count)) => {
                    *count = count.saturating_add(1);
                    nth = *count;
                }
                None => self.marks.push((o, 0)),
            }
            right = alike(angle(a, o, b)?, 90.0);
        }
        let points = self.scale.outline(drawn, nth, right)?;
        self.places.insert(id, points.clone());
        let (inner, how) = if matches!(drawn, Shape::Dot { .. }) {
            let p = points.first().copied().unwrap_or_default();
            self.paper.taken.push(((p.x - 7.0, p.y - 7.0, p.x + 7.0, p.y + 7.0), part.first, part.last));
            let dot = format!("<circle cx=\"{:.2}\" cy=\"{:.2}\" r=\"5.5\" fill=\"{}\"/>", p.x, p.y, super::css(part.color)?);
            (dot, "pop".to_owned())
        } else {
            let mut inner = stroked(&points, part, matches!(drawn, Shape::Corner { .. }));
            if part.fill {
                inner = filled(part.color, &path(&points, 2), FAINT)? + &inner;
            }
            let mut how = "draw".to_owned();
            match (drawn, points.as_slice()) {
                (Shape::Arrow { .. }, &[from, to]) => {
                    let head = head(from, to, 15.0)?;
                    self.paper.stroke(&head, part.first, part.last);
                    inner += &stroked(&head, part, false);
                }
                // its far corners rise out of its first side
                (Shape::Polygon { unfolds: true, .. }, &[a, b, ..]) => {
                    let d = direction(b.minus(a))?;
                    let flat: Vec<Pt> = points.iter().map(|&p| a.plus(d.scale(dot(p.minus(a), d)))).collect();
                    how = format!("unfold {}", path(&flat, 2));
                }
                _ => {}
            }
            (inner, how)
        };
        let mut before = 0.0;
        let mut seen = part.first;
        for (stage, (shape, until)) in stages(part).enumerate() {
            let now = self.scale.outline(shape, nth, right)?;
            if now.len() > 1 {
                self.paper.stroke(&now, seen, until);
            }
            if stage > 0 {
                let (by, degrees) = way(&points, &now, before)?;
                before = degrees;
                self.move_by(part, seen, by);
            }
            seen = until;
        }
        self.follow_runs(part, id, drawn, nth, right)?;
        self.paper.add(part, &inner, &how);
        Ok(())
    }

    fn follow_runs(&mut self, part: &Part, id: usize, drawn: &Shape, nth: usize, right: bool) -> Result<(), Fault> {
        for (when, frames) in &part.runs {
            let frames = frames.iter().map(Option::as_ref).collect::<Option<Vec<_>>>().ok_or_else(|| unfit("o"))?;
            let paths = frames.iter().map(|f| Ok(path(&self.scale.outline(f, nth, right)?, 1))).collect::<Result<Vec<_>, Fault>>()?;
            if paths.iter().all(|p| Some(p) == paths.first()) {
                continue;
            }
            // A square mark cannot follow an angle that does not stay right.
            if right {
                let mut stays = true;
                for frame in &frames {
                    let Shape::Corner { a, o, b } = **frame else { return Err(unfit("a")) };
                    if !alike(angle(a, o, b)?, 90.0) {
                        stays = false;
                        break;
                    }
                }
                if !stays {
                    continue;
                }
            }
            let name = Value::text(self.paper.figure.id_of(part));
            self.paper.acts.push((*when, act("run", [name, Value::list(paths.into_iter().map(Value::text).collect())])));
            if !matches!(drawn, Shape::Dot { .. } | Shape::Corner { .. }) {
                continue;
            }
            let held = frames
                .iter()
                .map(|f| match **f {
                    Shape::Dot { p } => Ok(self.scale.at(p)),
                    Shape::Corner { o, .. } => Ok(self.scale.at(o)),
                    _ => Err(unfit("o")),
                })
                .collect::<Result<Vec<_>, _>>()?;
            let start = held.first().copied().unwrap_or_default();
            let one = |x: f64| Value::Float(num::round_to(x, 1).unwrap_or(x));
            let ride: Vec<Value> = held.iter().map(|p| p.minus(start)).map(|v| Value::list(vec![one(v.x), one(v.y)])).collect();
            for label in self.labels {
                let Mark::Label { target, .. } = &label.mark else { continue };
                let named = *target == Target::Shape(id) || matches!((drawn, target), (Shape::Dot { p }, Target::Point(q)) if p == q);
                if label.first < *when && *when < label.last && named {
                    let name = Value::text(self.paper.figure.id_of(label));
                    self.paper.acts.push((*when, act("ride", [name, Value::list(ride.clone())])));
                }
            }
        }
        Ok(())
    }

    /// The smaller areas that lie there while a name is there: what is written on one of them names that one.
    fn others(&self, label: &Part, named: usize, points: &[Pt]) -> Result<Vec<Vec<Pt>>, Fault> {
        let own = area(points.split_last().map_or(points, |(_, rest)| rest));
        let mut found = Vec::new();
        for part in self.parts {
            let shape = part.shape().and_then(|id| self.paper.figure.shape(id));
            if !part.fill || part.shape() == Some(named) || !matches!(shape, Some(Shape::Polygon { .. } | Shape::Circle { .. })) {
                continue;
            }
            let since = std::iter::once(part.first).chain(part.moves.iter().map(|(when, _)| *when));
            for ((stage, until), since) in stages(part).zip(since) {
                if since < label.last && label.first < until {
                    let mut outline = self.scale.outline(stage, 0, false)?;
                    outline.pop();
                    if area(&outline) < 0.98 * own {
                        found.push(outline);
                    }
                }
            }
        }
        Ok(found)
    }

    /// Writes a label that names a point: away from the lines that meet there.
    fn at_point(&mut self, label: &'a Part, text: &str, p: Pt) -> Result<Option<Pt>, Fault> {
        let p = self.scale.at(p);
        let strokes = &self.paper.strokes;
        let lines: Vec<Pt> = strokes
            .iter()
            .filter(|(a, ..)| a.minus(p).abs() < 1.0)
            .map(|&(a, b, ..)| b.minus(a))
            .chain(strokes.iter().filter(|(_, b, ..)| b.minus(p).abs() < 1.0).map(|&(a, b, ..)| a.minus(b)))
            .collect();
        let up = Pt::new(-0.0, -1.0); // `-1j`
        let away = if lines.is_empty() {
            up
        } else {
            let directions = lines.iter().filter(|d| d.abs() > 1e-6).map(|&d| direction(d)).collect::<Result<Vec<_>, _>>()?;
            let sum = Pt::new(num::sum(directions.iter().map(|d| d.x)), num::sum(directions.iter().map(|d| d.y)));
            if directions.is_empty() { Pt::default() } else { sum.negated() }
        };
        let first = if away.abs() > 0.05 { away.over(away.abs()) } else { up };
        self.paper.write(label, text, |w, h| Ok(around(p, w, h, &[10.0, 15.0, 22.0, 32.0], first)), "")
    }

    /// Writes a label that names a shape, where that kind of shape has its names.
    fn at_shape(&mut self, label: &'a Part, text: &str, id: usize) -> Result<Option<Pt>, Fault> {
        let mut points = self.places.get(&id).cloned().ok_or_else(|| Fault::Other("KeyError", "no outline".into()))?;
        let part = self.parts.iter().find(|p| p.shape() == Some(id)).ok_or_else(|| Fault::Other("KeyError", "no part".into()))?;
        if !part.moves.is_empty()
            && let Some(then) = named_as(part, label.first)
        {
            points = self.scale.outline(then, 0, false)?; // where it is when it gets its name
        }
        let shape = self.paper.figure.shape(id).ok_or_else(|| unfit("shape"))?;
        let at = self.scale;
        let point = |i: usize| points.get(i).copied().ok_or_else(|| Fault::Other("IndexError", "list index out of range".into()));
        let name = part.name.as_str();
        match *shape {
            Shape::Dot { .. } => {
                let p = point(0)?;
                let spots = |w, h| Ok(around(p, w, h, &[10.0, 15.0, 22.0, 32.0], Pt::new(-0.0, -1.0)));
                self.paper.write(label, text, spots, name)
            }
            Shape::Corner { a, o, b } => {
                let middle = at.at(o);
                let half = if angle(a, o, b)? < 179.0 {
                    direction(direction(at.at(a).minus(middle))?.plus(direction(at.at(b).minus(middle))?))?
                } else {
                    Pt::new(-0.0, -1.0)
                };
                let r = point(points.len().checked_div(2).unwrap_or_default())?.minus(middle).abs();
                let spots = |w: f64, h: f64| {
                    let sides = [0.0, 0.25, -0.25, 0.5, -0.5].map(|side| half.times(rect(1.0, side)));
                    Ok((3..93)
                        .step_by(6)
                        .flat_map(|reach| {
                            sides.map(|d| middle.plus(d.scale(r + 5.0 + f64::from(reach) + d.x.abs() * w / 2.0 + d.y.abs() * h / 2.0)))
                        })
                        .collect())
                };
                self.paper.write(label, text, spots, name)
            }
            Shape::Line { .. } | Shape::Arrow { .. } => {
                let (a, b) = (point(0)?, point(1)?);
                self.paper.write(label, text, |w, h| beside(a, b, w, h), name)
            }
            Shape::Arc { ref sector, .. } if !sector.truthy() => {
                let spans = [(point(30)?, point(31)?), (point(15)?, point(16)?), (point(45)?, point(46)?)];
                let spots = |w, h| {
                    let beside_each = spans.iter().map(|&(a, b)| beside(a, b, w, h)).collect::<Result<Vec<_>, _>>()?;
                    Ok(beside_each.concat())
                };
                self.paper.write(label, text, spots, name)
            }
            // inside it, or beyond its arc
            Shape::Arc { turn, .. } => {
                let o = point(0)?;
                let d = if turn < TAU - 0.01 { direction(point(31)?.minus(o))? } else { Pt::new(-0.0, -1.0) };
                let r = point(31)?.minus(o).abs();
                let spots = |w: f64, h: f64| {
                    let body = within(points.split_last().map_or(&[][..], |(_, rest)| rest), w, h)?;
                    let beyond = [8.0, 14.0, 22.0, 32.0, 46.0].into_iter().flat_map(|reach| {
                        [0.0, 0.2, -0.2, 0.4, -0.4]
                            .map(|side| o.plus(d.times(rect(1.0, side)).scale(r + reach + d.x.abs() * w / 2.0 + d.y.abs() * h / 2.0)))
                    });
                    let first = body.iter().copied().filter(|&p| inside(p, &points));
                    Ok(first.chain(beyond).chain(body.iter().copied()).collect())
                };
                self.paper.write(label, text, spots, name)
            }
            Shape::Polygon { .. }
            | Shape::Circle { .. }
            | Shape::Tiles { .. }
            | Shape::Cells { .. }
            | Shape::CellMark { .. }
            | Shape::Box { .. }
            | Shape::Bar { .. } => {
                let others = self.others(label, id, &points)?;
                let spots = |w, h| {
                    let body = within(points.split_last().map_or(&[][..], |(_, rest)| rest), w, h)?;
                    Ok(own(body, &others))
                };
                self.paper.write(label, text, spots, name)
            }
        }
    }

    /// A name goes along when its thing is moved.
    fn follow(&mut self, label: &Part, text: &str, id: usize, written: Pt) -> Result<(), Fault> {
        let Some(&part) = self.parts.iter().find(|p| p.shape() == Some(id)) else { return Ok(()) };
        let Some(then) = named_as(part, label.first).filter(|_| !part.moves.is_empty()) else { return Ok(()) };
        let scale = self.scale;
        let centre = |shape: &Shape| {
            let (x0, y0, x1, y1) = bounds(&scale.outline(shape, 0, false)?)?;
            Ok::<_, Fault>(Pt::new(x0 + x1, y0 + y1).over(2.0))
        };
        let start = centre(then)?;
        let (w, h) = (width_of(text, self.paper.size), self.paper.size * 1.12);
        for (when, stage) in &part.moves {
            if label.first < *when && *when < label.last {
                let gone = centre(stage)?.minus(start);
                let now = written.plus(gone);
                let room = (now.x - w / 2.0, now.y - h / 2.0, now.x + w / 2.0, now.y + h / 2.0);
                self.paper.taken.push((room, *when, label.last));
                let by = Value::list(vec![Value::Float(round2(gone.x)), Value::Float(round2(gone.y)), Value::Int(0)]);
                let name = Value::text(self.paper.figure.id_of(label));
                self.paper.acts.push((*when, act("move", [name, by])));
            }
        }
        Ok(())
    }
}

pub fn plane<'a>(
    figure: &'a Figure,
    parts: &[&'a Part],
    labels: &[&'a Part],
    room: Rect,
    size: f64,
    shrink: f64,
) -> Result<Paper<'a>, Fault> {
    let mut all = Vec::new();
    for part in parts {
        for (shape, _) in stages(part) {
            all.extend(extent(shape)?);
        }
    }
    all.extend(labels.iter().filter_map(|l| if let Some((Target::Point(p), _)) = label_of(l) { Some(p) } else { None }));
    let (x0, y0, x1, y1) = bounds(&all)?;
    let (w, h) = (room.2 - room.0, room.3 - room.1);
    let scale = Scale {
        middle: Pt::new(f64::midpoint(x0, x1), f64::midpoint(y0, y1)),
        there: Pt::new(f64::midpoint(room.0, room.2), f64::midpoint(room.1, room.3)),
        scale: least((w - 8.0) / most(x1 - x0, 1e-9), (h - 8.0) / most(y1 - y0, 1e-9)) * shrink,
        room,
    };
    let paper = Paper::new(figure, room, size);
    let mut plane = Plane { paper, scale, places: BTreeMap::new(), marks: Vec::new(), parts, labels };
    for &part in parts {
        let (Some(id), Some(drawn)) = (part.shape(), part.drawn.as_ref()) else { continue };
        match drawn {
            Shape::Tiles { pieces, .. } => plane.tiles(part, pieces)?,
            Shape::Line { .. }
            | Shape::Polygon { .. }
            | Shape::Circle { .. }
            | Shape::Arc { .. }
            | Shape::Corner { .. }
            | Shape::Dot { .. }
            | Shape::Cells { .. }
            | Shape::CellMark { .. }
            | Shape::Box { .. }
            | Shape::Arrow { .. }
            | Shape::Bar { .. } => plane.stroked_part(part, id, drawn)?,
        }
    }
    // who has the least choice goes first
    let choice = |label: &&Part| match label_of(label) {
        Some((Target::Point(_), _)) => 0,
        Some((Target::Shape(id), _)) => match figure.shape(id) {
            Some(Shape::Dot { .. }) => 0,
            Some(Shape::Corner { .. }) => 1,
            Some(Shape::Line { .. } | Shape::Arrow { .. }) => 2,
            _ => 3,
        },
        None => 3,
    };
    let mut ordered = labels.to_vec();
    ordered.sort_by_key(choice);
    for label in ordered {
        match label_of(label) {
            Some((Target::Point(p), text)) => {
                plane.at_point(label, text, p)?;
            }
            Some((Target::Shape(id), text)) => {
                if let Some(written) = plane.at_shape(label, text, id)? {
                    plane.follow(label, text, id, written)?;
                }
            }
            None => {}
        }
    }
    Ok(plane.paper)
}
