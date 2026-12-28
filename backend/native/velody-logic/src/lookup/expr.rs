//! Parser and evaluator for lookup's arithmetic and calendar expressions.

use super::{Error, Result, age, ahead, clock, lunar, num_error, round, zone};
use crate::py::re::{Flags, Re, ReError};
use crate::py::{
    date::{Date, DateTime},
    num, text,
};
use std::collections::BTreeMap;
use std::sync::LazyLock;

fn identifier(s: &str) -> Result<Option<&str>> {
    static IDENTIFIER: LazyLock<std::result::Result<regex::Regex, regex::Error>> =
        LazyLock::new(|| regex::Regex::new(r"^[_\p{XID_Start}][_\p{XID_Continue}]*"));
    let pattern = IDENTIFIER.as_ref().map_err(|_| Error::Syntax)?;
    Ok(pattern.find(s).map(|m| m.as_str()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Floor,
    Mod,
    Pow,
    Lt,
    Le,
    Gt,
    Ge,
    Other,
}
#[derive(Debug)]
pub(super) enum Expr<'a> {
    Int(i128),
    Float(f64),
    Bool(bool),
    Str(String),
    Name(&'a str),
    Unary(Op, Box<Self>),
    Bin(Op, Box<Self>, Box<Self>),
    Compare(Box<Self>, Vec<(Op, Self)>),
    If(Box<Self>, Box<Self>, Box<Self>),
    Attr(Box<Self>, &'a str),
    Call(Box<Self>, Vec<Self>, Vec<Self>),
    Unsupported(Vec<Self>),
}
impl<'a> Expr<'a> {
    pub(super) fn number(&self) -> Option<f64> {
        match self {
            Self::Int(n) => Some(*n as f64),
            Self::Float(n) => Some(*n),
            Self::Bool(n) => Some(f64::from(*n)),
            _ => None,
        }
    }
    pub(super) fn children(&self) -> Vec<&Self> {
        match self {
            Self::Unary(_, n) | Self::Attr(n, _) => vec![n],
            Self::Bin(_, a, b) => vec![a, b],
            Self::Compare(a, bs) => std::iter::once(a.as_ref()).chain(bs.iter().map(|(_, b)| b)).collect(),
            Self::If(a, b, c) => vec![a, b, c],
            Self::Call(f, a, k) => std::iter::once(f.as_ref()).chain(a).chain(k).collect(),
            Self::Unsupported(a) => a.iter().collect(),
            _ => Vec::new(),
        }
    }
    pub(super) fn any(&self, f: &impl Fn(&Self) -> bool) -> bool {
        f(self) || self.children().into_iter().any(|n| n.any(f))
    }
    pub(super) fn name(&self) -> Option<&'a str> {
        if let Self::Name(s) = self { Some(s) } else { None }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    Atom(&'a str),
    Number(&'a str),
    String(&'a str),
    Prefixed(&'a str),
    Sym(&'a str),
    End,
}
struct Parser<'a> {
    rest: &'a str,
    token: Token<'a>,
    depth: u8,
    tokens: u16,
    brackets: usize,
}
impl<'a> Parser<'a> {
    fn next(&mut self) -> Result<Token<'a>> {
        self.tokens = self.tokens.checked_add(1).filter(|n| *n <= 512).ok_or(Error::Syntax)?;
        let mut crossed_line = false;
        loop {
            let trimmed = self.rest.trim_start_matches([' ', '\t', '\u{c}']);
            if trimmed.starts_with('#') {
                self.rest = trimmed.split_once('\n').map_or("", |(_, rest)| rest);
                crossed_line = true;
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("\r\n").or_else(|| trimmed.strip_prefix(['\r', '\n'])) {
                self.rest = rest;
                crossed_line = true;
                continue;
            }
            if self.brackets == 0 && crossed_line {
                if matches!(
                    self.token,
                    Token::Sym(
                        "+" | "-"
                            | "*"
                            | "/"
                            | "//"
                            | "%"
                            | "**"
                            | "|"
                            | "&"
                            | "^"
                            | "<"
                            | ">"
                            | "<="
                            | ">="
                            | "=="
                            | "!="
                            | "and"
                            | "or"
                            | "if"
                            | "else"
                    )
                ) {
                    return Err(Error::Syntax);
                }
                if self.rest.starts_with([' ', '\t']) && (!trimmed.is_empty() || self.token != Token::End) {
                    return Err(Error::Indent);
                }
                if !trimmed.is_empty() && self.token != Token::End {
                    return Err(Error::Syntax);
                }
            }
            if let Some(rest) = trimmed.strip_prefix("\\\n").or_else(|| trimmed.strip_prefix("\\\r\n")) {
                self.rest = rest;
                crossed_line = false;
                continue;
            }
            self.rest = trimmed;
            break;
        }
        let s = self.rest;
        let Some(c) = s.chars().next() else {
            return Ok(Token::End);
        };
        let prefix = s.find(['\'', '"']).filter(|n| *n <= 2).and_then(|n| s.get(..n)).filter(|p| {
            matches!(p.to_ascii_lowercase().as_str(), "" | "r" | "u" | "b" | "br" | "rb" | "f" | "fr" | "rf" | "t" | "tr" | "rt")
        });
        let token = if let Some(prefix) = prefix {
            let quote = s.get(prefix.len()..).and_then(|s| s.chars().next()).ok_or(Error::Syntax)?;
            let mut escaped = false;
            let mut end = None;
            for (i, ch) in s.char_indices().skip(prefix.len().saturating_add(1)) {
                if !escaped && ch == quote {
                    end = Some(i.saturating_add(1));
                    break;
                }
                if !escaped && ch == '\n' {
                    return Err(Error::Syntax);
                }
                escaped = !escaped && ch == '\\';
            }
            let token = s.get(..end.ok_or(Error::Syntax)?).ok_or(Error::Syntax)?;
            if prefix.is_empty() { Token::String(token) } else { Token::Prefixed(token) }
        } else if c.is_ascii_digit() || c == '.' && s.as_bytes().get(1).is_some_and(u8::is_ascii_digit) {
            let m = super::pattern!(r"(?a)^(?:0[xX]_?[0-9A-Fa-f](?:_?[0-9A-Fa-f])*|0[bB]_?[01](?:_?[01])*|0[oO]_?[0-7](?:_?[0-7])*|(?:(?:[0-9](?:_?[0-9])*(?:\.(?:[0-9](?:_?[0-9])*)?)?|\.[0-9](?:_?[0-9])*)(?:[eE][+-]?[0-9](?:_?[0-9])*)?)[jJ]?)").match_(s)?.and_then(|m|m.group(0)).ok_or(Error::Syntax)?;
            Token::Number(m)
        } else if let Some(word) = identifier(s)? {
            if matches!(word, "if" | "else" | "lambda" | "and" | "or" | "not" | "is" | "in") { Token::Sym(word) } else { Token::Atom(word) }
        } else {
            let pair = ["**", "//", "<=", ">=", "==", "!=", "<<", ">>", ":="].into_iter().find(|p| s.starts_with(p));
            if let Some(pair) = pair {
                Token::Sym(pair)
            } else if "+-*/%<>()[]{}.,:=~&|^@".contains(c) {
                Token::Sym(s.get(..c.len_utf8()).ok_or(Error::Syntax)?)
            } else {
                return Err(Error::Syntax);
            }
        };
        let (Token::Atom(raw) | Token::Number(raw) | Token::String(raw) | Token::Prefixed(raw) | Token::Sym(raw)) = token else {
            return Err(Error::Syntax);
        };
        self.rest = s.get(raw.len()..).ok_or(Error::Syntax)?;
        match token {
            Token::Sym("(" | "[" | "{") => self.brackets = self.brackets.saturating_add(1),
            Token::Sym(")" | "]" | "}") => self.brackets = self.brackets.saturating_sub(1),
            _ => (),
        }
        Ok(token)
    }
    fn pop(&mut self) -> Result<Token<'a>> {
        let prior = self.token;
        self.token = self.next()?;
        Ok(prior)
    }
    fn eat(&mut self, s: &str) -> Result<bool> {
        if self.token == Token::Sym(s) {
            self.pop()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    fn require(&mut self, s: &str) -> Result<()> {
        self.eat(s)?.then_some(()).ok_or(Error::Syntax)
    }
    fn expression(&mut self, min: u8) -> Result<Expr<'a>> {
        self.depth = self.depth.checked_add(1).filter(|n| *n <= 48).ok_or(Error::Syntax)?;
        let expr = self.inner(min)?;
        self.depth = self.depth.saturating_sub(1);
        Ok(expr)
    }
    fn inner(&mut self, min: u8) -> Result<Expr<'a>> {
        let mut a = match self.pop()? {
            Token::Number(s) => literal(s)?,
            Token::String(s) => {
                let mut out = unquote(s)?;
                while let Token::String(s) = self.token {
                    self.pop()?;
                    out.push_str(&unquote(s)?);
                }
                Expr::Str(out)
            }
            Token::Prefixed(s) => {
                let (prefix, body) = s.split_at(s.find(['\'', '"']).ok_or(Error::Syntax)?);
                if prefix.eq_ignore_ascii_case("u") {
                    Expr::Str(unquote(body)?)
                } else if prefix.eq_ignore_ascii_case("r") {
                    Expr::Str(body.get(1..body.len().saturating_sub(1)).ok_or(Error::Syntax)?.to_owned())
                } else {
                    Expr::Unsupported(Vec::new())
                }
            }
            Token::Atom("True") => Expr::Bool(true),
            Token::Atom("False") => Expr::Bool(false),
            Token::Atom("None") => Expr::Unsupported(Vec::new()),
            Token::Atom(s)
                if !matches!(
                    s,
                    "for"
                        | "return"
                        | "def"
                        | "class"
                        | "import"
                        | "await"
                        | "yield"
                        | "pass"
                        | "from"
                        | "raise"
                        | "break"
                        | "continue"
                        | "del"
                        | "try"
                        | "with"
                        | "while"
                        | "except"
                        | "finally"
                        | "global"
                        | "nonlocal"
                        | "assert"
                        | "async"
                        | "elif"
                ) =>
            {
                Expr::Name(s)
            }
            Token::Sym(s @ ("+" | "-" | "~" | "not")) => Expr::Unary(
                match s {
                    "+" => Op::Add,
                    "-" => Op::Sub,
                    _ => Op::Other,
                },
                Box::new(self.expression(if s == "not" { 3 } else { 12 })?),
            ),
            Token::Sym("(") => {
                if self.eat(")")? {
                    Expr::Unsupported(Vec::new())
                } else {
                    let first = self.expression(0)?;
                    if self.eat(",")? {
                        let mut list = vec![first];
                        list.extend(self.sequence(")")?);
                        Expr::Unsupported(list)
                    } else {
                        self.require(")")?;
                        first
                    }
                }
            }
            Token::Sym("[") => Expr::Unsupported(self.sequence("]")?),
            Token::Sym("{") => {
                let mut parts = Vec::new();
                while !self.eat("}")? {
                    parts.push(self.expression(0)?);
                    if self.eat(":")? {
                        parts.push(self.expression(0)?);
                    }
                    if !self.eat(",")? {
                        self.require("}")?;
                        break;
                    }
                }
                Expr::Unsupported(parts)
            }
            Token::Sym("lambda") => {
                while let Token::Atom(_) = self.token {
                    self.pop()?;
                    if !self.eat(",")? {
                        break;
                    }
                }
                self.require(":")?;
                Expr::Unsupported(vec![self.expression(0)?])
            }
            _ => return Err(Error::Syntax),
        };
        loop {
            if min <= 14 && self.eat("(")? {
                let mut args = Vec::new();
                let mut kwargs = Vec::new();
                while !self.eat(")")? {
                    let node = self.unpacking_expression()?;
                    if self.eat("=")? {
                        if node.name().is_none() {
                            return Err(Error::Syntax);
                        }
                        kwargs.push(self.expression(0)?);
                    } else if kwargs.is_empty() {
                        args.push(node);
                    } else {
                        return Err(Error::Syntax);
                    }
                    if !self.eat(",")? {
                        self.require(")")?;
                        break;
                    }
                }
                a = Expr::Call(Box::new(a), args, kwargs);
                continue;
            }
            if min <= 14 && self.eat(".")? {
                let Token::Atom(key) = self.pop()? else {
                    return Err(Error::Syntax);
                };
                a = Expr::Attr(Box::new(a), key);
                continue;
            }
            if min <= 14 && self.eat("[")? {
                if self.token == Token::Sym("]") {
                    return Err(Error::Syntax);
                }
                let mut parts = vec![a];
                parts.extend(self.sequence("]")?);
                a = Expr::Unsupported(parts);
                continue;
            }
            if min == 0 && self.eat("if")? {
                let b = self.expression(1)?;
                self.require("else")?;
                a = Expr::If(Box::new(a), Box::new(b), Box::new(self.expression(0)?));
                continue;
            }
            let (op, prec) = match self.token {
                Token::Sym("or") => (Op::Other, 1),
                Token::Sym("and") => (Op::Other, 2),
                Token::Sym("<") => (Op::Lt, 4),
                Token::Sym("<=") => (Op::Le, 4),
                Token::Sym(">") => (Op::Gt, 4),
                Token::Sym(">=") => (Op::Ge, 4),
                Token::Sym("==" | "!=" | "is" | "in" | "not") => (Op::Other, 4),
                Token::Sym("|") => (Op::Other, 5),
                Token::Sym("^") => (Op::Other, 6),
                Token::Sym("&") => (Op::Other, 7),
                Token::Sym("<<" | ">>") => (Op::Other, 8),
                Token::Sym("+") => (Op::Add, 9),
                Token::Sym("-") => (Op::Sub, 9),
                Token::Sym("*") => (Op::Mul, 10),
                Token::Sym("/") => (Op::Div, 10),
                Token::Sym("//") => (Op::Floor, 10),
                Token::Sym("%") => (Op::Mod, 10),
                Token::Sym("@") => (Op::Other, 10),
                Token::Sym("**") => (Op::Pow, 13),
                _ => break,
            };
            if prec < min {
                break;
            }
            match self.pop()? {
                Token::Sym("is") => {
                    self.eat("not")?;
                }
                Token::Sym("not") => self.require("in")?,
                _ => (),
            }
            let b = self.expression(if op == Op::Pow { 12 } else { prec.saturating_add(1) })?;
            a = if prec == 4 {
                match a {
                    Expr::Compare(left, mut rest) => {
                        rest.push((op, b));
                        Expr::Compare(left, rest)
                    }
                    other => Expr::Compare(Box::new(other), vec![(op, b)]),
                }
            } else if prec <= 2 {
                Expr::Unsupported(vec![a, b])
            } else {
                Expr::Bin(op, Box::new(a), Box::new(b))
            };
        }
        Ok(a)
    }
    fn unpacking_expression(&mut self) -> Result<Expr<'a>> {
        if self.eat("*")? {
            return Ok(Expr::Unsupported(vec![self.expression(9)?]));
        }
        self.expression(0)
    }

    fn sequence(&mut self, end: &str) -> Result<Vec<Expr<'a>>> {
        let mut out = Vec::new();
        while !self.eat(end)? {
            out.push(self.unpacking_expression()?);
            if !self.eat(",")? {
                self.require(end)?;
                break;
            }
        }
        Ok(out)
    }
}
fn unquote(s: &str) -> Result<String> {
    let body = s.get(1..s.len().saturating_sub(1)).ok_or(Error::Syntax)?;
    let mut chars = body.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let escaped = chars.next().ok_or(Error::Syntax)?;
        match escaped {
            '\\' | '\'' | '"' => out.push(escaped),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            '\n' => (),
            'x' | 'u' | 'U' => {
                let size = match escaped {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                let code: String = chars.by_ref().take(size).collect();
                if code.len() != size {
                    return Err(Error::Syntax);
                }
                out.push(char::from_u32(u32::from_str_radix(&code, 16).map_err(|_| Error::Syntax)?).ok_or(Error::Syntax)?);
            }
            _ => {
                out.push('\\');
                out.push(escaped);
            }
        }
    }
    Ok(out)
}
fn literal(s: &str) -> Result<Expr<'_>> {
    if let Some(imaginary) = s.strip_suffix(['j', 'J']) {
        literal(imaginary)?;
        return Ok(Expr::Unsupported(Vec::new()));
    }
    let radix = match s.get(..2) {
        Some("0x" | "0X") => 16,
        Some("0b" | "0B") => 2,
        Some("0o" | "0O") => 8,
        _ => 10,
    };
    let mut chars = s.chars().peekable();
    let mut previous = None;
    while let Some(c) = chars.next() {
        if c == '_'
            && !(chars.peek().is_some_and(|ch| ch.is_digit(radix))
                && previous.is_some_and(|p: char| p.is_digit(radix) || radix != 10 && matches!(p, 'x' | 'X' | 'b' | 'B' | 'o' | 'O')))
        {
            return Err(Error::Syntax);
        }
        previous = Some(c);
    }
    let clean = s.replace('_', "");
    if radix == 10 && clean.contains(['.', 'e', 'E']) {
        return clean.parse().map(Expr::Float).map_err(|_| Error::Syntax);
    }
    if radix == 10 && clean.starts_with('0') && !clean.bytes().all(|b| b == b'0') {
        return Err(Error::Syntax);
    }
    let digits = if radix == 10 { &clean } else { clean.get(2..).ok_or(Error::Syntax)? };
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_digit(radix)) {
        return Err(Error::Syntax);
    }
    Ok(match i128::from_str_radix(digits, radix) {
        Ok(n) => Expr::Int(n),
        Err(_) => Expr::Unsupported(Vec::new()),
    })
}
pub(super) fn parse(s: &str) -> Result<Expr<'_>> {
    if s.rsplit(['\r', '\n']).next().is_some_and(|line| !line.is_empty() && line.bytes().all(|b| matches!(b, b' ' | b'\t')))
        && text::strip(s).is_empty()
    {
        return Err(Error::Indent);
    }
    for line in s.lines() {
        let content = line.trim_start_matches([' ', '\t', '\u{c}']);
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        if line.starts_with([' ', '\t']) {
            return Err(Error::Indent);
        }
        break;
    }
    let mut p = Parser { rest: s, token: Token::End, depth: 0, tokens: 0, brackets: 0 };
    p.pop()?;
    let a = p.expression(0)?;
    let expr = if p.eat(",")? {
        let mut nodes = vec![a];
        while p.token != Token::End {
            nodes.push(p.expression(0)?);
            if !p.eat(",")? {
                break;
            }
        }
        Expr::Unsupported(nodes)
    } else {
        a
    };
    if p.token == Token::End { Ok(expr) } else { Err(Error::Syntax) }
}

pub fn grounded(expr: &str, said: &super::Amounts, today: Date) -> Result<bool> {
    let known = |n: &Expr<'_>| matches!(n, Expr::Bool(_)) || n.number().is_none_or(|v| v.abs() <= 12.0 || said.get(v).is_some());
    Ok(!parse(expr)?.any(&|n| match n {
        Expr::Bin(Op::Add | Op::Sub, a, b) => !known(a) || !known(b),
        Expr::Compare(a, b) => !known(a) || b.iter().any(|(_, n)| !known(n)),
        Expr::Call(f, args, _) if f.name() == Some("date") => match args.first() {
            Some(Expr::Int(year)) => year.abs_diff(i128::from(today.year())) > 1 && said.get(*year as f64).is_none(),
            _ => false,
        },
        _ => false,
    }))
}

#[derive(Clone, Copy, Debug)]
pub enum Quantity {
    Int(i128),
    WideInt { base: i128, exponent: u32 },
    Float(f64),
    Flag(bool),
    Day(Date),
    Moment(DateTime),
    Span(i64),
    Other,
}
impl Quantity {
    fn int(self) -> Result<i128> {
        match self {
            Self::Int(n) => Ok(n),
            Self::Flag(b) => Ok(i128::from(b)),
            Self::WideInt { .. } => Err(Error::Overflow),
            _ => Err(Error::Type),
        }
    }
    fn integer(self) -> Result<i64> {
        i64::try_from(self.int()?).map_err(|_| Error::Overflow)
    }
    fn float(self) -> Result<f64> {
        match self {
            Self::Float(f) => Ok(f),
            Self::WideInt { base, exponent } => {
                let approximation = (base as f64).powf(f64::from(exponent));
                if approximation.is_finite() { Ok(approximation) } else { Err(Error::Overflow) }
            }
            v => v.int().map(|n| n as f64),
        }
    }
    fn truth(self) -> bool {
        match self {
            Self::Int(n) => n != 0,
            Self::Float(n) => n != 0.0,
            Self::WideInt { .. } => true,
            Self::Flag(b) => b,
            Self::Span(n) => n != 0,
            Self::Other | Self::Day(_) | Self::Moment(_) => true,
        }
    }
}
const DAY: i64 = 86_400_000_000;
const HOUR: i64 = 3_600_000_000;
struct Evaluator<'a> {
    names: &'a BTreeMap<String, Quantity>,
    now: DateTime,
    year: Option<i64>,
}
impl Evaluator<'_> {
    fn evaluate(&self, n: &Expr<'_>) -> Result<Quantity> {
        use Quantity as Q;
        Ok(match n {
            Expr::Int(x) => Q::Int(*x),
            Expr::Float(x) => Q::Float(*x),
            Expr::Bool(x) => Q::Flag(*x),
            Expr::Str(_) | Expr::Unsupported(_) => return Err(Error::Value),
            Expr::Name(s) => self
                .names
                .get(*s)
                .copied()
                .or_else(|| match *s {
                    "today" => Some(Q::Day(self.now.date())),
                    "now" => Some(Q::Moment(self.now)),
                    "pi" => Some(Q::Float(std::f64::consts::PI)),
                    _ => None,
                })
                .ok_or(Error::Key)?,
            Expr::If(a, b, c) => self.evaluate(if self.evaluate(b)?.truth() { a } else { c })?,
            Expr::Unary(op, a) => {
                if *op == Op::Other {
                    return Err(Error::Key);
                }
                let a = self.evaluate(a)?;
                match a {
                    Q::Span(v) => Q::Span(if *op == Op::Sub { v.checked_neg().ok_or(Error::Overflow)? } else { v }),
                    Q::Float(v) => Q::Float(if *op == Op::Sub { -v } else { v }),
                    _ => {
                        let v = a.int()?;
                        Q::Int(if *op == Op::Sub { v.checked_neg().ok_or(Error::Overflow)? } else { v })
                    }
                }
            }
            Expr::Bin(op, a, b) => {
                if *op == Op::Other {
                    return Err(Error::Key);
                }
                binary(*op, self.evaluate(a)?, self.evaluate(b)?)?
            }
            Expr::Compare(a, tests) => {
                let [(op, b)] = tests.as_slice() else {
                    return Err(Error::Value);
                };
                if *op == Op::Other {
                    return Err(Error::Key);
                }
                binary(*op, self.evaluate(a)?, self.evaluate(b)?)?
            }
            Expr::Attr(a, "days") => {
                if let Q::Span(m) = self.evaluate(a)? {
                    Q::Int(i128::from(m.div_euclid(DAY)))
                } else {
                    return Err(Error::Attribute);
                }
            }
            Expr::Attr(_, _) => return Err(Error::Value),
            Expr::Call(f, args, _) => {
                let name = f.name().ok_or(Error::Value)?;
                match (name, args.as_slice()) {
                    ("clock", [Expr::Str(z)]) => Q::Moment(clock(z, self.now)?),
                    ("ahead", [Expr::Str(z)]) => Q::Float(ahead(z, self.now)?),
                    ("sum", [Expr::Call(f, ends, _)]) if f.name() == Some("range") => {
                        let ends = ends.iter().map(|e| self.evaluate(e)?.int()).collect::<Result<Vec<_>>>()?;
                        Q::Int(sum_range(&ends)?)
                    }
                    (
                        "round" | "sqrt" | "min" | "max" | "abs" | "date" | "lunar" | "months" | "age" | "days" | "hours" | "clock"
                        | "ahead",
                        _,
                    ) => {
                        let values = args.iter().map(|e| self.evaluate(e)).collect::<Result<Vec<_>>>()?;
                        self.call(name, &values)?
                    }
                    _ => return Err(Error::Key),
                }
            }
        })
    }
    fn call(&self, f: &str, args: &[Quantity]) -> Result<Quantity> {
        use Quantity as Q;
        let duration = |n: Quantity, scale: i64| -> Result<Q> {
            let micros = round(n.float()? * scale as f64)?;
            Ok(Q::Span(i64::try_from(micros).map_err(|_| Error::Overflow)?))
        };
        Ok(match (f, args) {
            ("round", [a]) => Q::Int(if let Ok(n) = a.int() { n } else { round(a.float()?)? }),
            ("round", [Q::Float(a), b]) => Q::Float(num::round_to(*a, b.integer()?).map_err(num_error)?),
            ("round", [a, b]) => {
                let n = a.int()?;
                let digits = b.integer()?;
                if digits >= 0 {
                    Q::Int(n)
                } else if digits < -38 {
                    Q::Int(0)
                } else {
                    let div =
                        10_i128.checked_pow(u32::try_from(digits.unsigned_abs()).map_err(|_| Error::Overflow)?).ok_or(Error::Overflow)?;
                    let q = n.checked_div(div).ok_or(Error::Overflow)?;
                    let r = n.checked_rem(div).ok_or(Error::Overflow)?.saturating_abs();
                    let half = div.div_euclid(2);
                    let up = r > half || r == half && q % 2 != 0;
                    let q = q.saturating_add(if up { n.signum() } else { 0 });
                    Q::Int(q.checked_mul(div).ok_or(Error::Overflow)?)
                }
            }
            ("abs", [Q::Float(x)]) => Q::Float(x.abs()),
            ("abs", [Q::Span(x)]) => Q::Span(x.checked_abs().ok_or(Error::Overflow)?),
            ("abs", [x]) => Q::Int(x.int()?.checked_abs().ok_or(Error::Overflow)?),
            ("sqrt", [x]) => {
                let x = x.float()?;
                if x < 0.0 {
                    return Err(Error::Value);
                }
                Q::Float(x.sqrt())
            }
            ("min" | "max", [first, rest @ ..]) if !rest.is_empty() => {
                let op = if f == "min" { Op::Lt } else { Op::Gt };
                let mut best = *first;
                for v in rest {
                    if binary(op, *v, best)?.truth() {
                        best = *v;
                    }
                }
                best
            }
            ("date", [y, m, d]) => Q::Day(Date::new(
                i16::try_from(y.int()?).map_err(|_| Error::Overflow)?,
                i8::try_from(m.int()?).map_err(|_| Error::Value)?,
                i8::try_from(d.int()?).map_err(|_| Error::Value)?,
            )?),
            ("lunar", [m, d, tail @ ..]) if tail.len() <= 1 => {
                if !(1.0..=12.0).contains(&m.float()?) || d.float()? < 1.0 || d.float()? > 30.0 {
                    return Err(Error::Value);
                }
                let y = tail.first().map(|v| v.integer()).transpose()?.or(self.year);
                if y.is_some_and(|year| year != 0 && !(2025..2050).contains(&year)) {
                    return Err(Error::Value);
                }
                let day = d.float()?;
                let rounded = ((day - 1.0) * DAY as f64).round_ties_even().div_euclid(DAY as f64) + 1.0;
                let day = i64::try_from(num::round_half_even(rounded)).map_err(|_| Error::Value)?;
                Q::Day(lunar(m.integer()?, day, y, self.now.date())?)
            }
            ("months", [Q::Day(d), n]) => Q::Day(months(*d, n.integer()?)?),
            ("age", [Q::Day(d)]) => Q::Int(i128::from(age(*d, self.now.date()))),
            ("months", [Q::Moment(at), n]) => Q::Day(months(at.date(), n.integer()?)?),
            ("age", [Q::Moment(at)]) => Q::Int(i128::from(age(at.date(), self.now.date()))),
            ("days", [a]) => duration(*a, DAY)?,
            ("hours", [a]) => duration(*a, HOUR)?,
            _ => return Err(Error::Type),
        })
    }
}
fn months(d: Date, n: i64) -> Result<Date> {
    let offset = i64::from(d.year())
        .saturating_mul(12)
        .saturating_add(i64::from(d.month().saturating_sub(1)))
        .checked_add(n)
        .ok_or(Error::Overflow)?;
    let y = i16::try_from(offset.div_euclid(12)).map_err(|_| Error::Value)?;
    let m = i8::try_from(offset.rem_euclid(12).saturating_add(1)).map_err(|_| Error::Value)?;
    let civil = jiff::civil::Date::new(y, m, 1).map_err(|_| Error::Value)?;
    Ok(Date::new(y, m, d.day().min(civil.days_in_month()))?)
}
fn sum_range(ends: &[i128]) -> Result<i128> {
    let (start, end, step) = match ends {
        [end] => (0, *end, 1),
        [a, b] => (*a, *b, 1),
        [a, b, s] => (*a, *b, *s),
        _ => return Err(Error::Type),
    };
    if step == 0 {
        return Err(Error::Value);
    }
    if (step > 0 && start >= end) || (step < 0 && start <= end) {
        return Ok(0);
    }
    let length = start.abs_diff(end).div_ceil(step.unsigned_abs());
    if length > isize::MAX as u128 {
        return Err(Error::Overflow);
    }
    if length > 1_000_000 {
        return Err(Error::Value);
    }
    let mut total = 0_i128;
    let mut n = start;
    for i in 0..length {
        total = total.checked_add(n).ok_or(Error::Overflow)?;
        if i.saturating_add(1) < length {
            n = n.checked_add(step).ok_or(Error::Overflow)?;
        }
    }
    Ok(total)
}
fn binary(op: Op, a: Quantity, mut b: Quantity) -> Result<Quantity> {
    use Quantity as Q;
    let compare = |ordering: Option<std::cmp::Ordering>| {
        Q::Flag(ordering.is_some_and(|o| match op {
            Op::Lt => o.is_lt(),
            Op::Le => o.is_le(),
            Op::Gt => o.is_gt(),
            Op::Ge => o.is_ge(),
            _ => false,
        }))
    };
    let ordering = matches!(op, Op::Lt | Op::Le | Op::Gt | Op::Ge);
    if matches!(a, Q::Day(_) | Q::Moment(_))
        && matches!(op, Op::Add | Op::Sub | Op::Lt | Op::Le | Op::Gt | Op::Ge)
        && let Ok(days) = b.integer()
    {
        b = Q::Span(days.checked_mul(DAY).ok_or(Error::Overflow)?);
    }
    let adjusted = |value: i64| if op == Op::Sub { value.checked_neg().ok_or(Error::Overflow) } else { Ok(value) };
    let timestamp = |v: DateTime| -> Result<f64> { Ok(v.timestamp_in(&zone("Asia/Seoul")?)?) };
    match (a, b) {
        (Q::Day(a), Q::Day(b)) if ordering => return Ok(compare(Some(a.cmp(&b)))),
        (Q::Day(a), Q::Day(b)) if op == Op::Sub => return Ok(Q::Span(a.days_since(b).checked_mul(DAY).ok_or(Error::Overflow)?)),
        (Q::Day(a), Q::Span(b)) if matches!(op, Op::Add | Op::Sub) => return Ok(Q::Day(a.add_days(adjusted(b.div_euclid(DAY))?)?)),
        (Q::Span(a), Q::Day(b)) if op == Op::Add => return Ok(Q::Day(b.add_days(a.div_euclid(DAY))?)),
        (Q::Moment(a), Q::Span(b)) if matches!(op, Op::Add | Op::Sub) => {
            let moved = timestamp(a)? + adjusted(b)? as f64 / 1e6;
            // a clock elsewhere goes on showing the time there
            return Ok(Q::Moment(match a.offset() {
                Some(there) => DateTime::from_timestamp_offset(moved, there)?,
                None => DateTime::from_timestamp_in(moved, &zone("Asia/Seoul")?)?,
            }));
        }
        (Q::Moment(_), Q::Moment(_) | Q::Day(_)) | (Q::Day(_), Q::Moment(_)) if ordering || op == Op::Sub => {
            let moment = |v| match v {
                Q::Moment(d) => timestamp(d),
                Q::Day(d) => timestamp(DateTime::midnight(d)),
                _ => Err(Error::Type),
            };
            let (a, b) = (moment(a)?, moment(b)?);
            if ordering {
                return Ok(compare(a.partial_cmp(&b)));
            }
            return Ok(Q::Span(i64::try_from(num::round_half_even((a - b) * 1e6)).map_err(|_| Error::Overflow)?));
        }
        (Q::Span(a), Q::Span(b)) => {
            return Ok(match op {
                Op::Add => Q::Span(a.checked_add(b).ok_or(Error::Overflow)?),
                Op::Sub => Q::Span(a.checked_sub(b).ok_or(Error::Overflow)?),
                Op::Div | Op::Floor | Op::Mod if b == 0 => return Err(Error::Division),
                Op::Div => Q::Float(a as f64 / b as f64),
                Op::Floor | Op::Mod => {
                    let (q, r) = num::divmod(i128::from(a), i128::from(b)).ok_or(Error::Division)?;
                    if op == Op::Floor { Q::Int(q) } else { Q::Span(i64::try_from(r).map_err(|_| Error::Overflow)?) }
                }
                Op::Lt | Op::Le | Op::Gt | Op::Ge => compare(Some(a.cmp(&b))),
                _ => return Err(Error::Type),
            });
        }
        (Q::Span(a), b) if matches!(op, Op::Mul | Op::Div | Op::Floor) => {
            let n = b.float()?;
            if op != Op::Mul && n == 0.0 {
                return Err(Error::Division);
            }
            let raw = if op == Op::Mul { a as f64 * n } else { a as f64 / n };
            return Ok(Q::Span(
                i64::try_from(if op == Op::Floor { round(raw.floor())? } else { round(raw)? }).map_err(|_| Error::Overflow)?,
            ));
        }
        (a, Q::Span(b)) if op == Op::Mul => return binary(op, Q::Span(b), a),
        _ => (),
    }
    if let (Ok(x), Ok(y)) = (a.int(), b.int()) {
        if ordering {
            return Ok(compare(Some(x.cmp(&y))));
        }
        if op == Op::Pow && y >= 0 {
            guard_power(x as f64, y as f64)?;
            let exponent = u32::try_from(y).map_err(|_| Error::Overflow)?;
            return Ok(match x.checked_pow(exponent) {
                Some(n) => Q::Int(n),
                None => Q::WideInt { base: x, exponent },
            });
        }
        let exact = match op {
            Op::Add => x.checked_add(y),
            Op::Sub => x.checked_sub(y),
            Op::Mul => x.checked_mul(y),
            Op::Floor | Op::Mod => {
                if y == 0 {
                    return Err(Error::Division);
                }
                let (q, r) = num::divmod(x, y).ok_or(Error::Overflow)?;
                Some(if op == Op::Floor { q } else { r })
            }
            Op::Div | Op::Pow => return float_op(op, x as f64, y as f64),
            _ => return Err(Error::Type),
        };
        return exact.map(Q::Int).ok_or(Error::Overflow);
    }
    let (a, b) = (a.float()?, b.float()?);
    if ordering { Ok(compare(a.partial_cmp(&b))) } else { float_op(op, a, b) }
}
fn guard_power(a: f64, b: f64) -> Result<()> {
    if b.abs() * (a.abs() + 2.0).log2() > 4000.0 { Err(Error::Value) } else { Ok(()) }
}
fn float_op(op: Op, a: f64, b: f64) -> Result<Quantity> {
    if matches!(op, Op::Div | Op::Floor | Op::Mod) && b == 0.0 {
        return Err(Error::Division);
    }
    let n = match op {
        Op::Add => a + b,
        Op::Sub => a - b,
        Op::Mul => a * b,
        Op::Div => a / b,
        Op::Floor | Op::Mod => {
            let (q, r) = num::float_divmod(a, b);
            if op == Op::Floor { q } else { r }
        }
        Op::Pow => {
            guard_power(a, b)?;
            if a == 0.0 && b < 0.0 {
                return Err(Error::Division);
            }
            let p = a.powf(b);
            if p.is_infinite() && a.is_finite() && b.is_finite() {
                return Err(Error::Overflow);
            }
            p
        }
        _ => return Err(Error::Type),
    };
    Ok(Quantity::Float(n))
}
fn decimal_power(base: i128, exponent: u32) -> Result<String> {
    use std::fmt::Write;
    const RADIX: u64 = 1_000_000_000;
    let mut remaining = base.unsigned_abs();
    let mut factor = Vec::new();
    while remaining != 0 {
        factor.push(u64::try_from(remaining.checked_rem(u128::from(RADIX)).unwrap_or(0)).map_err(|_| Error::Overflow)?);
        remaining = remaining.div_euclid(u128::from(RADIX));
    }
    let mut digits = vec![1_u64];
    for _ in 0..exponent {
        let mut next = vec![0_u64; digits.len().saturating_add(factor.len())];
        for (i, x) in digits.iter().enumerate() {
            let mut carry = 0_u64;
            for (j, y) in factor.iter().enumerate() {
                let slot = next.get_mut(i.saturating_add(j)).ok_or(Error::Overflow)?;
                let sum = x.saturating_mul(*y).saturating_add(*slot).saturating_add(carry);
                *slot = sum % RADIX;
                carry = sum.div_euclid(RADIX);
            }
            *next.get_mut(i.saturating_add(factor.len())).ok_or(Error::Overflow)? = carry;
        }
        while next.len() > 1 && next.last() == Some(&0) {
            next.pop();
        }
        digits = next;
    }
    let mut digits = digits.into_iter().rev();
    let mut out = if base < 0 && exponent % 2 == 1 { "-".to_owned() } else { String::new() };
    write!(&mut out, "{}", digits.next().unwrap_or(0)).map_err(|_| Error::Value)?;
    for digit in digits {
        write!(&mut out, "{digit:09}").map_err(|_| Error::Value)?;
    }
    Ok(out)
}

