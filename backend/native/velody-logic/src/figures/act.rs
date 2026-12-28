//! What happens on the board: a new scene, things that go, travel, are copied, or follow a running point.

use super::{
    Fault,
    board::{Figure, Mark, STAYS, Style, head, number, point},
    call::Args,
    make::{piece, whole},
    shapes::{NEAR, Pt, Shape, alike, centroid, cross, direction, dot, placed, rect},
    value::Value,
    wrong,
};
use crate::py::num;

/// Places at which a running point is worked out on each stretch.
pub(super) const RUN: u32 = 10;
const NOT_TILES: &str = "fly(tiles, ..., into=square) needs tiles and a square or rectangle";

/// The rigid movement that takes `start` to `end`, turning on the way.
fn rigid(start: &Value, end: &Value, degrees: &Value) -> Result<impl Fn(Pt) -> Pt + use<>, Fault> {
    let turn = rect(1.0, number(degrees)?.get().to_radians());
    let (start, end) = (point(start)?, point(end)?);
    Ok(move |p: Pt| end.plus(p.minus(start).times(turn)))
}

impl Figure {
    /// An empty board, for a new thought.
    pub(super) fn scene(&mut self, _args: Args) -> Result<Value, Fault> {
        let scene = self.board.scene;
        if self.board.parts.iter().any(|p| p.scene == scene) {
            let when = self.when();
            for part in &mut self.board.parts {
                part.last = part.last.min(when);
            }
            self.board.scene = scene.saturating_add(1);
            self.board.scenes.push((self.board.scene, when));
        }
        Ok(Value::None)
    }

    pub(super) fn hide(&mut self, args: Args) -> Result<Value, Fault> {
        for shape in &args.rest {
            let when = self.when();
            let part = self.here(shape)?;
            for i in [Some(part), self.label_of(shape, None)].into_iter().flatten() {
                if let Some(part) = self.board.parts.get_mut(i) {
                    part.last = when;
                }
            }
        }
        Ok(Value::None)
    }

    /// Changes the shape of a part; all who have it see it where it is now.
    fn go(&mut self, part: usize, there: Shape) {
        let when = self.when();
        let Some(part) = self.board.parts.get_mut(part) else { return };
        if let Some(shape) = part.shape().and_then(|id| self.board.shapes.get_mut(id)) {
            shape.clone_from(&there);
        }
        part.moves.push((when, there));
    }

    fn moved_shape(&self, shape: &Value, to: &dyn Fn(Pt) -> Pt) -> Result<Shape, Fault> {
        self.shape_of(shape).map_or_else(|| wrong("this cannot be moved"), |s| placed(s, to))
    }

    /// Slides something until the point `start` of it lies at `end`.
    pub(super) fn slide(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (shape, start, end, degrees) = (args.get(0), args.get(1), args.get(2), args.opt(3).unwrap_or(Value::Int(0)));
        let part = self.here(&shape)?;
        let there = self.moved_shape(&shape, &rigid(&start, &end, &degrees)?)?;
        self.go(part, there);
        Ok(shape)
    }

    /// Another one of the same shape, which leaves it and goes where `move` would take it.
    pub(super) fn copy(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (shape, start, end) = (args.get(0), args.get(1), args.get(2));
        let (degrees, text) = (args.opt(3).unwrap_or(Value::Int(0)), args.text(4));
        self.copy_of(&shape, [&start, &end, &degrees], &text, args.look)
    }

    fn copy_of(&mut self, shape: &Value, way: [&Value; 3], text: &Value, look: Vec<(String, Value)>) -> Result<Value, Fault> {
        let own = self.here(shape)?;
        let Some(own) = self.board.parts.get(own) else { return wrong("only what stands on the board now") };
        let style = Style { color: Value::text(own.color), dashed: own.dashed, fill: own.fill };
        let Some(original) = self.shape_of(shape).cloned() else {
            // A point with a dot on it: Python puts the copy and then cannot move it.
            self.admit(style, look)?;
            self.when();
            rigid(way[0], way[1], way[2]).map(drop)?;
            return wrong("this cannot be moved");
        };
        let twin = self.put(original, style, look)?;
        let part = self.board.parts.len().saturating_sub(1);
        let twin = Value::Shape(twin);
        let there = self.moved_shape(shape, &rigid(way[0], way[1], way[2])?)?;
        self.go(part, there);
        if text.truthy() {
            self.name_it(&twin, text, Value::None)?;
        }
        Ok(twin)
    }

