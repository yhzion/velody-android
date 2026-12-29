//! The picture: the board as one SVG with every part in it, and what happens to them step by step.

mod plane;

use super::{
    Fault,
    board::{COLORS, Figure, Mark, Part, Target, When},
    place::{Paper, beside, width_of},
    shapes::{End, Pt, Rect, Shape, direction, dot},
    value::Value,
};
use crate::py::{num, text};
use std::f64::consts::{FRAC_PI_2, TAU};

pub use plane::plane;

pub const FAINT: f64 = 0.2; // how strongly an area is filled
const GAP: f64 = 26.0; // px between two pictures
const FONT: &str = "'Gowun Dodum','Noto Sans KR',sans-serif";

fn css(color: &str) -> Result<&'static str, Fault> {
    let found = COLORS.iter().find(|(name, _)| *name == color);
    found.map(|&(_, css)| css).ok_or_else(|| Fault::Other("KeyError", text::repr_str(color)))
}

pub fn words(said: &str, at: Pt, size: f64, color: &str) -> Result<String, Fault> {
    Ok(format!(
        "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"{size:.1}\" text-anchor=\"middle\" fill=\"{}\" stroke=\"#18232d\" \
         stroke-width=\"{:.1}\" stroke-linejoin=\"round\" paint-order=\"stroke\" font-weight=\"700\">{}</text>",
        at.x,
        at.y + size * 0.35,
        css(color)?,
        size / 5.0,
        text::html_escape(said)
    ))
}

pub fn look(part: &Part, thin: bool) -> String {
    let dash = if part.dashed { " stroke-dasharray=\"9 8\"" } else { "" };
    let width = if part.dashed || thin { "2.5" } else { "4" };
    let color = css(part.color).unwrap_or_default();
    format!("fill=\"none\" stroke=\"{color}\" stroke-width=\"{width}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"{dash}")
}

pub fn filled(color: &str, d: &str, strength: f64) -> Result<String, Fault> {
    Ok(format!("<path class=\"area\" d=\"{d}Z\" fill=\"{}\" fill-opacity=\"{}\"/>", css(color)?, num::float_str(strength)))
}

pub fn path(points: &[Pt], digits: usize) -> String {
    let each: Vec<_> = points.iter().map(|p| format!("{} {}", num::fixed(p.x, digits), num::fixed(p.y, digits))).collect();
    format!("M{}", each.join("L"))
}

fn stroked(points: &[Pt], part: &Part, thin: bool) -> String {
    format!("<path d=\"{}\" {}/>", path(points, 2), look(part, thin))
}

/// The head of an arrow that ends at `b`.
pub fn head(a: Pt, b: Pt, size: f64) -> Result<[Pt; 3], Fault> {
    let d = direction(b.minus(a))?.scale(size);
    Ok([b.minus(d.times(Pt::new(0.87, 0.5))), b, b.minus(d.times(Pt::new(0.87, -0.5)))])
}

/// An arc on paper (y down) as points close to each other, of which there are always as many.
pub fn round_arc(o: Pt, r: f64, start: f64, turn: f64) -> Vec<Pt> {
    let at = |i: u32| start + turn * f64::from(i) / 60.0;
    (0..61).map(|i| o.plus(Pt::new(at(i).cos(), -at(i).sin()).scale(r))).collect()
}

/// The words of a box, in lines no wider than `width`.
pub fn lines_of(said: &str, width: f64, size: f64) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text::split(said) {
        match out.last_mut().filter(|line| width_of(&format!("{line} {word}"), size) <= width) {
            Some(line) => {
                line.push(' ');
                line.push_str(word);
            }
            None => out.push(word.to_owned()),
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// Python's `min` and `max` of two: the first unless the second is less, or more.
fn least(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}
fn most(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// `room / words` as wide: Python cannot divide by the width of no words.
fn fitting(room: f64, said: &str) -> Result<f64, Fault> {
    let wide = width_of(said, 1.0);
    if wide == 0.0 { Err(Fault::zero_division()) } else { Ok(room / wide) }
}

fn label_of(part: &Part) -> Option<(Target, &str)> {
    if let Mark::Label { target, text } = &part.mark { Some((*target, text)) } else { None }
}

fn corners_of((x0, y0, x1, y1): Rect) -> [Pt; 5] {
    [Pt::new(x0, y0), Pt::new(x1, y0), Pt::new(x1, y1), Pt::new(x0, y1), Pt::new(x0, y0)]
}

/// The labels that name the shape `id`.
fn naming<'a, 's>(labels: &'s [&'a Part], id: usize) -> impl Iterator<Item = (&'a Part, &'a str)> + 's {
    labels.iter().filter_map(move |&label| {
        let (target, text) = label_of(label)?;
        (target == Target::Shape(id)).then_some((label, text))
    })
}

fn box_text<'a>(figure: &'a Figure, part: &Part) -> &'a str {
    if let Some(Shape::Box { text }) = part.shape().and_then(|id| figure.shape(id)) { text } else { "" }
}

