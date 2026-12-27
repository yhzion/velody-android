//! `Figure`: the board as it is built up, statement by statement. A
//! failed statement restores `names, parts, scene, scenes, riding` and
//! records a fault, as Python's `add` does with a deep copy.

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

use super::parse::{BinOp, CmpOp, Expr, Stmt, Target, UnOp, const_value, parse_expression, parse_statements};
use super::shapes::*;
use std::rc::Rc;

pub struct Figure {
    pub names: Vec<(String, Value)>,
    pub parts: Vec<Part>,
    pub faults: Vec<(i64, String)>,
    pub made: Vec<(String, i64)>,
    pub scene: i64,
    pub scenes: Vec<(i64, When)>,
    pub now: When,
    pub riding: Vec<(String, (Shape, Value))>,
    pub moved: Vec<(String, f64)>,
}

impl Default for Figure {
    fn default() -> Self {
        Figure::new()
    }
}

impl Figure {
    pub fn new() -> Figure {
        Figure {
            names: vec![("pi".to_owned(), Value::Float(std::f64::consts::PI))],
            parts: Vec::new(),
            faults: Vec::new(),
            made: Vec::new(),
            scene: 0,
            scenes: vec![(0, (0, 0))],
            now: (0, 0),
            riding: Vec::new(),
            moved: Vec::new(),
        }
    }

