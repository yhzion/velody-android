//! The `do_*` methods: points, lines, shapes, and what happens to them.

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
    reason = "pure reckoning over figure coordinates and canvas indices; bounds come from the parsed figure and the byte-for-byte parity tests"
)]

use super::figure::{Bind, Figure};
use super::fmt;
use super::shapes::*;
use std::rc::Rc;

impl Figure {
    // -- reading a `**look` / text default helpers
    pub fn look_for(&self, b: &Bind, defined: &[&str]) -> Result<Vec<(String, Value)>, Fault> {
        b.look(defined)
    }

    pub fn do_point(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(2)?;
        b.check_kw(&["x", "y"])?;
        let x = number_f64(&b.take(0, "x")?)?;
        let y = number_f64(&b.take(1, "y")?)?;
        Ok(Value::Complex(Pt::new(x, y)))
    }

    pub fn do_mid(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_kw(&[])?;
        let line = self.line_of(&b.rest_pos(0))?;
        let ShapeData::Line { a, b: bb, .. } = line else {
            return Err(Fault::wrong("a line is needed: two points, or a segment or line"));
        };
        Ok(Value::Complex(a.add(bb).mul_f(0.5)))
    }

    pub fn do_between(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        b.check_kw(&["a", "b", "ratio"])?;
        let a = py_point(&b.take(0, "a")?)?;
        let bb = py_point(&b.take(1, "b")?)?;
        let ratio = number_f64(&b.take(2, "ratio")?)?;
        Ok(Value::Complex(a.add(bb.sub(a).mul_f(ratio))))
    }

    pub fn do_foot(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_kw(&["p"])?;
        let p = py_point(&b.take(0, "p")?)?;
        let line = self.line_of(&b.rest_pos(1))?;
        let ShapeData::Line { a, b: bb, .. } = line else {
            return Err(Fault::wrong("a line is needed: two points, or a segment or line"));
        };
        let d = direction(bb.sub(a))?;
        Ok(Value::Complex(a.add(d.mul_f(dot(p.sub(a), d)))))
    }

    pub fn do_on_shape(&self, circle: &Shape, degrees: Value) -> Result<Value, Fault> {
        let ShapeData::Circle { o, r } = &*circle.get() else {
            return Err(Fault::wrong("on(circle, degrees) needs a circle"));
        };
        let deg = number_f64(&degrees)?;
        Ok(Value::Complex(o.add(rect(r.as_f64(), deg.to_radians()))))
    }

    pub fn do_on(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(2)?;
        b.check_kw(&["circle", "degrees"])?;
        let circle = b.take(0, "circle")?;
        let degrees = b.take(1, "degrees")?;
        let Value::Shape(s) = circle else {
            return Err(Fault::wrong("on(circle, degrees) needs a circle"));
        };
        self.do_on_shape(&s, degrees)
    }

    pub fn do_turn(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        b.check_kw(&["p", "around", "degrees"])?;
        let p = py_point(&b.take(0, "p")?)?;
        let around = py_point(&b.take(1, "around")?)?;
        let deg = number_f64(&b.take(2, "degrees")?)?;
        Ok(Value::Complex(around.add(p.sub(around).mul(rect(1.0, deg.to_radians())))))
    }

    pub fn do_shift(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        b.check_kw(&["p", "dx", "dy"])?;
        let p = py_point(&b.take(0, "p")?)?;
        let dx = number_f64(&b.take(1, "dx")?)?;
        let dy = number_f64(&b.take(2, "dy")?)?;
        Ok(Value::Complex(p.add(Pt::new(dx, dy))))
    }

    pub fn do_mirror(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_kw(&["p"])?;
        let p = py_point(&b.take(0, "p")?)?;
        // do_foot(p, *line) with the original p value (not re-checked).
        let line = self.line_of(&b.rest_pos(1))?;
        let ShapeData::Line { a, b: bb, .. } = line else {
            return Err(Fault::wrong("a line is needed: two points, or a segment or line"));
        };
        let d = direction(bb.sub(a))?;
        let foot = a.add(d.mul_f(dot(p.sub(a), d)));
        Ok(Value::Complex(foot.mul_f(2.0).sub(p)))
    }

