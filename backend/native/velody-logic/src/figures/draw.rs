//! On paper: `Paper`, `_plane`, `_boxes`, `_row`, `_bars`, and `draw`.

#![allow(
    clippy::arithmetic_side_effects,
    clippy::integer_division,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::wildcard_enum_match_arm,
    clippy::match_wildcard_for_single_variants,
    clippy::collapsible_if,
    clippy::type_complexity,
    reason = "pure reckoning over figure coordinates and canvas indices; bounds come from the parsed figure and the byte-for-byte parity tests"
)]

use super::figure::Figure;
use super::fmt;
use super::shapes::*;
use std::collections::HashMap;
use std::rc::Rc;

pub struct Paper {
    pub room: Rect,
    pub size: f64,
    pub strokes: Vec<(Pt, Pt, When, When)>,
    pub taken: Vec<(Rect, When, When)>,
    pub shapes: Vec<String>,
    pub texts: Vec<String>,
    pub acts: Vec<(When, Value)>,
    pub lost: Vec<Part>,
}

impl Paper {
    pub fn new(room: Rect, size: f64) -> Paper {
        Paper {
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

    pub fn stroke(&mut self, points: &[Pt], first: When, last: When) {
        for pair in points.windows(2) {
            self.strokes.push((pair[0], pair[1], first, last));
        }
    }

    pub fn add(&mut self, part: &Part, inner: &str, how: &str) {
        let mut s = format!("<g data-id=\"{}\" style=\"display:none\"", part.id());
        if !how.is_empty() {
            s.push_str(&format!(" data-in=\"{how}\""));
        }
        if !part.name.is_empty() {
            s.push_str(&format!(" data-part=\"{}\"", part.name));
        }
        s.push_str(&format!(">{inner}</g>"));
        self.shapes.push(s);
        self.comes(part);
    }

    pub fn comes(&mut self, part: &Part) {
        self.acts.push((part.first, Value::List(vec![Value::Str("in".to_owned()), Value::Str(part.id())])));
        if part.last.0 < 1_000_000 {
            self.acts.push((part.last, Value::List(vec![Value::Str("out".to_owned()), Value::Str(part.id())])));
        }
    }

    pub fn free(&self, r: Rect, first: When, last: When) -> bool {
        let (x0, y0, x1, y1) = self.room;
        if r.0 < x0 || r.1 < y0 || r.2 > x1 || r.3 > y1 {
            return false;
        }
        !(self.taken.iter().any(|(t, start, end)| first < *end && *start < last && meets(r, *t))
            || self.strokes.iter().any(|(a, b, start, end)| first < *end && *start < last && crosses(*a, *b, r)))
    }

    /// `write`: at the first spot that is free.
    pub fn write(&mut self, part: &Part, spots: &dyn Fn(f64, f64) -> Spots, name: &str) -> Result<Option<Pt>, Fault> {
        let PartShape::Label(label) = &part.shape else { return Ok(None) };
        let text = label.text.clone();
        let w = width_of(&text, self.size);
        let h = self.size * 1.12;
        for at in spots(w, h) {
            let at = at?;
            let r = (at.x - w / 2.0 - 4.0, at.y - h / 2.0 - 2.0, at.x + w / 2.0 + 4.0, at.y + h / 2.0 + 2.0);
            if self.free(r, part.first, part.last) {
                self.taken.push((r, part.first, part.last));
                let mut s = format!("<g data-id=\"{}\" style=\"display:none\" data-in=\"write\"", part.id());
                if !name.is_empty() {
                    s.push_str(&format!(" data-part=\"{name}\""));
                }
                s.push_str(&format!(">{}</g>", words(&text, at, self.size, &part.color)));
                self.texts.push(s);
                self.comes(part);
                return Ok(Some(at));
            }
        }
        self.lost.push(part.clone());
        Ok(None)
    }
}

/// Where a name may stand, the best place first. A fault counts when its place is reached, not before.
type Spots = Vec<Result<Pt, Fault>>;

fn free_of_fault(spots: Vec<Pt>) -> Spots {
    spots.into_iter().map(Ok).collect()
}

fn along(a: Pt, b: Pt, w: f64, h: f64) -> Spots {
    beside(a, b, w, h).map_or_else(|fault| vec![Err(fault)], free_of_fault)
}

/// HTML-escape as Python `html.escape` does (quotes included).
pub fn escape_html(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            other => out.push(other),
        }
    }
    out
}

pub fn words(text: &str, at: Pt, size: f64, color: &str) -> String {
    let fill = COLORS.iter().find(|(n, _)| *n == color).map(|(_, v)| *v).unwrap_or("var(--ink)");
    format!(
        "<text x=\"{}\" y=\"{}\" font-size=\"{}\" text-anchor=\"middle\" fill=\"{fill}\" stroke=\"#18232d\" stroke-width=\"{}\" stroke-linejoin=\"round\" paint-order=\"stroke\" font-weight=\"700\">{}</text>",
        fmt::fixed(at.x, 1),
        fmt::fixed(at.y + size * 0.35, 1),
        fmt::fixed(size, 1),
        fmt::fixed(size / 5.0, 1),
        escape_html(text)
    )
}

pub fn look(part: &Part, thin: bool) -> String {
    let dash = if part.dashed { " stroke-dasharray=\"9 8\"" } else { "" };
    let fill = COLORS.iter().find(|(n, _)| *n == part.color).map(|(_, v)| *v).unwrap_or("var(--ink)");
    let width = if part.dashed || thin { "2.5" } else { "4" };
    format!("fill=\"none\" stroke=\"{fill}\" stroke-width=\"{width}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"{dash}")
}

pub fn filled(color: &str, d: &str, strength: f64) -> String {
    let fill = COLORS.iter().find(|(n, _)| *n == color).map(|(_, v)| *v).unwrap_or("var(--ink)");
    format!("<path class=\"area\" d=\"{d}Z\" fill=\"{fill}\" fill-opacity=\"{strength}\"/>")
}

pub fn lines_of(text: &str, width: f64, size: f64) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in fmt::split(text) {
        if !out.is_empty() && width_of(&format!("{} {word}", out.last().unwrap_or(&String::new())), size) <= width {
            if let Some(last) = out.last_mut() {
                last.push(' ');
                last.push_str(&word);
            }
        } else {
            out.push(word);
        }
    }
    if out.is_empty() { vec![String::new()] } else { out }
}

fn act_list(items: Vec<Value>) -> Value {
    Value::List(items)
}