    pub fn get_name(&self, name: &str) -> Option<&Value> {
        self.names.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    fn set_name(&mut self, name: &str, value: Value) {
        if let Some(slot) = self.names.iter_mut().find(|(n, _)| *n == name) {
            slot.1 = value;
        } else {
            self.names.push((name.to_owned(), value));
        }
    }

    pub fn add(&mut self, statement: &str, step: i64) {
        let kept = (self.names.clone(), self.parts.clone(), self.scene, self.scenes.clone(), self.riding.clone());
        match self.carry_out(statement, step) {
            Ok(()) => self.made.push((statement.to_owned(), step)),
            Err(exc) => {
                self.names = kept.0;
                self.parts = kept.1;
                self.scene = kept.2;
                self.scenes = kept.3;
                self.riding = kept.4;
                let why = match &exc {
                    Fault::Wrong(msg) => msg.clone(),
                    Fault::Other(name, _) if *name == "SyntaxError" => "it cannot be read".to_owned(),
                    _ => "its arguments do not fit".to_owned(),
                };
                self.faults.push((step, format!("{}: {}", statement.trim().chars().take(120).collect::<String>(), why)));
            }
        }
    }

    pub fn carry_out(&mut self, statement: &str, step: i64) -> Result<(), Fault> {
        if step != self.now.0 {
            self.now = (step, 0);
        }
        for node in parse_statements(statement.trim())? {
            self.do_stmt(&node)?;
        }
        Ok(())
    }

    fn do_stmt(&mut self, node: &Stmt) -> Result<(), Fault> {
        match node {
            Stmt::Expr(e) => {
                self.value_of(e)?;
                Ok(())
            }
            Stmt::Assign(targets, value_expr) => {
                if targets.len() != 1 {
                    return Err(Fault::wrong("only name = something(...) or something(...)"));
                }
                let value = self.value_of(value_expr)?;
                let names = match &targets[0] {
                    Target::Tuple(items) | Target::List(items) => items.clone(),
                    single => vec![single.clone()],
                };
                if !names.iter().all(|n| matches!(n, Target::Name(_))) {
                    return Err(Fault::wrong("only a plain name can stand left of ="));
                }
                let ids: Vec<String> = names
                    .iter()
                    .map(|n| match n {
                        Target::Name(s) => s.clone(),
                        _ => String::new(),
                    })
                    .collect();
                if ids.len() > 1 {
                    let (given, items) = match &value {
                        Value::List(v) | Value::Tuple(v) => (v.len(), v.clone()),
                        _ => (1, Vec::new()),
                    };
                    if !matches!(value, Value::List(_) | Value::Tuple(_)) || given != ids.len() {
                        return Err(Fault::wrong(format!("it gives {given} things, not {}", ids.len())));
                    }
                    // `on` special case only applies to single names.
                    for (name, one) in ids.iter().zip(items) {
                        self.set_name(name, one.clone());
                        if let Some(idx) = self.part_of_idx(&one) {
                            if self.parts[idx].name.is_empty() {
                                self.parts[idx].name = name.clone();
                            }
                        }
                    }
                    return Ok(());
                }
                // Single name: check the `on` riding special case before
                // storing, using the already-evaluated value.
                if let Expr::Call(func, args, _kw) = value_expr {
                    if let Expr::Name(fname) = func.as_ref() {
                        if fname == "on" && args.len() == 2 {
                            if let (CallArg::Pos(circle_expr), CallArg::Pos(_)) = (&args[0], &args[1]) {
                                let circle = self.value_of(circle_expr)?;
                                let degrees = self.value_of(args[1].as_expr())?;
                                let name = &ids[0];
                                self.riding.retain(|(n, _)| n != name);
                                let Value::Shape(circle_cell) = circle else {
                                    return Ok(());
                                };
                                self.riding.push((name.clone(), (circle_cell, degrees.clone())));
                                if let Some(mv) = self.moved.iter().find(|(n, _)| n == name).map(|(_, v)| *v) {
                                    if let Some(c) = self.riding.iter().find(|(n, _)| n == name).map(|(_, (c, _))| c.clone()) {
                                        let recomputed = self.do_on_shape(&c, Value::Float(mv))?;
                                        self.set_name(name, recomputed);
                                        return Ok(());
                                    }
                                }
                            }
                        }
                    }
                }
                let name = &ids[0];
                self.set_name(name, value.clone());
                if let Some(idx) = self.part_of_idx(&value) {
                    if self.parts[idx].name.is_empty() {
                        self.parts[idx].name = name.clone();
                    }
                }
                Ok(())
            }
            Stmt::Other => Err(Fault::wrong("only name = something(...) or something(...)")),
        }
    }

    pub fn value(&mut self, expression: &str) -> Result<Value, Fault> {
        // Wrong propagates as-is; every other trouble becomes a Wrong.
        match self.value_of_expr_str(expression) {
            Ok(v) => Ok(v),
            Err(Fault::Wrong(msg)) => Err(Fault::Wrong(msg)),
            Err(_) => Err(Fault::wrong("it cannot be worked out")),
        }
    }

    fn value_of_expr_str(&mut self, expression: &str) -> Result<Value, Fault> {
        let expr = parse_expression(expression.trim())?;
        self.value_of(&expr)
    }

    /// Evaluate an expression node, mirroring `_value` branch order.
    pub fn value_of(&mut self, node: &Expr) -> Result<Value, Fault> {
        match node {
            Expr::Const(c) => match const_value(c) {
                Some(v) => Ok(v),
                None => Err(Fault::wrong("this is not part of the language")),
            },
            Expr::Name(id) => match self.get_name(id) {
                Some(v) => Ok(v.clone()),
                None => Err(Fault::wrong(format!("{id} is not known"))),
            },
            Expr::List(items) | Expr::Tuple(items) => {
                let mut out = Vec::new();
                for item in items {
                    out.push(self.value_of(item)?);
                }
                Ok(Value::List(out))
            }
            Expr::Unary(op, operand) => match op {
                UnOp::USub | UnOp::UAdd => {
                    let value = py_number(&self.value_of(operand)?)?;
                    Ok(match op {
                        UnOp::USub => negate(value),
                        _ => value,
                    })
                }
                _ => Err(Fault::wrong("this is not part of the language")),
            },
            Expr::Bin(op, left, right) => {
                let a = py_number(&self.value_of(left)?)?;
                let b = py_number(&self.value_of(right)?)?;
                match op {
                    BinOp::Pow => {
                        let af = a.as_float().unwrap_or(0.0);
                        let bf = b.as_float().unwrap_or(0.0);
                        if bf.abs() > 400.0 || af.abs() > 1e6 {
                            return Err(Fault::wrong("too large"));
                        }
                        let result = if matches!(a, Value::Int(_)) && matches!(b, Value::Int(_)) {
                            let ai = match &a {
                                Value::Int(i) => *i,
                                _ => 0,
                            };
                            let bi = match &b {
                                Value::Int(i) => *i,
                                _ => 0,
                            };
                            if bi >= 0 {
                                match ai.checked_pow(bi as u32) {
                                    Some(v) => Value::Int(v),
                                    None => return Err(Fault::wrong("a number is needed")),
                                }
                            } else if ai == 0 {
                                return Err(Fault::Other("ZeroDivisionError", String::new()));
                            } else {
                                let v = (ai as f64).powf(bi as f64);
                                if !v.is_finite() {
                                    return Err(Fault::Other("OverflowError", String::new()));
                                }
                                Value::Float(v)
                            }
                        } else {
                            if af < 0.0 && bf.fract() != 0.0 {
                                return Err(Fault::wrong("a number is needed"));
                            }
                            let v = af.powf(bf);
                            if !v.is_finite() && !(af == 0.0 && bf < 0.0) {
                                // Python: 0.0 ** -1 -> ZeroDivisionError;
                                // overflow -> OverflowError.
                                if af == 0.0 && bf < 0.0 {
                                    return Err(Fault::Other("ZeroDivisionError", String::new()));
                                }
                                return Err(Fault::Other("OverflowError", String::new()));
                            }
                            if af == 0.0 && bf < 0.0 {
                                return Err(Fault::Other("ZeroDivisionError", String::new()));
                            }
                            Value::Float(v)
                        };
                        py_number(&result)
                    }
                    BinOp::Add | BinOp::Sub | BinOp::Mult | BinOp::Div | BinOp::FloorDiv | BinOp::Mod => bin_numeric(op.clone(), a, b),
                    _ => Err(Fault::wrong("this is not part of the language")),
                }
            }
            Expr::BoolOp(is_and, values) => {
                // Every operand is evaluated, as Python does here.
                let mut vals = Vec::new();
                for v in values {
                    vals.push(self.value_of(v)?.truthy());
                }
                Ok(Value::Bool(if *is_and { vals.iter().all(|b| *b) } else { vals.iter().any(|b| *b) }))
            }
            Expr::Compare(left, ops, comparators) => {
                let mut sides = vec![py_number(&self.value_of(left)?)?];
                for c in comparators {
                    sides.push(py_number(&self.value_of(c)?)?);
                }
                if ops.iter().all(|o| matches!(o, CmpOp::Eq | CmpOp::NotEq | CmpOp::Lt | CmpOp::Gt | CmpOp::LtE | CmpOp::GtE)) {
                    let mut ok = true;
                    for (i, op) in ops.iter().enumerate() {
                        let a = sides[i].as_float().unwrap_or(0.0);
                        let b = sides[i + 1].as_float().unwrap_or(0.0);
                        let r = match op {
                            CmpOp::Eq => alike(a, b),
                            CmpOp::NotEq => !alike(a, b),
                            CmpOp::Lt => a < b && !alike(a, b),
                            CmpOp::Gt => a > b && !alike(a, b),
                            CmpOp::LtE => a < b || alike(a, b),
                            CmpOp::GtE => a > b || alike(a, b),
                            _ => false,
                        };
                        if !r {
                            ok = false;
                        }
                    }
                    return Ok(Value::Bool(ok));
                }
                Err(Fault::wrong("this is not part of the language"))
            }
            Expr::Call(func, args, keywords) => {
                let Expr::Name(fname) = func.as_ref() else {
                    return Err(Fault::wrong("this is not part of the language"));
                };
                let fname = fname.clone();
                if self.do_name(&fname).is_none() {
                    return Err(Fault::wrong(format!("there is no {fname}()")));
                }
                let mut pos: Vec<Value> = Vec::new();
                for arg in args {
                    match arg {
                        CallArg::Pos(e) => pos.push(self.value_of(e)?),
                        _ => return Err(Fault::wrong("this is not part of the language")),
                    }
                }
                let mut kw: Vec<(String, Value)> = Vec::new();
                for k in keywords {
                    if let Some(arg) = &k.arg {
                        kw.push((arg.clone(), self.value_of(&k.value)?));
                    }
                    // `**kwargs` (arg None) is dropped silently.
                }
                self.call_do(&fname, pos, kw)
            }
            _ => Err(Fault::wrong("this is not part of the language")),
        }
    }
}

use super::parse::CallArg;

impl CallArg {
    pub fn as_expr(&self) -> &Expr {
        match self {
            CallArg::Pos(e) | CallArg::Star(e) | CallArg::StarStar(e) => e,
        }
    }
}

fn negate(v: Value) -> Value {
    match v {
        Value::Int(i) => Value::Int(-i),
        Value::Float(f) => Value::Float(-f),
        other => other,
    }
}

fn bin_numeric(op: BinOp, a: Value, b: Value) -> Result<Value, Fault> {
    if matches!(a, Value::Int(_)) && matches!(b, Value::Int(_)) {
        let (ai, bi) = (
            match &a {
                Value::Int(i) => *i,
                _ => 0,
            },
            match &b {
                Value::Int(i) => *i,
                _ => 0,
            },
        );
        return match op {
            BinOp::Add => Ok(Value::Int(ai.wrapping_add(bi))),
            BinOp::Sub => Ok(Value::Int(ai.wrapping_sub(bi))),
            BinOp::Mult => Ok(Value::Int(ai.wrapping_mul(bi))),
            BinOp::Div => {
                if bi == 0 {
                    return Err(Fault::Other("ZeroDivisionError", "division by zero".to_owned()));
                }
                Ok(Value::Float(ai as f64 / bi as f64))
            }
            BinOp::FloorDiv => {
                if bi == 0 {
                    return Err(Fault::Other("ZeroDivisionError", "division by zero".to_owned()));
                }
                let q = ai / bi;
                let r = ai % bi;
                Ok(Value::Int(if r != 0 && ((ai < 0) != (bi < 0)) { q - 1 } else { q }))
            }
            BinOp::Mod => {
                if bi == 0 {
                    return Err(Fault::Other("ZeroDivisionError", "division by zero".to_owned()));
                }
                let q = ai / bi;
                let r = ai % bi;
                let q = if r != 0 && ((ai < 0) != (bi < 0)) { q - 1 } else { q };
                Ok(Value::Int(ai - q * bi))
            }
            _ => Err(Fault::wrong("this is not part of the language")),
        };
    }
    let (af, bf) = (a.as_float().unwrap_or(0.0), b.as_float().unwrap_or(0.0));
    let result = match op {
        BinOp::Add => af + bf,
        BinOp::Sub => af - bf,
        BinOp::Mult => af * bf,
        BinOp::Div => {
            if bf == 0.0 {
                return Err(Fault::Other("ZeroDivisionError", "division by zero".to_owned()));
            }
            af / bf
        }
        BinOp::FloorDiv => {
            if bf == 0.0 {
                return Err(Fault::Other("ZeroDivisionError", "division by zero".to_owned()));
            }
            (af / bf).floor()
        }
        BinOp::Mod => {
            if bf == 0.0 {
                return Err(Fault::Other("ZeroDivisionError", "division by zero".to_owned()));
            }
            let q = (af / bf).floor();
            let mut r = af - q * bf;
            if r != 0.0 && (r < 0.0) != (bf < 0.0) {
                r += bf;
            }
            if r == 0.0 {
                r = bf.copysign(0.0);
            }
            r
        }
        _ => return Err(Fault::wrong("this is not part of the language")),
    };
    Ok(Value::Float(result))
}

impl Figure {
    pub fn do_name(&self, name: &str) -> Option<()> {
        match name {
            "point" | "mid" | "between" | "foot" | "on" | "turn" | "shift" | "mirror" | "center" | "meet" | "corner" | "dot"
            | "segment" | "line" | "parallel" | "perpendicular" | "polygon" | "triangle" | "square" | "regular" | "circle"
            | "circumcircle" | "arc" | "sector" | "half" | "angle" | "right" | "tiles" | "cells" | "mark" | "cross" | "box" | "arrow"
            | "bar" | "label" | "scene" | "hide" | "move" | "copy" | "repeat" | "fly" | "run" | "length" | "distance" | "area"
            | "around" | "degrees" | "radius" | "is_parallel" | "is_on" | "cell" | "count" | "height" | "fills" | "round" | "sqrt"
            | "log2" | "ceil" => Some(()),
            _ => None,
        }
    }
}

impl Figure {
    /// `part_of`: the latest part that is this shape, or the Dot part
    /// marked at this point.
    pub fn part_of_idx(&self, shape: &Value) -> Option<usize> {
        if let Value::Complex(p) = shape {
            return self.parts.iter().rposition(|part| match &part.shape {
                PartShape::Shape(s) => matches!(&*s.get(), ShapeData::Dot { p: q } if q == p),
                PartShape::Label(_) => false,
            });
        }
        let Value::Shape(target) = shape else { return None };
        self.parts.iter().rposition(|part| match &part.shape {
            PartShape::Shape(s) => Rc::ptr_eq(s, target),
            PartShape::Label(_) => false,
        })
    }