/// A number as it is printed, with a comma before every three digits.
pub fn grouped(n: &str) -> String {
    if n.contains(['e', 'E']) {
        return n.to_owned();
    }
    let (sign, digits) = n.strip_prefix('-').map_or(("", n), |n| ("-", n));
    let (whole, frac) = digits.split_once('.').map_or((digits, None), |(a, b)| (a, Some(b)));
    let mut out = sign.to_owned();
    for (i, c) in whole.char_indices() {
        if i != 0 && whole.len().saturating_sub(i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(frac) = frac {
        out.push('.');
        out.push_str(frac);
    }
    out
}
pub fn calculate(expr: &str, names: &BTreeMap<String, Quantity>, unit: &str, year: Option<i64>, now: DateTime) -> Result<String> {
    use Quantity as Q;
    let result = Evaluator { names, now, year }.evaluate(&parse(expr)?)?;
    let date_text = |date: Date| -> String {
        let day = usize::try_from(date.weekday()).ok().and_then(|i| "월화수목금토일".chars().nth(i)).unwrap_or(' ');
        format!("{} ({day})", date.isoformat())
    };
    let n = match result {
        Q::Day(date) => return Ok(date_text(date)),
        Q::Moment(moment) => return Ok(format!("{} {:02}:{:02}", date_text(moment.date()), moment.hour(), moment.minute())),
        Q::Span(span) => {
            let size = span.unsigned_abs().div_euclid(1_000_000);
            let (days, secs) = (size.div_euclid(86400), size % 86400);
            let mut out = if span < 0 { "-".to_owned() } else { String::new() };
            if days != 0 || secs == 0 {
                out.push_str(&format!("{days}일"));
            }
            if secs != 0 {
                if days != 0 {
                    out.push(' ');
                }
                out.push_str(&format!("{}시간 {}분", secs.div_euclid(3600), (secs % 3600).div_euclid(60)));
            }
            return Ok(out);
        }
        Q::Int(n) => n.to_string(),
        Q::WideInt { base, exponent } => {
            result.float()?;
            decimal_power(base, exponent)?
        }
        Q::Float(n) if n.is_finite() => {
            let n = if n.abs() >= 1.0 {
                num::round_to(n, if unit == "원" && n.abs() >= 100.0 { 0 } else { 2 }).map_err(num_error)?
            } else {
                num::general(n, 4).parse().map_err(|_| Error::Value)?
            };
            if n.fract() == 0.0 { format!("{:.0}", n + 0.0) } else { num::float_str(n) }
        }
        Q::Float(_) | Q::Flag(_) | Q::Other => return Err(Error::Value),
    };
    let sep = if matches!(unit, "원" | "%" | "일" | "살" | "년" | "개" | "배") { "" } else { " " };
    Ok(text::strip(&format!("{}{sep}{unit}", grouped(&n))).to_owned())
}
