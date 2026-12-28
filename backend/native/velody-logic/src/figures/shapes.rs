//! The things on a board and their geometry. Points are complex numbers, and the order of every operation is
//! Python's, for the last digit of a number is printed.

use super::{Fault, value::Value, wrong};
use crate::py::num;

pub const NEAR: f64 = 1e-6;
/// An endless line takes no room of its own.
pub(super) const SHORT: f64 = 1e-3;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pt {
    pub x: f64,
    pub y: f64,
}

pub type Rect = (f64, f64, f64, f64); // left, top, right, bottom

impl Pt {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    pub fn plus(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y)
    }
    pub fn minus(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y)
    }
    pub fn negated(self) -> Self {
        Self::new(-self.x, -self.y)
    }
    /// By a real number: each part on its own, as Python 3.14 does it.
    pub fn scale(self, k: f64) -> Self {
        Self::new(self.x * k, self.y * k)
    }
    pub fn over(self, k: f64) -> Self {
        Self::new(self.x / k, self.y / k)
    }
    pub fn times(self, o: Self) -> Self {
        Self::new(self.x * o.x - self.y * o.y, self.x * o.y + self.y * o.x)
    }
    /// CPython's complex division, which scales with the larger part.
    pub fn quot(self, o: Self) -> Result<Self, Fault> {
        if o.x == 0.0 && o.y == 0.0 {
            return Err(Fault::Other("ZeroDivisionError", "division by zero".into()));
        }
        Ok(if o.x.abs() >= o.y.abs() {
            let r = o.y / o.x;
            let d = o.x + o.y * r;
            Self::new((self.x + self.y * r) / d, (self.y - self.x * r) / d)
        } else {
            let r = o.x / o.y;
            let d = o.x * r + o.y;
            Self::new((self.x * r + self.y) / d, (self.y * r - self.x) / d)
        })
    }
    pub fn abs(self) -> f64 {
        self.x.hypot(self.y)
    }
    pub fn phase(self) -> f64 {
        self.y.atan2(self.x)
    }
}

pub fn rect(r: f64, phase: f64) -> Pt {
    Pt::new(r * phase.cos(), r * phase.sin())
}

pub fn direction(z: Pt) -> Result<Pt, Fault> {
    if z.abs() < NEAR {
        return wrong("two points that have to be apart are the same");
    }
    Ok(z.over(z.abs()))
}

pub fn dot(a: Pt, b: Pt) -> f64 {
    a.x * b.x + a.y * b.y
}

pub fn cross(a: Pt, b: Pt) -> f64 {
    a.x * b.y - a.y * b.x
}

/// Every side of an outline, the closing one last.
pub fn edges(corners: &[Pt]) -> impl Iterator<Item = (Pt, Pt)> + Clone + '_ {
    corners.iter().copied().zip(corners.iter().copied().cycle().skip(1))
}

fn total(points: impl Iterator<Item = Pt> + Clone) -> Pt {
    Pt::new(num::sum(points.clone().map(|p| p.x)), num::sum(points.map(|p| p.y)))
}

/// Twice the area, above 0 when the corners go counterclockwise.
fn turning(corners: &[Pt]) -> f64 {
    num::sum(edges(corners).map(|(a, b)| cross(a, b)))
}

pub fn area(corners: &[Pt]) -> f64 {
    turning(corners).abs() / 2.0
}

pub fn centroid(corners: &[Pt]) -> Pt {
    let whole = turning(corners);
    if whole.abs() < NEAR {
        return total(corners.iter().copied()).over(corners.len() as f64);
    }
    total(edges(corners).map(|(a, b)| a.plus(b).scale(cross(a, b)))).over(3.0 * whole)
}

pub fn inside(p: Pt, corners: &[Pt]) -> bool {
    edges(corners)
        .fold(false, |inside, (a, b)| inside ^ ((a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y)))
}