    pub fn part_of(&self, shape: &Value) -> Option<&Part> {
        self.part_of_idx(shape).map(|i| &self.parts[i])
    }

    pub fn here(&self, shape: &Value) -> Result<usize, Fault> {
        let idx = self.part_of_idx(shape).ok_or_else(|| Fault::wrong("only what stands on the board now"))?;
        let part = &self.parts[idx];
        if part.scene != self.scene || part.last.0 < 1_000_000 {
            return Err(Fault::wrong("only what stands on the board now"));
        }
        Ok(idx)
    }

    pub fn label_of(&self, target: &Value, step: Option<i64>) -> Option<usize> {
        self.parts.iter().rposition(|part| {
            let PartShape::Label(label) = &part.shape else { return false };
            let target_ok = match (&label.target, target) {
                (LabelTarget::Shape(s), Value::Shape(t)) => Rc::ptr_eq(s, t),
                (LabelTarget::Point(p), Value::Complex(q)) => p == q,
                _ => false,
            };
            let step_ok = match step {
                None => part.last.0 == 1_000_000,
                Some(s) => part.first.0 <= s && s < part.last.0,
            };
            target_ok && step_ok
        })
    }

    pub fn seen(&self, name: &str, step: i64) -> Vec<Part> {
        let Some(thing) = self.get_name(name).cloned() else { return Vec::new() };
        let things: Vec<Value> = match thing {
            Value::List(v) => v,
            other => vec![other],
        };
        let mut found: Vec<Part> = Vec::new();
        for t in &things {
            if !matches!(t, Value::Shape(_) | Value::Complex(_)) {
                continue;
            }
            if let Some(idx) = self.part_of_idx(t) {
                found.push(self.parts[idx].clone());
            }
            if let Some(idx) = self.label_of(t, Some(step)) {
                found.push(self.parts[idx].clone());
            }
        }
        found.retain(|p| p.first.0 <= step && step < p.last.0);
        found
    }

