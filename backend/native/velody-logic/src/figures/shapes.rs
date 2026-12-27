//! Shapes, points as complex numbers, stateless geometry, and the `Value`
//! type the language works with.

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
    clippy::should_implement_trait,
    reason = "pure reckoning over figure coordinates and canvas indices; bounds come from the parsed figure and the byte-for-byte parity tests"
)]

use super::fmt;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};

pub const COLORS: &[(&str, &str)] = &[
    ("white", "var(--ink)"),
    ("blue", "#8ec5ff"),
    ("yellow", "#ffd479"),
    ("pink", "#ff9fb2"),
    ("green", "#9be3b0"),
    ("gray", "color-mix(in srgb,var(--ink) 55%,transparent)"),
];
pub const FAINT: f64 = 0.2;
pub const NEAR: f64 = 1e-6;
pub const GAP: i64 = 26;
pub const PARTS: usize = 200;
pub const SHORT: f64 = 1e-3;
pub const RUN: usize = 10;
pub const FONT: &str = "'Gowun Dodum','Noto Sans KR',sans-serif";

/// The exception a statement can meet. `Wrong` carries its words; `Other`
/// is a Python builtin exception, matched by name only at the door.
#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    Wrong(String),
    Other(&'static str, String),
}

impl Fault {
    pub fn wrong<S: Into<String>>(msg: S) -> Fault {
        Fault::Wrong(msg.into())
    }
}

type R<T> = Result<T, Fault>;

fn other(name: &'static str) -> Fault {
    Fault::Other(name, String::new())
}

/// A point, a complex number. Arithmetic keeps Python's order of adding
/// and multiplying; division scales with the larger part, as CPython does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pt {
    pub x: f64,
    pub y: f64,
}

impl Eq for Pt {}

impl std::hash::Hash for Pt {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (if self.x == 0.0 { 0.0 } else { self.x }).to_bits().hash(state);
        (if self.y == 0.0 { 0.0 } else { self.y }).to_bits().hash(state);
    }
}

impl Pt {
    pub const fn new(x: f64, y: f64) -> Pt {
        Pt { x, y }
    }
    pub fn zero() -> Pt {
        Pt { x: 0.0, y: 0.0 }
    }
    pub fn add(self, o: Pt) -> Pt {
        Pt::new(self.x + o.x, self.y + o.y)
    }
    pub fn sub(self, o: Pt) -> Pt {
        Pt::new(self.x - o.x, self.y - o.y)
    }
    pub fn neg(self) -> Pt {
        Pt::new(-self.x, -self.y)
    }
    pub fn mul(self, o: Pt) -> Pt {
        Pt::new(self.x * o.x - self.y * o.y, self.x * o.y + self.y * o.x)
    }
    pub fn mul_f(self, k: f64) -> Pt {
        Pt::new(self.x * k, self.y * k)
    }
    pub fn abs(self) -> f64 {
        self.x.hypot(self.y)
    }
    pub fn phase(self) -> f64 {
        self.y.atan2(self.x)
    }
    pub fn div(self, o: Pt) -> R<Pt> {
        if o.y.abs() > o.x.abs() {
            let r = o.x / o.y;
            let denom = r * o.x + o.y;
            Ok(Pt::new((self.x * r + self.y) / denom, (self.y * r - self.x) / denom))
        } else {
            let r = o.y / o.x;
            let denom = r * o.y + o.x;
            Ok(Pt::new((self.x + self.y * r) / denom, (self.y - self.x * r) / denom))
        }
    }
    pub fn conj(self) -> Pt {
        Pt::new(self.x, -self.y)
    }
}

/// `cmath.rect(r, phase)`.
pub fn rect(r: f64, phase: f64) -> Pt {
    Pt::new(r * phase.cos(), r * phase.sin())
}

pub type When = (i64, i64);
pub type Rect = (f64, f64, f64, f64);

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A number as Python stores it: int and float stay apart.
#[derive(Clone, Copy, Debug)]
pub enum Num {
    Int(i128),
    Float(f64),
}