pub fn plane(parts: &[Part], labels: &[Part], room: Rect, size: f64, shrink: f64) -> Result<Paper, Fault> {
    let mut paper = Paper::new(room, size);
    let mut all_points: Vec<Pt> = Vec::new();
    for part in parts {
        let mut stages: Vec<PartShape> = Vec::new();
        if let Some(d) = &part.drawn {
            stages.push(d.clone());
        }
        for (_, m) in &part.moves {
            stages.push(PartShape::Shape(m.clone()));
        }
        for s in stages {
            if let PartShape::Shape(cell) = s {
                all_points.extend(extent(&(*cell.get()).clone()));
            }
        }
    }
    for l in labels {
        if let PartShape::Label(label) = &l.shape {
            if let LabelTarget::Point(p) = label.target {
                all_points.push(p);
            }
        }
    }
    if all_points.is_empty() {
        return Err(Fault::Other("ValueError", String::new()));
    }
    let (x0, y0, x1, y1) = bounds(&all_points);
    let (w, h) = (room.2 - room.0, room.3 - room.1);
    let scale = ((w - 8.0) / (x1 - x0).max(1e-9)).min((h - 8.0) / (y1 - y0).max(1e-9)) * shrink;
    let middle = Pt::new((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let there = Pt::new((room.0 + room.2) / 2.0, (room.1 + room.3) / 2.0);
    let at = |p: Pt| there.add(p.sub(middle).mul_f(scale).conj());
    let mut marks: HashMap<Pt, i32> = HashMap::new();
    // `outline` needs `at`, `scale`, `room`; defined as a closure via fn-like macro-free helper.
    let outline = |s: &ShapeData, nth: i32, right: bool, at: &dyn Fn(Pt) -> Pt| -> Result<Vec<Pt>, Fault> {
        match s {
            ShapeData::Dot { p } => Ok(vec![at(*p)]),
            ShapeData::Corner { a, o, b } => {
                let o2 = at(*o);
                let a_dir = direction(at(*a).sub(o2))?;
                let b_dir = direction(at(*b).sub(o2))?;
                let r = (0.2f64 * (at(*a).sub(o2).abs()).min(at(*b).sub(o2).abs())).clamp(16.0, 34.0) + 9.0 * nth as f64;
                if right {
                    Ok(vec![o2.add(a_dir.mul_f(r * 0.75)), o2.add(a_dir.add(b_dir).mul_f(r * 0.75)), o2.add(b_dir.mul_f(r * 0.75))])
                } else {
                    Ok(round_arc(o2, r, (a.sub(*o)).phase(), (b.sub(*o).div(a.sub(*o))?).phase()))
                }
            }
            ShapeData::Line { a, b, endless: true } => {
                let a2 = at(*a);
                let d = direction(at(*b).sub(a2))?;
                let mut far: Vec<f64> = Vec::new();
                for (v, k, edges) in [(a2.x, d.x, (room.0, room.2)), (a2.y, d.y, (room.1, room.3))] {
                    if k.abs() > 1e-9 {
                        for edge in [edges.0, edges.1] {
                            far.push((edge - v) / k);
                        }
                    }
                }
                let inside: Vec<f64> = far
                    .into_iter()
                    .filter(|t| {
                        let p = a2.add(d.mul_f(*t));
                        p.x >= room.0 - 1.0 && p.x <= room.2 + 1.0 && p.y >= room.1 - 1.0 && p.y <= room.3 + 1.0
                    })
                    .collect();
                let lo = *inside.iter().min_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(&0.0);
                let hi = *inside.iter().max_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(&0.0);
                Ok(vec![a2.add(d.mul_f(lo)), a2.add(d.mul_f(hi))])
            }
            ShapeData::Line { a, b, .. } => Ok(vec![at(*a), at(*b)]),
            ShapeData::Arrow { a, b } => match (a.as_point(), b.as_point()) {
                (Some(x), Some(y)) => Ok(vec![at(x), at(y)]),
                _ => Ok(Vec::new()),
            },
            ShapeData::Polygon { corners, .. } => {
                let mut pts: Vec<Pt> = corners.iter().map(|p| at(*p)).collect();
                pts.push(at(corners[0]));
                Ok(pts)
            }
            ShapeData::Circle { o, r } => Ok(round_arc(at(*o), r.as_f64() * scale, 0.0, std::f64::consts::TAU)),
            ShapeData::Arc { o, r, start, turn, sector } => {
                let pts = round_arc(at(*o), r.as_f64() * scale, *start, *turn);
                if *sector {
                    let mut v = vec![at(*o)];
                    v.extend(pts);
                    v.push(at(*o));
                    Ok(v)
                } else {
                    Ok(pts)
                }
            }
            _ => Ok(Vec::new()),
        }
    };
    let mut places: HashMap<usize, Vec<Pt>> = HashMap::new();
    for (part_idx, part) in parts.iter().enumerate() {
        let Some(PartShape::Shape(drawn_cell)) = &part.drawn else { continue };
        let drawn_data = (*drawn_cell.get()).clone();
        let first = part.first;
        let last = part.last;
        let stops: Vec<When> = part.moves.iter().map(|(w, _)| *w).chain(std::iter::once(last)).collect();
        if let ShapeData::Tiles { corners, .. } = &drawn_data {
            let pieces: Vec<Vec<Pt>> = corners.iter().map(|piece| piece.iter().map(|p| at(*p)).collect()).collect();
            let mut inner = String::new();
            for piece in &pieces {
                let c = centroid(piece);
                let shrunk: Vec<Pt> = piece.iter().map(|p| c.add(p.sub(c).mul_f(0.94))).collect();
                inner.push_str(&filled(&part.color, &path(&shrunk, 2), 0.45));
            }
            let mut before = vec![0.0f64; pieces.len()];
            let mut seen = first;
            let mut stage_cells: Vec<ShapeData> = vec![drawn_data.clone()];
            stage_cells.extend(part.moves.iter().map(|(_, m)| (*m.get()).clone()));
            for (stage_i, stage) in stage_cells.iter().enumerate() {
                let until = stops.get(stage_i).copied().unwrap_or(last);
                if let ShapeData::Tiles { corners: sc, .. } = stage {
                    for piece in sc.iter().map(|pc| pc.iter().map(|p| at(*p)).collect::<Vec<_>>()) {
                        let mut closed = piece.clone();
                        closed.push(piece[0]);
                        paper.stroke(&closed, seen, until);
                    }
                }
                if stage_i > 0 {
                    let ShapeData::Tiles { corners: sc, .. } = stage else { continue };
                    let now: Vec<Vec<Pt>> = sc.iter().map(|pc| pc.iter().map(|p| at(*p)).collect()).collect();
                    let mut ways: Vec<Value> = Vec::new();
                    for (k, (a_piece, b_piece)) in pieces.iter().zip(now.iter()).enumerate() {
                        let (way, new_before) = way(a_piece, b_piece, before[k])?;
                        before[k] = new_before;
                        ways.push(Value::List(way.iter().map(|v| Value::Float(*v)).collect()));
                    }
                    paper.acts.push((seen, act_list(vec![Value::Str("fly".to_owned()), Value::Str(part.id()), Value::List(ways)])));
                }
                seen = until;
            }
            paper.add(part, &inner, "tiles");
            continue;
        }
        let mut nth: i32 = 0;
        let mut right = false;
        if let ShapeData::Corner { o, .. } = &drawn_data {
            nth = *marks.get(o).unwrap_or(&-1) + 1;
            marks.insert(*o, nth);
            if let ShapeData::Corner { a, o: oo, b } = &drawn_data {
                right = alike(angle(*a, *oo, *b)?, 90.0);
            }
        }
        let points = outline(&drawn_data, nth, right, &at)?;
        places.insert(part_idx, points.clone());
        let (inner, how): (String, String) = if let ShapeData::Dot { .. } = &drawn_data {
            let p2 = points[0];
            paper.taken.push(((p2.x - 7.0, p2.y - 7.0, p2.x + 7.0, p2.y + 7.0), first, last));
            (
                format!(
                    "<circle cx=\"{}\" cy=\"{}\" r=\"5.5\" fill=\"{}\"/>",
                    fmt::fixed(p2.x, 2),
                    fmt::fixed(p2.y, 2),
                    COLORS.iter().find(|(n, _)| *n == part.color).map(|(_, v)| *v).unwrap_or("var(--ink)")
                ),
                "pop".to_owned(),
            )
        } else {
            let mut inner = format!("<path d=\"{}\" {}/>", path(&points, 2), look(part, matches!(drawn_data, ShapeData::Corner { .. })));
            let mut how = "draw".to_owned();
            if part.fill {
                inner = filled(&part.color, &path(&points, 2), FAINT) + &inner;
            }
            if let ShapeData::Arrow { .. } = &drawn_data {
                let head_pts = head(points[0], points[1], 15.0)?;
                paper.stroke(&head_pts, first, last);
                inner.push_str(&format!("<path d=\"{}\" {}/>", path(&head_pts, 2), look(part, false)));
            }
            if let ShapeData::Polygon { unfolds: true, .. } = &drawn_data {
                let a = points[0];
                let d = direction(points[1].sub(a))?;
                how = format!("unfold {}", path(&points.iter().map(|p| a.add(d.mul_f(dot(p.sub(a), d)))).collect::<Vec<_>>(), 2));
            }
            (inner, how)
        };
        let mut before = 0.0f64;
        let mut seen = first;
        let mut stage_cells: Vec<ShapeData> = vec![drawn_data.clone()];
        stage_cells.extend(part.moves.iter().map(|(_, m)| (*m.get()).clone()));
        for (stage_i, stage) in stage_cells.iter().enumerate() {
            let until = stops.get(stage_i).copied().unwrap_or(last);
            let now = outline(stage, nth, right, &at)?;
            if now.len() > 1 {
                paper.stroke(&now, seen, until);
            }
            if stage_i > 0 {
                let (way, new_before) = way(&points, &now, before)?;
                before = new_before;
                paper.acts.push((
                    seen,
                    act_list(vec![
                        Value::Str("move".to_owned()),
                        Value::Str(part.id()),
                        Value::List(way.iter().map(|v| Value::Float(*v)).collect()),
                    ]),
                ));
            }
            seen = until;
        }
        for (when, frames) in &part.runs {
            let seen_paths: Vec<String> =
                frames.iter().map(|f| Ok(path(&outline(&(*f.get()).clone(), nth, right, &at)?, 1))).collect::<Result<_, Fault>>()?;
            let distinct: Vec<&String> = {
                let mut v: Vec<&String> = Vec::new();
                for s in &seen_paths {
                    if !v.contains(&s) {
                        v.push(s);
                    }
                }
                v
            };
            let mut ok_runs = distinct.len() > 1;
            if ok_runs && right {
                for f in frames {
                    if let ShapeData::Corner { a, o, b } = &*f.get()
                        && !alike(angle(*a, *o, *b)?, 90.0)
                    {
                        ok_runs = false;
                        break;
                    }
                }
            }
            if ok_runs {
                paper.acts.push((
                    *when,
                    act_list(vec![
                        Value::Str("run".to_owned()),
                        Value::Str(part.id()),
                        Value::List(seen_paths.into_iter().map(Value::Str).collect()),
                    ]),
                ));
                if matches!(drawn_data, ShapeData::Dot { .. } | ShapeData::Corner { .. }) {
                    let way_pts: Vec<Pt> = frames
                        .iter()
                        .map(|f| {
                            let cur = match &*f.get() {
                                ShapeData::Dot { p } => *p,
                                ShapeData::Corner { o, .. } => *o,
                                _ => Pt::zero(),
                            };
                            let base = match &*frames[0].get() {
                                ShapeData::Dot { p } => *p,
                                ShapeData::Corner { o, .. } => *o,
                                _ => Pt::zero(),
                            };
                            at(cur).sub(at(base))
                        })
                        .collect();
                    for label in labels {
                        let PartShape::Label(ll) = &label.shape else { continue };
                        let hit = match (&ll.target, &drawn_data) {
                            (LabelTarget::Shape(t), _) => {
                                // label target is the part's shape object
                                match &part.shape {
                                    PartShape::Shape(sc) => Rc::ptr_eq(sc, t),
                                    _ => false,
                                }
                            }
                            (LabelTarget::Point(p), ShapeData::Dot { p: dp }) => *p == *dp,
                            _ => false,
                        };
                        if label.first < *when && *when < label.last && hit {
                            paper.acts.push((
                                *when,
                                act_list(vec![
                                    Value::Str("ride".to_owned()),
                                    Value::Str(label.id()),
                                    Value::List(
                                        way_pts
                                            .iter()
                                            .map(|v| {
                                                Value::List(vec![Value::Float(fmt::round_to(v.x, 1)), Value::Float(fmt::round_to(v.y, 1))])
                                            })
                                            .collect(),
                                    ),
                                ]),
                            ));
                        }
                    }
                }
            }
        }
        paper.add(part, &inner, &how);
    }
    // Labels: spots and follow.
    let order_key = |label: &Part| -> i32 {
        if let PartShape::Label(ll) = &label.shape {
            match &ll.target {
                LabelTarget::Point(_) => 0,
                LabelTarget::Shape(s) => match &*s.get() {
                    ShapeData::Dot { .. } => 0,
                    ShapeData::Corner { .. } => 1,
                    ShapeData::Line { .. } | ShapeData::Arrow { .. } => 2,
                    _ => 3,
                },
            }
        } else {
            3
        }
    };
    let mut indexed: Vec<usize> = (0..labels.len()).collect();
    indexed.sort_by_key(|&i| order_key(&labels[i]));
    for &li in &indexed {
        let label = &labels[li];
        let strokes = paper.strokes.clone();
        let spots = spots_for(label, parts, &places, strokes, &at, &outline, &mut marks)?;
        let name_for = label_name_for(label, parts);
        let written = paper.write(label, &spots, &name_for)?;
        if let Some(w) = written {
            follow(label, w, parts, &mut paper, &at, &outline);
        }
    }
    Ok(paper)
}

fn label_name_for(label: &Part, parts: &[Part]) -> String {
    if let PartShape::Label(ll) = &label.shape {
        if let LabelTarget::Shape(t) = &ll.target {
            if let Some(p) = parts.iter().find(|p| matches!(&p.shape, PartShape::Shape(s) if Rc::ptr_eq(s, t))) {
                return p.name.clone();
            }
        }
    }
    String::new()
}

fn others(
    label: &Part,
    points: &[Pt],
    parts: &[Part],
    at: &dyn Fn(Pt) -> Pt,
    outline: &dyn Fn(&ShapeData, i32, bool, &dyn Fn(Pt) -> Pt) -> Result<Vec<Pt>, Fault>,
) -> Vec<Vec<Pt>> {
    let PartShape::Label(ll) = &label.shape else { return Vec::new() };
    let LabelTarget::Shape(target) = &ll.target else { return Vec::new() };
    let mut found: Vec<Vec<Pt>> = Vec::new();
    for p in parts {
        let PartShape::Shape(cell) = &p.shape else { continue };
        if !p.fill || Rc::ptr_eq(cell, target) || !matches!(&*cell.get(), ShapeData::Polygon { .. } | ShapeData::Circle { .. }) {
            continue;
        }
        let mut stages: Vec<(When, ShapeData)> = Vec::new();
        if let Some(PartShape::Shape(d)) = &p.drawn {
            stages.push((p.first, (*d.get()).clone()));
        }
        for (w, m) in &p.moves {
            stages.push((*w, (*m.get()).clone()));
        }
        let untils: Vec<When> = p.moves.iter().map(|(w, _)| *w).chain(std::iter::once(p.last)).collect();
        for ((since, stage), until) in stages.iter().zip(untils.iter()) {
            if *since < label.last && label.first < *until {
                if let Ok(area_stage) = outline(stage, 0, false, at) {
                    if area(&area_stage[..area_stage.len().saturating_sub(1)]) < 0.98 * area(&points[..points.len().saturating_sub(1)]) {
                        found.push(area_stage[..area_stage.len().saturating_sub(1)].to_vec());
                    }
                }
            }
        }
    }
    found
}

fn spots_for<'a>(
    label: &'a Part,
    parts: &'a [Part],
    places: &'a HashMap<usize, Vec<Pt>>,
    strokes: Vec<(Pt, Pt, When, When)>,
    at: &'a dyn Fn(Pt) -> Pt,
    outline: &'a dyn Fn(&ShapeData, i32, bool, &dyn Fn(Pt) -> Pt) -> Result<Vec<Pt>, Fault>,
    _marks: &'a mut HashMap<Pt, i32>,
) -> Result<Box<dyn Fn(f64, f64) -> Spots + 'a>, Fault> {
    let PartShape::Label(ll) = &label.shape else {
        return Ok(Box::new(|_, _| Vec::new()));
    };
    Ok(match &ll.target {
        LabelTarget::Point(p) => {
            let p2 = at(*p);
            let mut lines: Vec<Pt> = Vec::new();
            for (a, b, _, _) in &strokes {
                if a.sub(p2).abs() < 1.0 {
                    lines.push(b.sub(*a));
                }
            }
            for (a, b, _, _) in &strokes {
                if b.sub(p2).abs() < 1.0 {
                    lines.push(a.sub(*b));
                }
            }
            let away = if lines.is_empty() {
                Pt::new(0.0, -1.0)
            } else {
                let mut sum = Pt::zero();
                for d in &lines {
                    if d.abs() > 1e-6 {
                        sum = sum.add(direction(*d)?);
                    }
                }
                sum.neg()
            };
            let first = if away.abs() > 0.05 { away.mul_f(1.0 / away.abs()) } else { Pt::new(0.0, -1.0) };
            Box::new(move |w, h| free_of_fault(around(p2, w, h, &[10.0, 15.0, 22.0, 32.0], first)))
        }
        LabelTarget::Shape(t) => {
            let own_idx = parts.iter().position(|p| matches!(&p.shape, PartShape::Shape(s) if Rc::ptr_eq(s, t)));
            let mut points: Vec<Pt> = own_idx.and_then(|i| places.get(&i).cloned()).unwrap_or_default();
            if let Some(i) = own_idx {
                if !parts[i].moves.is_empty() {
                    let chosen =
                        parts[i].moves.iter().rev().find(|(when, _)| *when < label.first).map(|(_, m)| (*m.get()).clone()).or_else(|| {
                            parts[i].drawn.as_ref().and_then(|d| match d {
                                PartShape::Shape(c) => Some((*c.get()).clone()),
                                PartShape::Label(_) => None,
                            })
                        });
                    if let Some(stage) = chosen {
                        points = outline(&stage, 0, false, at)?;
                    }
                }
            }
            match &*t.get() {
                ShapeData::Dot { .. } => {
                    let p0 = *points.first().unwrap_or(&Pt::zero());
                    Box::new(move |w, h| free_of_fault(around(p0, w, h, &[10.0, 15.0, 22.0, 32.0], Pt::new(0.0, -1.0))))
                }
                ShapeData::Corner { a, o, b } => {
                    let o2 = at(*o);
                    let half = if angle(*a, *o, *b)? < 179.0 {
                        direction(direction(at(*a).sub(o2))?.add(direction(at(*b).sub(o2))?))?
                    } else {
                        Pt::new(0.0, -1.0)
                    };
                    let mid = points.get(points.len() / 2).copied().unwrap_or(o2);
                    let r = mid.sub(o2).abs();
                    Box::new(move |w, h| {
                        let mut out = Vec::new();
                        for reach in (3..93).step_by(6) {
                            for side in [0.0f64, 0.25, -0.25, 0.5, -0.5] {
                                let d = half.mul(rect(1.0, side));
                                out.push(Ok(o2.add(d.mul_f(r + 5.0 + reach as f64 + d.x.abs() * w / 2.0 + d.y.abs() * h / 2.0))));
                            }
                        }
                        out
                    })
                }
                ShapeData::Line { .. } | ShapeData::Arrow { .. } => {
                    let (p0, p1) = (points.first().copied().unwrap_or(Pt::zero()), points.get(1).copied().unwrap_or(Pt::zero()));
                    Box::new(move |w, h| along(p0, p1, w, h))
                }
                ShapeData::Arc { sector: false, .. } => {
                    let pts = points.clone();
                    Box::new(move |w, h| {
                        let mut out = Vec::new();
                        for j in [30usize, 15, 45] {
                            if let (Some(x), Some(y)) = (pts.get(j), pts.get(j + 1)) {
                                out.extend(along(*x, *y, w, h));
                            }
                        }
                        out
                    })
                }
                ShapeData::Arc { turn, sector: true, .. } => {
                    let pts = points.clone();
                    let o2 = *pts.first().unwrap_or(&Pt::zero());
                    let d = if *turn < std::f64::consts::TAU - 0.01 {
                        direction(pts.get(31).copied().unwrap_or(o2).sub(o2))?
                    } else {
                        Pt::new(0.0, -1.0)
                    };
                    let r = pts.get(31).copied().unwrap_or(o2).sub(o2).abs();
                    Box::new(move |w, h| {
                        let inner: Vec<Pt> = pts.get(..pts.len().saturating_sub(1)).map(|v| v.to_vec()).unwrap_or_default();
                        let mut out: Vec<Pt> = within(&inner, w, h).into_iter().filter(|p| inside(*p, &pts)).collect();
                        for reach in [8.0f64, 14.0, 22.0, 32.0, 46.0] {
                            for side in [0.0f64, 0.2, -0.2, 0.4, -0.4] {
                                let dd = d.mul(rect(1.0, side));
                                out.push(o2.add(dd.mul_f(r + reach + d.x.abs() * w / 2.0 + d.y.abs() * h / 2.0)));
                            }
                        }
                        out.extend(within(&inner, w, h));
                        free_of_fault(out)
                    })
                }
                _ => {
                    let pts = points.clone();
                    let others = others(label, &pts, parts, at, outline);
                    Box::new(move |w, h| {
                        let inner: Vec<Pt> = pts.get(..pts.len().saturating_sub(1)).map(|v| v.to_vec()).unwrap_or_default();
                        free_of_fault(own(within(&inner, w, h), &others))
                    })
                }
            }
        }
    })
}