    pub fn when(&mut self) -> When {
        self.now = (self.now.0, self.now.1 + 1);
        self.now
    }

    /// `_put`: append a part, checking colour and the part limit.
    pub fn put(&mut self, shape: PartShape, look: &[(String, Value)]) -> Result<PartShape, Fault> {
        let mut color: Value = Value::Str("white".to_owned());
        let mut dashed = Value::Bool(false);
        let mut fill = Value::Bool(false);
        for (k, v) in look {
            match k.as_str() {
                "color" => color = v.clone(),
                "dashed" => dashed = v.clone(),
                "fill" => fill = v.clone(),
                _ => return Err(Fault::Other("TypeError", String::new())),
            }
        }
        let color_str = match &color {
            Value::Str(s) => s.clone(),
            Value::List(_) | Value::Tuple(_) | Value::Shape(_) => return Err(Fault::Other("TypeError", String::new())),
            other => {
                return Err(Fault::wrong(format!(
                    "no color {}; there are {}",
                    py_str(other),
                    COLORS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
                )));
            }
        };
        if !COLORS.iter().any(|(n, _)| *n == color_str) {
            return Err(Fault::wrong(format!(
                "no color {color_str}; there are {}",
                COLORS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
            )));
        }
        if self.parts.len() >= PARTS {
            return Err(Fault::wrong("too many parts"));
        }
        let drawn = Some(match &shape {
            PartShape::Shape(s) => PartShape::Shape(s.shallow_copy()),
            PartShape::Label(l) => PartShape::Label(l.clone()),
        });
        let first = self.when();
        self.parts.push(Part {
            shape: shape.clone(),
            scene: self.scene,
            first,
            name: String::new(),
            color: color_str,
            dashed: dashed.truthy(),
            fill: fill.truthy(),
            last: (1_000_000, 0),
            drawn,
            moves: Vec::new(),
            runs: Vec::new(),
        });
        Ok(shape)
    }