/// An outline as triangles.
pub fn ears(corners: &[Pt]) -> Vec<Vec<Pt>> {
    let mut left = corners.to_vec();
    if turning(corners) <= 0.0 {
        left.reverse();
    }
    let mut out = Vec::new();
    while left.len() > 3 {
        let before = left.iter().cycle().skip(left.len().saturating_sub(1));
        let mut triples = before.zip(&left).zip(left.iter().cycle().skip(1)).enumerate();
        let ear = triples.find_map(|(i, ((&a, &b), &c))| {
            let free = |&p: &Pt| p == a || p == b || p == c || !inside(p, &[a, b, c]);
            (cross(b.minus(a), c.minus(b)) > NEAR && left.iter().all(free)).then(|| (i, vec![a, b, c]))
        });
        let at = ear.map_or(left.len().saturating_sub(1), |(i, triangle)| {
            out.push(triangle);
            i
        });
        left.remove(at);
    }
    out.push(left);
    out
}

/// How much area two outlines have in common.
pub fn shared(a: &[Pt], b: &[Pt]) -> Result<f64, Fault> {
    let mut total = 0.0;
    let others = ears(b);
    for one in ears(a) {
        for other in &others {
            let &[p0, p1, p2, ..] = other.as_slice() else {
                return Err(Fault::Other("IndexError", "list index out of range".into()));
            };
            let mut other = other.clone();
            if cross(p1.minus(p0), p2.minus(p0)) < 0.0 {
                other.reverse();
            }
            let mut kept = one.clone();
            for (p, q) in edges(&other) {
                let side = |c: Pt| cross(q.minus(p), c.minus(p));
                let mut cutting = Vec::new();
                for (c, d) in edges(&kept) {
                    let (x, y) = (side(c), side(d));
                    if x >= 0.0 {
                        cutting.push(c);
                    }
                    if x * y < 0.0 {
                        cutting.push(c.plus(d.minus(c).scale(x).over(x - y)));
                    }
                }
                kept = cutting;
                if kept.len() < 3 {
                    break;
                }
            }
            if kept.len() >= 3 {
                total += area(&kept);
            }
        }
    }
    Ok(total)
}

pub fn angle(a: Pt, o: Pt, b: Pt) -> Result<f64, Fault> {
    Ok(direction(b.minus(o))?.quot(direction(a.minus(o))?)?.phase().to_degrees().abs())
}

/// `math.isclose` as the language compares: 3.14 is pi.
pub fn alike(a: f64, b: f64) -> bool {
    a == b || a.is_finite() && b.is_finite() && (a - b).abs() <= (1e-3 * a.abs().max(b.abs())).max(1e-6)
}

/// The least and the greatest of the points, the first of equal ones, as Python's `min` and `max` keep it.
pub fn bounds(points: &[Pt]) -> Result<Rect, Fault> {
    let Some(&first) = points.first() else {
        return Err(Fault::Other("ValueError", "min() iterable argument is empty".into()));
    };
    let low = |m: f64, v: f64| if v < m { v } else { m };
    let high = |m: f64, v: f64| if v > m { v } else { m };
    Ok(points.iter().fold((first.x, first.y, first.x, first.y), |r, p| (low(r.0, p.x), low(r.1, p.y), high(r.2, p.x), high(r.3, p.y))))
}

/// A number that a shape keeps as it was given: Python tells a whole one from the others.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    Int(i64),
    Float(f64),
}

impl Num {
    pub fn get(self) -> f64 {
        match self {
            Self::Int(i) => i as f64,
            Self::Float(f) => f,
        }
    }
    /// `r ** 2`, a whole number staying whole.
    pub(super) fn squared(self) -> f64 {
        match self {
            Self::Int(i) => i128::from(i).saturating_mul(i.into()) as f64,
            Self::Float(f) => f * f,
        }
    }
}

/// One end of an arrow: a point, or the box it starts or ends at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    Point(Pt),
    Box(usize),
}