    pub fn do_center(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(1)?;
        b.check_kw(&["shape"])?;
        let v = b.take(0, "shape")?;
        if let Value::Shape(s) = &v {
            match &*s.get() {
                ShapeData::Polygon { corners, .. } => return Ok(Value::Complex(centroid(corners))),
                ShapeData::Circle { o, .. } | ShapeData::Arc { o, .. } => return Ok(Value::Complex(*o)),
                _ => {}
            }
        }
        Err(Fault::wrong("center() needs a polygon or a circle"))
    }

    pub fn do_meet(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        b.check_kw(&["a", "b", "near"])?;
        let a = b.take(0, "a")?;
        let bb = b.take(1, "b")?;
        let near = b.take_default(2, "near", Value::None)?;
        self.meet_values(&a, &bb, if matches!(near, Value::None) { None } else { Some(near) })
    }

    fn meet_values(&mut self, a: &Value, b: &Value, near: Option<Value>) -> Result<Value, Fault> {
        let a_shape = a.as_shape().cloned();
        let b_shape = b.as_shape().cloned();
        let found: Vec<Pt> = match (&a_shape, &b_shape) {
            (Some(sa), Some(sb)) => {
                let (da, db) = ((*sa.get()).clone(), (*sb.get()).clone());
                match (&da, &db) {
                    (ShapeData::Line { a: aa, b: ab, .. }, ShapeData::Line { a: ba, b: bb, .. }) => {
                        let d = ab.sub(*aa);
                        let e = bb.sub(*ba);
                        if cross(direction(d)?, direction(e)?).abs() < NEAR {
                            return Err(Fault::wrong("these lines are parallel, they do not meet"));
                        }
                        vec![aa.add(d.mul_f(cross(ba.sub(*aa), e)).div(Pt::new(cross(d, e), 0.0))?)]
                    }
                    (ShapeData::Circle { .. }, ShapeData::Line { .. }) | (ShapeData::Line { .. }, ShapeData::Circle { .. }) => {
                        let circle = if matches!(da, ShapeData::Circle { .. }) { &da } else { &db };
                        let line = if matches!(da, ShapeData::Line { .. }) { &da } else { &db };
                        let (ShapeData::Circle { o, r }, ShapeData::Line { a: la, b: lb, .. }) = (circle, line) else {
                            return Err(Fault::wrong("meet() needs lines or circles"));
                        };
                        // do_foot(circle.o, line) via the segment form.
                        let d = direction(lb.sub(*la))?;
                        let foot = la.add(d.mul_f(dot(o.sub(*la), d)));
                        let half = r.as_f64().powf(2.0) - foot.sub(*o).abs().powf(2.0);
                        if half < -NEAR {
                            return Err(Fault::wrong("the line passes the circle by"));
                        }
                        let s = half.max(0.0).sqrt();
                        vec![foot.sub(d.mul_f(s)), foot.add(d.mul_f(s))]
                    }
                    (ShapeData::Circle { o: oa, r: ra }, ShapeData::Circle { o: ob, r: rb }) => {
                        let (ra, rb) = (ra.as_f64(), rb.as_f64());
                        let apart = ob.sub(*oa).abs();
                        if !((ra - rb).abs() - NEAR <= apart && apart <= ra + rb + NEAR) || apart < NEAR {
                            return Err(Fault::wrong("these circles do not meet"));
                        }
                        let along = (ra.powf(2.0) - rb.powf(2.0) + apart.powf(2.0)) / (2.0 * apart);
                        let d = direction(ob.sub(*oa))?;
                        let up = (ra.powf(2.0) - along.powf(2.0)).max(0.0).sqrt();
                        vec![oa.add(d.mul(Pt::new(along, up))), oa.add(d.mul(Pt::new(along, -up)))]
                    }
                    _ => return Err(Fault::wrong("meet() needs lines or circles")),
                }
            }
            _ => return Err(Fault::wrong("meet() needs lines or circles")),
        };
        if let Some(near_v) = near {
            let np = py_point(&near_v)?;
            let best = found
                .iter()
                .min_by(|x, y| x.sub(np).abs().partial_cmp(&y.sub(np).abs()).unwrap_or(std::cmp::Ordering::Equal))
                .copied()
                .unwrap_or(Pt::zero());
            return Ok(Value::Complex(best));
        }
        if found.len() == 1 { Ok(Value::Complex(found[0])) } else { Ok(Value::List(found.iter().map(|p| Value::Complex(*p)).collect())) }
    }