/// Boxes and arrows: a ring when they go round, otherwise in the order of the arrows.
fn boxes<'a>(figure: &'a Figure, parts: &[&'a Part], labels: &[&'a Part], room: Rect, size: f64, shrink: f64) -> Result<Paper<'a>, Fault> {
    let mut paper = Paper::new(figure, room, size);
    let mut boxes = Vec::new();
    let mut arrows = Vec::new();
    for &part in parts {
        match part.shape().and_then(|id| Some((id, figure.shape(id)?))) {
            Some((id, Shape::Box { .. })) => boxes.push((id, part)),
            Some((id, &Shape::Arrow { a, b })) => arrows.push((id, part, a, b)),
            _ => {}
        }
    }
    let at = |end: End| {
        let found = boxes.iter().position(|&(id, _)| end == End::Box(id));
        found.ok_or_else(|| Fault::Other("KeyError", "no such box".into()))
    };
    let ways = arrows.iter().map(|&(_, _, a, b)| Ok((at(a)?, at(b)?))).collect::<Result<Vec<_>, Fault>>()?;
    let (n, (x0, y0, x1, y1)) = (boxes.len(), room);
    let following = |k: usize| ways.iter().rev().find(|&&(a, _)| a == k).map(|&(_, b)| b);
    let mut ring = vec![0];
    let mut k = following(0);
    while let Some(next) = k.filter(|next| !ring.contains(next)) {
        ring.push(next);
        k = following(next);
    }
    let round = n > 2 && k == Some(0) && ring.len() == n && ways.len() == n;
    let mut ranks: Vec<Vec<usize>> = Vec::new();
    let across = x1 - x0 > 1.25 * (y1 - y0);
    let (cols, rows) = if round {
        let each = if n > 4 { 3.0 } else { 2.4 };
        (each, each)
    } else {
        // An arrow back to where one came from does not push anything further.
        let counts: Vec<bool> =
            ways.iter().map(|&(a, b)| a != b && !ways.iter().take_while(|&&way| way != (a, b)).any(|&way| way == (b, a))).collect();
        let last = n.saturating_sub(1);
        let mut rank = vec![0_usize; n];
        for _ in 0..n {
            for (&(a, b), _) in ways.iter().zip(&counts).filter(|(_, counts)| **counts) {
                let from = rank.get(a).copied().unwrap_or_default();
                if let Some(to) = rank.get_mut(b).filter(|_| a < b || from < n) {
                    *to = (*to).max(from.saturating_add(1).min(last));
                }
            }
        }
        if ways.is_empty() {
            rank = (0..n).collect();
        }
        let mut used = rank.clone();
        used.sort_unstable();
        used.dedup();
        ranks = used.into_iter().map(|r| (0..n).filter(|&i| rank.get(i) == Some(&r)).collect()).collect();
        let wide = ranks.iter().map(Vec::len).max();
        let Some(wide) = wide else { return Err(Fault::Other("ValueError", "max() iterable argument is empty".into())) };
        let (deep, wide) = (ranks.len() as f64, wide as f64);
        if across { (deep, wide) } else { (wide, deep) }
    };
    let share = if ways.is_empty() { 0.86 } else { 0.62 * shrink };
    let (bw, bh) = (least((x1 - x0) / cols * share, 270.0), least((y1 - y0) / rows * share, 108.0));
    let mut middles = vec![Pt::default(); n];
    if round {
        let middle = Pt::new(f64::midpoint(x0, x1), f64::midpoint(y0, y1));
        let radius = Pt::new((x1 - x0 - bw) / 2.0, (y1 - y0 - bh) / 2.0);
        for (place, &i) in ring.iter().enumerate() {
            let a = -FRAC_PI_2 + TAU * place as f64 / n as f64;
            if let Some(m) = middles.get_mut(i) {
                *m = middle.plus(Pt::new(a.cos() * radius.x, a.sin() * radius.y));
            }
        }
    } else {
        for (r, row) in ranks.iter().enumerate() {
            for (c, &i) in row.iter().enumerate() {
                let (u, v) = ((r as f64 + 0.5) / ranks.len() as f64, (c as f64 + 0.5) / row.len() as f64);
                let (u, v) = if across { (u, v) } else { (v, u) };
                if let Some(m) = middles.get_mut(i) {
                    *m = Pt::new(x0 + (x1 - x0) * u, y0 + (y1 - y0) * v);
                }
            }
        }
    }

    for (&(_, part), &m) in boxes.iter().zip(&middles) {
        let r = (m.x - bw / 2.0, m.y - bh / 2.0, m.x + bw / 2.0, m.y + bh / 2.0);
        paper.taken.push((r, part.first, part.last));
        let frame = corners_of(r);
        let lines = lines_of(box_text(figure, part), bw - 16.0, size);
        let mut fit = size;
        for line in &lines {
            fit = least(fit, fitting(bw - 14.0, line)?);
        }
        fit = least(fit, (bh - 8.0) / (1.2 * lines.len() as f64));
        let mut inner = filled(part.color, &path(&frame, 2), FAINT)? + &stroked(&frame, part, true);
        for (i, line) in lines.iter().enumerate() {
            let down = (i as f64 - (lines.len() as f64 - 1.0) / 2.0) * fit;
            inner += &words(line, m.plus(Pt::new(down * 0.0, down * 1.2)), fit, part.color)?;
        }
        paper.add(part, &inner, "draw");
    }
    for (&(id, part, ..), &(a, b)) in arrows.iter().zip(&ways) {
        let (from, to) = (middles.get(a).copied().unwrap_or_default(), middles.get(b).copied().unwrap_or_default());
        let d = direction(to.minus(from))?;
        let edge = least(bw / 2.0 / most(d.x.abs(), 1e-9), bh / 2.0 / most(d.y.abs(), 1e-9)) + 7.0;
        // there and back lie side by side
        let shift = ways.contains(&(b, a)).then(|| d.times(Pt::new(0.0, 1.0)).scale(9.0));
        let beside_it = |p: Pt| shift.map_or_else(|| Pt::new(p.x + 0.0, p.y), |s| p.plus(s));
        let ends = [beside_it(from.plus(d.scale(edge))), beside_it(to.minus(d.scale(edge)))];
        let [start, end] = ends;
        if dot(end.minus(start), d) < 12.0 {
            paper.lost.push(part);
            continue;
        }
        let head = head(start, end, 14.0)?;
        paper.stroke(&ends, part.first, part.last);
        paper.stroke(&head, part.first, part.last);
        paper.add(part, &(stroked(&ends, part, false) + &stroked(&head, part, false)), "draw");
        for (label, text) in naming(labels, id) {
            paper.write(label, text, |w, h| beside(start, end, w, h), &part.name)?;
        }
    }
    Ok(paper)
}

