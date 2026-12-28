//! What happens to shapes on the board, and what can be measured.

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

use crate::py::text;

use super::figure::{Bind, Figure};
use super::fmt;
use super::shapes::*;

impl Figure {
    pub fn do_scene(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(0)?;
        b.check_kw(&[])?;
        if self.parts.iter().any(|p| p.scene == self.scene) {
            let when = self.when();
            for part in &mut self.parts {
                if when < part.last {
                    part.last = when;
                }
            }
            self.scene += 1;
            self.scenes.push((self.scene, when));
        }
        Ok(Value::None)
    }

    pub fn do_hide(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_kw(&[])?;
        for shape in b.rest_pos(0) {
            let when = self.when();
            {
                let idx = self.here(&shape)?;
                self.parts[idx].last = when;
            }
            if let Some(idx) = self.label_of(&shape, None) {
                self.parts[idx].last = when;
            }
        }
        Ok(Value::None)
    }

    fn go(&mut self, part_idx: usize, there: ShapeData) -> Result<(), Fault> {
        let there_cell: Shape = ShapeCell::new(there).into();
        let new_data = there_cell.data.borrow().clone();
        if let PartShape::Shape(s) = &self.parts[part_idx].shape {
            *s.data.borrow_mut() = new_data;
        }
        let when = self.when();
        self.parts[part_idx].moves.push((when, there_cell));
        Ok(())
    }

    fn rigid(&self, start: Value, end: Value, degrees: Value) -> Result<Box<dyn Fn(Pt) -> Pt>, Fault> {
        let turn = rect(1.0, number_f64(&degrees)?.to_radians());
        let sp = py_point(&start)?;
        let ep = py_point(&end)?;
        Ok(Box::new(move |p: Pt| ep.add(p.sub(sp).mul(turn))))
    }

    pub fn do_move(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(4)?;
        let shape = b.take(0, "shape")?;
        let start = b.take(1, "start")?;
        let end = b.take(2, "end")?;
        let degrees = b.take_default(3, "degrees", Value::Int(0))?;
        let idx = self.here(&shape)?;
        let placed = {
            let Some(shape_cell) = shape.as_shape() else { return Err(Fault::wrong("only what stands on the board now")) };
            let f = self.rigid(start, end, degrees)?;
            placed(&(*shape_cell.get()).clone(), &f)?
        };
        self.go(idx, placed)?;
        Ok(shape)
    }

    pub fn do_copy(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(5)?;
        let shape = b.take(0, "shape")?;
        let start = b.take(1, "start")?;
        let end = b.take(2, "end")?;
        let degrees = b.take_default(3, "degrees", Value::Int(0))?;
        let text = b.take_default(4, "text", Value::Str(String::new()))?;
        let look = self.look_for(b, &["shape", "start", "end", "degrees", "text"])?;
        let own_idx = self.here(&shape)?;
        let (own_color, own_fill, own_dashed) = {
            let p = &self.parts[own_idx];
            (p.color.clone(), p.fill, p.dashed)
        };
        let Some(shape_cell) = shape.as_shape() else { return Err(Fault::wrong("only what stands on the board now")) };
        let twin_data = (*shape_cell.get()).clone();
        let mut look2 = vec![
            ("color".to_owned(), Value::Str(own_color)),
            ("fill".to_owned(), Value::Bool(own_fill)),
            ("dashed".to_owned(), Value::Bool(own_dashed)),
        ];
        look2.extend(look);
        let twin: Shape = ShapeCell::new(twin_data).into();
        self.put(PartShape::Shape(twin.clone()), &look2)?;
        let twin_idx = self.part_of_idx(&Value::Shape(twin.clone())).ok_or_else(|| Fault::wrong("only what stands on the board now"))?;
        let f = self.rigid(start, end, degrees)?;
        let placed = placed(&(*shape_cell.get()).clone(), &f)?;
        self.go(twin_idx, placed)?;
        if text.truthy() {
            self.do_label(Value::Shape(twin.clone()), text, Value::Str(String::new()))?;
        }
        Ok(Value::Shape(twin))
    }

    pub fn do_repeat(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        let shape = b.take(0, "shape")?;
        let around = b.take(1, "around")?;
        let times = b.take(2, "times")?;
        let times_i = py_int(&py_number(&times)?)?;
        if !(2..=12).contains(&times_i) {
            return Err(Fault::wrong("2 to 12 times"));
        }
        let mut out = vec![shape.clone()];
        for k in 1..times_i as usize {
            let bb_pos = vec![shape.clone(), around.clone(), around.clone(), Value::Float(360.0 * k as f64 / times_i as f64)];
            let bb_kw: Vec<(String, Value)> = Vec::new();
            let bind = Bind { pos: &bb_pos, kw: &bb_kw };
            out.push(self.do_copy(&bind)?);
        }
        Ok(Value::List(out))
    }