    pub fn do_corner(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(2)?;
        b.check_kw(&["shape", "n"])?;
        let shape = b.take(0, "shape")?;
        let n = b.take(1, "n")?;
        if let Value::Shape(s) = &shape {
            if let ShapeData::Polygon { corners, .. } = &*s.get() {
                let nf = n.as_float();
                if let Some(nf) = nf {
                    if nf >= 1.0 && nf <= corners.len() as f64 {
                        let idx = (nf as i128) - 1;
                        if let Some(p) = corners.get(idx as usize) {
                            return Ok(Value::Complex(*p));
                        }
                    }
                }
            }
        }
        Err(Fault::wrong("there is no such corner"))
    }
}

impl Figure {
    fn text_default(&self, b: &Bind, idx: usize) -> Result<Value, Fault> {
        b.take_default(idx, "text", Value::Str(String::new()))
    }

    pub fn do_dot(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(2)?;
        let p = py_point(&b.take(0, "p")?)?;
        let text = self.text_default(b, 1)?;
        let look = self.look_for(b, &["p", "text"])?;
        self.put(PartShape::Shape(ShapeCell::new(ShapeData::Dot { p }).into()), &look)?;
        if text.truthy() {
            self.do_label(Value::Complex(p), text, Value::Str(String::new()))?;
        }
        Ok(Value::Complex(p))
    }

    pub fn do_segment(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        let a = b.take(0, "a")?;
        let bb = b.take(1, "b")?;
        let text = self.text_default(b, 2)?;
        let look = self.look_for(b, &["a", "b", "text"])?;
        let line = self.line_of(&[a.clone(), bb.clone()])?;
        let ShapeData::Line { a: la, b: lb, .. } = line else {
            return Err(Fault::wrong("a line is needed: two points, or a segment or line"));
        };
        let shape: Shape = ShapeCell::new(ShapeData::Line { a: la, b: lb, endless: false }).into();
        self.drawn(shape, &text, &look)
    }

    pub fn do_line(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        let a = b.take(0, "a")?;
        let bb = b.take(1, "b")?;
        let text = self.text_default(b, 2)?;
        let look = self.look_for(b, &["a", "b", "text"])?;
        let line = self.line_of(&[a.clone(), bb.clone()])?;
        let ShapeData::Line { a: la, b: lb, .. } = line else {
            return Err(Fault::wrong("a line is needed: two points, or a segment or line"));
        };
        let shape: Shape = ShapeCell::new(ShapeData::Line { a: la, b: lb, endless: true }).into();
        self.drawn(shape, &text, &look)
    }

    pub fn do_parallel(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_kw(&["p"])?;
        let p = py_point(&b.take(0, "p")?)?;
        let line = self.line_of(&b.rest_pos(1))?;
        let ShapeData::Line { a, b: bb, .. } = line else {
            return Err(Fault::wrong("a line is needed: two points, or a segment or line"));
        };
        let look = self.look_for(b, &["p"])?;
        let shape: Shape = ShapeCell::new(ShapeData::Line { a: p, b: p.add(direction(bb.sub(a))?.mul_f(SHORT)), endless: true }).into();
        self.put(PartShape::Shape(shape.clone()), &look)?;
        Ok(Value::Shape(shape))
    }

    pub fn do_perpendicular(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_kw(&["p"])?;
        let p = py_point(&b.take(0, "p")?)?;
        let line = self.line_of(&b.rest_pos(1))?;
        let ShapeData::Line { a, b: bb, .. } = line else {
            return Err(Fault::wrong("a line is needed: two points, or a segment or line"));
        };
        let look = self.look_for(b, &["p"])?;
        let shape: Shape =
            ShapeCell::new(ShapeData::Line { a: p, b: p.add(direction(bb.sub(a))?.mul_f(SHORT).mul(Pt::new(0.0, 1.0))), endless: true })
                .into();
        self.put(PartShape::Shape(shape.clone()), &look)?;
        Ok(Value::Shape(shape))
    }