fn follow(
    label: &Part,
    written: Pt,
    parts: &[Part],
    paper: &mut Paper,
    at: &dyn Fn(Pt) -> Pt,
    outline: &dyn Fn(&ShapeData, i32, bool, &dyn Fn(Pt) -> Pt) -> Result<Vec<Pt>, Fault>,
) {
    let PartShape::Label(ll) = &label.shape else { return };
    let LabelTarget::Shape(t) = &ll.target else { return };
    let Some(own) = parts.iter().find(|p| matches!(&p.shape, PartShape::Shape(s) if Rc::ptr_eq(s, t))) else { return };
    if own.moves.is_empty() {
        return;
    }
    let centre = |stage: &ShapeData| -> Pt {
        let pts = outline(stage, 0, false, at).unwrap_or_default();
        if pts.is_empty() {
            return Pt::zero();
        }
        let (x0, y0, x1, y1) = bounds(&pts);
        Pt::new((x0 + x1) / 2.0, (y0 + y1) / 2.0)
    };
    let start_stage = own.moves.iter().rev().find(|(when, _)| *when < label.first).map(|(_, m)| (*m.get()).clone()).or_else(|| {
        own.drawn.as_ref().and_then(|d| match d {
            PartShape::Shape(c) => Some((*c.get()).clone()),
            PartShape::Label(_) => None,
        })
    });
    let Some(start_stage) = start_stage else { return };
    let start = centre(&start_stage);
    let w = width_of(&ll.text, paper.size);
    let h = paper.size * 1.12;
    for (when, stage) in &own.moves {
        if label.first < *when && *when < label.last {
            let way = centre(&(*stage.get()).clone()).sub(start);
            let now = written.add(way);
            paper.taken.push(((now.x - w / 2.0, now.y - h / 2.0, now.x + w / 2.0, now.y + h / 2.0), *when, label.last));
            paper.acts.push((
                *when,
                act_list(vec![
                    Value::Str("move".to_owned()),
                    Value::Str(label.id()),
                    Value::List(vec![Value::Float(fmt::round_to(way.x, 2)), Value::Float(fmt::round_to(way.y, 2)), Value::Int(0)]),
                ]),
            ));
        }
    }
}