/// Cells side by side, with what is pointed at and what is ruled out.
fn row<'a>(figure: &'a Figure, part: &'a Part, parts: &[&'a Part], labels: &[&'a Part], room: Rect, size: f64) -> Result<Paper<'a>, Fault> {
    let mut paper = Paper::new(figure, room, size);
    let Some((cells, Shape::Cells { texts })) = part.shape().and_then(|id| Some((id, figure.shape(id)?))) else { return Ok(paper) };
    let (x0, y0, x1, y1) = room;
    let n = texts.len() as f64;
    let side = least(least((x1 - x0 - 6.0) / n, y1 - y0 - 2.0 * size * 1.5), 96.0);
    let (left, top) = ((x0 + x1 - side * n) / 2.0, f64::midpoint(y0, y1) - side / 2.0);
    let mut fit = least(size * 1.1, side * 0.6);
    for text in texts {
        fit = least(fit, fitting(side - 6.0, if text.is_empty() { " " } else { text })?);
    }
    let frame = |first: i64, last: i64, inset: f64| {
        let a = left + side * first.saturating_sub(1) as f64 + inset;
        let b = left + side * last as f64 - inset;
        corners_of((a, top + inset, b, top + side - inset))
    };
    let all = frame(1, i64::try_from(texts.len()).unwrap_or_default(), 0.0);
    paper.taken.push(((left, top, left + side * n, top + side), part.first, part.last));
    let mut inner = stroked(&all, part, true);
    for i in 1..texts.len() {
        let x = left + side * i as f64;
        inner += &stroked(&[Pt::new(x, top), Pt::new(x, top + side)], part, true);
    }
    for (i, text) in texts.iter().enumerate() {
        inner += &words(text, Pt::new(left + side * (i as f64 + 0.5), top + side / 2.0), fit, part.color)?;
    }
    paper.add(part, &inner, "draw");
    for &mark in parts {
        let Some((id, &Shape::CellMark { cells: of, first, last, out })) = mark.shape().and_then(|id| Some((id, figure.shape(id)?))) else {
            continue;
        };
        if of != cells {
            continue;
        }
        let inner = if out {
            let across = [
                Pt::new(left + side * first.saturating_sub(1) as f64 + 6.0, top + side - 6.0),
                Pt::new(left + side * last as f64 - 6.0, top + 6.0),
            ];
            let veil = path(&frame(first, last, 2.0), 2);
            format!("<path class=\"area\" d=\"{veil}Z\" fill=\"var(--ground)\" fill-opacity=\".62\"/>{}", stroked(&across, mark, true))
        } else {
            let points = frame(first, last, 3.0);
            filled(mark.color, &path(&points, 2), FAINT)? + &stroked(&points, mark, false)
        };
        paper.add(mark, &inner, "draw");
        for (label, text) in naming(labels, id) {
            let [a, b, c, d, _] = frame(first, last, 0.0);
            let both = |w, h| Ok([beside(a, b, w, h)?, beside(c, d, w, h)?].concat());
            paper.write(label, text, both, &mark.name)?;
        }
    }
    Ok(paper)
}

/// As high as their values, from one ground.
fn bars<'a>(figure: &'a Figure, bars: &[&'a Part], labels: &[&'a Part], room: Rect, size: f64) -> Result<Paper<'a>, Fault> {
    let mut paper = Paper::new(figure, room, size);
    let (x0, y0, x1, y1) = room;
    let found: Vec<_> = bars
        .iter()
        .filter_map(|&part| {
            let id = part.shape()?;
            if let Some(Shape::Bar { text, value }) = figure.shape(id) { Some((id, part, text.as_str(), value.get())) } else { None }
        })
        .collect();
    let n = found.len() as f64;
    let each = least((x1 - x0) / n, 170.0);
    let (left, wide) = ((x0 + x1 - each * n) / 2.0, each * 0.56);
    let ground = y1 - size * 1.7;
    let highest = found.iter().map(|&(.., value)| value).reduce(most).unwrap_or_default();
    let highest = if highest == 0.0 { 1.0 } else { highest };
    let high = ground - y0 - size * 1.7;
    for (i, &(id, part, text, value)) in found.iter().enumerate() {
        let (x, h) = (left + each * (i as f64 + 0.5), high * value / highest);
        let corners = [(-1.0, 0.0), (1.0, 0.0), (1.0, h), (-1.0, h), (-1.0, 0.0)].map(|(to, up)| Pt::new(x + to * wide / 2.0, ground - up));
        let flat = corners.map(|p| Pt::new(p.x, ground));
        let under = least(size, fitting(each - 4.0, text)?);
        let inner = filled(part.color, &path(corners.get(..4).unwrap_or_default(), 2), FAINT)?
            + &stroked(&corners, part, false)
            + &words(text, Pt::new(x, ground + size * 0.85), under, "white")?;
        paper.add(part, &inner, &format!("unfold {}", path(&flat, 2)));
        for (label, text) in naming(labels, id) {
            paper.size = least(size, fitting(each - 4.0, text)?);
            paper.write(label, text, |_, _| Ok(vec![Pt::new(x, ground - h - size * 0.8)]), &part.name)?;
            paper.size = size;
        }
    }
    Ok(paper)
}