    fn polygon_from(&mut self, corners: &[Value], text: &Value, look: &[(String, Value)]) -> Result<Value, Fault> {
        if corners.len() < 3 {
            return Err(Fault::wrong("these corners make no area"));
        }
        let mut pts: Vec<Pt> = Vec::new();
        for c in corners {
            pts.push(py_point(c)?);
        }
        if area(&pts) < NEAR {
            return Err(Fault::wrong("these corners make no area"));
        }
        let shape: Shape = ShapeCell::new(ShapeData::Polygon { corners: pts, unfolds: false }).into();
        self.drawn(shape, text, look)
    }

    pub fn do_polygon(&mut self, b: &Bind) -> Result<Value, Fault> {
        // *corners, text="", **look (text is keyword-only)
        let text = b.take_default(usize::MAX, "text", Value::Str(String::new())).unwrap_or(Value::Str(String::new()));
        let look = self.look_for(b, &["text"])?;
        let mut corners: Vec<Value> = b.rest_pos(0).to_vec();
        if corners.len() == 1 {
            if let Value::List(v) = &corners[0] {
                corners = v.clone();
            }
        }
        self.polygon_from(&corners, &text, &look)
    }

    pub fn do_square(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(4)?;
        let a = b.take(0, "a")?;
        let bb = b.take(1, "b")?;
        let away = b.take_default(2, "away", Value::None)?;
        let text = self.text_default(b, 3)?;
        let look = self.look_for(b, &["a", "b", "away", "text"])?;
        self.do_regular_values(a, bb, Value::Int(4), away, text, look)
    }

    pub fn do_regular(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(5)?;
        let a = b.take(0, "a")?;
        let bb = b.take(1, "b")?;
        let n = b.take(2, "n")?;
        let away = b.take_default(3, "away", Value::None)?;
        let text = self.text_default(b, 4)?;
        let look = self.look_for(b, &["a", "b", "n", "away", "text"])?;
        self.do_regular_values(a, bb, n, away, text, look)
    }

    fn do_regular_values(
        &mut self,
        a: Value,
        b: Value,
        n: Value,
        away: Value,
        text: Value,
        look: Vec<(String, Value)>,
    ) -> Result<Value, Fault> {
        let n = py_int(&py_number(&n)?)?;
        if !(3..=24).contains(&n) {
            return Err(Fault::wrong("3 to 24 sides"));
        }
        let n = n as usize;
        let line = self.line_of(&[a.clone(), b.clone()])?;
        let ShapeData::Line { b: lb, .. } = line else { return Err(Fault::wrong("a line is needed: two points, or a segment or line")) };
        let ap = py_point(&a)?;
        let side = lb.sub(ap);
        let way_sign = if matches!(away, Value::None) || cross(side, py_point(&away)?.sub(ap)) < 0.0 { 1.0 } else { -1.0 };
        let mut corners = vec![ap, lb];
        for k in 1..(n - 1) {
            let last = *corners.last().unwrap_or(&Pt::zero());
            corners.push(last.add(side.mul(rect(1.0, way_sign * k as f64 * std::f64::consts::TAU / n as f64))));
        }
        let mut look2 = vec![("fill".to_owned(), Value::Bool(true))];
        look2.extend(look);
        let shape: Shape = ShapeCell::new(ShapeData::Polygon { corners, unfolds: true }).into();
        self.drawn(shape, &text, &look2)
    }