    /// `_drawn`: put a shape, then label it when the text is truthy.
    pub fn drawn(&mut self, shape: Shape, text: &Value, look: &[(String, Value)]) -> Result<Value, Fault> {
        self.put(PartShape::Shape(shape.clone()), look)?;
        if text.truthy() {
            self.do_label(Value::Shape(shape.clone()), text.clone(), Value::Str(String::new()))?;
        }
        Ok(Value::Shape(shape))
    }

    /// `_line` on a list of argument values.
    pub fn line_of(&self, args: &[Value]) -> Result<ShapeData, Fault> {
        if args.len() == 1 {
            if let Value::Shape(s) = &args[0] {
                if let ShapeData::Line { .. } = &*s.get() {
                    return Ok(s.get().clone());
                }
            }
        }
        if args.len() == 2 {
            if let (Some(a), Some(b)) = (args[0].as_point(), args[1].as_point()) {
                direction(b.sub(a))?;
                return Ok(ShapeData::Line { a, b, endless: false });
            }
        }
        Err(Fault::wrong("a line is needed: two points, or a segment or line"))
    }
}

/// Binding helpers for `do_*` signatures, in Python order.
pub struct Bind<'a> {
    pub pos: &'a [Value],
    pub kw: &'a [(String, Value)],
}