#[derive(Clone, Debug)]
pub enum Shape {
    Line {
        a: Pt,
        b: Pt,
        endless: bool,
    },
    Polygon {
        corners: Vec<Pt>,
        unfolds: bool, // out of its first side
    },
    Circle {
        o: Pt,
        r: Num,
    },
    /// From one direction counterclockwise to another. `sector` is whatever was said: Python keeps it.
    Arc {
        o: Pt,
        r: Num,
        start: f64,
        turn: f64,
        sector: Value,
    },
    /// An angle at `o`, marked by a small arc, or by a small square when it is a right one.
    Corner {
        a: Pt,
        o: Pt,
        b: Pt,
    },
    Dot {
        p: Pt,
    },
    /// An area of four corners cut into equal pieces that can be counted, and can travel.
    Tiles {
        pieces: Vec<Vec<Pt>>,
        across: i64,
        up: i64,
    },
    Cells {
        texts: Vec<String>,
    },
    CellMark {
        cells: usize,
        first: i64,
        last: i64,
        out: bool, // they are ruled out, not pointed at
    },
    Box {
        text: String,
    },
    Arrow {
        a: End,
        b: End,
    },
    Bar {
        text: String,
        value: Num,
    },
}

impl Shape {
    /// The class name in Python, in small letters.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Line { .. } => "line",
            Self::Polygon { .. } => "polygon",
            Self::Circle { .. } => "circle",
            Self::Arc { .. } => "arc",
            Self::Corner { .. } => "corner",
            Self::Dot { .. } => "dot",
            Self::Tiles { .. } => "tiles",
            Self::Cells { .. } => "cells",
            Self::CellMark { .. } => "cellmark",
            Self::Box { .. } => "box",
            Self::Arrow { .. } => "arrow",
            Self::Bar { .. } => "bar",
        }
    }
    /// Whether it has coordinates of its own.
    pub(super) fn is_plane(&self) -> bool {
        matches!(
            self,
            Self::Line { .. }
                | Self::Polygon { .. }
                | Self::Circle { .. }
                | Self::Arc { .. }
                | Self::Corner { .. }
                | Self::Dot { .. }
                | Self::Tiles { .. }
        )
    }
}

/// The same shape where the rigid movement `to` takes it.
pub fn placed(shape: &Shape, to: &dyn Fn(Pt) -> Pt) -> Result<Shape, Fault> {
    let all = |points: &[Pt]| points.iter().map(|&p| to(p)).collect::<Vec<_>>();
    Ok(match *shape {
        Shape::Polygon { ref corners, unfolds } => Shape::Polygon { corners: all(corners), unfolds },
        Shape::Tiles { ref pieces, across, up } => Shape::Tiles { pieces: pieces.iter().map(|p| all(p)).collect(), across, up },
        Shape::Line { a, b, endless } => Shape::Line { a: to(a), b: to(b), endless },
        Shape::Circle { o, r } => Shape::Circle { o: to(o), r },
        Shape::Arc { o, r, start, turn, ref sector } => {
            let start = start + to(Pt::new(1.0, 0.0)).minus(to(Pt::default())).phase();
            Shape::Arc { o: to(o), r, start, turn, sector: sector.clone() }
        }
        Shape::Corner { a, o, b } => Shape::Corner { a: to(a), o: to(o), b: to(b) },
        Shape::Dot { .. } | Shape::Cells { .. } | Shape::CellMark { .. } | Shape::Box { .. } | Shape::Arrow { .. } | Shape::Bar { .. } => {
            return wrong("this cannot be moved");
        }
    })
}