    pub fn do_fly(&mut self, b: &Bind) -> Result<Value, Fault> {
        // *tiles, into=None (keyword-only)
        let tiles = b.rest_pos(0).to_vec();
        let into = b.take_default(usize::MAX, "into", Value::None)?;
        let tiles_ok =
            !tiles.is_empty() && tiles.iter().all(|t| matches!(t, Value::Shape(s) if matches!(&*s.get(), ShapeData::Tiles { .. })));
        let into_corners: Vec<Pt> = match &into {
            Value::Shape(s) => match &*s.get() {
                ShapeData::Polygon { corners, .. } => corners.clone(),
                _ => return Err(Fault::wrong("fly(tiles, ..., into=square) needs tiles and a square or rectangle")),
            },
            _ => return Err(Fault::wrong("fly(tiles, ..., into=square) needs tiles and a square or rectangle")),
        };
        if !tiles_ok || into_corners.len() != 4 {
            return Err(Fault::wrong("fly(tiles, ..., into=square) needs tiles and a square or rectangle"));
        }
        let Some(first_cell) = tiles[0].as_shape() else {
            return Err(Fault::wrong("fly(tiles, ..., into=square) needs tiles and a square or rectangle"));
        };
        let first_corners: Vec<Vec<Pt>> = match &*first_cell.get() {
            ShapeData::Tiles { corners, .. } => corners.clone(),
            _ => return Err(Fault::wrong("fly(tiles, ..., into=square) needs tiles and a square or rectangle")),
        };
        let one = &first_corners[0];
        let wide = one[1].sub(one[0]).abs();
        let high = one[3].sub(one[0]).abs();
        let (a, bb, _c, d) = (into_corners[0], into_corners[1], into_corners[2], into_corners[3]);
        let across_f = bb.sub(a).abs() / wide;
        let up_f = d.sub(a).abs() / high;
        if dot(direction(bb.sub(a))?, direction(d.sub(a))?).abs() > NEAR
            || !alike(across_f, fmt::round_half_even_int(across_f) as f64)
            || !alike(up_f, fmt::round_half_even_int(up_f) as f64)
        {
            return Err(Fault::wrong(format!(
                "the tiles do not fit: {} by {} of them would lie in it",
                fmt::general(across_f, 4),
                fmt::general(up_f, 4)
            )));
        }
        let across = fmt::round_half_even_int(across_f) as usize;
        let up = fmt::round_half_even_int(up_f) as usize;
        for t in &tiles {
            let Some(t_cell) = t.as_shape() else { continue };
            let ShapeData::Tiles { corners, .. } = &*t_cell.get() else { continue };
            for p in corners {
                if !alike(p[1].sub(p[0]).abs(), wide) || !alike(p[3].sub(p[0]).abs(), high) {
                    return Err(Fault::wrong("the tiles are not all of the same size"));
                }
            }
        }
        let u = bb.sub(a).div(Pt::new(across as f64, 0.0))?;
        let v = d.sub(a).div(Pt::new(up as f64, 0.0))?;
        let mut places: Vec<Vec<Pt>> = Vec::new();
        for j in 0..up {
            for i in 0..across {
                places.push(vec![
                    a.add(u.mul_f(i as f64)).add(v.mul_f(j as f64)),
                    a.add(u.mul_f((i + 1) as f64)).add(v.mul_f(j as f64)),
                    a.add(u.mul_f((i + 1) as f64)).add(v.mul_f((j + 1) as f64)),
                    a.add(u.mul_f(i as f64)).add(v.mul_f((j + 1) as f64)),
                ]);
            }
        }
        let mut taken = 0usize;
        for part in &self.parts {
            if let PartShape::Shape(s) = &part.shape {
                if part.scene == self.scene && part.last.0 == 1_000_000 {
                    if let ShapeData::Tiles { corners, .. } = &*s.get() {
                        for piece in corners {
                            for place in &places {
                                if centroid(piece).sub(centroid(place)).abs() < NEAR * 10.0 {
                                    taken += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        let count: usize = tiles
            .iter()
            .filter_map(Value::as_shape)
            .map(|cell| match &*cell.get() {
                ShapeData::Tiles { corners, .. } => corners.len(),
                _ => 0,
            })
            .sum();
        if taken + count > places.len() {
            return Err(Fault::wrong(format!("{} tiles do not fit into {} places", taken + count, places.len())));
        }
        for t in &tiles {
            let idx = self.here(t)?;
            let Some(t_cell) = t.as_shape() else { continue };
            let (t_corners, t_across, t_up) = match &*t_cell.get() {
                ShapeData::Tiles { corners, across, up } => (corners.clone(), *across, *up),
                _ => continue,
            };
            let one = &t_corners[0];
            let mut there: Vec<Vec<Pt>> = places[taken..taken + t_corners.len()].to_vec();
            if cross(one[1].sub(one[0]), one[3].sub(one[0])) * cross(u, v) < 0.0 {
                there = there.iter().map(|p| vec![p[1], p[0], p[3], p[2]]).collect();
            }
            taken += t_corners.len();
            self.go(idx, ShapeData::Tiles { corners: there, across: t_across, up: t_up })?;
        }
        Ok(Value::None)
    }

    pub fn do_run(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(3)?;
        let p = b.take(0, "p")?;
        let first = b.take(1, "first")?;
        let last = b.take(2, "last")?;
        if !self.moved.is_empty() {
            return Ok(Value::None);
        }
        let name = self
            .riding
            .iter()
            .find(|(n, _)| matches!((self.get_name(n), &p), (Some(Value::Complex(x)), Value::Complex(y)) if x == y))
            .map(|(n, _)| n.clone());
        let Some(name) = name else {
            return Err(Fault::wrong("only a point made by name = on(circle, degrees) can run"));
        };
        let home = self
            .riding
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, (_, v))| v.clone())
            .ok_or_else(|| Fault::wrong("only a point made by name = on(circle, degrees) can run"))?;
        let home_f = number_f64(&home)?;
        let first_f = number_f64(&first)?;
        let last_f = number_f64(&last)?;
        let mut frames: Vec<Figure> = Vec::new();
        for (start, end) in [(home_f, first_f), (first_f, last_f), (last_f, home_f)] {
            for i in 0..RUN {
                let mut frame = Figure::new();
                frame.moved = vec![(name.clone(), start + (end - start) * i as f64 / RUN as f64)];
                for (statement, step) in &self.made {
                    if let Err(exc) = frame.carry_out(statement, *step) {
                        return Err(Fault::wrong(format!(
                            "it cannot run there: {}: {}",
                            statement.trim().chars().take(120).collect::<String>(),
                            fault_text(&exc)
                        )));
                    }
                }
                if frame.parts.len() != self.parts.len() {
                    return Err(Fault::wrong("it cannot run there: something is missing on the way"));
                }
                frames.push(frame);
            }
        }
        let when = self.when();
        for (i, part) in self.parts.iter_mut().enumerate() {
            if part.scene == self.scene && part.last.0 == 1_000_000 {
                if let PartShape::Shape(s) = &part.shape {
                    if s.is_plane() {
                        let shapes: Vec<Shape> = frames
                            .iter()
                            .map(|f| match &f.parts[i].shape {
                                PartShape::Shape(s2) => s2.clone(),
                                PartShape::Label(_) => s.clone(),
                            })
                            .collect();
                        part.runs.push((when, shapes));
                    }
                }
            }
        }
        Ok(Value::None)
    }
}

fn fault_text(exc: &Fault) -> String {
    match exc {
        Fault::Wrong(m) => m.clone(),
        Fault::Other(_, msg) => {
            if msg.is_empty() {
                String::new()
            } else {
                msg.clone()
            }
        }
    }
}

impl Figure {
    pub fn do_length(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_kw(&[])?;
        let of = b.rest_pos(0).to_vec();
        if of.len() == 1 {
            if let Value::Shape(s) = &of[0] {
                if let ShapeData::Arc { r, turn, .. } = &*s.get() {
                    return Ok(Value::Float(r.as_f64() * turn));
                }
            }
        }
        if of.len() == 2 {
            return Ok(Value::Float(py_point(&of[1])?.sub(py_point(&of[0])?).abs()));
        }
        let line = self.line_of(&of)?;
        let ShapeData::Line { a, b: bb, endless } = line else {
            return Err(Fault::wrong("a line is needed: two points, or a segment or line"));
        };
        if endless {
            return Err(Fault::wrong("an endless line has no length"));
        }
        Ok(Value::Float(bb.sub(a).abs()))
    }

    pub fn do_area(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(1)?;
        b.check_kw(&["shape"])?;
        let v = b.take(0, "shape")?;
        if let Value::Shape(s) = &v {
            match &*s.get() {
                ShapeData::Polygon { corners, .. } => return Ok(Value::Float(area(corners))),
                ShapeData::Circle { r, .. } => return Ok(Value::Float(std::f64::consts::PI * r.as_f64().powf(2.0))),
                ShapeData::Arc { r, turn, sector: true, .. } => return Ok(Value::Float(r.as_f64().powf(2.0) * turn / 2.0)),
                ShapeData::Tiles { corners, .. } => return Ok(Value::Float(py_sum(corners.iter().map(|c| area(c))))),
                _ => {}
            }
        }
        Err(Fault::wrong("this has no area"))
    }

    pub fn do_around(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(1)?;
        b.check_kw(&["shape"])?;
        let v = b.take(0, "shape")?;
        if let Value::Shape(s) = &v {
            match &*s.get() {
                ShapeData::Polygon { corners, .. } => {
                    return Ok(Value::Float(py_sum(
                        corners.iter().enumerate().map(|(i, _)| corners[(i + 1) % corners.len()].sub(corners[i]).abs()),
                    )));
                }
                ShapeData::Circle { r, .. } => return Ok(Value::Float(std::f64::consts::TAU * r.as_f64())),
                _ => {}
            }
        }
        Err(Fault::wrong("around() needs a polygon or a circle"))
    }

    pub fn do_degrees(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_kw(&[])?;
        let of = b.rest_pos(0).to_vec();
        if of.len() == 1 {
            if let Value::Shape(s) = &of[0] {
                match &*s.get() {
                    ShapeData::Corner { a, o, b: bb } => return Ok(Value::Float(angle(*a, *o, *bb)?)),
                    ShapeData::Arc { turn, .. } => return Ok(Value::Float(turn.to_degrees())),
                    _ => {}
                }
            }
        }
        if of.len() != 3 {
            // Python: _angle(*map(_point, of)) checks each point, then
            // _angle itself complains about the count.
            for v in &of {
                py_point(v)?;
            }
            return Err(Fault::Other("TypeError", String::new()));
        }
        Ok(Value::Float(angle(py_point(&of[0])?, py_point(&of[1])?, py_point(&of[2])?)?))
    }

    pub fn do_radius(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(1)?;
        b.check_kw(&["circle"])?;
        if let Value::Shape(s) = b.take(0, "circle")? {
            match &*s.get() {
                ShapeData::Circle { r, .. } | ShapeData::Arc { r, .. } => return Ok(r.to_value()),
                _ => {}
            }
        }
        Err(Fault::wrong("radius() needs a circle"))
    }

    pub fn do_is_parallel(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(2)?;
        b.check_kw(&["a", "b"])?;
        let a = b.take(0, "a")?;
        let bb = b.take(1, "b")?;
        let la = self.line_of(std::slice::from_ref(&a))?;
        let lb = self.line_of(std::slice::from_ref(&bb))?;
        let ShapeData::Line { a: aa, b: ab, .. } = la else {
            return Err(Fault::wrong("a line is needed: two points, or a segment or line"));
        };
        let ShapeData::Line { a: ba, b: bb2, .. } = lb else {
            return Err(Fault::wrong("a line is needed: two points, or a segment or line"));
        };
        let _ = (aa, ba);
        Ok(Value::Bool(cross(direction(ab.sub(aa))?, direction(bb2.sub(ba))?).abs() < 1e-4))
    }

    pub fn do_is_on(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(2)?;
        b.check_kw(&["p", "thing"])?;
        let p = py_point(&b.take(0, "p")?)?;
        let thing = b.take(1, "thing")?;
        let Value::Shape(s) = thing else { return Err(Fault::wrong("this is no place a point can be on")) };
        Ok(Value::Bool(on(p, &(*s.get()).clone())? < 1e-4 * (1.0f64).max(p.abs())))
    }

    pub fn do_cell(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(2)?;
        b.check_kw(&["cells", "n"])?;
        let cells = b.take(0, "cells")?;
        let n = b.take(1, "n")?;
        let Value::Shape(s) = &cells else { return Err(Fault::Other("AttributeError", String::new())) };
        let ShapeData::Cells { texts } = &*s.get() else { return Err(Fault::Other("AttributeError", String::new())) };
        let idx = py_int(&py_number(&n)?)? - 1;
        let Some(text) = (if idx >= 0 { texts.get(idx as usize) } else { texts.get((texts.len() as i128 + idx) as usize) }) else {
            return Err(Fault::Other("IndexError", String::new()));
        };
        let cleaned: String = text.chars().filter(|c| *c != ',').collect();
        Ok(Value::Float(py_float_of_str(&cleaned)?))
    }

    pub fn do_count(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(1)?;
        b.check_kw(&["things"])?;
        if let Value::Shape(s) = b.take(0, "things")? {
            match &*s.get() {
                ShapeData::Tiles { corners, .. } => return Ok(Value::Int(corners.len() as i128)),
                ShapeData::Cells { texts } => return Ok(Value::Int(texts.len() as i128)),
                _ => {}
            }
        }
        Err(Fault::Other("AttributeError", String::new()))
    }

    pub fn do_height(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(1)?;
        b.check_kw(&["bar"])?;
        if let Value::Shape(s) = b.take(0, "bar")? {
            if let ShapeData::Bar { value, .. } = &*s.get() {
                return Ok(value.to_value());
            }
        }
        Err(Fault::Other("AttributeError", String::new()))
    }

    pub fn do_round(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(2)?;
        b.check_kw(&["x", "digits"])?;
        let x = b.take(0, "x")?;
        let digits = b.take_default(1, "digits", Value::Int(0))?;
        let digits_i = py_int(&digits)?;
        let x = py_number(&x)?;
        match &x {
            Value::Int(i) => {
                if digits_i >= 0 {
                    return Ok(Value::Int(*i));
                }
                let scale = 10i128.pow(digits_i.unsigned_abs() as u32);
                let q = round_half_even_div(*i, scale);
                Ok(Value::Int(q * scale))
            }
            Value::Float(f) => Ok(Value::Float(fmt::round_to(*f, digits_i as i32))),
            _ => Err(Fault::wrong("a number is needed")),
        }
    }

    pub fn do_sqrt(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(1)?;
        b.check_kw(&["x"])?;
        let x = number_f64(&b.take(0, "x")?)?;
        if x < 0.0 {
            return Err(Fault::Other("ValueError", String::new()));
        }
        Ok(Value::Float(x.sqrt()))
    }

    pub fn do_log2(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(1)?;
        b.check_kw(&["x"])?;
        let x = number_f64(&b.take(0, "x")?)?;
        if x < 0.0 {
            return Err(Fault::Other("ValueError", String::new()));
        }
        if x == 0.0 {
            return Err(Fault::Other("ValueError", String::new()));
        }
        Ok(Value::Float(x.log2()))
    }

    pub fn do_ceil(&self, b: &Bind) -> Result<Value, Fault> {
        b.check_extra(1)?;
        b.check_kw(&["x"])?;
        let x = number_f64(&b.take(0, "x")?)?;
        Ok(Value::Int((x - 1e-9).ceil() as i128))
    }

    pub fn do_fills(&mut self, b: &Bind) -> Result<Value, Fault> {
        b.check_kw(&["whole"])?;
        let whole = b.take(0, "whole")?;
        let mut pieces: Vec<Value> = Vec::new();
        for p in b.rest_pos(1) {
            if let Value::List(v) = &p {
                pieces.extend(v.clone());
            } else {
                pieces.push(p);
            }
        }
        if pieces.is_empty() {
            return Err(Fault::wrong("fills(whole, piece, ...) needs pieces"));
        }
        let outline = |s: &Shape| -> Result<Vec<Pt>, Fault> {
            match &*s.get() {
                ShapeData::Polygon { corners, .. } => Ok(corners.clone()),
                ShapeData::Corner { a, o, b: bb } => {
                    let first = (a.sub(*o)).phase();
                    let turn = bb.sub(*o).div(a.sub(*o))?.phase();
                    let n = ((turn.abs() / 2.0f64.to_radians()).ceil() as usize).max(2);
                    let mut pts = vec![*o];
                    for i in 0..=n {
                        pts.push(o.add(rect(1.0, first + turn * i as f64 / n as f64)));
                    }
                    Ok(pts)
                }
                ShapeData::Circle { o, r } => {
                    let turn = std::f64::consts::TAU * 0.99999;
                    let n = ((turn.abs() / 2.0f64.to_radians()).ceil() as usize).max(2);
                    let mut pts = vec![*o];
                    for i in 0..=n {
                        pts.push(o.add(rect(r.as_f64(), turn * i as f64 / n as f64)));
                    }
                    Ok(pts)
                }
                ShapeData::Arc { o, r, start, turn, sector: true } => {
                    let n = (turn.abs() / 2.0f64.to_radians()).ceil() as usize;
                    let n = n.max(2);
                    let mut pts = vec![*o];
                    for i in 0..=n {
                        pts.push(o.add(rect(r.as_f64(), start + turn * i as f64 / n as f64)));
                    }
                    Ok(pts)
                }
                _ => Err(Fault::wrong("fills(whole, piece, ...) needs polygons, tiles, sectors or angles")),
            }
        };
        let mut flat: Vec<Vec<Pt>> = Vec::new();
        for p in &pieces {
            let Value::Shape(s) = p else {
                return Err(Fault::wrong("fills(whole, piece, ...) needs polygons, tiles, sectors or angles"));
            };
            if matches!(&*s.get(), ShapeData::Tiles { .. }) {
                if let ShapeData::Tiles { corners, .. } = &*s.get() {
                    flat.extend(corners.clone());
                }
            } else {
                flat.push(outline(s)?);
            }
        }
        let Value::Shape(ws) = whole else {
            return Err(Fault::wrong("fills(whole, piece, ...) needs polygons, tiles, sectors or angles"));
        };
        let whole_corners = outline(&ws)?;
        let room = area(&whole_corners);
        for (i, a) in flat.iter().enumerate() {
            if area(a) - shared(a, &whole_corners) > room * 1e-4 {
                return Err(Fault::wrong(format!("piece {} sticks out of the whole", i + 1)));
            }
            for (j, b_poly) in flat.iter().take(i).enumerate() {
                if shared(a, b_poly) > room * 1e-4 {
                    return Err(Fault::wrong(format!("pieces {} and {} overlap", j + 1, i + 1)));
                }
            }
        }
        let covered: f64 = flat.iter().map(|c| area(c)).sum();
        if (covered - room).abs() > room * 1e-3 {
            return Err(Fault::wrong(format!("the pieces cover {} of {}", fmt::general(covered, 4), fmt::general(room, 4))));
        }
        Ok(Value::Bool(true))
    }
}

fn round_half_even_div(v: i128, scale: i128) -> i128 {
    let q = v / scale;
    let r = v % scale;
    let twice = (r.abs() * 2).cmp(&(scale.abs()));
    match twice {
        std::cmp::Ordering::Greater => q + if v < 0 { -1 } else { 1 },
        std::cmp::Ordering::Less => q,
        std::cmp::Ordering::Equal => {
            if q % 2 == 0 {
                q
            } else {
                q + if v < 0 { -1 } else { 1 }
            }
        }
    }
}

impl Figure {
    /// `measures`: every measure of something, by what it is called.
    /// Python suppresses Wrong/TypeError/AttributeError per measure.
    pub fn measures(&self, thing: &Value) -> Vec<(String, Value)> {
        let mut found: Vec<(String, Value)> = Vec::new();
        let mut put = |k: &str, v: Value| {
            if let Some(slot) = found.iter_mut().find(|(kk, _)| kk == k) {
                slot.1 = v;
            } else {
                found.push((k.to_owned(), v));
            }
        };
        for what in ["length", "area", "around", "degrees", "radius", "height"] {
            let b = Bind { pos: std::slice::from_ref(thing), kw: &[] };
            let res = match what {
                "length" => self.do_length(&b),
                "area" => self.do_area(&b),
                "around" => self.do_around(&b),
                "degrees" => self.do_degrees(&b),
                "radius" => self.do_radius(&b),
                _ => self.do_height(&b),
            };
            if let Ok(v) = res {
                put(what, v);
            }
        }
        if let Value::Shape(s) = thing {
            match &*s.get() {
                ShapeData::Tiles { .. } | ShapeData::Cells { .. } => {
                    if let Ok(v) = self.do_count(&Bind { pos: std::slice::from_ref(thing), kw: &[] }) {
                        put("count", v);
                    }
                }
                ShapeData::CellMark { first, last, cells, .. } => {
                    put("count", Value::Int((*last - *first + 1) as i128));
                    if first == last {
                        put("place", Value::Int(*first as i128));
                        if let Ok(v) = self.do_cell(&Bind { pos: &[Value::Shape(cells.clone()), Value::Int(*first as i128)], kw: &[] }) {
                            put("value", v);
                        }
                    }
                }
                _ => {}
            }
        }
        found
    }

    pub fn numbers(&self) -> Vec<Value> {
        let mut out: Vec<Value> = Vec::new();
        let push = |v: Value, out: &mut Vec<Value>| {
            let is_dup = out.iter().any(|x| numeric_equal(x, &v));
            if !is_dup {
                out.push(v);
            }
        };
        for (n, v) in &self.names {
            if n != "pi" {
                if let Some(f) = v.as_float() {
                    if matches!(v, Value::Int(_) | Value::Float(_)) {
                        push(Value::Float(f), &mut out);
                    }
                }
            }
        }
        for part in &self.parts {
            let PartShape::Shape(s) = &part.shape else { continue };
            for (_, v) in self.measures(&Value::Shape(s.clone())) {
                if matches!(v, Value::Int(_) | Value::Float(_)) {
                    push(v, &mut out);
                }
            }
            match &*s.get() {
                ShapeData::Polygon { corners, .. } => {
                    for i in 0..corners.len() {
                        push(Value::Float(corners[(i + 1) % corners.len()].sub(corners[i]).abs()), &mut out);
                    }
                }
                ShapeData::Line { endless: false, .. } => {
                    let len = self
                        .do_length(&Bind { pos: &[Value::Shape(s.clone())], kw: &[] })
                        .map(|v| v.as_float().unwrap_or(0.0))
                        .unwrap_or(0.0);
                    push(Value::Float(len.powf(2.0)), &mut out);
                }
                ShapeData::Tiles { across, up, .. } => {
                    push(Value::Float(*across as f64), &mut out);
                    push(Value::Float(*up as f64), &mut out);
                }
                ShapeData::Cells { texts } => {
                    for text in texts {
                        if is_number_text(text) {
                            push(Value::Float(text.replace(',', "").parse::<f64>().unwrap_or(0.0)), &mut out);
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn told(&self, step: i64) -> Vec<String> {
        let mut rows: Vec<((i64, i64), String)> = Vec::new();
        for (n, at) in &self.scenes {
            if *n != 0 && at.0 == step {
                rows.push((*at, "a new, empty board".to_owned()));
            }
        }
        for p in &self.parts {
            let s = &p.shape;
            let mut name = match s {
                PartShape::Shape(sh) => format!("{} {} {}", p.color, sh.name().to_lowercase(), p.name),
                PartShape::Label(_) => format!("{} label {}", p.color, p.name),
            };
            name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            if let PartShape::Shape(sh) = s {
                if let ShapeData::Corner { .. } = &*sh.get() {
                    let deg = self.do_degrees(&Bind { pos: &[Value::Shape(sh.clone())], kw: &[] });
                    if let Ok(Value::Float(d)) = deg {
                        if alike(d, 90.0) {
                            name = format!("right angle {}", p.name);
                        }
                    }
                }
            }
            if let PartShape::Label(label) = s {
                let target = match &label.target {
                    LabelTarget::Shape(t) => {
                        if let Some(nm) = self.part_of_idx(&Value::Shape(t.clone())).and_then(|i| {
                            let n = &self.parts[i].name;
                            if n.is_empty() { None } else { Some(n.clone()) }
                        }) {
                            nm
                        } else {
                            t.name().to_lowercase()
                        }
                    }
                    LabelTarget::Point(pt) => {
                        if let Some(nm) = self.part_of_idx(&Value::Complex(*pt)).and_then(|i| {
                            let n = &self.parts[i].name;
                            if n.is_empty() { None } else { Some(n.clone()) }
                        }) {
                            nm
                        } else if let Some((n, _)) = self.names.iter().find(|(_, v)| matches!(v, Value::Complex(q) if q == pt)) {
                            n.clone()
                        } else {
                            "complex".to_owned()
                        }
                    }
                };
                name = format!("the words \"{}\" at {}", label.text, target);
            }
            let own = match s {
                PartShape::Shape(sh) => match &*sh.get() {
                    ShapeData::Cells { texts } => texts.join(" "),
                    ShapeData::Box { text } => text.clone(),
                    ShapeData::Bar { text, .. } => text.clone(),
                    ShapeData::Tiles { across, up, .. } => format!("{across} by {up}"),
                    ShapeData::Arrow { a, b } => match (a, b) {
                        (Endpoint::Box(x), Endpoint::Box(y)) => format!("{} -> {}", x.text, y.text),
                        _ => String::new(),
                    },
                    ShapeData::CellMark { cells, first, last, out, .. } => match &*cells.get() {
                        ShapeData::Cells { texts } => format!(
                            "{}: {}",
                            if *out { "ruled out" } else { "pointed at" },
                            texts.get(*first as usize - 1..*last as usize).map(|s| s.join(" ")).unwrap_or_default()
                        ),
                        _ => String::new(),
                    },
                    _ => String::new(),
                },
                PartShape::Label(_) => String::new(),
            };
            let measured = if matches!(s, PartShape::Label(_)) {
                String::new()
            } else {
                let mut parts: Vec<String> = Vec::new();
                if let PartShape::Shape(sh) = s {
                    for (k, v) in self.measures(&Value::Shape(sh.clone())) {
                        if let Some(f) = v.as_float() {
                            parts.push(format!("{k} {}", fmt::general(f, 4)));
                        }
                    }
                }
                parts.join(", ")
            };
            if p.first.0 == step {
                let mut bits: Vec<String> = Vec::new();
                bits.push(name.clone());
                if !own.is_empty() {
                    bits.push(format!("\"{own}\""));
                }
                if !measured.is_empty() {
                    bits.push(format!("({measured})"));
                }
                rows.push((p.first, bits.join(" ")));
            }
            for (at, _) in &p.moves {
                if at.0 == step {
                    rows.push((*at, format!("{name} moves to another place")));
                }
            }
            if p.last.0 == step && !self.scenes.iter().any(|(_, at)| *at == p.last) {
                rows.push((p.last, format!("{name} goes away")));
            }
            for (at, frames) in &p.runs {
                if at.0 == step
                    && !p.name.is_empty()
                    && extent_of(&frames.first().cloned().unwrap_or_else(|| ShapeCell::new(ShapeData::Dot { p: Pt::zero() }).into()))
                        != extent_of(&frames[RUN].clone())
                {
                    if let PartShape::Shape(sh) = s {
                        for (what, _) in self.measures(&Value::Shape(sh.clone())) {
                            let seen: Vec<f64> = frames
                                .iter()
                                .map(|f| {
                                    self.measures(&Value::Shape(f.clone()))
                                        .iter()
                                        .find(|(k, _)| *k == what)
                                        .and_then(|(_, v)| v.as_float())
                                        .unwrap_or(f64::NAN)
                                })
                                .collect();
                            let first_v = seen[0];
                            let min_v = seen.iter().cloned().fold(f64::INFINITY, f64::min);
                            let max_v = seen.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                            let desc = if max_v - min_v < 1e-6 * (1.0f64).max(first_v.abs()) {
                                format!("stays {}", fmt::general(first_v, 4))
                            } else {
                                format!("goes from {} to {}", fmt::general(min_v, 4), fmt::general(max_v, 4))
                            };
                            rows.push((*at, format!("while a point runs along the circle, {what} of {name} {desc}")));
                        }
                    }
                }
            }
        }
        rows.sort_by_key(|r| r.0);
        rows.into_iter().map(|(_, r)| r).collect()
    }
}

fn numeric_equal(a: &Value, b: &Value) -> bool {
    match (a.as_float(), b.as_float()) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

fn extent_of(s: &Shape) -> Vec<Pt> {
    extent(&(*s.get()).clone())
}

/// Python's `re.fullmatch(r"[\d,]*\d(?:\.\d+)?", t)`.
fn is_number_text(t: &str) -> bool {
    let digit = |c: char| text::decimal_digit(c).is_some();
    let (whole, part) = t.split_once('.').map_or((t, None), |(whole, part)| (whole, Some(part)));
    whole.ends_with(digit) && whole.chars().all(|c| c == ',' || digit(c)) && part.is_none_or(text::isdecimal)
}

#[cfg(test)]
mod tests {
    use super::is_number_text;

    #[test]
    fn number_text_matches_python_decimal_pattern() {
        let cases = [
            ("7", true),
            ("3.5", true),
            ("12,000.5", true),
            (",5", true),
            ("\u{0663}", true),
            ("1,\u{0663}", true),
            ("", false),
            (",", false),
            ("1,", false),
            ("1.", false),
            (".5", false),
            ("\u{00b2}", false),
            ("1\u{00b2}", false),
            ("\u{00bd}", false),
            ("\u{216b}", false),
            ("1.\u{00b2}", false),
            ("1.5.2", false),
        ];
        let mut wrong = Vec::new();
        for (text, expected) in cases {
            let actual = is_number_text(text);
            if actual != expected {
                wrong.push(format!("{text:?}: {actual}, expected {expected}"));
            }
        }
        assert_eq!(wrong, Vec::<String>::new(), "number text must match Python's decimal pattern");
    }
}