impl<'a> Bind<'a> {
    pub fn take(&self, idx: usize, name: &str) -> Result<Value, Fault> {
        if idx < self.pos.len() {
            if self.kw.iter().any(|(k, _)| k == name) {
                return Err(Fault::Other("TypeError", String::new()));
            }
            return Ok(self.pos[idx].clone());
        }
        self.kw.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()).ok_or_else(|| Fault::Other("TypeError", String::new()))
    }
    pub fn take_default(&self, idx: usize, name: &str, default: Value) -> Result<Value, Fault> {
        if idx < self.pos.len() || self.kw.iter().any(|(k, _)| k == name) { self.take(idx, name) } else { Ok(default) }
    }
    pub fn rest_pos(&self, from: usize) -> Vec<Value> {
        self.pos.get(from..).unwrap_or(&[]).to_vec()
    }
    pub fn check_extra(&self, count: usize) -> Result<(), Fault> {
        if self.pos.len() > count {
            return Err(Fault::Other("TypeError", String::new()));
        }
        Ok(())
    }
    /// Remaining keywords not in `defined`, for `**look`. Unknown
    /// keywords when the method takes no `**look` are TypeError.
    pub fn look(&self, defined: &[&str]) -> Result<Vec<(String, Value)>, Fault> {
        Ok(self.kw.iter().filter(|(k, _)| !defined.contains(&k.as_str())).cloned().collect())
    }
    pub fn check_kw(&self, defined: &[&str]) -> Result<(), Fault> {
        if self.kw.iter().any(|(k, _)| !defined.contains(&k.as_str())) {
            return Err(Fault::Other("TypeError", String::new()));
        }
        Ok(())
    }
}

