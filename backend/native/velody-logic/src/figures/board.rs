//! `Figure`: the board as it is built up, statement by statement, with its names and parts. A statement that fails
//! is undone, and the expressions of the language are worked out here.

use super::{
    Fault,
    read::{self, Cmp, Expr, Op, Signs, Stmt},
    shapes::{Num, Pt, Shape, alike},
    value::{Value, plain, str_of},
    wrong,
};
use crate::py::{num, text};

pub const COLORS: [(&str, &str); 6] = [
    ("white", "var(--ink)"),
    ("blue", "#8ec5ff"),
    ("yellow", "#ffd479"),
    ("pink", "#ff9fb2"),
    ("green", "#9be3b0"),
    ("gray", "color-mix(in srgb,var(--ink) 55%,transparent)"),
];
/// More than this is no picture any more.
const PARTS: usize = 200;
/// Python's limit of calls inside calls, less those that are on the way when it works something out.
const DEEP: usize = 992;
/// The step in which a part goes that stays.
pub const STAYS: i64 = 1_000_000;
const NOT_A_STATEMENT: &str = "only name = something(...) or something(...)";

/// (step, the how manieth act)
pub type When = (i64, i64);
/// The keyword arguments that say how something looks.
pub(super) type Look = Vec<(String, Value)>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Point(Pt),
    Shape(usize),
}