    pub fn do_circle(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        let o = py_point(&b.take(0, "o")?)?;
        let r_arg = b.take(1, "r")?;
        let text = self.text_default(b, 2)?;
        let look = self.look_for(b, &["o", "r", "text"])?;
        let r: Num = if let Some(p) = r_arg.as_point() {
            Num::Float(p.sub(o).abs())
        } else {
            match py_number(&r_arg)? {
                Value::Int(i) => Num::Int(i),
                Value::Float(f) => Num::Float(f),
                _ => return Err(Fault::wrong("a number is needed")),
            }
        };
        if r.as_f64() < NEAR {
            return Err(Fault::wrong("a circle needs a radius"));
        }
        let shape: Shape = ShapeCell::new(ShapeData::Circle { o, r }).into();
        self.drawn(shape, &text, &look)
    }

    pub fn do_circumcircle(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        let a = b.take(0, "a")?;
        let bb = b.take(1, "b")?;
        let c = b.take(2, "c")?;
        let look = self.look_for(b, &["a", "b", "c"])?;
        let ap = py_point(&a)?;
        let bp = py_point(&bb)?;
        let cp = py_point(&c)?;
        let side = ShapeData::Line { a: ap, b: bp, endless: false };
        let other = ShapeData::Line { a: bp, b: cp, endless: false };
        let mut lines: Vec<ShapeData> = Vec::new();
        for l in [&side, &other] {
            let ShapeData::Line { a: la, b: lb, .. } = l else { continue };
            let m = la.add(*lb).mul_f(0.5);
            lines.push(ShapeData::Line { a: m, b: m.add(lb.sub(*la).mul(Pt::new(0.0, 1.0))), endless: true });
        }
        let o = self.meet_values(
            &Value::Shape({
                let s: Shape = ShapeCell::new(lines[0].clone()).into();
                s
            }),
            &Value::Shape({
                let s: Shape = ShapeCell::new(lines[1].clone()).into();
                s
            }),
            None,
        )?;
        let op = py_point(&o)?;
        let shape: Shape = ShapeCell::new(ShapeData::Circle { o: op, r: Num::Float(ap.sub(op).abs()) }).into();
        self.put(PartShape::Shape(shape.clone()), &look)?;
        Ok(Value::Shape(shape))
    }

    fn do_arc_values(
        &mut self,
        o: Value,
        a: Value,
        b: Value,
        text: Value,
        sector: bool,
        look: Vec<(String, Value)>,
    ) -> Result<Value, Fault> {
        let op = py_point(&o)?;
        let ap = py_point(&a)?;
        let bp = py_point(&b)?;
        let start = direction(ap.sub(op))?.phase();
        let turn = (direction(bp.sub(op))?.phase() - start).rem_euclid(std::f64::consts::TAU);
        let shape: Shape = ShapeCell::new(ShapeData::Arc {
            o: op,
            r: Num::Float(ap.sub(op).abs()),
            start,
            turn: if turn == 0.0 { std::f64::consts::TAU } else { turn },
            sector,
        })
        .into();
        self.drawn(shape, &text, &look)
    }

    pub fn do_arc(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(5)?;
        let o = b.take(0, "o")?;
        let a = b.take(1, "a")?;
        let bb = b.take(2, "b")?;
        let text = self.text_default(b, 3)?;
        let sector = b.take_default(4, "sector", Value::Bool(false))?.truthy();
        let look = self.look_for(b, &["o", "a", "b", "text", "sector"])?;
        self.do_arc_values(o, a, bb, text, sector, look)
    }

    pub fn do_sector(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(4)?;
        let o = b.take(0, "o")?;
        let a = b.take(1, "a")?;
        let bb = b.take(2, "b")?;
        let text = self.text_default(b, 3)?;
        let mut look = vec![("fill".to_owned(), Value::Bool(true))];
        look.extend(self.look_for(b, &["o", "a", "b", "text"])?);
        self.do_arc_values(o, a, bb, text, true, look)
    }