impl Num {
    pub fn as_f64(self) -> f64 {
        match self {
            Num::Int(i) => i as f64,
            Num::Float(f) => f,
        }
    }
    pub fn to_value(self) -> Value {
        match self {
            Num::Int(i) => Value::Int(i),
            Num::Float(f) => Value::Float(f),
        }
    }
}

#[derive(Clone, Debug)]
pub enum ShapeData {
    Line { a: Pt, b: Pt, endless: bool },
    Polygon { corners: Vec<Pt>, unfolds: bool },
    Circle { o: Pt, r: Num },
    Arc { o: Pt, r: Num, start: f64, turn: f64, sector: bool },
    Corner { a: Pt, o: Pt, b: Pt },
    Dot { p: Pt },
    Tiles { corners: Vec<Vec<Pt>>, across: i64, up: i64 },
    Cells { texts: Vec<String> },
    CellMark { cells: Shape, first: i64, last: i64, out: bool },
    Box { text: String },
    Arrow { a: Endpoint, b: Endpoint },
    Bar { text: String, value: Num },
}

#[derive(Clone, Debug)]
pub enum Endpoint {
    Point(Pt),
    Box(BoxData),
}

#[derive(Clone, Debug)]
pub struct BoxData {
    pub text: String,
    pub id: u64,
}

impl Endpoint {
    pub fn as_point(&self) -> Option<Pt> {
        match self {
            Endpoint::Point(p) => Some(*p),
            Endpoint::Box(_) => None,
        }
    }
    pub fn is_box(&self) -> bool {
        matches!(self, Endpoint::Box(_))
    }
}

/// Identity matters in Python (`part_of` uses `is`), so every shape is a
/// cell; a shallow copy is a new cell with cloned data.
#[derive(Clone, Debug)]
pub struct ShapeCell {
    pub id: u64,
    pub data: RefCell<ShapeData>,
}

impl ShapeCell {
    pub fn new(data: ShapeData) -> ShapeCell {
        ShapeCell { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), data: RefCell::new(data) }
    }
    pub fn shallow_copy(&self) -> Rc<ShapeCell> {
        Rc::new(ShapeCell::new(self.data.borrow().clone()))
    }
    pub fn get(&self) -> std::cell::Ref<'_, ShapeData> {
        self.data.borrow()
    }
    pub fn name(&self) -> &'static str {
        match *self.data.borrow() {
            ShapeData::Line { .. } => "Line",
            ShapeData::Polygon { .. } => "Polygon",
            ShapeData::Circle { .. } => "Circle",
            ShapeData::Arc { .. } => "Arc",
            ShapeData::Corner { .. } => "Corner",
            ShapeData::Dot { .. } => "Dot",
            ShapeData::Tiles { .. } => "Tiles",
            ShapeData::Cells { .. } => "Cells",
            ShapeData::CellMark { .. } => "CellMark",
            ShapeData::Box { .. } => "Box",
            ShapeData::Arrow { .. } => "Arrow",
            ShapeData::Bar { .. } => "Bar",
        }
    }
    pub fn is_line(&self) -> bool {
        matches!(*self.data.borrow(), ShapeData::Line { .. })
    }
    pub fn is_polygon(&self) -> bool {
        matches!(*self.data.borrow(), ShapeData::Polygon { .. })
    }
    pub fn is_circle(&self) -> bool {
        matches!(*self.data.borrow(), ShapeData::Circle { .. })
    }
    pub fn is_arc(&self) -> bool {
        matches!(*self.data.borrow(), ShapeData::Arc { .. })
    }
    pub fn is_corner(&self) -> bool {
        matches!(*self.data.borrow(), ShapeData::Corner { .. })
    }
    pub fn is_dot(&self) -> bool {
        matches!(*self.data.borrow(), ShapeData::Dot { .. })
    }
    pub fn is_tiles(&self) -> bool {
        matches!(*self.data.borrow(), ShapeData::Tiles { .. })
    }
    pub fn is_cells(&self) -> bool {
        matches!(*self.data.borrow(), ShapeData::Cells { .. })
    }
    pub fn is_cell_mark(&self) -> bool {
        matches!(*self.data.borrow(), ShapeData::CellMark { .. })
    }
    pub fn is_box(&self) -> bool {
        matches!(*self.data.borrow(), ShapeData::Box { .. })
    }
    pub fn is_arrow(&self) -> bool {
        matches!(*self.data.borrow(), ShapeData::Arrow { .. })
    }
    pub fn is_bar(&self) -> bool {
        matches!(*self.data.borrow(), ShapeData::Bar { .. })
    }
    pub fn is_plane(&self) -> bool {
        matches!(
            *self.data.borrow(),
            ShapeData::Line { .. }
                | ShapeData::Polygon { .. }
                | ShapeData::Circle { .. }
                | ShapeData::Arc { .. }
                | ShapeData::Corner { .. }
                | ShapeData::Dot { .. }
                | ShapeData::Tiles { .. }
        )
    }
}