impl Figure {
    pub fn call_do(&mut self, name: &str, pos: Vec<Value>, kw: Vec<(String, Value)>) -> Result<Value, Fault> {
        let b = Bind { pos: &pos, kw: &kw };
        match name {
            "point" => self.do_point(&b),
            "mid" => self.do_mid(&b),
            "between" => self.do_between(&b),
            "foot" => self.do_foot(&b),
            "on" => self.do_on(&b),
            "turn" => self.do_turn(&b),
            "shift" => self.do_shift(&b),
            "mirror" => self.do_mirror(&b),
            "center" => self.do_center(&b),
            "meet" => self.do_meet(&b),
            "corner" => self.do_corner(&b),
            "dot" => self.do_dot(&b),
            "segment" => self.do_segment(&b),
            "line" => self.do_line(&b),
            "parallel" => self.do_parallel(&b),
            "perpendicular" => self.do_perpendicular(&b),
            "polygon" | "triangle" => self.do_polygon(&b),
            "square" => self.do_square(&b),
            "regular" => self.do_regular(&b),
            "circle" => self.do_circle(&b),
            "circumcircle" => self.do_circumcircle(&b),
            "arc" => self.do_arc(&b),
            "sector" => self.do_sector(&b),
            "half" => self.do_half(&b),
            "angle" => self.do_angle(&b),
            "right" => self.do_right(&b),
            "tiles" => self.do_tiles(&b),
            "cells" => self.do_cells(&b),
            "mark" => self.do_mark(&b),
            "cross" => self.do_cross(&b),
            "box" => self.do_box(&b),
            "arrow" => self.do_arrow(&b),
            "bar" => self.do_bar(&b),
            "label" => self.do_label_value(&b),
            "scene" => self.do_scene(&b),
            "hide" => self.do_hide(&b),
            "move" => self.do_move(&b),
            "copy" => self.do_copy(&b),
            "repeat" => self.do_repeat(&b),
            "fly" => self.do_fly(&b),
            "run" => self.do_run(&b),
            "length" | "distance" => self.do_length(&b),
            "area" => self.do_area(&b),
            "around" => self.do_around(&b),
            "degrees" => self.do_degrees(&b),
            "radius" => self.do_radius(&b),
            "is_parallel" => self.do_is_parallel(&b),
            "is_on" => self.do_is_on(&b),
            "cell" => self.do_cell(&b),
            "count" => self.do_count(&b),
            "height" => self.do_height(&b),
            "fills" => self.do_fills(&b),
            "round" => self.do_round(&b),
            "sqrt" => self.do_sqrt(&b),
            "log2" => self.do_log2(&b),
            "ceil" => self.do_ceil(&b),
            _ => Err(Fault::wrong(format!("there is no {name}()"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fig_with(steps: &[&str]) -> Figure {
        let mut fig = Figure::new();
        for (i, s) in steps.iter().enumerate() {
            fig.add(s, 1 + i as i64);
        }
        fig
    }

    #[test]
    fn ceil_trap() {
        let mut fig = Figure::new();
        assert_eq!(fig.value("ceil(2.000000001)"), Ok(Value::Int(2)));
    }

    #[test]
    fn banker_round() {
        let mut fig = Figure::new();
        assert_eq!(fig.value("round(2.5)"), Ok(Value::Float(2.0)));
        assert_eq!(fig.value("round(3.5)"), Ok(Value::Float(4.0)));
    }

    #[test]
    fn cell_zero_is_last() {
        let mut fig = fig_with(&["x = cells('1', '2', '3')"]);
        assert_eq!(fig.value("cell(x, 0)"), Ok(Value::Float(3.0)));
    }

    #[test]
    fn failed_add_rolls_back() {
        let fig = fig_with(&["A = point(0, 0)", "B = point(4, 0)", "bad = point(1, 0) / 0"]);
        assert!(fig.get_name("bad").is_none());
        assert_eq!(fig.faults.len(), 1);
        assert_eq!(fig.names.len(), 3);
    }

    #[test]
    fn int_truncates_toward_zero() {
        let mut fig = fig_with(&["A = point(0, 0)", "B = point(4, 0)", "t = polygon(A, B, point(0, 3))"]);
        assert_eq!(fig.value("corner(t, 1.9)"), Ok(Value::Complex(Pt::new(0.0, 0.0))));
    }

    #[test]
    fn meet_circle_line_uses_infinite_line() {
        let mut fig = Figure::new();
        assert_eq!(
            fig.value("meet(circle(point(0, 0), 1), segment(point(5, 1), point(6, 1)))"),
            Ok(Value::List(vec![Value::Complex(Pt::new(0.0, 1.0)), Value::Complex(Pt::new(0.0, 1.0))]))
        );
    }
}