    pub fn do_half(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(2)?;
        let circle = b.take(0, "circle")?;
        let towards = b.take(1, "towards")?;
        let look = self.look_for(b, &["circle", "towards"])?;
        let Value::Shape(s) = circle else {
            return Err(Fault::wrong("half(circle, towards=point) needs a circle"));
        };
        let ShapeData::Circle { o, r } = &*s.get() else {
            return Err(Fault::wrong("half(circle, towards=point) needs a circle"));
        };
        let facing = direction(py_point(&towards)?.sub(*o))?.phase();
        let mut look2 = vec![("fill".to_owned(), Value::Bool(true))];
        look2.extend(look);
        let shape: Shape = ShapeCell::new(ShapeData::Arc {
            o: *o,
            r: *r,
            start: facing - std::f64::consts::PI / 2.0,
            turn: std::f64::consts::PI,
            sector: true,
        })
        .into();
        self.put(PartShape::Shape(shape.clone()), &look2)?;
        Ok(Value::Shape(shape))
    }

    pub fn do_angle(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(4)?;
        let a = b.take(0, "a")?;
        let o = b.take(1, "o")?;
        let bb = b.take(2, "b")?;
        let text = self.text_default(b, 3)?;
        let look = self.look_for(b, &["a", "o", "b", "text"])?;
        angle(py_point(&a)?, py_point(&o)?, py_point(&bb)?)?;
        let shape: Shape = ShapeCell::new(ShapeData::Corner { a: py_point(&a)?, o: py_point(&o)?, b: py_point(&bb)? }).into();
        self.drawn(shape, &text, &look)
    }

    pub fn do_right(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        let a = b.take(0, "a")?;
        let o = b.take(1, "o")?;
        let bb = b.take(2, "b")?;
        let look = self.look_for(b, &["a", "o", "b"])?;
        let ang = angle(py_point(&a)?, py_point(&o)?, py_point(&bb)?)?;
        if !alike(ang, 90.0) {
            return Err(Fault::wrong(format!("this angle is {} degrees, no right angle", fmt::fixed(ang, 1))));
        }
        let shape: Shape = ShapeCell::new(ShapeData::Corner { a: py_point(&a)?, o: py_point(&o)?, b: py_point(&bb)? }).into();
        self.put(PartShape::Shape(shape.clone()), &look)?;
        Ok(Value::Shape(shape))
    }
}

impl Figure {
    pub fn do_tiles(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        let shape_v = b.take(0, "shape")?;
        let across_v = b.take(1, "across")?;
        let up_v = b.take_default(2, "up", Value::None)?;
        let look = self.look_for(b, &["shape", "across", "up"])?;
        let across = py_int(&py_number(&across_v)?)?;
        let up = py_int(&py_number(if matches!(up_v, Value::None) { &across_v } else { &up_v })?)?;
        let Value::Shape(shape) = &shape_v else {
            return Err(Fault::wrong("tiles(shape, across, up) needs a shape of four corners and at most 12 by 12 pieces"));
        };
        let ShapeData::Polygon { corners, .. } = &*shape.get() else {
            return Err(Fault::wrong("tiles(shape, across, up) needs a shape of four corners and at most 12 by 12 pieces"));
        };
        if corners.len() != 4 || !(1..=12).contains(&across) || !(1..=12).contains(&up) {
            return Err(Fault::wrong("tiles(shape, across, up) needs a shape of four corners and at most 12 by 12 pieces"));
        }
        let (a, bb, c, d) = (corners[0], corners[1], corners[2], corners[3]);
        if (a.add(c).sub(bb).sub(d)).abs() > NEAR * (1.0f64).max(c.sub(a).abs()) {
            return Err(Fault::wrong("only a square, rectangle or parallelogram can be cut into equal tiles"));
        }
        let u = bb.sub(a).div(Pt::new(across as f64, 0.0))?;
        let v = d.sub(a).div(Pt::new(up as f64, 0.0))?;
        let mut pieces: Vec<Vec<Pt>> = Vec::new();
        for j in 0..up as usize {
            for i in 0..across as usize {
                pieces.push(vec![
                    a.add(u.mul_f(i as f64)).add(v.mul_f(j as f64)),
                    a.add(u.mul_f((i + 1) as f64)).add(v.mul_f(j as f64)),
                    a.add(u.mul_f((i + 1) as f64)).add(v.mul_f((j + 1) as f64)),
                    a.add(u.mul_f(i as f64)).add(v.mul_f((j + 1) as f64)),
                ]);
            }
        }
        let here_idx = self.here(&shape_v)?;
        let color = self.parts[here_idx].color.clone();
        let mut look2 = vec![("color".to_owned(), Value::Str(color)), ("fill".to_owned(), Value::Bool(true))];
        look2.extend(look);
        let tiles: Shape = ShapeCell::new(ShapeData::Tiles { corners: pieces, across: across as i64, up: up as i64 }).into();
        self.put(PartShape::Shape(tiles.clone()), &look2)?;
        Ok(Value::Shape(tiles))
    }