    /// The shape and its copies, evenly spread around a point.
    pub(super) fn repeat(&mut self, mut args: Args) -> Result<Value, Fault> {
        let (shape, around) = (args.get(0), args.get(1));
        let times = whole(&args.get(2))?;
        if !(2..=12).contains(&times) {
            return wrong("2 to 12 times");
        }
        let mut all = vec![shape.clone()];
        for k in 1..times {
            let degrees = Value::Float(360_i64.saturating_mul(k) as f64 / times as f64);
            all.push(self.copy_of(&shape, [&around, &around, &degrees], &Value::text(""), Vec::new())?);
        }
        Ok(Value::list(all))
    }

    fn pieces(&self, tiles: &Value) -> Option<&[Vec<Pt>]> {
        if let Some(Shape::Tiles { pieces, .. }) = self.shape_of(tiles) { Some(pieces) } else { None }
    }

    /// The tiles travel one after another into a square or rectangle, each to a place of its own.
    pub(super) fn fly(&mut self, mut args: Args) -> Result<Value, Fault> {
        let into = args.opt(0).unwrap_or(Value::None);
        let tiles = args.rest;
        let corners = match self.shape_of(&into) {
            Some(Shape::Polygon { corners, .. }) => <[Pt; 4]>::try_from(corners.as_slice()).ok(),
            _ => None,
        };
        let sizes = tiles.iter().map(|t| self.pieces(t).map(<[_]>::len)).collect::<Option<Vec<_>>>();
        let one = tiles.first().and_then(|t| self.pieces(t)?.first()).map(Vec::as_slice);
        let (Some([a, b, _, d]), Some(sizes), Some(&[p, q, _, s])) = (corners, sizes, one) else { return wrong(NOT_TILES) };
        let (wide, high) = (q.minus(p).abs(), s.minus(p).abs());
        if wide == 0.0 || high == 0.0 {
            return Err(Fault::zero_division());
        }
        let (across, up) = (b.minus(a).abs() / wide, d.minus(a).abs() / high);
        if dot(direction(b.minus(a))?, direction(d.minus(a))?).abs() > NEAR
            || !(alike(across, across.round_ties_even()) && alike(up, up.round_ties_even()))
        {
            let (across, up) = (num::general(across, 4), num::general(up, 4));
            return wrong(format!("the tiles do not fit: {across} by {up} of them would lie in it"));
        }
        let same_size = |p: &Vec<Pt>| {
            let &[o, x, _, y] = p.as_slice() else { return false };
            alike(x.minus(o).abs(), wide) && alike(y.minus(o).abs(), high)
        };
        if !tiles.iter().filter_map(|t| self.pieces(t)).flatten().all(same_size) {
            return wrong("the tiles are not all of the same size");
        }
        let (across, up) = (across.round_ties_even(), up.round_ties_even());
        if across == 0.0 || up == 0.0 {
            return Err(Fault::zero_division());
        }
        let (u, v) = (b.minus(a).over(across), d.minus(a).over(up));
        // The places are not all listed: there can be more of them than memory.
        let columns = num::trunc(across).ok().and_then(|n| i64::try_from(n).ok()).unwrap_or(i64::MAX);
        let rows = num::trunc(up).ok().and_then(|n| i64::try_from(n).ok()).unwrap_or(i64::MAX);
        let places = columns.saturating_mul(rows);
        let place = |n: usize| {
            let n = i64::try_from(n).unwrap_or(i64::MAX);
            piece(a, u, v, n.checked_rem(columns).unwrap_or_default(), n.checked_div(columns).unwrap_or_default())
        };
        let lies = self.lying([a, u, v], columns, rows);
        let flying = sizes.iter().fold(0_usize, |all, &n| all.saturating_add(n));
        let needed = lies.saturating_add(flying);
        if i64::try_from(needed).map_or(true, |needed| needed > places) {
            return wrong(format!("{needed} tiles do not fit into {places} places"));
        }
        let mut taken = lies;
        for tiles in &tiles {
            let part = self.here(tiles)?;
            let Some(&Shape::Tiles { ref pieces, across, up }) = self.shape_of(tiles) else { continue };
            let turned = match pieces.first().map(Vec::as_slice) {
                // A tile is turned, never turned over.
                Some(&[o, x, _, y]) => cross(x.minus(o), y.minus(o)) * cross(u, v) < 0.0,
                _ => false,
            };
            let end = taken.saturating_add(pieces.len());
            let mut there: Vec<Vec<Pt>> = (taken..end).map(place).collect();
            if turned {
                for p in &mut there {
                    if let &[p0, p1, p2, p3] = p.as_slice() {
                        *p = vec![p1, p0, p3, p2];
                    }
                }
            }
            taken = end;
            self.go(part, Shape::Tiles { pieces: there, across, up });
        }
        Ok(Value::None)
    }