#[derive(Clone, Copy)]
enum Block<'a> {
    Plane,
    Boxes,
    Bars,
    Cells(&'a Part),
}

impl Block<'_> {
    fn weight(self) -> f64 {
        match self {
            Self::Plane => 5.0,
            Self::Boxes => 4.0,
            Self::Bars => 3.4,
            Self::Cells(_) => 1.6,
        }
    }
}

/// The pictures of one scene, one below the other, in the order they begin.
fn scene_papers<'a>(figure: &'a Figure, parts: &[&'a Part], w: f64, h: f64, size: f64) -> Result<Vec<Paper<'a>>, Fault> {
    let (mut labels, mut planar, mut boxed, mut tall, mut cells) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for &part in parts {
        let Some(shape) = part.shape().and_then(|id| figure.shape(id)) else {
            labels.push(part);
            continue;
        };
        match *shape {
            Shape::Box { .. } | Shape::Arrow { a: End::Box(_), .. } => boxed.push(part),
            Shape::Bar { .. } => tall.push(part),
            Shape::Cells { .. } => cells.push(part),
            Shape::CellMark { .. } => {}
            Shape::Line { .. }
            | Shape::Polygon { .. }
            | Shape::Circle { .. }
            | Shape::Arc { .. }
            | Shape::Corner { .. }
            | Shape::Dot { .. }
            | Shape::Tiles { .. }
            | Shape::Arrow { .. } => planar.push(part),
        }
    }
    let loose: Vec<&Part> = labels
        .iter()
        .copied()
        .filter(|label| match label_of(label) {
            Some((Target::Point(_), _)) => true,
            Some((Target::Shape(id), _)) => planar.iter().any(|p| p.shape() == Some(id)),
            None => false,
        })
        .collect();
    let mut blocks: Vec<(When, Block)> = Vec::new();
    if let Some(first) = planar.first().or_else(|| loose.first()) {
        blocks.push((first.first, Block::Plane));
    }
    blocks.extend(boxed.first().map(|p| (p.first, Block::Boxes)));
    blocks.extend(tall.first().map(|p| (p.first, Block::Bars)));
    blocks.extend(cells.iter().map(|&p| (p.first, Block::Cells(p))));
    blocks.sort_by_key(|b| b.0);
    let total = num::sum(blocks.iter().map(|b| b.1.weight()));
    let room = h - GAP * (blocks.len() as f64 - 1.0);
    let mut top = 0.0;
    let mut papers = Vec::new();
    for (_, block) in blocks {
        let high = room * block.weight() / total;
        let area = (4.0, top + 4.0, w - 4.0, top + high - 4.0);
        let paper = match block {
            Block::Bars => bars(figure, &tall, &labels, area, size)?,
            Block::Cells(part) => row(figure, part, parts, &labels, area, size)?,
            Block::Plane | Block::Boxes => {
                // smaller until every label has its place
                let mut sizes = [1.0, 0.88].into_iter().flat_map(|s| [1.0, 0.92, 0.84, 0.76, 0.66, 0.56].map(|k| (size * s, k)));
                let at = |(size, shrink)| match block {
                    Block::Plane => plane(figure, &planar, &loose, area, size, shrink),
                    Block::Boxes | Block::Bars | Block::Cells(_) => boxes(figure, &boxed, &labels, area, size, shrink),
                };
                let mut best = at((size, 1.0))?;
                for way in sizes.by_ref().skip(1) {
                    if best.lost.is_empty() {
                        break;
                    }
                    let paper = at(way)?;
                    if paper.lost.len() < best.lost.len() {
                        best = paper;
                    }
                }
                best
            }
        };
        papers.push(paper);
        top += high + GAP;
    }
    Ok(papers)
}

/// One picture, what happens in it step by step, and what there was no room for.
pub type Picture = (String, Vec<(i64, Vec<Value>)>, Vec<(i64, String)>);

/// The board as one SVG with every part in it.
///
/// An act is `["in", id]`, `["out", id]`, `["move", id, [x, y, degrees]]`, `["fly", id, [[x, y, degrees], ...]]`
/// with one entry for each tile, `["run", id, [path, ...]]`, `["ride", id, [[x, y], ...]]` or `["scene", number]`.
pub fn draw(figure: &Figure, w: i64, h: i64) -> Result<Picture, Fault> {
    let size = least(most(w.min(h) as f64 * 0.055, 19.0), 36.0);
    let board = &figure.board;
    let mut acts: Vec<(When, Value)> =
        board.scenes.iter().filter(|(n, _)| *n != 0).map(|&(n, at)| (at, super::place::act("scene", [Value::Int(n.into())]))).collect();
    let mut lost = Vec::new();
    let mut scenes = String::new();
    for &(scene, _) in &board.scenes {
        let parts: Vec<&Part> = board.parts.iter().filter(|p| p.scene == scene).collect();
        let papers = scene_papers(figure, &parts, w as f64, h as f64, size)?;
        let shapes: String = papers.iter().flat_map(|p| &p.shapes).map(String::as_str).collect();
        let written: String = papers.iter().flat_map(|p| &p.texts).map(String::as_str).collect();
        scenes += &format!("<g data-scene=\"{scene}\">{shapes}{written}</g>");
        let ends = board.scenes.iter().find(|(n, _)| *n == scene.saturating_add(1)).map(|&(_, at)| at);
        for paper in papers {
            lost.extend(paper.lost.iter().map(|p| (p.first.0, label_of(p).map_or_else(|| p.name.clone(), |(_, text)| text.to_owned()))));
            let goes = |act: &Value| matches!(act, Value::List(l) if l.items.first().is_some_and(|what| what.same(&Value::text("out"))));
            acts.extend(paper.acts.into_iter().filter(|(when, act)| !(goes(act) && ends == Some(*when))));
        }
    }
    acts.sort_by_key(|a| a.0);
    let mut steps: Vec<(i64, Vec<Value>)> = Vec::new();
    for (when, act) in acts {
        match steps.last_mut().filter(|(step, _)| *step == when.0) {
            Some((_, of_step)) => of_step.push(act),
            None => steps.push((when.0, vec![act])),
        }
    }
    Ok((format!("<svg viewBox=\"0 0 {w} {h}\" fill=\"none\" font-family=\"{FONT}\">{scenes}</svg>"), steps, lost))
}