    pub fn do_cells(&mut self, b: &Bind) -> Result<Value, Fault> {
        let look = self.look_for(b, &[])?;
        let mut texts: Vec<Value> = b.rest_pos(0).to_vec();
        if texts.len() == 1 {
            if let Value::List(v) = &texts[0] {
                texts = v.clone();
            }
        }
        if !(1..=16).contains(&texts.len()) {
            return Err(Fault::wrong("1 to 16 cells"));
        }
        let plain: Vec<String> = texts.iter().map(plain).collect();
        let shape: Shape = ShapeCell::new(ShapeData::Cells { texts: plain }).into();
        self.put(PartShape::Shape(shape.clone()), &look)?;
        Ok(Value::Shape(shape))
    }

    fn cells_mark(
        &mut self,
        cells: Value,
        first: Value,
        last: Value,
        out: bool,
        text: Value,
        look: Vec<(String, Value)>,
    ) -> Result<Value, Fault> {
        let first_i = py_int(&py_number(&first)?)?;
        let last_i = if matches!(last, Value::None) { first_i } else { py_int(&py_number(&last)?)? };
        let Value::Shape(cells_shape) = &cells else {
            return Err(Fault::wrong("there are no such cells; the first one is 1"));
        };
        let ShapeData::Cells { texts } = &*cells_shape.get() else {
            return Err(Fault::wrong("there are no such cells; the first one is 1"));
        };
        if !(1..=last_i).contains(&first_i) || last_i > texts.len() as i128 || first_i > last_i {
            return Err(Fault::wrong("there are no such cells; the first one is 1"));
        }
        let shape: Shape =
            ShapeCell::new(ShapeData::CellMark { cells: (*cells_shape).clone(), first: first_i as i64, last: last_i as i64, out }).into();
        self.drawn(shape, &text, &look)
    }

    pub fn do_mark(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(4)?;
        let cells = b.take(0, "cells")?;
        let first = b.take(1, "first")?;
        let mut last = b.take_default(2, "last", Value::None)?;
        let mut text = self.text_default(b, 3)?;
        if let Value::Str(s) = last.clone() {
            last = Value::None;
            text = Value::Str(s);
        }
        let mut look = vec![("color".to_owned(), Value::Str("yellow".to_owned()))];
        look.extend(self.look_for(b, &["cells", "first", "last", "text"])?);
        self.cells_mark(cells, first, last, false, text, look)
    }

    pub fn do_cross(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        let cells = b.take(0, "cells")?;
        let first = b.take(1, "first")?;
        let last = b.take_default(2, "last", Value::None)?;
        let mut look = vec![("color".to_owned(), Value::Str("gray".to_owned()))];
        look.extend(self.look_for(b, &["cells", "first", "last"])?);
        self.cells_mark(cells, first, last, true, Value::Str(String::new()), look)
    }

    pub fn do_box(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(1)?;
        let text = b.take(0, "text")?;
        let look = self.look_for(b, &["text"])?;
        let shape: Shape = ShapeCell::new(ShapeData::Box { text: plain(&text) }).into();
        self.put(PartShape::Shape(shape.clone()), &look)?;
        Ok(Value::Shape(shape))
    }