    /// How many of the places a tile already lies on.
    fn lying(&self, [a, u, v]: [Pt; 3], columns: i64, rows: i64) -> usize {
        let over = cross(u, v);
        let here = self.board.parts.iter().filter(|p| p.scene == self.board.scene && p.last.0 == STAYS);
        let lying = here.filter_map(|p| if let Some(Shape::Tiles { pieces, .. }) = self.shape(p.shape()?) { Some(pieces) } else { None });
        let mut count = 0_usize;
        for middle in lying.flatten().map(|p| centroid(p)) {
            // Only the places next to the middle can be that close to it.
            let from = middle.minus(a);
            let near = |x: f64| num::trunc((x - 0.5).round_ties_even()).ok().and_then(|n| i64::try_from(n).ok()).unwrap_or(i64::MIN);
            let (i, j) = (near(cross(from, v) / over), near(cross(u, from) / over));
            for j in j.saturating_sub(1).max(0)..j.saturating_add(2).min(rows) {
                for i in i.saturating_sub(1).max(0)..i.saturating_add(2).min(columns) {
                    let off = middle.minus(centroid(&piece(a, u, v, i, j))).abs();
                    count = count.saturating_add(usize::from(off < NEAR * 10.0));
                }
            }
        }
        count
    }

    /// A point that was put on a circle runs along it, between two directions and back, and takes along what
    /// hangs on it.
    pub(super) fn run(&mut self, mut args: Args) -> Result<Value, Fault> {
        if !self.moved.is_empty() {
            return Ok(Value::None); // another point is followed; this one comes home again
        }
        let (p, first, last) = (args.get(0), args.get(1), args.get(2));
        let riding = self.board.riding.iter().find(|(n, ..)| self.named(n).is_some_and(|v| v.same(&p)));
        let Some((name, _, home)) = riding else { return wrong("only a point made by name = on(circle, degrees) can run") };
        let (name, home) = (name.clone(), number(home)?);
        let (first, last) = (number(&first)?, number(&last)?);
        let mut frames = Vec::new();
        for (start, end) in [(home, first), (first, last), (last, home)] {
            for i in 0..RUN {
                let way = (end.get() - start.get()) * f64::from(i) / f64::from(RUN);
                let mut frame = Self::new();
                frame.moved.push((name.clone(), start.get() + way));
                for (statement, step) in &self.made {
                    if let Err(fault) = frame.carry_out(statement, *step) {
                        let (Fault::Wrong(why) | Fault::Other(_, why)) = fault;
                        return wrong(format!("it cannot run there: {}: {why}", head(statement)));
                    }
                }
                if frame.board.parts.len() != self.board.parts.len() {
                    return wrong("it cannot run there: something is missing on the way");
                }
                frames.push(frame);
            }
        }
        let when = self.when();
        let board = &mut self.board;
        for (i, part) in board.parts.iter_mut().enumerate() {
            let plane = matches!(&part.mark, Mark::Shape(id) if board.shapes.get(*id).is_some_and(Shape::is_plane));
            if plane && part.scene == board.scene && part.last.0 == STAYS {
                let there = |f: &Self| f.board.parts.get(i).and_then(|p| f.shape(p.shape()?)).cloned();
                part.runs.push((when, frames.iter().map(there).collect()));
            }
        }
        Ok(Value::None)
    }
}