pub fn boxes(parts: &[Part], labels: &[Part], room: Rect, size: f64, shrink: f64) -> Result<Paper, Fault> {
    let mut paper = Paper::new(room, size);
    let box_parts: Vec<&Part> =
        parts.iter().filter(|p| matches!(&p.shape, PartShape::Shape(s) if matches!(&*s.get(), ShapeData::Box { .. }))).collect();
    let arrow_parts: Vec<&Part> =
        parts.iter().filter(|p| matches!(&p.shape, PartShape::Shape(s) if matches!(&*s.get(), ShapeData::Arrow { .. }))).collect();
    let index: HashMap<u64, usize> = box_parts
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let PartShape::Shape(s) = &p.shape else { return (0, i) };
            (s.id, i)
        })
        .collect();
    let ways: Vec<(usize, usize)> = arrow_parts
        .iter()
        .filter_map(|p| {
            let PartShape::Shape(s) = &p.shape else { return None };
            let ShapeData::Arrow { a, b } = &*s.get() else { return None };
            let find = |ep: &Endpoint| -> Option<usize> { if let Endpoint::Box(bd) = ep { index.get(&bd.id).copied() } else { None } };
            Some((find(a)?, find(b)?))
        })
        .collect();
    let n = box_parts.len();
    let (x0, y0, x1, y1) = room;
    let middle = Pt::new((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let mut following: HashMap<usize, usize> = HashMap::new();
    for (a, b) in &ways {
        following.insert(*a, *b);
    }
    let mut ring: Vec<usize> = vec![0];
    let mut k = following.get(&0).copied();
    while let Some(kv) = k {
        if ring.contains(&kv) {
            break;
        }
        ring.push(kv);
        k = following.get(&kv).copied();
    }
    let round_ = n > 2 && k == Some(0) && ring.len() == n && ways.len() == n;
    let (cols, rows, ranks): (f64, f64, Option<Vec<Vec<usize>>>) = if round_ {
        let v = if n > 4 { 3.0 } else { 2.4 };
        (v, v, None)
    } else {
        let mut rank = vec![0usize; n];
        for _ in 0..n {
            for (ai, bi) in &ways {
                if *ai < *bi || rank[*ai] < n {
                    let update = *ai != *bi && !ways[..ways.iter().position(|w| *w == (*ai, *bi)).unwrap_or(0)].contains(&(*bi, *ai));
                    if update {
                        rank[*bi] = rank[*bi].max((rank[*ai] + 1).min(n - 1));
                    }
                }
            }
        }
        if ways.is_empty() {
            rank = (0..n).collect();
        }
        let used: Vec<usize> = {
            let mut u = rank.clone();
            u.sort_unstable();
            u.dedup();
            u
        };
        let ranks: Vec<Vec<usize>> = used.iter().map(|r| (0..n).filter(|i| rank[*i] == *r).collect()).collect();
        let across = (x1 - x0) > 1.25 * (y1 - y0);
        let max_len = ranks.iter().map(Vec::len).max().unwrap_or(0) as f64;
        let (cols, rows) = if across { (ranks.len() as f64, max_len) } else { (max_len, ranks.len() as f64) };
        (cols, rows, Some(ranks))
    };
    let share = if !ways.is_empty() { 0.62 * shrink } else { 0.86 };
    let bw = ((x1 - x0) / cols * share).min(270.0);
    let bh = ((y1 - y0) / rows * share).min(108.0);
    let mut middles: Vec<Pt> = vec![Pt::zero(); n];
    if round_ {
        let radius = Pt::new((x1 - x0 - bw) / 2.0, (y1 - y0 - bh) / 2.0);
        for (place, i) in ring.iter().enumerate() {
            let a = -std::f64::consts::PI / 2.0 + std::f64::consts::TAU * place as f64 / n as f64;
            middles[*i] = middle.add(Pt::new(a.cos() * radius.x, a.sin() * radius.y));
        }
    } else if let Some(ranks) = &ranks {
        let across = (x1 - x0) > 1.25 * (y1 - y0);
        for (r, row) in ranks.iter().enumerate() {
            for (c, i) in row.iter().enumerate() {
                let u = (r as f64 + 0.5) / ranks.len() as f64;
                let v = (c as f64 + 0.5) / row.len() as f64;
                middles[*i] = Pt::new(x0 + (x1 - x0) * if across { u } else { v }, y0 + (y1 - y0) * if across { v } else { u });
            }
        }
    }
    for (part, m) in box_parts.iter().zip(middles.iter()) {
        let r = (m.x - bw / 2.0, m.y - bh / 2.0, m.x + bw / 2.0, m.y + bh / 2.0);
        paper.taken.push((r, part.first, part.last));
        let frame = vec![Pt::new(r.0, r.1), Pt::new(r.2, r.1), Pt::new(r.2, r.3), Pt::new(r.0, r.3), Pt::new(r.0, r.1)];
        let PartShape::Shape(cell) = &part.shape else { continue };
        let ShapeData::Box { text } = &*cell.get() else { continue };
        let lines = lines_of(text, bw - 16.0, size);
        let mut fit = size;
        for l in &lines {
            let w1 = width_of(l, 1.0);
            if w1 == 0.0 {
                return Err(Fault::Other("ZeroDivisionError", String::new()));
            }
            fit = fit.min((bw - 14.0) / w1);
        }
        fit = fit.min((bh - 8.0) / (1.2 * lines.len() as f64));
        let mut inner = filled(&part.color, &path(&frame, 2), FAINT) + &format!("<path d=\"{}\" {}/>", path(&frame, 2), look(part, true));
        for (i, l) in lines.iter().enumerate() {
            let offset = (i as f64 - (lines.len() as f64 - 1.0) / 2.0) * fit * 1.2;
            inner.push_str(&words(l, m.add(Pt::new(0.0, offset)), fit, &part.color));
        }
        paper.add(part, &inner, "draw");
    }
    for (part, (a, b)) in arrow_parts.iter().zip(ways.iter()) {
        let d = direction(middles[*b].sub(middles[*a]))?;
        let edge = ((bw / 2.0) / d.x.abs().max(1e-9)).min((bh / 2.0) / d.y.abs().max(1e-9)) + 7.0;
        let side = if ways.contains(&(*b, *a)) { d.mul(Pt::new(0.0, 1.0)).mul_f(9.0) } else { Pt::zero() };
        let ends = vec![middles[*a].add(d.mul_f(edge)).add(side), middles[*b].sub(d.mul_f(edge)).add(side)];
        if dot(ends[1].sub(ends[0]), d) < 12.0 {
            paper.lost.push((*part).clone());
            continue;
        }
        let head_pts = head(ends[0], ends[1], 14.0)?;
        paper.stroke(&ends, part.first, part.last);
        paper.stroke(&head_pts, part.first, part.last);
        let inner =
            format!("<path d=\"{}\" {}/><path d=\"{}\" {}/>", path(&ends, 2), look(part, false), path(&head_pts, 2), look(part, false));
        paper.add(part, &inner, "draw");
        for label in labels {
            if let PartShape::Label(ll) = &label.shape {
                if let LabelTarget::Shape(t) = &ll.target {
                    if let PartShape::Shape(cell) = &part.shape {
                        if Rc::ptr_eq(cell, t) {
                            let ends2 = ends.clone();
                            paper.write(label, &|w, h| along(ends2[0], ends2[1], w, h), &part.name)?;
                        }
                    }
                }
            }
        }
    }
    Ok(paper)
}

pub fn row(part: &Part, marks: &[Part], labels: &[Part], room: Rect, size: f64) -> Result<Paper, Fault> {
    let mut paper = Paper::new(room, size);
    let PartShape::Shape(cell) = &part.shape else { return Ok(paper) };
    let ShapeData::Cells { texts } = &*cell.get() else { return Ok(paper) };
    let texts = texts.clone();
    let (x0, y0, x1, y1) = room;
    let side = ((x1 - x0 - 6.0) / texts.len() as f64).min(y1 - y0 - 2.0 * size * 1.5).min(96.0);
    let left = (x0 + x1 - side * texts.len() as f64) / 2.0;
    let top = (y0 + y1 - side) / 2.0;
    let mut fit = (size * 1.1).min(side * 0.6);
    for t in &texts {
        let w1 = width_of(if t.is_empty() { " " } else { t }, 1.0);
        fit = fit.min((side - 6.0) / w1);
    }
    let frame = |first: i64, last: i64, inset: f64| -> Vec<Pt> {
        let a = left + side * (first as f64 - 1.0) + inset;
        let b = left + side * last as f64 - inset;
        vec![
            Pt::new(a, top + inset),
            Pt::new(b, top + inset),
            Pt::new(b, top + side - inset),
            Pt::new(a, top + side - inset),
            Pt::new(a, top + inset),
        ]
    };
    paper.taken.push(((left, top, left + side * texts.len() as f64, top + side), part.first, part.last));
    let mut lines: Vec<Vec<Pt>> = vec![frame(1, texts.len() as i64, 0.0)];
    for i in 1..texts.len() {
        lines.push(vec![Pt::new(left + side * i as f64, top), Pt::new(left + side * i as f64, top + side)]);
    }
    let mut inner = String::new();
    for l in &lines {
        inner.push_str(&format!("<path d=\"{}\" {}/>", path(l, 2), look(part, true)));
    }
    for (i, t) in texts.iter().enumerate() {
        inner.push_str(&words(t, Pt::new(left + side * (i as f64 + 0.5), top + side / 2.0), fit, &part.color));
    }
    paper.add(part, &inner, "draw");
    for mark in marks {
        let PartShape::Shape(mcell) = &mark.shape else { continue };
        let ShapeData::CellMark { first, last, out, .. } = &*mcell.get() else { continue };
        let (first, last, out) = (*first, *last, *out);
        let mut minner = String::new();
        if out {
            let across = path(
                &[Pt::new(left + side * (first as f64 - 1.0) + 6.0, top + side - 6.0), Pt::new(left + side * last as f64 - 6.0, top + 6.0)],
                2,
            );
            minner.push_str(&format!(
                "<path class=\"area\" d=\"{}Z\" fill=\"var(--ground)\" fill-opacity=\".62\"/><path d=\"{across}\" {}/>",
                path(&frame(first, last, 2.0), 2),
                look(mark, true)
            ));
        } else {
            let points = frame(first, last, 3.0);
            minner.push_str(&filled(&mark.color, &path(&points, 2), FAINT));
            minner.push_str(&format!("<path d=\"{}\" {}/>", path(&points, 2), look(mark, false)));
        }
        paper.add(mark, &minner, "draw");
        let f = frame(first, last, 0.0);
        for label in labels {
            if let PartShape::Label(ll) = &label.shape {
                if let LabelTarget::Shape(t) = &ll.target {
                    if Rc::ptr_eq(mcell, t) {
                        let f2 = f.clone();
                        paper.write(
                            label,
                            &|w, h| {
                                let mut out = Vec::new();
                                if let (Some(a), Some(b)) = (f2.first().copied(), f2.get(1).copied()) {
                                    out.extend(along(a, b, w, h));
                                }
                                if let (Some(a), Some(b)) = (f2.get(2).copied(), f2.get(3).copied()) {
                                    out.extend(along(a, b, w, h));
                                }
                                out
                            },
                            &mark.name,
                        )?;
                    }
                }
            }
        }
    }
    Ok(paper)
}

pub fn bars(bars_list: &[Part], labels: &[Part], room: Rect, size: f64) -> Result<Paper, Fault> {
    let mut paper = Paper::new(room, size);
    let (x0, y0, x1, y1) = room;
    let each = ((x1 - x0) / bars_list.len() as f64).min(170.0);
    let left = (x0 + x1 - each * bars_list.len() as f64) / 2.0;
    let wide = each * 0.56;
    let ground = y1 - size * 1.7;
    let most = bars_list
        .iter()
        .filter_map(|p| match &p.shape {
            PartShape::Shape(s) => match &*s.get() {
                ShapeData::Bar { value, .. } => Some(value.as_f64()),
                _ => None,
            },
            _ => None,
        })
        .fold(f64::NEG_INFINITY, f64::max);
    let most = if most == 0.0 { 1.0 } else { most };
    let high = ground - y0 - size * 1.7;
    for (i, part) in bars_list.iter().enumerate() {
        let PartShape::Shape(s) = &part.shape else { continue };
        let ShapeData::Bar { text, value } = &*s.get() else { continue };
        let (text, value) = (text.clone(), value.as_f64());
        let x = left + each * (i as f64 + 0.5);
        let h = high * value / most;
        let corners = vec![
            Pt::new(x - wide / 2.0, ground),
            Pt::new(x + wide / 2.0, ground),
            Pt::new(x + wide / 2.0, ground - h),
            Pt::new(x - wide / 2.0, ground - h),
        ];
        let flat: Vec<Pt> = corners.iter().map(|p| Pt::new(p.x, ground)).collect();
        let mut inner = filled(&part.color, &path(&corners, 2), FAINT);
        let mut closed = corners.clone();
        closed.push(corners[0]);
        inner.push_str(&format!("<path d=\"{}\" {}/>", path(&closed, 2), look(part, false)));
        let w1 = width_of(&text, 1.0);
        let label_size = if w1 == 0.0 {
            return Err(Fault::Other("ZeroDivisionError", String::new()));
        } else {
            size.min((each - 4.0) / w1)
        };
        inner.push_str(&words(&text, Pt::new(x, ground + size * 0.85), label_size, "white"));
        let mut flat_closed = flat.clone();
        flat_closed.push(flat[0]);
        paper.add(part, &inner, &format!("unfold {}", path(&flat_closed, 2)));
        for label in labels {
            if let PartShape::Label(ll) = &label.shape {
                if let LabelTarget::Shape(t) = &ll.target {
                    if Rc::ptr_eq(s, t) {
                        let w1 = width_of(&ll.text, 1.0);
                        if w1 == 0.0 {
                            return Err(Fault::Other("ZeroDivisionError", String::new()));
                        }
                        let saved = paper.size;
                        paper.size = size.min((each - 4.0) / w1);
                        let spot = Pt::new(x, ground - h - size * 0.8);
                        paper.write(label, &|_, _| vec![Ok(spot)], &part.name)?;
                        paper.size = saved;
                    }
                }
            }
        }
    }
    Ok(paper)
}

const WEIGHTS: &[(&str, f64)] = &[("plane", 5.0), ("boxes", 4.0), ("bars", 3.4), ("cells", 1.6)];

fn weight(kind: &str) -> f64 {
    WEIGHTS.iter().find(|(k, _)| *k == kind).map(|(_, v)| *v).unwrap_or(0.0)
}

pub fn draw(figure: &Figure, w: i64, h: i64) -> Result<(String, Vec<(i64, Vec<Value>)>, Vec<(i64, String)>), Fault> {
    let size = (w.min(h) as f64 * 0.055).clamp(19.0, 36.0);
    let mut acts: Vec<(When, Value)> = figure
        .scenes
        .iter()
        .filter(|(n, _)| *n != 0)
        .map(|(n, at)| (*at, Value::List(vec![Value::Str("scene".to_owned()), Value::Int(*n as i128)])))
        .collect();
    let mut lost: Vec<(i64, String)> = Vec::new();
    let mut scenes_out = String::new();
    for (scene, _) in &figure.scenes {
        let scene_parts: Vec<Part> = figure.parts.iter().filter(|p| p.scene == *scene).cloned().collect();
        let papers = scene_papers(&scene_parts, w, h, size)?;
        scenes_out.push_str(&format!("<g data-scene=\"{scene}\">"));
        for p in &papers {
            for x in &p.shapes {
                scenes_out.push_str(x);
            }
        }
        for p in &papers {
            for x in &p.texts {
                scenes_out.push_str(x);
            }
        }
        scenes_out.push_str("</g>");
        let ends = figure.scenes.iter().find(|(n, _)| *n == scene + 1).map(|(_, at)| *at);
        for p in &papers {
            for act in &p.acts {
                if let Some(e) = ends {
                    if act.0 == e {
                        if let Value::List(items) = &act.1 {
                            if matches!(items.first(), Some(Value::Str(s)) if s == "out") {
                                continue;
                            }
                        }
                    }
                }
                acts.push(act.clone());
            }
        }
        for p in &papers {
            for part in &p.lost {
                let name = match &part.shape {
                    PartShape::Label(l) => l.text.clone(),
                    _ => part.name.clone(),
                };
                lost.push((part.first.0, name));
            }
        }
    }
    acts.sort_by_key(|a| a.0);
    let mut steps: Vec<(i64, Vec<Value>)> = Vec::new();
    for (when, act) in acts {
        if let Some(slot) = steps.iter_mut().find(|(k, _)| *k == when.0) {
            slot.1.push(act);
        } else {
            steps.push((when.0, vec![act]));
        }
    }
    Ok((format!("<svg viewBox=\"0 0 {w} {h}\" fill=\"none\" font-family=\"{FONT}\">{scenes_out}</svg>"), steps, lost))
}

fn scene_papers(parts: &[Part], w: i64, h: i64, size: f64) -> Result<Vec<Paper>, Fault> {
    let labels: Vec<&Part> = parts.iter().filter(|p| matches!(&p.shape, PartShape::Label(_))).collect();
    let is_box_arrow = |p: &Part| matches!(&p.shape, PartShape::Shape(s) if matches!(&*s.get(), ShapeData::Arrow { a, .. } if a.is_box()));
    let box_parts: Vec<&Part> = parts
        .iter()
        .filter(|p| matches!(&p.shape, PartShape::Shape(s) if matches!(&*s.get(), ShapeData::Box { .. })) || is_box_arrow(p))
        .collect();
    let plane_parts: Vec<&Part> = parts.iter().filter(|p| matches!(&p.shape, PartShape::Shape(s) if s.is_plane() || (matches!(&*s.get(), ShapeData::Arrow { .. }) && !is_box_arrow(p)))).collect();
    let loose: Vec<&Part> = labels
        .iter()
        .copied()
        .filter(|l| {
            if let PartShape::Label(ll) = &l.shape {
                match &ll.target {
                    LabelTarget::Point(_) => true,
                    LabelTarget::Shape(t) => plane_parts.iter().any(|p| matches!(&p.shape, PartShape::Shape(s) if Rc::ptr_eq(s, t))),
                }
            } else {
                false
            }
        })
        .collect();
    let bar_parts: Vec<&Part> =
        parts.iter().filter(|p| matches!(&p.shape, PartShape::Shape(s) if matches!(&*s.get(), ShapeData::Bar { .. }))).collect();
    let mut blocks: Vec<(&str, When, Option<&Part>, Vec<&Part>, Vec<&Part>)> = Vec::new();
    let mut plane_all = plane_parts.clone();
    plane_all.extend(loose.iter().copied());
    if !plane_all.is_empty() {
        blocks.push(("plane", plane_all[0].first, None, plane_all, loose));
    }
    if !box_parts.is_empty() {
        blocks.push(("boxes", box_parts[0].first, None, box_parts, labels.clone()));
    }
    if !bar_parts.is_empty() {
        blocks.push(("bars", bar_parts[0].first, None, bar_parts, labels.clone()));
    }
    for p in parts.iter().filter(|p| matches!(&p.shape, PartShape::Shape(s) if matches!(&*s.get(), ShapeData::Cells { .. }))) {
        blocks.push(("cells", p.first, Some(p), Vec::new(), labels.clone()));
    }
    blocks.sort_by_key(|b| b.1);
    let total: f64 = blocks.iter().map(|(k, _, _, _, _)| weight(k)).sum();
    let room_h = h as f64 - GAP as f64 * (blocks.len().saturating_sub(1)) as f64;
    let mut papers: Vec<Paper> = Vec::new();
    let mut top = 0.0f64;
    for (kind, _, cell_part, some, lbls) in &blocks {
        let high = room_h * weight(kind) / total;
        let area = (4.0, top + 4.0, w as f64 - 4.0, top + high - 4.0);
        let best: Paper = match *kind {
            "bars" => bars(
                &some.iter().map(|p| (*p).clone()).collect::<Vec<_>>(),
                &lbls.iter().map(|p| (*p).clone()).collect::<Vec<_>>(),
                area,
                size,
            )?,
            "cells" => {
                let Some(cp_ref) = cell_part else { continue };
                let cp = (*cp_ref).clone();
                let marks: Vec<Part> = parts.iter().filter(|p| matches!(&p.shape, PartShape::Shape(s) if matches!(&*s.get(), ShapeData::CellMark { cells, .. } if Rc::ptr_eq(cells, match &cp.shape { PartShape::Shape(cs) => cs, _ => return false })))).cloned().collect();
                row(&cp, &marks, &lbls.iter().map(|p| (*p).clone()).collect::<Vec<_>>(), area, size)?
            }
            _ => {
                let mut best: Option<Paper> = None;
                for s in [1.0f64, 0.88] {
                    for k in [1.0f64, 0.92, 0.84, 0.76, 0.66, 0.56] {
                        let paper = if *kind == "plane" {
                            plane(
                                &some.iter().map(|p| (*p).clone()).collect::<Vec<_>>(),
                                &lbls.iter().map(|p| (*p).clone()).collect::<Vec<_>>(),
                                area,
                                size * s,
                                k,
                            )?
                        } else {
                            boxes(
                                &some.iter().map(|p| (*p).clone()).collect::<Vec<_>>(),
                                &labels.iter().map(|p| (*p).clone()).collect::<Vec<_>>(),
                                area,
                                size * s,
                                k,
                            )?
                        };
                        if best.as_ref().is_none_or(|b| paper.lost.len() < b.lost.len()) {
                            best = Some(paper);
                        }
                        if best.as_ref().is_some_and(|b| b.lost.is_empty()) {
                            break;
                        }
                    }
                    if best.as_ref().is_some_and(|b| b.lost.is_empty()) {
                        break;
                    }
                }
                best.unwrap_or_else(|| Paper::new(area, size))
            }
        };
        papers.push(best);
        top += high + GAP as f64;
    }
    Ok(papers)
}