impl Target {
    pub fn value(self) -> Value {
        match self {
            Self::Point(p) => Value::Point(p),
            Self::Shape(id) => Value::Shape(id),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Mark {
    Shape(usize),
    Label { target: Target, text: String },
}

/// Something on the board: what it is, how it looks, and from which act to which it is there.
#[derive(Clone, Debug)]
pub struct Part {
    pub mark: Mark,
    pub scene: i64,
    pub first: When,
    pub name: String,
    pub color: &'static str,
    pub dashed: bool,
    pub fill: bool,
    pub last: When,
    pub drawn: Option<Shape>,                  // as it was when it came; the board's shape is where it is now
    pub moves: Vec<(When, Shape)>,             // when it went where
    pub runs: Vec<(When, Vec<Option<Shape>>)>, // when it followed a running point, and how; `None`: words
}

impl Part {
    pub fn shape(&self) -> Option<usize> {
        match self.mark {
            Mark::Shape(id) => Some(id),
            Mark::Label { .. } => None,
        }
    }
}

/// How a new part looks unless the statement says otherwise.
pub(super) struct Style {
    pub(super) color: Value,
    pub(super) dashed: bool,
    pub(super) fill: bool,
}

impl Style {
    pub(super) fn of(color: &str, fill: bool) -> Self {
        Self { color: Value::text(color), dashed: false, fill }
    }
    pub(super) fn white() -> Self {
        Self::of("white", false)
    }
    /// The look as the statement changes it, and the name of its colour.
    fn over(mut self, look: Look, shapes: &[Shape]) -> Result<(Self, &'static str), Fault> {
        for (key, value) in look {
            match &*key {
                "color" => self.color = value,
                "dashed" => self.dashed = value.truthy(),
                "fill" => self.fill = value.truthy(),
                _ => return Err(Fault::not_fitting()),
            }
        }
        if matches!(self.color, Value::List(_)) {
            return Err(Fault::not_fitting());
        }
        match COLORS.iter().find(|(name, _)| matches!(&self.color, Value::Str(c) if **c == **name)) {
            Some(&(name, _)) => Ok((self, name)),
            None => {
                let all = COLORS.map(|(name, _)| name).join(", ");
                wrong(format!("no color {}; there are {all}", str_of(&self.color, shapes, usize::MAX)))
            }
        }
    }
}

/// What a failed statement puts back: nothing is left half done.
#[derive(Clone, Debug, Default)]
pub struct Board {
    pub names: Vec<(String, Value)>,
    pub parts: Vec<Part>,
    pub shapes: Vec<Shape>,
    pub scene: i64,
    pub scenes: Vec<(i64, When)>,            // when each of them began
    pub riding: Vec<(String, usize, Value)>, // points that were put on a circle, and at which degrees
    kin: Vec<(String, usize)>,               // names of one and the same thing bear one number
}

impl Board {
    fn one(&self, a: &str, b: &str) -> bool {
        a == b || self.kin_of(a).is_some_and(|kin| self.kin_of(b) == Some(kin))
    }

    fn kin_of(&self, name: &str) -> Option<usize> {
        self.kin.iter().find(|(n, _)| n == name).map(|&(_, kin)| kin)
    }

    /// The number that says "the very thing that `source` names".
    fn number_of(&mut self, source: &str) -> usize {
        self.kin_of(source).unwrap_or_else(|| {
            let fresh = self.kin.iter().map(|&(_, kin)| kin).max().map_or(0, |last| last.saturating_add(1));
            self.kin.push((source.to_owned(), fresh));
            fresh
        })
    }

    /// `name` was given something: maybe a thing that another name has already.
    fn bind(&mut self, name: &str, kin: Option<usize>) {
        self.kin.retain(|(n, _)| n != name);
        self.kin.extend(kin.map(|kin| (name.to_owned(), kin)));
    }
}

#[derive(Debug)]
pub struct Figure {
    pub board: Board,
    pub faults: Vec<(i64, String)>, // (step, what is wrong)
    pub made: Vec<(String, i64)>,
    pub now: When,
    pub moved: Vec<(String, f64)>, // where riding points are instead, on the way of a running one
}

impl Default for Figure {
    fn default() -> Self {
        Self::new()
    }
}

/// A statement as a fault names it.
pub(super) fn head(statement: &str) -> String {
    text::strip(statement).chars().take(120).collect()
}

/// `_number`: a finite number that is not too large.
pub fn number(value: &Value) -> Result<Num, Fault> {
    match *value {
        Value::Int(i) if i.unsigned_abs() <= 1_000_000_000_000_000 => i64::try_from(i).map(Num::Int).or_else(|_cause| needed()),
        Value::Float(f) if f.abs() <= 1e15 => Ok(Num::Float(f)),
        Value::None
        | Value::Bool(_)
        | Value::Int(_)
        | Value::Huge(_)
        | Value::Float(_)
        | Value::Str(_)
        | Value::Point(_)
        | Value::List(_)
        | Value::Shape(_) => needed(),
    }
}

fn needed<T>() -> Result<T, Fault> {
    wrong("a number is needed")
}

/// `_point`
pub fn point(value: &Value) -> Result<Pt, Fault> {
    if let Value::Point(p) = *value { Ok(p) } else { wrong("a point is needed") }
}

fn refused<T>() -> Result<T, Fault> {
    wrong("this is not part of the language")
}

fn arithmetic(op: Op, a: Num, b: Num) -> Result<Value, Fault> {
    if op == Op::Other {
        return refused();
    }
    let by_nothing = matches!(op, Op::Div | Op::FloorDiv | Op::Mod) && b.get() == 0.0;
    if by_nothing {
        return Err(Fault::zero_division());
    }
    if let (Num::Int(x), Num::Int(y)) = (a, b) {
        let (x, y) = (i128::from(x), i128::from(y));
        let whole = match op {
            Op::Add => x.checked_add(y),
            Op::Sub => x.checked_sub(y),
            Op::Mul => x.checked_mul(y),
            Op::FloorDiv => num::divmod(x, y).map(|(q, _)| q),
            Op::Mod => num::divmod(x, y).map(|(_, r)| r),
            Op::Div | Op::Other => return Ok(Value::Float(x as f64 / y as f64)),
        };
        return whole.map(Value::Int).map_or_else(needed, Ok);
    }
    let (x, y) = (a.get(), b.get());
    Ok(Value::Float(match op {
        Op::Add => x + y,
        Op::Sub => x - y,
        Op::Mul => x * y,
        Op::FloorDiv => num::float_divmod(x, y).0,
        Op::Mod => num::float_divmod(x, y).1,
        Op::Div | Op::Other => x / y,
    }))
}

fn power(a: Num, b: Num) -> Result<Value, Fault> {
    let (x, y) = (a.get(), b.get());
    if y.abs() > 400.0 || x.abs() > 1e6 {
        return wrong("too large");
    }
    if let (Num::Int(x), Num::Int(y)) = (a, b)
        && let Ok(y) = u32::try_from(y)
    {
        return i128::from(x).checked_pow(y).map(Value::Int).map_or_else(needed, Ok);
    }
    if x == 0.0 && y < 0.0 {
        return Err(Fault::Other("ZeroDivisionError", "zero to a negative power".into()));
    }
    if x < 0.0 && y.fract() != 0.0 {
        return needed(); // Python gets a complex number
    }
    let out = x.powf(y);
    if out.is_infinite() {
        return Err(Fault::Other("OverflowError", "(34, 'Numerical result out of range')".into()));
    }
    Ok(Value::Float(out))
}

impl Figure {
    pub fn new() -> Self {
        let board = Board { names: vec![("pi".into(), Value::Float(std::f64::consts::PI))], scenes: vec![(0, (0, 0))], ..Board::default() };
        Self { board, faults: Vec::new(), made: Vec::new(), now: (0, 0), moved: Vec::new() }
    }

    // ---------------------------------------------------------------- statements

    /// Carries out one statement, or notes why not.
    pub fn add(&mut self, statement: &str, step: i64) {
        let kept = self.board.clone();
        match self.carry_out(statement, step) {
            Ok(()) => self.made.push((statement.to_owned(), step)),
            Err(fault) => {
                self.board = kept;
                let why = match &fault {
                    Fault::Wrong(words) => words,
                    Fault::Other("SyntaxError", _) => "it cannot be read",
                    Fault::Other(..) => "its arguments do not fit",
                };
                self.faults.push((step, format!("{}: {why}", head(statement))));
            }
        }
    }

    pub(super) fn carry_out(&mut self, statement: &str, step: i64) -> Result<(), Fault> {
        if step != self.now.0 {
            self.now = (step, 0);
        }
        let statements = read::statements(text::strip(statement)).map_err(|_cause| Fault::Other("SyntaxError", "invalid syntax".into()))?;
        statements.iter().try_for_each(|s| self.perform(s))
    }

    fn perform(&mut self, statement: &Stmt) -> Result<(), Fault> {
        let (target, expression) = match statement {
            Stmt::Expr(e) => return self.eval(e, DEEP).map(drop),
            Stmt::Assign(target, expression) => (target, expression),
            Stmt::Other => return wrong(NOT_A_STATEMENT),
        };
        let value = self.eval(expression, DEEP)?;
        let targets = if let Expr::List(items) = target { items.as_slice() } else { std::slice::from_ref(target) };
        let names = targets
            .iter()
            .map(|t| if let Expr::Name(n) = t { Ok(n.as_str()) } else { wrong("only a plain name can stand left of =") })
            .collect::<Result<Vec<_>, _>>()?;
        let mut values = vec![value];
        if names.len() > 1 {
            let items = values.first().and_then(|v| if let Value::List(l) = v { Some(l.items.clone()) } else { None });
            let given = items.as_ref().map_or(1, Vec::len);
            match items.filter(|i| i.len() == names.len()) {
                Some(items) => values = items,
                None => return wrong(format!("it gives {given} things, not {}", names.len())),
            }
        } else if let (&[name], Expr::Call(function, given, _)) = (names.as_slice(), expression)
            && function == "on"
            && let [circle, degrees] = given.as_slice()
        {
            // The arguments are worked out a second time, as Python does.
            let (circle, degrees) = (self.eval(circle, DEEP)?, self.eval(degrees, DEEP)?);
            if let Value::Shape(id) = circle {
                // As a dict does it: a name that rides already keeps its place.
                match self.board.riding.iter_mut().find(|(n, ..)| n == name) {
                    Some(riding) => (riding.1, riding.2) = (id, degrees),
                    None => self.board.riding.push((name.to_owned(), id, degrees)),
                }
            }
            if let Some(&(_, at)) = self.moved.iter().find(|(n, _)| n == name) {
                values = vec![self.on_circle(&circle, &Value::Float(at))?];
            }
        }
        // What was written as a name is the same thing afterwards: `B = A`, `B, C = [A, A]`.
        let written = match expression {
            Expr::List(items) if names.len() > 1 => items.iter().collect(),
            _ => vec![expression],
        };
        let kin: Vec<_> =
            written.into_iter().map(|e| if let Expr::Name(source) = e { Some(self.board.number_of(source)) } else { None }).collect();
        let kin = kin.into_iter().chain(std::iter::repeat(None));
        for ((name, value), kin) in names.iter().zip(values).zip(kin) {
            self.board.bind(name, kin);
            if let Some(part) = self.part_of(&value).and_then(|i| self.board.parts.get_mut(i))
                && part.name.is_empty()
            {
                (*name).clone_into(&mut part.name);
            }
            match self.board.names.iter_mut().find(|(n, _)| n == name) {
                Some(slot) => slot.1 = value,
                None => self.board.names.push(((*name).to_owned(), value)),
            }
        }
        Ok(())
    }

    // ---------------------------------------------------------------- expressions

    /// What an expression about the board comes to: a number, or whether it is so.
    pub fn value(&mut self, expression: &str) -> Result<Value, Fault> {
        let read = read::expression(text::strip(expression)).map_err(|_cause| Fault::Other("SyntaxError", String::new()));
        read.and_then(|e| self.eval(&e, DEEP)).map_err(|fault| match fault {
            Fault::Wrong(_) => fault,
            Fault::Other(..) => Fault::Wrong("it cannot be worked out".into()),
        })
    }

    fn all(&mut self, expressions: &[Expr], deeper: usize) -> Result<Vec<Value>, Fault> {
        expressions.iter().map(|e| self.eval(e, deeper)).collect()
    }

    /// Works an expression out, `room` calls inside calls at the most, as Python counts them.
    fn eval(&mut self, expression: &Expr, room: usize) -> Result<Value, Fault> {
        let Some(deeper) = room.checked_sub(1) else { return Err(Fault::recursion()) };
        Ok(match expression {
            Expr::Const(value) => value.clone(),
            Expr::Name(name) => return self.named(name).cloned().map_or_else(|| wrong(format!("{name} is not known")), Ok),
            Expr::List(items) => return Value::list(self.all(items, deeper)?).bounded(),
            Expr::Signed(parts) => self.signed(parts, deeper)?,
            Expr::Chain(first, rest) => {
                // Python works out a chain from the inside: the first operand is the deepest.
                let Some(inmost) = deeper.checked_sub(rest.len().saturating_sub(1)) else { return Err(Fault::recursion()) };
                let mut left = self.eval(first, inmost)?;
                for (op, right) in rest {
                    let a = number(&left)?;
                    let b = number(&self.eval(right, deeper)?)?;
                    left = arithmetic(*op, a, b)?;
                }
                left
            }
            // Every operand is worked out, also when the first one settles it.
            Expr::Bool(and, operands) => {
                let values = self.all(operands, deeper)?;
                Value::Bool(if *and { values.iter().all(Value::truthy) } else { values.iter().any(Value::truthy) })
            }
            Expr::Compare(first, rest) => {
                let mut sides = vec![number(&self.eval(first, deeper)?)?.get()];
                for (_, side) in rest {
                    sides.push(number(&self.eval(side, deeper)?)?.get());
                }
                let mut so = true;
                for ((cmp, _), (&a, &b)) in rest.iter().zip(sides.iter().zip(sides.iter().skip(1))) {
                    so &= match cmp {
                        Cmp::Eq => alike(a, b),
                        Cmp::Ne => !alike(a, b),
                        Cmp::Lt => a < b && !alike(a, b),
                        Cmp::Gt => a > b && !alike(a, b),
                        Cmp::Le => a < b || alike(a, b),
                        Cmp::Ge => a > b || alike(a, b),
                        Cmp::Other => return refused(),
                    };
                }
                Value::Bool(so)
            }
            Expr::Call(function, given, named) => {
                if Self::method(function).is_none() {
                    return wrong(format!("there is no {function}()"));
                }
                // Python's `arrow(A, A)` sees one and the same thing twice, as after `B = A`.
                let same_name = matches!(given.as_slice(), [Expr::Name(a), Expr::Name(b), ..] if self.board.one(a, b));
                let given = self.all(given, deeper)?;
                let mut keywords: Look = Vec::new();
                for (key, e) in named {
                    let value = self.eval(e, deeper)?;
                    match keywords.iter_mut().find(|(k, _)| k == key) {
                        Some(slot) => slot.1 = value,
                        None => keywords.push((key.clone(), value)),
                    }
                }
                return self.call(function, given, keywords, same_name);
            }
            Expr::Starred(_) | Expr::Place | Expr::Other => return refused(),
        })
    }

    /// `-a ** -b`: the operands from the left, then the powers and signs from the right.
    fn signed(&mut self, parts: &[(Signs, Expr)], room: usize) -> Result<Value, Fault> {
        let mut operands = Vec::with_capacity(parts.len());
        let mut above = 0_usize;
        for (signs, operand) in parts {
            // a call for each sign and each `**` above this operand; the first of them is the one made already
            above = above.saturating_add(signs.count);
            let Some(inmost) = room.checked_sub(above.saturating_add(operands.len()).saturating_sub(1)) else {
                return Err(Fault::recursion());
            };
            if signs.inverted {
                return refused();
            }
            operands.push(number(&self.eval(operand, inmost)?)?);
        }
        let mut out: Option<Num> = None;
        for ((signs, _), mut x) in parts.iter().zip(operands).rev() {
            if let Some(exponent) = out {
                x = number(&power(x, exponent)?)?;
            }
            if signs.negative {
                x = match x {
                    Num::Int(i) => Num::Int(i.saturating_neg()),
                    Num::Float(f) => Num::Float(-f),
                };
            }
            out = Some(x);
        }
        out.map(Value::from).map_or_else(refused, Ok)
    }

    // ---------------------------------------------------------------- what is there

    pub fn named(&self, name: &str) -> Option<&Value> {
        self.board.names.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    pub fn shape(&self, id: usize) -> Option<&Shape> {
        self.board.shapes.get(id)
    }

    pub fn shape_of(&self, value: &Value) -> Option<&Shape> {
        if let Value::Shape(id) = *value { self.shape(id) } else { None }
    }

    /// The words of a cell, a box or a label.
    pub fn plain(&self, value: &Value) -> String {
        plain(value, &self.board.shapes)
    }

    /// The latest thing on the board that is this shape, or the point that is marked there.
    pub fn part_of(&self, value: &Value) -> Option<usize> {
        match *value {
            Value::Point(p) => self
                .board
                .parts
                .iter()
                .rposition(|part| part.shape().is_some_and(|id| matches!(self.shape(id), Some(&Shape::Dot { p: q }) if q == p))),
            Value::Shape(id) => self.board.parts.iter().rposition(|part| part.shape() == Some(id)),
            Value::None | Value::Bool(_) | Value::Int(_) | Value::Huge(_) | Value::Float(_) | Value::Str(_) | Value::List(_) => None,
        }
    }

    pub fn here(&self, value: &Value) -> Result<usize, Fault> {
        let stands = |&i: &usize| self.board.parts.get(i).is_some_and(|p| p.scene == self.board.scene && p.last.0 >= STAYS);
        self.part_of(value).filter(stands).map_or_else(|| wrong("only what stands on the board now"), Ok)
    }

    /// The words that name something, now or in a step.
    pub fn label_of(&self, value: &Value, step: Option<i64>) -> Option<usize> {
        self.board.parts.iter().rposition(|part| {
            let Mark::Label { target, .. } = &part.mark else { return false };
            let named = match (*target, value) {
                (Target::Shape(a), Value::Shape(b)) => a == *b,
                (Target::Point(a), Value::Point(b)) => a == *b,
                _ => false,
            };
            named && step.map_or(part.last.0 == STAYS, |step| part.first.0 <= step && step < part.last.0)
        })
    }

    /// What of this name stands on the board at the end of a step: a thing with its words, or the words at a point.
    pub fn seen(&self, name: &str, step: i64) -> Vec<&Part> {
        let Some(thing) = self.named(name) else { return Vec::new() };
        let things = if let Value::List(l) = thing { l.items.as_slice() } else { std::slice::from_ref(thing) };
        things
            .iter()
            .filter(|t| matches!(t, Value::Shape(_) | Value::Point(_)))
            .flat_map(|t| [self.part_of(t), self.label_of(t, Some(step))])
            .filter_map(|i| self.board.parts.get(i?))
            .filter(|p| p.first.0 <= step && step < p.last.0)
            .collect()
    }

    /// The name of a part in the picture.
    pub fn id_of(&self, part: &Part) -> String {
        let kind = part.shape().map_or("label", |id| self.shape(id).map_or("", Shape::kind));
        format!("s{}-{}-{}-{kind}", part.scene, part.first.0, part.first.1)
    }

    // ---------------------------------------------------------------- putting

    pub(super) fn when(&mut self) -> When {
        self.now = (self.now.0, self.now.1.saturating_add(1));
        self.now
    }

    /// The checks a new part has to pass, in Python's order: how it looks, then whether there is room.
    pub(super) fn admit(&self, style: Style, look: Look) -> Result<(Style, &'static str), Fault> {
        let admitted = style.over(look, &self.board.shapes)?;
        if self.board.parts.len() >= PARTS {
            return wrong("too many parts");
        }
        Ok(admitted)
    }

    fn enter(&mut self, mark: Mark, drawn: Option<Shape>, style: Style, look: Look) -> Result<(), Fault> {
        let (style, color) = self.admit(style, look)?;
        let first = self.when();
        self.board.parts.push(Part {
            mark,
            scene: self.board.scene,
            first,
            name: String::new(),
            color,
            dashed: style.dashed,
            fill: style.fill,
            last: (STAYS, 0),
            drawn,
            moves: Vec::new(),
            runs: Vec::new(),
        });
        Ok(())
    }

    /// Puts a new shape on the board.
    pub(super) fn put(&mut self, shape: Shape, style: Style, look: Look) -> Result<usize, Fault> {
        let id = self.board.shapes.len();
        self.enter(Mark::Shape(id), Some(shape.clone()), style, look)?;
        self.board.shapes.push(shape);
        Ok(id)
    }

    /// Names something; a second name takes the place of the first, as when ? becomes a number.
    pub(super) fn name_it(&mut self, target: &Value, words: &Value, color: Value) -> Result<(), Fault> {
        let unfit = || wrong("label(thing, text) needs a point or a shape without words of its own");
        let target_is = match *target {
            Value::Point(p) => Target::Point(p),
            Value::Shape(id) if !matches!(self.shape(id), Some(Shape::Cells { .. } | Shape::Box { .. } | Shape::Tiles { .. })) => {
                Target::Shape(id)
            }
            _ => return unfit(),
        };
        let own = if matches!(target_is, Target::Point(_)) { self.part_of(target) } else { Some(self.here(target)?) };
        let own = own.and_then(|i| self.board.parts.get(i)).map_or("white", |p| p.color);
        if let Some(before) = self.label_of(target, None) {
            let when = self.when();
            if let Some(part) = self.board.parts.get_mut(before) {
                part.last = when;
            }
        }
        let text = self.plain(words);
        let color = if color.truthy() { color } else { Value::text(own) };
        self.enter(Mark::Label { target: target_is, text }, None, Style { color, dashed: false, fill: false }, Vec::new())
    }

    /// Puts a shape, then names it when something was said.
    pub(super) fn drawn(&mut self, shape: Shape, words: &Value, style: Style, look: Look) -> Result<Value, Fault> {
        let value = Value::Shape(self.put(shape, style, look)?);
        if words.truthy() {
            self.name_it(&value, words, Value::None)?;
        }
        Ok(value)
    }
}
