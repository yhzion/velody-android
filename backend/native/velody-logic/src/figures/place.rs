//! Where words go: one picture in its room, with its strokes first, then every label where it touches none of them
//! and no other label that is there at the same time.

use super::{
    Fault,
    board::{Figure, Part, STAYS, When},
    draw::words,
    shapes::{Pt, Rect, centroid, direction, edges, inside, rect},
    value::Value,
};
use crate::py::num;
use std::f64::consts::PI;

/// About as wide as it will be set, rather too wide.
pub fn width_of(text: &str, size: f64) -> f64 {
    size * num::sum(text.chars().map(|c| match c {
        '²' | '³' => 0.42,
        '\u{1100}'..='\u{ffdc}' => 1.0,
        ' ' | '.' | ',' | ':' | ';' | '\'' | '!' | '|' | 'i' | 'l' | '(' | ')' => 0.32,
        _ => 0.66,
    }))
}

/// Whether a stroke runs through a rectangle.
pub fn crosses(a: Pt, b: Pt, r: Rect) -> bool {
    let (mut t0, mut t1, d) = (0.0_f64, 1.0_f64, b.minus(a));
    for (start, step, low, high) in [(a.x, d.x, r.0, r.2), (a.y, d.y, r.1, r.3)] {
        if step.abs() < 1e-9 {
            if !(low <= start && start <= high) {
                return false;
            }
            continue;
        }
        let (mut near, mut far) = ((low - start) / step, (high - start) / step);
        if far < near {
            std::mem::swap(&mut near, &mut far);
        }
        t0 = t0.max(near);
        t1 = t1.min(far);
    }
    t0 <= t1
}

pub fn meets(a: Rect, b: Rect) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

/// Middles of words around a point, the direction `first` before the others.
pub fn around(middle: Pt, w: f64, h: f64, reach: &[f64], first: Pt) -> Vec<Pt> {
    let turns = [0, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6];
    reach
        .iter()
        .flat_map(|&r| {
            turns.map(|k| {
                let d = first.times(rect(1.0, f64::from(k) * PI / 6.0));
                middle.plus(d.scale(r)).plus(Pt::new(d.x * w / 2.0, d.y * h / 2.0))
            })
        })
        .collect()
}

/// Middles of words along a stroke, on either side.
pub fn beside(a: Pt, b: Pt, w: f64, h: f64) -> Result<Vec<Pt>, Fault> {
    let d = direction(b.minus(a))?;
    // `d * 1j` and `d * -1j`, whose real part is a negative zero.
    let sides = [d.times(Pt::new(0.0, 1.0)), d.times(Pt::new(-0.0, -1.0))];
    let mut out = Vec::with_capacity(50);
    for gap in [10.0, 16.0, 24.0, 34.0, 48.0] {
        for t in [0.5, 0.4, 0.6, 0.28, 0.72] {
            for n in sides {
                out.push(a.plus(b.minus(a).scale(t)).plus(n.scale(n.x.abs() * w / 2.0 + n.y.abs() * h / 2.0 + gap)));
            }
        }
    }
    Ok(out)
}

/// Middles of words inside an outline, the middle of it first; then next to it.
pub fn within(corners: &[Pt], w: f64, h: f64) -> Result<Vec<Pt>, Fault> {
    let c = centroid(corners);
    let (x0, y0, x1, y1) = super::shapes::bounds(corners)?;
    let grid =
        (1..14).flat_map(|i| (1..14).map(move |j| Pt::new(x0 + (x1 - x0) * f64::from(i) / 14.0, y0 + (y1 - y0) * f64::from(j) / 14.0)));
    let mut out: Vec<Pt> = std::iter::once(c).chain(grid).collect();
    out.sort_by(|a, b| a.minus(c).abs().total_cmp(&b.minus(c).abs()));
    let room = [-w / 2.0, 0.0, w / 2.0];
    out.retain(|p| room.iter().all(|&x| [-h / 2.0, h / 2.0].iter().all(|&y| inside(p.plus(Pt::new(x, y)), corners))));
    let outside = edges(corners)
        .filter(|(a, b)| b.minus(*a).abs() > 1.0)
        .map(|(a, b)| Ok(beside(a, b, w, h)?.into_iter().filter(|&p| !inside(p, corners)).collect::<Vec<_>>()))
        .collect::<Result<Vec<_>, Fault>>()?;
    // the closest on any side
    let longest = outside.iter().map(Vec::len).max().unwrap_or(0);
    out.extend((0..longest).flat_map(|i| outside.iter().filter_map(move |side| side.get(i))));
    Ok(out)
}

