//! What the language can hold: Python's values, how Python compares them and how it writes them.

use super::{
    Fault,
    shapes::{End, Num, Pt, Shape},
};
use crate::py::{num, text};
use std::rc::Rc;

/// Lists in lists beyond this are what Python cannot copy any more.
const NESTED: usize = 200;

#[derive(Clone, Debug)]
pub enum Value {
    None,
    Bool(bool),
    Int(i128),
    Huge(Rc<str>), // a whole number that was written out with more digits than fit
    Float(f64),
    Str(Rc<str>),
    Point(Pt),
    List(Rc<List>),
    Shape(usize), // which of the board's
}

#[derive(Debug)]
pub struct List {
    depth: usize,
    pub items: Vec<Value>,
}

impl Value {
    pub fn text(text: impl Into<Rc<str>>) -> Self {
        Self::Str(text.into())
    }
    pub fn list(items: Vec<Self>) -> Self {
        let depth = items.iter().map(|v| if let Self::List(l) = v { l.depth } else { 0 }).max().unwrap_or(0).saturating_add(1);
        Self::List(Rc::new(List { depth, items }))
    }
    /// The list, unless it has grown too deep to be one.
    pub(super) fn bounded(self) -> Result<Self, Fault> {
        match &self {
            Self::List(l) if l.depth > NESTED => Err(Fault::recursion()),
            Self::None
            | Self::Bool(_)
            | Self::Int(_)
            | Self::Huge(_)
            | Self::Float(_)
            | Self::Str(_)
            | Self::Point(_)
            | Self::List(_)
            | Self::Shape(_) => Ok(self),
        }
    }
    pub fn truthy(&self) -> bool {
        match self {
            Self::None => false,
            Self::Bool(b) => *b,
            Self::Int(i) => *i != 0,
            Self::Float(f) => *f != 0.0,
            Self::Str(s) => !s.is_empty(),
            Self::Point(p) => *p != Pt::default(),
            Self::List(l) => !l.items.is_empty(),
            Self::Huge(_) | Self::Shape(_) => true,
        }
    }
    /// A whole or a floating number; a truth value is none here.
    pub fn as_float(&self) -> Option<f64> {
        match *self {
            Self::Int(i) => Some(i as f64),
            Self::Float(f) => Some(f),
            Self::None | Self::Bool(_) | Self::Huge(_) | Self::Str(_) | Self::Point(_) | Self::List(_) | Self::Shape(_) => None,
        }
    }
    fn as_complex(&self) -> Option<Pt> {
        match *self {
            Self::Bool(b) => Some(Pt::new(f64::from(u8::from(b)), 0.0)),
            Self::Point(p) => Some(p),
            Self::None | Self::Int(_) | Self::Float(_) | Self::Huge(_) | Self::Str(_) | Self::List(_) | Self::Shape(_) => {
                self.as_float().map(|x| Pt::new(x, 0.0))
            }
        }
    }
    /// Python's `==`.
    pub fn same(&self, other: &Self) -> bool {
        if let (Some(a), Some(b)) = (self.as_complex(), other.as_complex()) {
            return a == b;
        }
        match (self, other) {
            (Self::None, Self::None) => true,
            (Self::Str(a), Self::Str(b)) | (Self::Huge(a), Self::Huge(b)) => a == b,
            (Self::Shape(a), Self::Shape(b)) => a == b,
            (Self::List(a), Self::List(b)) => {
                Rc::ptr_eq(a, b) || a.items.len() == b.items.len() && a.items.iter().zip(&b.items).all(|(a, b)| a.same(b))
            }
            _ => false,
        }
    }
}

impl From<Num> for Value {
    fn from(n: Num) -> Self {
        match n {
            Num::Int(i) => Self::Int(i.into()),
            Num::Float(f) => Self::Float(f),
        }
    }
}