use std::rc::Rc;
pub type Shape = Rc<ShapeCell>;

#[derive(Clone, Debug)]
pub enum LabelTarget {
    Point(Pt),
    Shape(Shape),
}

#[derive(Clone, Debug)]
pub struct LabelData {
    pub target: LabelTarget,
    pub text: String,
}

#[derive(Clone, Debug)]
pub enum PartShape {
    Shape(Shape),
    Label(LabelData),
}

impl PartShape {
    pub fn name(&self) -> String {
        match self {
            PartShape::Shape(s) => s.name().to_lowercase(),
            PartShape::Label(_) => "label".to_owned(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Part {
    pub shape: PartShape,
    pub scene: i64,
    pub first: When,
    pub name: String,
    pub color: String,
    pub dashed: bool,
    pub fill: bool,
    pub last: When,
    pub drawn: Option<PartShape>,
    pub moves: Vec<(When, Shape)>,
    pub runs: Vec<(When, Vec<Shape>)>,
}

impl Part {
    pub fn id(&self) -> String {
        format!("s{}-{}-{}-{}", self.scene, self.first.0, self.first.1, self.shape.name())
    }
}

/// A Python value as the language can hold: numbers keep the int/float
/// distinction, lists and tuples stay apart for encoding.
#[derive(Clone, Debug)]
pub enum Value {
    None,
    Bool(bool),
    Int(i128),
    Float(f64),
    Str(String),
    Complex(Pt),
    List(Vec<Value>),
    Tuple(Vec<Value>),
    Shape(Shape),
}

impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::None, Value::None) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Complex(a), Value::Complex(b)) => a == b,
            (Value::List(a), Value::List(b)) => a == b,
            (Value::Tuple(a), Value::Tuple(b)) => a == b,
            (Value::Shape(a), Value::Shape(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Value {
    pub fn truthy(&self) -> bool {
        match self {
            Value::None => false,
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0,
            Value::Str(s) => !s.is_empty(),
            Value::Complex(_) => true,
            Value::List(v) | Value::Tuple(v) => !v.is_empty(),
            Value::Shape(_) => true,
        }
    }
    pub fn is_number(&self) -> bool {
        matches!(self, Value::Int(_) | Value::Float(_))
    }
    pub fn as_float(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }
    pub fn as_point(&self) -> Option<Pt> {
        match self {
            Value::Complex(p) => Some(*p),
            _ => None,
        }
    }
    pub fn as_shape(&self) -> Option<&Shape> {
        match self {
            Value::Shape(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
}

/// Python `str(x)` for the values that reach it.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::None => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => fmt::repr_float(*f),
        Value::Str(s) => s.clone(),
        Value::Complex(p) => format!("({}{}j)", fmt::repr_float(p.x), if p.y.is_sign_negative() { "" } else { "+" }),
        Value::List(items) => format!("[{}]", items.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Value::Tuple(items) => {
            if items.len() == 1 {
                format!("({},)", py_repr(&items[0]))
            } else {
                format!("({})", items.iter().map(py_repr).collect::<Vec<_>>().join(", "))
            }
        }
        Value::Shape(s) => format!("<{}>", s.name()),
    }
}

fn py_repr(v: &Value) -> String {
    match v {
        Value::Str(s) => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")),
        _ => py_str(v),
    }
}

/// `_number`: a finite int/float, not a bool, with `abs(x) <= 1e15`.
pub fn py_number(x: &Value) -> R<Value> {
    match x {
        Value::Int(i) if i.abs() <= 1_000_000_000_000_000 => Ok(x.clone()),
        Value::Float(f) if f.is_finite() && f.abs() <= 1e15 => Ok(x.clone()),
        _ => Err(Fault::wrong("a number is needed")),
    }
}

/// `_number` as an f64, keeping the int/float distinction out of callers
/// that only need the numeric value after the check.
pub fn number_f64(x: &Value) -> R<f64> {
    Ok(py_number(x)?.as_float().unwrap_or(0.0))
}

pub fn py_point(x: &Value) -> R<Pt> {
    x.as_point().ok_or_else(|| Fault::wrong("a point is needed"))
}

/// Python `int(x)`: truncation toward zero for floats, identity for ints,
/// parse for strings, 1/0 for bools.
pub fn py_int(x: &Value) -> R<i128> {
    match x {
        Value::Bool(b) => Ok(if *b { 1 } else { 0 }),
        Value::Int(i) => Ok(*i),
        Value::Float(f) => {
            if f.is_nan() {
                return Err(other("ValueError"));
            }
            if f.is_infinite() {
                return Err(other("OverflowError"));
            }
            Ok(f.trunc() as i128)
        }
        Value::Str(s) => {
            let t = s.trim();
            let (neg, digits) = match t.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, t.strip_prefix('+').unwrap_or(t)),
            };
            let cleaned: String = digits.chars().filter(|c| *c != '_').collect();
            if cleaned.is_empty() || !cleaned.chars().all(|c| c.is_ascii_digit()) {
                return Err(other("ValueError"));
            }
            let mut v: i128 = 0;
            for c in cleaned.chars() {
                v = v.checked_mul(10).and_then(|v| v.checked_add((c as i128) - 48)).ok_or_else(|| other("ValueError"))?;
            }
            Ok(if neg { -v } else { v })
        }
        _ => Err(other("TypeError")),
    }
}

/// Python `float(x)` for the shapes `do_cell` can meet.
pub fn py_float_of_str(s: &str) -> R<f64> {
    s.parse::<f64>().map_err(|_error| other("ValueError"))
}

/// `math.isclose` with the language tolerances, on numbers.
pub fn alike(a: f64, b: f64) -> bool {
    if a == b {
        return true;
    }
    if a.is_nan() || b.is_nan() || a.is_infinite() || b.is_infinite() {
        return false;
    }
    (a - b).abs() <= (1e-3f64 * a.abs().max(b.abs())).max(1e-6)
}

pub fn direction(z: Pt) -> R<Pt> {
    if z.abs() < NEAR {
        return Err(Fault::wrong("two points that have to be apart are the same"));
    }
    z.div(Pt::new(z.abs(), 0.0))
}

/// Python's built-in `sum` for floats (Neumaier compensated summation).
pub fn py_sum(values: impl Iterator<Item = f64>) -> f64 {
    let mut sum = 0.0f64;
    let mut comp = 0.0f64;
    for v in values {
        let t = sum + v;
        if sum.abs() >= v.abs() {
            comp += (sum - t) + v;
        } else {
            comp += (v - t) + sum;
        }
        sum = t;
    }
    sum + comp
}

pub fn dot(a: Pt, b: Pt) -> f64 {
    a.x * b.x + a.y * b.y
}

pub fn cross(a: Pt, b: Pt) -> f64 {
    a.x * b.y - a.y * b.x
}

pub fn area(corners: &[Pt]) -> f64 {
    signed_cross_sum(corners).abs() / 2.0
}

fn signed_cross_sum(corners: &[Pt]) -> f64 {
    py_sum(corners.iter().enumerate().map(|(i, _)| cross(corners[i], corners[(i + 1) % corners.len()])))
}

pub fn inside(p: Pt, corners: &[Pt]) -> bool {
    let mut inside = false;
    for i in 0..corners.len() {
        let a = corners[i];
        let b = corners[(i + 1) % corners.len()];
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y) {
            inside = !inside;
        }
    }
    inside
}

/// `_ears`: an outline as triangles.
pub fn ears(corners: &[Pt]) -> Vec<Vec<Pt>> {
    let mut left: Vec<Pt> = if signed_cross_sum(corners) > 0.0 { corners.to_vec() } else { corners.iter().rev().copied().collect() };
    let mut out: Vec<Vec<Pt>> = Vec::new();
    while left.len() > 3 {
        let mut found: Option<usize> = None;
        for i in 0..left.len() {
            let a = left[(i + left.len() - 1) % left.len()];
            let b = left[i];
            let c = left[(i + 1) % left.len()];
            if cross(b.sub(a), c.sub(b)) > NEAR && !left.iter().filter(|p| **p != a && **p != b && **p != c).any(|p| inside(*p, &[a, b, c]))
            {
                out.push(vec![a, b, c]);
                found = Some(i);
                break;
            }
        }
        let i = found.unwrap_or(left.len() - 1);
        left.remove(i);
    }
    out.push(left);
    out
}

/// `_shared`: how much area two outlines have in common.
pub fn shared(a: &[Pt], b: &[Pt]) -> f64 {
    let mut total = 0.0;
    for one in ears(a) {
        for mut other in ears(b) {
            if cross(other[1].sub(other[0]), other[2].sub(other[0])) < 0.0 {
                other.reverse();
            }
            let mut kept = one.clone();
            'clip: for idx in 0..other.len() {
                let p = other[idx];
                let q = other[(idx + 1) % other.len()];
                let sides: Vec<f64> = kept.iter().map(|c| cross(q.sub(p), c.sub(p))).collect();
                let mut cutting: Vec<Pt> = Vec::new();
                for j in 0..kept.len() {
                    let (c, x) = (kept[j], sides[j]);
                    let (d, y) = (kept[(j + 1) % kept.len()], sides[(j + 1) % kept.len()]);
                    if x >= 0.0 {
                        cutting.push(c);
                    }
                    if x * y < 0.0 {
                        cutting.push(c.add(d.sub(c).mul_f(x / (x - y))));
                    }
                }
                kept = cutting;
                if kept.len() < 3 {
                    break 'clip;
                }
            }
            total += area(&kept);
        }
    }
    total
}

/// Python's `sum` for complex numbers: Neumaier compensation per component.
pub fn py_sum_complex(values: impl Iterator<Item = Pt>) -> Pt {
    let mut re = 0.0f64;
    let mut im = 0.0f64;
    let mut cre = 0.0f64;
    let mut cim = 0.0f64;
    for v in values {
        let t = re + v.x;
        if re.abs() >= v.x.abs() {
            cre += (re - t) + v.x;
        } else {
            cre += (v.x - t) + re;
        }
        re = t;
        let t = im + v.y;
        if im.abs() >= v.y.abs() {
            cim += (im - t) + v.y;
        } else {
            cim += (v.y - t) + im;
        }
        im = t;
    }
    Pt::new(re + cre, im + cim)
}

pub fn centroid(corners: &[Pt]) -> Pt {
    let whole = signed_cross_sum(corners);
    if whole.abs() < NEAR {
        return py_sum_complex(corners.iter().copied()).div(Pt::new(corners.len() as f64, 0.0)).unwrap_or(Pt::zero());
    }
    let acc = py_sum_complex(corners.iter().enumerate().map(|(i, _)| {
        let a = corners[i];
        let b = corners[(i + 1) % corners.len()];
        a.add(b).mul_f(cross(a, b))
    }));
    acc.div(Pt::new(3.0 * whole, 0.0)).unwrap_or(Pt::zero())
}

pub fn angle(a: Pt, o: Pt, b: Pt) -> R<f64> {
    Ok((direction(b.sub(o))?.div(direction(a.sub(o))?)?.phase().to_degrees()).abs())
}

/// `_on`: how far a point is from something.
pub fn on(p: Pt, x: &ShapeData) -> R<f64> {
    match x {
        ShapeData::Line { a, b, endless } => {
            let d = direction(b.sub(*a))?;
            let t = dot(p.sub(*a), d);
            let clamped = if *endless { t } else { t.clamp(0.0, b.sub(*a).abs()) };
            Ok(p.sub(a.add(d.mul_f(clamped))).abs())
        }
        ShapeData::Circle { o, r } | ShapeData::Arc { o, r, .. } => Ok((p.sub(*o).abs() - r.as_f64()).abs()),
        ShapeData::Polygon { corners, .. } => {
            let mut best: Option<f64> = None;
            for i in 0..corners.len() {
                let a = corners[i];
                let b = corners[(i + 1) % corners.len()];
                let v = on(p, &ShapeData::Line { a, b, endless: false })?;
                best = Some(match best {
                    None => v,
                    Some(cur) => cur.min(v),
                });
            }
            Ok(best.unwrap_or(0.0))
        }
        _ => Err(Fault::wrong("this is no place a point can be on")),
    }
}

/// `_plain`: format floats with `,.10g`, collapse whitespace, cap at 40
/// characters.
pub fn plain(text: &Value) -> String {
    let base = match text {
        Value::Float(f) => fmt::comma_general(*f, 10),
        other => py_str(other),
    };
    fmt::split(&base).join(" ").chars().take(40).collect()
}

/// `_placed`: the same shape where the rigid movement `to` takes it.
pub fn placed(shape: &ShapeData, to: &dyn Fn(Pt) -> Pt) -> R<ShapeData> {
    match shape {
        ShapeData::Polygon { corners, unfolds } => {
            Ok(ShapeData::Polygon { corners: corners.iter().map(|p| to(*p)).collect(), unfolds: *unfolds })
        }
        ShapeData::Tiles { corners, across, up } => Ok(ShapeData::Tiles {
            corners: corners.iter().map(|piece| piece.iter().map(|p| to(*p)).collect()).collect(),
            across: *across,
            up: *up,
        }),
        ShapeData::Line { a, b, endless } => Ok(ShapeData::Line { a: to(*a), b: to(*b), endless: *endless }),
        ShapeData::Circle { o, r } => Ok(ShapeData::Circle { o: to(*o), r: *r }),
        ShapeData::Arc { o, r, start, turn, sector } => Ok(ShapeData::Arc {
            o: to(*o),
            r: *r,
            start: *start + (to(Pt::new(1.0, 0.0)).sub(to(Pt::zero()))).phase(),
            turn: *turn,
            sector: *sector,
        }),
        ShapeData::Corner { a, o, b } => Ok(ShapeData::Corner { a: to(*a), o: to(*o), b: to(*b) }),
        _ => Err(Fault::wrong("this cannot be moved")),
    }
}

/// `_extent`: points bounding a shape.
pub fn extent(shape: &ShapeData) -> Vec<Pt> {
    match shape {
        ShapeData::Line { a, b, .. } => vec![*a, *b],
        ShapeData::Polygon { corners, .. } => corners.clone(),
        ShapeData::Tiles { corners, .. } => corners.iter().flatten().copied().collect(),
        ShapeData::Circle { o, r } => vec![Pt::new(o.x - r.as_f64(), o.y - r.as_f64()), Pt::new(o.x + r.as_f64(), o.y + r.as_f64())],
        ShapeData::Arc { o, r, start, turn, sector } => {
            let mut pts: Vec<Pt> = (0..=24).map(|i| o.add(rect(r.as_f64(), start + turn * i as f64 / 24.0))).collect();
            if *sector {
                pts.push(*o);
            }
            pts
        }
        ShapeData::Corner { o, .. } => vec![*o],
        ShapeData::Dot { p } => vec![*p],
        ShapeData::Arrow { a, b } => match (a.as_point(), b.as_point()) {
            (Some(x), Some(y)) => vec![x, y],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

pub fn bounds(points: &[Pt]) -> Rect {
    let mut xs = points.iter().map(|p| p.x);
    let x0 = xs.by_ref().fold(f64::INFINITY, f64::min);
    let x1 = points.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
    let y0 = points.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let y1 = points.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
    (x0, y0, x1, y1)
}

/// `_way`: how a rigid outline gets from one place to another.
pub fn way(old: &[Pt], new: &[Pt], before: f64) -> R<(Vec<f64>, f64)> {
    let turn = direction(new[1].sub(new[0]))?.div(direction(old[1].sub(old[0]))?)?;
    let (x0, y0, x1, y1) = bounds(old);
    let middle = Pt::new((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let there = new[0].add(middle.sub(old[0]).mul(turn));
    let mut degrees = turn.phase().to_degrees();
    degrees += 360.0 * fmt::round_half_even_int((before - degrees) / 360.0) as f64;
    Ok((vec![fmt::round_to(there.x - middle.x, 2), fmt::round_to(there.y - middle.y, 2), fmt::round_to(degrees, 2)], degrees))
}

pub fn width_of(text: &str, size: f64) -> f64 {
    size * py_sum(text.chars().map(|c| {
        if ('\u{1100}'..='\u{ffdc}').contains(&c) && c != '²' && c != '³' {
            1.0
        } else if " .,:;'!|il()".contains(c) {
            0.32
        } else if c == '²' || c == '³' {
            0.42
        } else {
            0.66
        }
    }))
}

/// `_round`: an arc on paper (y down) as 61 points.
pub fn round_arc(o: Pt, r: f64, start: f64, turn: f64) -> Vec<Pt> {
    (0..61).map(|i| o.add(Pt::new(r * (start + turn * i as f64 / 60.0).cos(), -r * (start + turn * i as f64 / 60.0).sin()))).collect()
}

/// `_path`: points as an SVG path, default 2 digits.
pub fn path(points: &[Pt], digits: usize) -> String {
    let mut out = String::from("M");
    for (i, p) in points.iter().enumerate() {
        if i > 0 {
            out.push('L');
        }
        out.push_str(&format!("{} {}", fmt::fixed(p.x, digits), fmt::fixed(p.y, digits)));
    }
    out
}

/// `_head`: arrow head points.
pub fn head(a: Pt, b: Pt, size: f64) -> R<Vec<Pt>> {
    let d = direction(b.sub(a))?.mul_f(size);
    Ok(vec![b.sub(d.mul(Pt::new(0.87, 0.5))), b, b.sub(d.mul(Pt::new(0.87, -0.5)))])
}

pub fn _head_compat(a: Pt, b: Pt, size: f64) -> R<Vec<Pt>> {
    head(a, b, size)
}

/// `_direction` used by `_on` etc. is above. `meets` for rectangles.
pub fn meets(a: Rect, b: Rect) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

pub fn crosses(a: Pt, b: Pt, r: Rect) -> bool {
    let mut t0: f64 = 0.0;
    let mut t1: f64 = 1.0;
    let d = b.sub(a);
    for (start, step, low, high) in [(a.x, d.x, r.0, r.2), (a.y, d.y, r.1, r.3)] {
        if step.abs() < 1e-9 {
            if !(low <= start && start <= high) {
                return false;
            }
            continue;
        }
        let (t_a, t_b) = ((low - start) / step, (high - start) / step);
        let (near, far) = if t_a <= t_b { (t_a, t_b) } else { (t_b, t_a) };
        t0 = t0.max(near);
        t1 = t1.min(far);
    }
    t0 <= t1
}

/// `_around`: middles of words around a point, default first direction down.
pub fn around(middle: Pt, w: f64, h: f64, reach: &[f64], first: Pt) -> Vec<Pt> {
    let mut out = Vec::new();
    for &r in reach {
        for k in [0i32, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6] {
            let d = first.mul(rect(1.0, k as f64 * std::f64::consts::PI / 6.0));
            out.push(middle.add(d.mul_f(r)).add(Pt::new(d.x * w / 2.0, d.y * h / 2.0)));
        }
    }
    out
}

pub fn beside(a: Pt, b: Pt, w: f64, h: f64) -> R<Vec<Pt>> {
    let d = direction(b.sub(a))?;
    let mut out = Vec::new();
    for gap in [10.0, 16.0, 24.0, 34.0, 48.0] {
        for t in [0.5, 0.4, 0.6, 0.28, 0.72] {
            for n in [d.mul(Pt::new(0.0, 1.0)), d.mul(Pt::new(0.0, -1.0))] {
                out.push(a.add(b.sub(a).mul_f(t)).add(n.mul_f(n.x.abs() * w / 2.0 + n.y.abs() * h / 2.0 + gap)));
            }
        }
    }
    Ok(out)
}

pub fn within(corners: &[Pt], w: f64, h: f64) -> Vec<Pt> {
    let c = centroid(corners);
    let xs: Vec<f64> = corners.iter().map(|p| p.x).collect();
    let ys: Vec<f64> = corners.iter().map(|p| p.y).collect();
    let (min_x, max_x) = (xs.iter().fold(f64::INFINITY, |a, &b| a.min(b)), xs.iter().fold(f64::NEG_INFINITY, |a, &b| a.max(b)));
    let (min_y, max_y) = (ys.iter().fold(f64::INFINITY, |a, &b| a.min(b)), ys.iter().fold(f64::NEG_INFINITY, |a, &b| a.max(b)));
    let mut grid: Vec<Pt> = Vec::new();
    for i in 1..14 {
        for j in 1..14 {
            grid.push(Pt::new(min_x + (max_x - min_x) * i as f64 / 14.0, min_y + (max_y - min_y) * j as f64 / 14.0));
        }
    }
    let mut candidates: Vec<Pt> = vec![c];
    candidates.extend(grid);
    candidates.sort_by(|a, b| a.sub(c).abs().partial_cmp(&b.sub(c).abs()).unwrap_or(std::cmp::Ordering::Equal));
    let mut out: Vec<Pt> = Vec::new();
    for p in candidates {
        if [
            (-w / 2.0, -h / 2.0),
            (-w / 2.0, 0.0),
            (-w / 2.0, h / 2.0),
            (0.0, -h / 2.0),
            (0.0, 0.0),
            (0.0, h / 2.0),
            (w / 2.0, -h / 2.0),
            (w / 2.0, 0.0),
            (w / 2.0, h / 2.0),
        ]
        .iter()
        .all(|(x, y)| inside(p.add(Pt::new(*x, *y)), corners))
        {
            out.push(p);
        }
    }
    // outside: zip_longest over per-edge beside lists, only edges > 1
    let mut lists: Vec<Vec<Pt>> = Vec::new();
    for i in 0..corners.len() {
        let a = corners[i];
        let b = corners[(i + 1) % corners.len()];
        if b.sub(a).abs() > 1.0 {
            if let Ok(v) = beside(a, b, w, h) {
                lists.push(v.into_iter().filter(|p| !inside(*p, corners)).collect());
            }
        }
    }
    let max_len = lists.iter().map(Vec::len).max().unwrap_or(0);
    for idx in 0..max_len {
        for list in &lists {
            if let Some(p) = list.get(idx) {
                out.push(*p);
            }
        }
    }
    out
}

/// `_own`: spots outside the areas of others first.
pub fn own(spots: Vec<Pt>, others: &[Vec<Pt>]) -> Vec<Pt> {
    let mut first: Vec<Pt> = Vec::new();
    let mut later: Vec<Pt> = Vec::new();
    for p in spots {
        if others.iter().any(|area| inside(p, area)) {
            later.push(p);
        } else {
            first.push(p);
        }
    }
    first.extend(later);
    first
}