/// Those outside the areas of others first.
pub fn own(spots: Vec<Pt>, others: &[Vec<Pt>]) -> Vec<Pt> {
    let (later, mut first): (Vec<Pt>, Vec<Pt>) = spots.into_iter().partition(|&p| others.iter().any(|area| inside(p, area)));
    first.extend(later);
    first
}

/// What happens to a part, as the player is told it: its name, then what it needs.
pub(super) fn act(what: &str, of: impl IntoIterator<Item = Value>) -> Value {
    Value::list(std::iter::once(Value::text(what)).chain(of).collect())
}

pub struct Paper<'a> {
    pub(super) figure: &'a Figure,
    room: Rect,
    pub(super) size: f64,
    pub(super) strokes: Vec<(Pt, Pt, When, When)>,
    pub(super) taken: Vec<(Rect, When, When)>, // by words
    pub shapes: Vec<String>,
    pub texts: Vec<String>,
    pub acts: Vec<(When, Value)>,
    pub lost: Vec<&'a Part>, // labels there is no room for
}

impl<'a> Paper<'a> {
    pub(super) fn new(figure: &'a Figure, room: Rect, size: f64) -> Self {
        Self {
            figure,
            room,
            size,
            strokes: Vec::new(),
            taken: Vec::new(),
            shapes: Vec::new(),
            texts: Vec::new(),
            acts: Vec::new(),
            lost: Vec::new(),
        }
    }

    pub(super) fn stroke(&mut self, points: &[Pt], first: When, last: When) {
        self.strokes.extend(points.iter().zip(points.iter().skip(1)).map(|(&a, &b)| (a, b, first, last)));
    }

    pub(super) fn add(&mut self, part: &Part, inner: &str, how: &str) {
        let attribute = |name: &str, value: &str| if value.is_empty() { String::new() } else { format!(" data-{name}=\"{value}\"") };
        let (how, name) = (attribute("in", how), attribute("part", &part.name));
        self.shapes.push(format!("<g data-id=\"{}\" style=\"display:none\"{how}{name}>{inner}</g>", self.figure.id_of(part)));
        self.comes(part);
    }

    fn comes(&mut self, part: &Part) {
        let id = self.figure.id_of(part);
        self.acts.push((part.first, act("in", [Value::text(id.as_str())])));
        if part.last.0 < STAYS {
            self.acts.push((part.last, act("out", [Value::text(id)])));
        }
    }

    fn free(&self, r: Rect, first: When, last: When) -> bool {
        let (x0, y0, x1, y1) = self.room;
        if r.0 < x0 || r.1 < y0 || r.2 > x1 || r.3 > y1 {
            return false;
        }
        !self.taken.iter().any(|&(t, start, end)| first < end && start < last && meets(r, t))
            && !self.strokes.iter().any(|&(a, b, start, end)| first < end && start < last && crosses(a, b, r))
    }

    /// Writes the words of a label at the first of the `spots` (middles of the words) that is free.
    pub(super) fn write(
        &mut self,
        part: &'a Part,
        text: &str,
        spots: impl FnOnce(f64, f64) -> Result<Vec<Pt>, Fault>,
        name: &str,
    ) -> Result<Option<Pt>, Fault> {
        let (w, h) = (width_of(text, self.size), self.size * 1.12);
        for at in spots(w, h)? {
            let r = (at.x - w / 2.0 - 4.0, at.y - h / 2.0 - 2.0, at.x + w / 2.0 + 4.0, at.y + h / 2.0 + 2.0);
            if !self.free(r, part.first, part.last) {
                continue;
            }
            self.taken.push((r, part.first, part.last));
            let name = if name.is_empty() { String::new() } else { format!(" data-part=\"{name}\"") };
            let written = words(text, at, self.size, part.color)?;
            let id = self.figure.id_of(part);
            self.texts.push(format!("<g data-id=\"{id}\" style=\"display:none\" data-in=\"write\"{name}>{written}</g>"));
            self.comes(part);
            return Ok(Some(at));
        }
        self.lost.push(part);
        Ok(None)
    }
}