    pub fn do_arrow(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        let a = b.take(0, "a")?;
        let bb = b.take(1, "b")?;
        let text = self.text_default(b, 2)?;
        let look = self.look_for(b, &["a", "b", "text"])?;
        let a_box = matches!(&a, Value::Shape(s) if matches!(&*s.get(), ShapeData::Box { .. }));
        let b_box = matches!(&bb, Value::Shape(s) if matches!(&*s.get(), ShapeData::Box { .. }));
        if a_box != b_box {
            return Err(Fault::wrong("an arrow goes from point to point or from box to box"));
        }
        let same = match (&a, &bb) {
            (Value::Shape(s1), Value::Shape(s2)) => Rc::ptr_eq(s1, s2),
            (Value::Complex(p1), Value::Complex(p2)) => p1 == p2,
            _ => false,
        };
        if same {
            return Err(Fault::wrong("an arrow goes from point to point or from box to box"));
        }
        let ep = |v: &Value| -> Result<Endpoint, Fault> {
            if let Value::Shape(s) = v {
                if let ShapeData::Box { text } = &*s.get() {
                    return Ok(Endpoint::Box(BoxData { text: text.clone(), id: s.id }));
                }
            }
            Ok(Endpoint::Point(py_point(v)?))
        };
        if !a_box {
            self.line_of(&[a.clone(), bb.clone()])?;
        }
        let shape: Shape = ShapeCell::new(ShapeData::Arrow { a: ep(&a)?, b: ep(&bb)? }).into();
        self.drawn(shape, &text, &look)
    }

    pub fn do_bar(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        let text = b.take(0, "text")?;
        let value = b.take(1, "value")?;
        let shown = b.take_default(2, "shown", Value::Str(String::new()))?;
        let look = self.look_for(b, &["text", "value", "shown"])?;
        if number_f64(&value)? < 0.0 {
            return Err(Fault::wrong("a bar cannot be less than nothing"));
        }
        let label = if shown.truthy() {
            shown.clone()
        } else {
            let r = match &value {
                Value::Int(i) => Value::Int(*i),
                Value::Float(f) => Value::Float(fmt::round_to(*f, 1)),
                _ => Value::Str(String::new()),
            };
            Value::Str(fmt::comma_general(r.as_float().unwrap_or(0.0), 10))
        };
        let mut look2 = vec![("color".to_owned(), Value::Str("blue".to_owned())), ("fill".to_owned(), Value::Bool(true))];
        look2.extend(look);
        let shape: Shape = ShapeCell::new(ShapeData::Bar {
            text: plain(&text),
            value: match py_number(&value)? {
                Value::Int(i) => Num::Int(i),
                Value::Float(f) => Num::Float(f),
                _ => return Err(Fault::wrong("a number is needed")),
            },
        })
        .into();
        self.drawn(shape, &label, &look2)
    }

    pub fn do_label(&mut self, target: Value, text: Value, color: Value) -> Result<Value, Fault> {
        let ok = match &target {
            Value::Complex(_) => true,
            Value::Shape(s) => !matches!(&*s.get(), ShapeData::Cells { .. } | ShapeData::Box { .. } | ShapeData::Tiles { .. }),
            _ => false,
        };
        if !ok {
            return Err(Fault::wrong("label(thing, text) needs a point or a shape without words of its own"));
        }
        let own_color: Option<String> = match &target {
            Value::Complex(_) => self.part_of_idx(&target).map(|i| self.parts[i].color.clone()),
            Value::Shape(_) => Some(self.parts[self.here(&target)?].color.clone()),
            _ => None,
        };
        if let Some(idx) = self.label_of(&target, None) {
            let when = self.when();
            self.parts[idx].last = when;
        }
        let use_color = if color.truthy() { color.clone() } else { Value::Str(own_color.unwrap_or_else(|| "white".to_owned())) };
        let label_target = match &target {
            Value::Complex(p) => LabelTarget::Point(*p),
            Value::Shape(s) => LabelTarget::Shape(s.clone()),
            _ => return Err(Fault::wrong("label(thing, text) needs a point or a shape without words of its own")),
        };
        let label = LabelData { target: label_target, text: plain(&text) };
        self.put(PartShape::Label(label), &[("color".to_owned(), use_color)])?;
        Ok(Value::None)
    }

    pub fn do_label_value(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        let target = b.take(0, "target")?;
        let text = b.take(1, "text")?;
        let color = b.take_default(2, "color", Value::Str(String::new()))?;
        b.check_kw(&["target", "text", "color"])?;
        self.do_label(target, text, color)
    }
}