/// A field of a dataclass: its name and how its value is written.
type Field<'f, 's> = (&'f str, &'f dyn Fn(&mut Writer<'s>));

/// Writes values as Python's `str` does, and stops once `enough` characters that are no spaces are there.
struct Writer<'a> {
    shapes: &'a [Shape],
    out: String,
    enough: usize,
}

impl<'s> Writer<'s> {
    fn full(&self) -> bool {
        self.enough < usize::MAX && self.out.chars().filter(|&c| !text::is_space(c)).nth(self.enough).is_some()
    }
    fn list<T>(&mut self, items: &[T], one: impl Fn(&mut Self, &T)) {
        self.out.push('[');
        for (i, item) in items.iter().enumerate() {
            if self.full() {
                break;
            }
            if i > 0 {
                self.out.push_str(", ");
            }
            one(self, item);
        }
        self.out.push(']');
    }
    fn point(&mut self, p: Pt) {
        let part = |x: f64| {
            let s = num::float_str(x);
            s.strip_suffix(".0").map(str::to_owned).unwrap_or(s)
        };
        if p.x == 0.0 && p.x.is_sign_positive() {
            self.out.push_str(&format!("{}j", part(p.y)));
        } else {
            let sign = if p.y.is_sign_negative() && !p.y.is_nan() { "" } else { "+" };
            self.out.push_str(&format!("({}{sign}{}j)", part(p.x), part(p.y)));
        }
    }
    fn word(&mut self, s: &str) {
        self.out.push_str(s);
    }
    fn points(&mut self, points: &[Pt]) {
        self.list(points, |w, &p| w.point(p));
    }
    fn texts(&mut self, texts: &[String]) {
        self.list(texts, |w, t| w.word(&text::repr_str(t)));
    }
    fn number(&mut self, n: Num) {
        self.value(&n.into());
    }
    /// `Name(first=..., second=...)`, as a dataclass writes itself.
    fn class(&mut self, name: &str, fields: &[Field<'_, 's>]) {
        self.word(name);
        self.word("(");
        for (i, (field, value)) in fields.iter().enumerate() {
            if i > 0 {
                self.word(", ");
            }
            self.word(field);
            self.word("=");
            value(self);
        }
        self.word(")");
    }
    fn truth(&mut self, b: bool) {
        self.word(if b { "True" } else { "False" });
    }
    fn whole(&mut self, i: i64) {
        self.out.push_str(&i.to_string());
    }
    fn end(&mut self, end: End) {
        match end {
            End::Point(p) => self.point(p),
            End::Box(id) => self.shape(id),
        }
    }
    fn shape(&mut self, id: usize) {
        let shapes = self.shapes;
        let Some(shape) = shapes.get(id) else { return };
        match *shape {
            Shape::Line { a, b, endless } => {
                self.class("Line", &[("a", &|w| w.point(a)), ("b", &|w| w.point(b)), ("endless", &|w| w.truth(endless))]);
            }
            Shape::Polygon { ref corners, unfolds } => {
                self.class("Polygon", &[("corners", &|w| w.points(corners)), ("unfolds", &|w| w.truth(unfolds))]);
            }
            Shape::Circle { o, r } => self.class("Circle", &[("o", &|w| w.point(o)), ("r", &|w| w.number(r))]),
            Shape::Arc { o, r, start, turn, ref sector } => self.class(
                "Arc",
                &[
                    ("o", &|w| w.point(o)),
                    ("r", &|w| w.number(r)),
                    ("start", &|w| w.value(&Value::Float(start))),
                    ("turn", &|w| w.value(&Value::Float(turn))),
                    ("sector", &|w| w.value(sector)),
                ],
            ),
            Shape::Corner { a, o, b } => self.class("Corner", &[("a", &|w| w.point(a)), ("o", &|w| w.point(o)), ("b", &|w| w.point(b))]),
            Shape::Dot { p } => self.class("Dot", &[("p", &|w| w.point(p))]),
            Shape::Tiles { ref pieces, across, up } => self.class(
                "Tiles",
                &[("corners", &|w| w.list(pieces, |w, p| w.points(p))), ("across", &|w| w.whole(across)), ("up", &|w| w.whole(up))],
            ),
            Shape::Cells { ref texts } => self.class("Cells", &[("texts", &|w| w.texts(texts))]),
            Shape::CellMark { cells, first, last, out } => self.class(
                "CellMark",
                &[("cells", &|w| w.shape(cells)), ("first", &|w| w.whole(first)), ("last", &|w| w.whole(last)), ("out", &|w| w.truth(out))],
            ),
            Shape::Box { ref text } => self.class("Box", &[("text", &|w| w.word(&text::repr_str(text)))]),
            Shape::Arrow { a, b } => self.class("Arrow", &[("a", &|w| w.end(a)), ("b", &|w| w.end(b))]),
            Shape::Bar { ref text, value } => {
                self.class("Bar", &[("text", &|w| w.word(&text::repr_str(text))), ("value", &|w| w.number(value))]);
            }
        }
    }
    /// `repr`.
    fn value(&mut self, value: &Value) {
        match value {
            Value::None => self.word("None"),
            Value::Bool(b) => self.truth(*b),
            Value::Int(i) => self.word(&i.to_string()),
            Value::Huge(digits) => self.word(digits),
            Value::Float(f) => self.word(&num::float_str(*f)),
            Value::Str(s) => self.word(&text::repr_str(s)),
            Value::Point(p) => self.point(*p),
            Value::List(l) => self.list(&l.items, Writer::value),
            Value::Shape(id) => self.shape(*id),
        }
    }
}

/// Python's `str`, cut short after `enough` characters.
pub(super) fn str_of(value: &Value, shapes: &[Shape], enough: usize) -> String {
    let mut writer = Writer { shapes, out: String::new(), enough };
    match value {
        Value::Str(s) => writer.word(s),
        Value::None
        | Value::Bool(_)
        | Value::Int(_)
        | Value::Huge(_)
        | Value::Float(_)
        | Value::Point(_)
        | Value::List(_)
        | Value::Shape(_) => writer.value(value),
    }
    writer.out
}

/// The words of a cell, a box or a label: one line, at most 40 characters.
pub fn plain(value: &Value, shapes: &[Shape]) -> String {
    let written = match value {
        Value::Float(f) => num::comma_general(*f, 10),
        Value::None
        | Value::Bool(_)
        | Value::Int(_)
        | Value::Huge(_)
        | Value::Str(_)
        | Value::Point(_)
        | Value::List(_)
        | Value::Shape(_) => str_of(value, shapes, 40),
    };
    text::split(&written).join(" ").chars().take(40).collect()
}