/// How far a point is from a shape.
pub fn on(p: Pt, shape: &Shape) -> Result<f64, Fault> {
    let segment = |a: Pt, b: Pt, endless: bool| {
        let d = direction(b.minus(a))?;
        let mut t = dot(p.minus(a), d);
        if !endless {
            let long = b.minus(a).abs();
            t = if 0.0 > t { 0.0 } else { t };
            t = if long < t { long } else { t };
        }
        Ok(p.minus(a.plus(d.scale(t))).abs())
    };
    match *shape {
        Shape::Line { a, b, endless } => segment(a, b, endless),
        Shape::Circle { o, r } | Shape::Arc { o, r, .. } => Ok((p.minus(o).abs() - r.get()).abs()),
        Shape::Polygon { ref corners, .. } => {
            let mut near = None;
            for (a, b) in edges(corners) {
                let far = segment(a, b, false)?;
                near = Some(near.map_or(far, |best| if far < best { far } else { best }));
            }
            near.ok_or_else(|| Fault::Other("ValueError", "min() iterable argument is empty".into()))
        }
        Shape::Corner { .. }
        | Shape::Dot { .. }
        | Shape::Tiles { .. }
        | Shape::Cells { .. }
        | Shape::CellMark { .. }
        | Shape::Box { .. }
        | Shape::Arrow { .. }
        | Shape::Bar { .. } => wrong("this is no place a point can be on"),
    }
}

/// The points whose bounds are the bounds of the shape.
pub fn extent(shape: &Shape) -> Result<Vec<Pt>, Fault> {
    Ok(match *shape {
        Shape::Line { a, b, .. } | Shape::Arrow { a: End::Point(a), b: End::Point(b) } => vec![a, b],
        Shape::Polygon { ref corners, .. } => corners.clone(),
        Shape::Tiles { ref pieces, .. } => pieces.iter().flatten().copied().collect(),
        Shape::Circle { o, r } => vec![o.minus(Pt::new(r.get(), r.get())), o.plus(Pt::new(r.get(), r.get()))],
        Shape::Arc { o, r, start, turn, ref sector } => {
            let round = (0..25).map(|i| o.plus(rect(r.get(), start + turn * f64::from(i) / 24.0)));
            // Python writes `[o] * sector`, which only a whole number or a truth value can do.
            let middles = match sector {
                Value::Bool(b) => usize::from(*b),
                Value::Int(i) => usize::try_from((*i).clamp(0, 2)).unwrap_or_default(),
                Value::None | Value::Huge(_) | Value::Float(_) | Value::Str(_) | Value::Point(_) | Value::List(_) | Value::Shape(_) => {
                    return Err(Fault::Other("TypeError", "can't multiply sequence by non-int".into()));
                }
            };
            round.chain(std::iter::repeat_n(o, middles)).collect()
        }
        Shape::Corner { o, .. } => vec![o],
        Shape::Dot { p } => vec![p],
        Shape::Cells { .. } | Shape::CellMark { .. } | Shape::Box { .. } | Shape::Arrow { .. } | Shape::Bar { .. } => Vec::new(),
    })
}

/// How a rigid outline gets from one place to another, as x, y and degrees around the middle of the old one.
pub fn way(old: &[Pt], new: &[Pt], before: f64) -> Result<([f64; 3], f64), Fault> {
    let (&[a, b, ..], &[c, d, ..]) = (old, new) else {
        return Err(Fault::Other("IndexError", "list index out of range".into()));
    };
    let turn = direction(d.minus(c))?.quot(direction(b.minus(a))?)?;
    let (x0, y0, x1, y1) = bounds(old)?;
    let middle = Pt::new(f64::midpoint(x0, x1), f64::midpoint(y0, y1));
    let gone = c.plus(middle.minus(a).times(turn)).minus(middle);
    let mut degrees = turn.phase().to_degrees();
    degrees += 360.0 * ((before - degrees) / 360.0).round_ties_even(); // it turns on, not all the way back
    Ok(([round2(gone.x), round2(gone.y), round2(degrees)], degrees))
}

pub(super) fn round2(x: f64) -> f64 {
    num::round_to(x, 2).unwrap_or(x)
}
