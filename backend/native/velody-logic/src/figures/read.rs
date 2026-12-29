//! The reader of the board's language. It reads as much of Python's grammar as it takes to tell what Python could
//! read from what it could not, and keeps a small tree of what the language can work out.

use super::{
    board::Figure,
    lex::{Kind, Lexer, Token, Unreadable},
    value::Value,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Op {
    Add,
    Sub,
    Mul,
    Div,
    FloorDiv,
    Mod,
    Other,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Cmp {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    Other,
}

/// The signs in front of an operand of `**`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Signs {
    pub(super) count: usize,
    pub(super) negative: bool,
    pub(super) inverted: bool, // a `~`, which is no part of the language
}

#[derive(Debug)]
pub(super) enum Expr {
    Const(Value),
    Name(String),
    List(Vec<Expr>),            // or a tuple
    Signed(Vec<(Signs, Expr)>), // `-a ** -b`: signs and operands of `**`, the leftmost first
    Chain(Box<Expr>, Vec<(Op, Expr)>),
    Bool(bool, Vec<Expr>), // true: and
    Compare(Box<Expr>, Vec<(Cmp, Expr)>),
    Call(String, Vec<Expr>, Vec<(String, Expr)>),
    Starred(Box<Expr>),
    Place, // `a.b` or `a[0]`: it can stand left of `=` and is no part of the language
    Other,
}

impl Expr {
    fn assignable(&self) -> bool {
        match self {
            Self::Name(_) | Self::Place => true,
            Self::List(items) => items.iter().all(Self::assignable),
            Self::Starred(inner) => inner.assignable(),
            Self::Const(_) | Self::Signed(_) | Self::Chain(..) | Self::Bool(..) | Self::Compare(..) | Self::Call(..) | Self::Other => false,
        }
    }
    fn calls(&self, names: &mut Vec<String>) {
        match self {
            // What the language has not is not called, nor are its arguments worked out.
            Self::Call(name, given, keywords) if Figure::method(name).is_some() => {
                names.push(name.clone());
                given.iter().chain(keywords.iter().map(|(_, e)| e)).for_each(|e| e.calls(names));
            }
            Self::List(items) | Self::Bool(_, items) => items.iter().for_each(|e| e.calls(names)),
            Self::Signed(parts) => parts.iter().for_each(|(_, e)| e.calls(names)),
            Self::Chain(first, rest) => std::iter::once(&**first).chain(rest.iter().map(|(_, e)| e)).for_each(|e| e.calls(names)),
            Self::Compare(first, rest) => std::iter::once(&**first).chain(rest.iter().map(|(_, e)| e)).for_each(|e| e.calls(names)),
            Self::Const(_) | Self::Name(_) | Self::Call(..) | Self::Starred(_) | Self::Place | Self::Other => {}
        }
    }
    fn single(&self) -> bool {
        matches!(self, Self::Name(_) | Self::Place)
    }
}

const NOT: u8 = 3;
const COMPARISON: u8 = 4;

#[derive(Clone, Copy)]
enum Join {
    Or,
    And,
    Not,
    Compare(Cmp),
    Chain(Op),
}

/// Operands of one level that wait for the last of them.
struct Group {
    level: u8,
    first: Expr,
    rest: Vec<(Join, Expr)>,
    join: Join, // before the operand that is awaited
}

impl Group {
    fn close(mut self, last: Expr) -> Expr {
        self.rest.push((self.join, last));
        let first = Box::new(self.first);
        let rest = self.rest.into_iter();
        match self.join {
            Join::Not => Expr::Other,
            Join::Or | Join::And => {
                let all = std::iter::once(*first).chain(rest.map(|(_, e)| e)).collect();
                Expr::Bool(matches!(self.join, Join::And), all)
            }
            Join::Compare(_) => Expr::Compare(
                first,
                rest.filter_map(|(join, e)| if let Join::Compare(cmp) = join { Some((cmp, e)) } else { None }).collect(),
            ),
            Join::Chain(_) => {
                Expr::Chain(first, rest.filter_map(|(join, e)| if let Join::Chain(op) = join { Some((op, e)) } else { None }).collect())
            }
        }
    }
}

pub(super) enum Stmt {
    Expr(Expr),
    Assign(Expr, Expr), // target, value
    Other,
}

type Read<T = Expr> = Result<T, Unreadable>;
/// By place and by name.
type Arguments = (Vec<Expr>, Vec<(String, Expr)>);

pub(super) fn statements(source: &str) -> Read<Vec<Stmt>> {
    let tokens = Lexer::new(source).all()?;
    let mut reader = Parser { tokens: &tokens, at: 0 };
    let mut out = Vec::new();
    while reader.kind() != Kind::End {
        reader.statement(&mut out)?;
    }
    Ok(out)
}

/// The names of what a statement, or an expression, would call: the tests of the kept cases count them, so that a
/// quoted `point(...)` or one in a comment is not taken for a call.
pub fn calls(source: &str, expression_only: bool) -> Vec<String> {
    let read = if expression_only { expression(source.trim()).map(|e| vec![Stmt::Expr(e)]) } else { statements(source.trim()) };
    let mut names = Vec::new();
    for statement in read.iter().flatten() {
        if let Stmt::Expr(e) | Stmt::Assign(_, e) = statement {
            e.calls(&mut names);
        }
    }
    names
}

pub(super) fn expression(source: &str) -> Read {
    let tokens = Lexer::new(source).all()?;
    let mut reader = Parser { tokens: &tokens, at: 0 };
    let e = reader.testlist()?;
    if matches!(&e, Expr::Starred(_)) || matches!(&e, Expr::List(l) if l.iter().any(|e| matches!(e, Expr::Starred(_)))) {
        return Err(Unreadable);
    }
    while reader.kind() == Kind::Newline {
        reader.bump();
    }
    reader.done()?;
    Ok(e)
}

/// The inside of a `{...}` of an f-string, which only has to be readable.
pub(super) fn field(tokens: &[Token]) -> Read<()> {
    let mut reader = Parser { tokens, at: 0 };
    reader.assigned()?;
    reader.newline()?;
    reader.done()
}

struct Parser<'a> {
    tokens: &'a [Token],
    at: usize,
}

impl<'a> Parser<'a> {
    fn kind(&self) -> Kind {
        self.tokens.get(self.at).map_or(Kind::End, |t| t.kind)
    }
    fn word(&self) -> &'a str {
        self.tokens.get(self.at).map_or("", |t| &t.word)
    }
    fn sign(&self) -> &'a str {
        if self.kind() == Kind::Sign { self.word() } else { "" }
    }
    fn is(&self, sign: &str) -> bool {
        self.sign() == sign
    }
    fn bump(&mut self) -> Option<&'a Token> {
        let token = self.tokens.get(self.at);
        self.at = self.at.saturating_add(1);
        token
    }
    fn eat(&mut self, sign: &str) -> bool {
        let is = self.is(sign);
        if is {
            self.bump();
        }
        is
    }
    fn need(&mut self, sign: &str) -> Read<()> {
        if self.eat(sign) { Ok(()) } else { Err(Unreadable) }
    }
    fn expect(&mut self, kind: Kind) -> Read<&'a str> {
        let word = self.word();
        if self.kind() != kind {
            return Err(Unreadable);
        }
        self.bump();
        Ok(word)
    }
    fn name(&mut self) -> Read<()> {
        self.expect(Kind::Name).map(|_| ())
    }
    fn newline(&mut self) -> Read<()> {
        self.expect(Kind::Newline).map(|_| ())
    }
    fn done(&self) -> Read<()> {
        if self.kind() == Kind::End { Ok(()) } else { Err(Unreadable) }
    }
    /// Whether an expression can begin here.
    fn starts(&self) -> bool {
        match self.kind() {
            Kind::Name | Kind::Constant | Kind::Text | Kind::Bytes | Kind::Format => true,
            Kind::Sign => {
                matches!(
                    self.word(),
                    "(" | "[" | "{" | "-" | "+" | "~" | "*" | "..." | "not" | "lambda" | "await" | "True" | "False" | "None"
                )
            }
            Kind::Newline | Kind::Indent | Kind::Dedent | Kind::End => false,
        }
    }
    fn comprehends(&self) -> bool {
        self.is("for") || self.is("async")
    }

    // ---------------------------------------------------------------- statements

    fn statement(&mut self, out: &mut Vec<Stmt>) -> Read<()> {
        if matches!(self.sign(), "if" | "while" | "for" | "try" | "def" | "class" | "with" | "async" | "@") {
            self.compound()?;
            out.push(Stmt::Other);
        } else if self.kind() == Kind::Name && self.word() == "match" {
            // `match` is also a name: it is a statement only if the line cannot be read otherwise.
            let (at, kept) = (self.at, out.len());
            if self.line(out).is_err() {
                self.at = at;
                out.truncate(kept);
                self.matching()?;
                out.push(Stmt::Other);
            }
        } else {
            self.line(out)?;
        }
        Ok(())
    }

    fn line(&mut self, out: &mut Vec<Stmt>) -> Read<()> {
        loop {
            out.push(self.simple()?);
            if !self.eat(";") || self.kind() == Kind::Newline {
                return self.newline();
            }
        }
    }

    fn simple(&mut self) -> Read<Stmt> {
        match self.sign() {
            "pass" | "break" | "continue" => {
                self.bump();
            }
            "return" => {
                self.bump();
                if self.starts() {
                    self.testlist()?;
                }
            }
            "raise" => {
                self.bump();
                if self.starts() {
                    self.test()?;
                    if self.eat("from") {
                        self.test()?;
                    }
                }
            }
            "assert" => {
                self.bump();
                self.test()?;
                if self.eat(",") {
                    self.test()?;
                }
            }
            "del" => {
                self.bump();
                loop {
                    let target = self.binary(5)?;
                    if !target.assignable() {
                        return Err(Unreadable);
                    }
                    if !self.eat(",") || !self.starts() {
                        break;
                    }
                }
            }
            "global" | "nonlocal" => {
                self.bump();
                self.name()?;
                while self.eat(",") {
                    self.name()?;
                }
            }
            "import" => {
                self.bump();
                loop {
                    self.dotted()?;
                    self.alias()?;
                    if !self.eat(",") {
                        break;
                    }
                }
            }
            "from" => self.import_from()?,
            "yield" => {
                self.yielded()?;
                return Ok(Stmt::Expr(Expr::Other));
            }
            _ => return self.assignment(),
        }
        Ok(Stmt::Other)
    }

    fn dotted(&mut self) -> Read<()> {
        self.name()?;
        while self.eat(".") {
            self.name()?;
        }
        Ok(())
    }

    fn alias(&mut self) -> Read<()> {
        if self.eat("as") {
            self.name()?;
        }
        Ok(())
    }

    fn import_from(&mut self) -> Read<()> {
        self.bump();
        let mut dots = false;
        while self.eat(".") || self.eat("...") {
            dots = true;
        }
        if !dots || !self.is("import") {
            self.dotted()?;
        }
        self.need("import")?;
        if self.eat("*") {
            return Ok(());
        }
        let bracketed = self.eat("(");
        loop {
            self.name()?;
            self.alias()?;
            if !self.eat(",") || bracketed && self.is(")") {
                break;
            }
        }
        if bracketed { self.need(")") } else { Ok(()) }
    }

    fn assignment(&mut self) -> Read<Stmt> {
        if self.kind() == Kind::Name
            && self.word() == "type"
            && self.tokens.get(self.at.saturating_add(1)).is_some_and(|t| t.kind == Kind::Name)
        {
            self.bump();
            self.bump();
            if self.eat("[") {
                self.slices()?;
            }
            self.need("=")?;
            self.test()?;
            return Ok(Stmt::Other);
        }
        let first = self.testlist()?;
        if matches!(self.sign(), "+=" | "-=" | "*=" | "/=" | "//=" | "%=" | "**=" | "&=" | "|=" | "^=" | "<<=" | ">>=" | "@=") {
            self.bump();
            self.assigned()?;
            return if first.single() { Ok(Stmt::Other) } else { Err(Unreadable) };
        }
        if self.eat(":") {
            self.test()?;
            if self.eat("=") {
                self.assigned()?;
            }
            return if first.single() { Ok(Stmt::Other) } else { Err(Unreadable) };
        }
        if !self.is("=") {
            return Ok(Stmt::Expr(first));
        }
        let mut targets = Vec::new();
        let mut value = first;
        while self.eat("=") {
            targets.push(std::mem::replace(&mut value, self.assigned()?));
        }
        if !targets.iter().all(Expr::assignable) {
            return Err(Unreadable);
        }
        let one = targets.len() == 1;
        Ok(targets.pop().filter(|_| one).map_or(Stmt::Other, |target| Stmt::Assign(target, value)))
    }

    /// What can stand right of `=`.
    fn assigned(&mut self) -> Read {
        if self.is("yield") {
            self.yielded()?;
            return Ok(Expr::Other);
        }
        self.testlist()
    }

    fn yielded(&mut self) -> Read<()> {
        self.need("yield")?;
        if self.eat("from") {
            self.test()?;
        } else if self.starts() {
            self.testlist()?;
        }
        Ok(())
    }

    /// A `:` and what belongs to it. Nothing in it is ever worked out.
    fn block(&mut self) -> Read<()> {
        self.need(":")?;
        let mut unused = Vec::new();
        if self.kind() != Kind::Newline {
            return self.line(&mut unused);
        }
        self.bump();
        self.expect(Kind::Indent)?;
        while self.kind() != Kind::Dedent {
            self.statement(&mut unused)?;
        }
        self.bump();
        Ok(())
    }

    fn otherwise(&mut self) -> Read<()> {
        if self.eat("else") { self.block() } else { Ok(()) }
    }

    fn compound(&mut self) -> Read<()> {
        if self.is("@") {
            while self.eat("@") {
                self.item(true)?;
                self.newline()?;
            }
            if !matches!(self.sign(), "def" | "class" | "async") {
                return Err(Unreadable);
            }
        }
        let asynchronous = self.eat("async");
        let word = self.sign();
        self.bump();
        if asynchronous && !matches!(word, "def" | "for" | "with") {
            return Err(Unreadable);
        }
        match word {
            "if" | "while" => {
                self.item(true)?;
                self.block()?;
                while word == "if" && self.eat("elif") {
                    self.item(true)?;
                    self.block()?;
                }
                self.otherwise()
            }
            "for" => {
                self.targets()?;
                self.need("in")?;
                self.testlist()?;
                self.block()?;
                self.otherwise()
            }
            "def" | "class" => {
                self.name()?;
                if self.eat("[") {
                    self.slices()?;
                }
                if word == "def" {
                    self.need("(")?;
                    self.parameters(")", true)?;
                    self.need(")")?;
                    if self.eat("->") {
                        self.test()?;
                    }
                } else if self.eat("(") {
                    self.arguments()?;
                }
                self.block()
            }
            "with" => {
                loop {
                    self.test()?;
                    if self.eat("as") && !self.binary(5)?.assignable() {
                        return Err(Unreadable);
                    }
                    if !self.eat(",") {
                        break;
                    }
                }
                self.block()
            }
            "try" => {
                self.block()?;
                let mut caught = false;
                while self.eat("except") {
                    caught = true;
                    self.eat("*");
                    if !self.is(":") {
                        self.testlist()?;
                        self.alias()?;
                    }
                    self.block()?;
                }
                if caught {
                    self.otherwise()?;
                }
                if self.eat("finally") {
                    self.block()
                } else if caught {
                    Ok(())
                } else {
                    Err(Unreadable)
                }
            }
            _ => Err(Unreadable),
        }
    }

    fn matching(&mut self) -> Read<()> {
        self.bump();
        self.testlist()?;
        self.need(":")?;
        self.newline()?;
        self.expect(Kind::Indent)?;
        while self.kind() != Kind::Dedent {
            if self.expect(Kind::Name)? != "case" {
                return Err(Unreadable);
            }
            // A pattern has no `if` of its own: that one guards the case.
            loop {
                self.eat("*");
                self.binary(1)?;
                if !self.eat(",") || self.is("if") || self.is(":") {
                    break;
                }
            }
            self.alias()?;
            if self.eat("if") {
                self.item(true)?;
            }
            self.block()?;
        }
        self.bump();
        Ok(())
    }

    // ---------------------------------------------------------------- expressions

    /// `a, b`: one expression, or several as a tuple.
    fn testlist(&mut self) -> Read {
        let first = self.item(false)?;
        if !self.is(",") {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.eat(",") && self.starts() {
            items.push(self.item(false)?);
        }
        Ok(Expr::List(items))
    }

    /// One of a list: also `*a` and, inside brackets, `a := b`.
    fn item(&mut self, walrus: bool) -> Read {
        if self.eat("*") {
            return Ok(Expr::Starred(Box::new(self.binary(5)?)));
        }
        let e = self.test()?;
        if walrus && matches!(e, Expr::Name(_)) && self.eat(":=") {
            self.test()?;
            return Ok(Expr::Other);
        }
        Ok(e)
    }

    /// `a if b else c`, `lambda: a`, or what stands below them.
    fn test(&mut self) -> Read {
        let mut refused = false;
        loop {
            if self.eat("lambda") {
                self.parameters(":", false)?;
                self.need(":")?;
                refused = true;
                continue;
            }
            let e = self.binary(1)?;
            if self.eat("if") {
                self.binary(1)?;
                self.need("else")?;
                refused = true;
                continue;
            }
            return Ok(if refused { Expr::Other } else { e });
        }
    }

    /// How tightly the operator here binds.
    fn level(&self) -> Option<u8> {
        Some(match self.sign() {
            "or" => 1,
            "and" => 2,
            "==" | "!=" | "<" | ">" | "<=" | ">=" | "in" | "is" => COMPARISON,
            "not" if self.tokens.get(self.at.saturating_add(1)).is_some_and(|t| t.kind == Kind::Sign && t.word == "in") => COMPARISON,
            "|" => 5,
            "^" => 6,
            "&" => 7,
            "<<" | ">>" => 8,
            "+" | "-" => 9,
            "*" | "/" | "//" | "%" | "@" => 10,
            _ => return None,
        })
    }

    fn comparison(&mut self) -> Option<Cmp> {
        if self.level() != Some(COMPARISON) {
            return None;
        }
        let cmp = match self.sign() {
            "==" => Cmp::Eq,
            "!=" => Cmp::Ne,
            "<" => Cmp::Lt,
            ">" => Cmp::Gt,
            "<=" => Cmp::Le,
            ">=" => Cmp::Ge,
            _ => Cmp::Other,
        };
        if self.eat("is") {
            self.eat("not");
        } else {
            self.eat("not");
            self.bump();
        }
        Some(cmp)
    }

    /// Operands joined by operators that bind at least as tightly as `min`. The operators that wait for their right
    /// side are kept in a list, so that only brackets make the reader call itself.
    fn binary(&mut self, min: u8) -> Read {
        let mut waiting: Vec<Group> = Vec::new();
        loop {
            // `not` stands below the comparisons and above `and`.
            let mut floor = waiting.last().map_or(min, |group| group.level.saturating_add(1));
            while floor <= NOT && self.eat("not") {
                waiting.push(Group { level: NOT, first: Expr::Other, rest: Vec::new(), join: Join::Not });
                floor = NOT;
            }
            let mut operand = self.factor()?;
            let next = self.level().filter(|&level| level >= min);
            while let Some(group) = waiting.pop_if(|group| next.is_none_or(|next| group.level > next)) {
                operand = group.close(operand);
            }
            let Some(level) = next else { return Ok(operand) };
            let join = self.joined(level).ok_or(Unreadable)?;
            match waiting.last_mut().filter(|group| group.level == level) {
                Some(group) => {
                    group.rest.push((group.join, operand));
                    group.join = join;
                }
                None => waiting.push(Group { level, first: operand, rest: Vec::new(), join }),
            }
        }
    }

    /// Takes the operator here, which binds at `level`.
    fn joined(&mut self, level: u8) -> Option<Join> {
        if level == COMPARISON {
            return self.comparison().map(Join::Compare);
        }
        let sign = self.sign();
        self.bump();
        Some(match sign {
            "or" => Join::Or,
            "and" => Join::And,
            "+" => Join::Chain(Op::Add),
            "-" => Join::Chain(Op::Sub),
            "*" => Join::Chain(Op::Mul),
            "/" => Join::Chain(Op::Div),
            "//" => Join::Chain(Op::FloorDiv),
            "%" => Join::Chain(Op::Mod),
            _ => Join::Chain(Op::Other),
        })
    }

    /// An operand with its signs, and the `**` after it.
    fn factor(&mut self) -> Read {
        let mut parts = Vec::new();
        loop {
            let mut signs = Signs::default();
            loop {
                if self.eat("-") {
                    signs.negative = !signs.negative;
                } else if self.eat("~") {
                    signs.inverted = true;
                } else if !self.eat("+") {
                    break;
                }
                signs.count = signs.count.saturating_add(1);
            }
            let awaited = self.eat("await");
            let operand = self.primary()?;
            parts.push((signs, if awaited { Expr::Other } else { operand }));
            if !self.eat("**") {
                break;
            }
        }
        if parts.len() == 1 && parts.iter().all(|(signs, _)| signs.count == 0) {
            return parts.pop().map(|(_, operand)| operand).ok_or(Unreadable);
        }
        Ok(Expr::Signed(parts))
    }

    fn primary(&mut self) -> Read {
        let kind = self.kind();
        let mut e = match kind {
            Kind::Text | Kind::Bytes | Kind::Format => self.strings()?,
            Kind::Name => Expr::Name(self.expect(Kind::Name)?.to_owned()),
            Kind::Constant => match self.bump().map(|t| &t.value) {
                Some(Value::Point(_)) | None => Expr::Other, // `1j`
                Some(value) => Expr::Const(value.clone()),
            },
            Kind::Sign => {
                let sign = self.sign();
                self.bump();
                match sign {
                    "True" => Expr::Const(Value::Bool(true)),
                    "False" => Expr::Const(Value::Bool(false)),
                    "None" | "..." => Expr::Other,
                    "(" => self.enclosed(")")?,
                    "[" => self.enclosed("]")?,
                    "{" => self.braces()?,
                    _ => return Err(Unreadable),
                }
            }
            Kind::Newline | Kind::Indent | Kind::Dedent | Kind::End => return Err(Unreadable),
        };
        loop {
            if self.eat("(") {
                let (given, named) = self.arguments()?;
                e = if let Expr::Name(name) = e { Expr::Call(name, given, named) } else { Expr::Other };
            } else if self.eat("[") {
                self.slices()?;
                e = Expr::Place;
            } else if self.eat(".") {
                self.name()?;
                e = Expr::Place;
            } else {
                return Ok(e);
            }
        }
    }

    /// Strings side by side are one.
    fn strings(&mut self) -> Read {
        let (mut joined, mut bytes, mut texts, mut format) = (String::new(), false, false, false);
        loop {
            match self.kind() {
                Kind::Text => texts = true,
                Kind::Bytes => bytes = true,
                Kind::Format => format = true,
                Kind::Name | Kind::Sign | Kind::Constant | Kind::Newline | Kind::Indent | Kind::Dedent | Kind::End => break,
            }
            joined.push_str(self.word());
            self.bump();
        }
        if bytes && (texts || format) {
            return Err(Unreadable);
        }
        Ok(if bytes || format { Expr::Other } else { Expr::Const(Value::text(joined)) })
    }

    /// After `(` or `[`.
    fn enclosed(&mut self, close: &str) -> Read {
        if self.eat(close) {
            return Ok(Expr::List(Vec::new()));
        }
        if close == ")" && self.is("yield") {
            self.yielded()?;
            self.need(close)?;
            return Ok(Expr::Other);
        }
        let first = self.item(true)?;
        if self.comprehends() {
            self.comprehension()?;
            self.need(close)?;
            return Ok(Expr::Other);
        }
        if close == ")" && self.eat(close) {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.eat(",") && !self.is(close) {
            items.push(self.item(true)?);
        }
        self.need(close)?;
        Ok(Expr::List(items))
    }

    /// A set or a dict, which the language has not.
    fn braces(&mut self) -> Read {
        while !self.eat("}") {
            if self.eat("**") {
                self.binary(5)?;
            } else {
                self.item(true)?;
                if self.eat(":") {
                    self.test()?;
                }
            }
            if self.comprehends() {
                self.comprehension()?;
            }
            if !self.eat(",") {
                self.need("}")?;
                break;
            }
        }
        Ok(Expr::Other)
    }

    /// After the `(` of a call.
    fn arguments(&mut self) -> Read<Arguments> {
        let (mut given, mut named) = (Vec::new(), Vec::new());
        let (mut keywords, mut spread) = (false, false);
        while !self.eat(")") {
            if self.eat("**") {
                self.test()?; // never worked out
                spread = true;
            } else if self.eat("*") {
                if spread {
                    return Err(Unreadable);
                }
                given.push(Expr::Starred(Box::new(self.test()?)));
            } else {
                let value = self.item(true)?;
                if self.eat("=") {
                    let Expr::Name(name) = value else { return Err(Unreadable) };
                    named.push((name, self.test()?));
                    keywords = true;
                } else if keywords || spread {
                    return Err(Unreadable);
                } else if self.comprehends() {
                    self.comprehension()?;
                    if !given.is_empty() || !self.is(")") {
                        return Err(Unreadable);
                    }
                    given.push(Expr::Other);
                } else {
                    given.push(value);
                }
            }
            if !self.eat(",") {
                self.need(")")?;
                break;
            }
        }
        Ok((given, named))
    }

    /// After the `[` of `a[...]`.
    fn slices(&mut self) -> Read<()> {
        let ends = |reader: &Self| reader.is(",") || reader.is("]");
        loop {
            if !self.is(":") {
                self.item(true)?;
            }
            if self.eat(":") {
                if !self.is(":") && !ends(self) {
                    self.test()?;
                }
                if self.eat(":") && !ends(self) {
                    self.test()?;
                }
            }
            if !self.eat(",") || self.is("]") {
                return self.need("]");
            }
        }
    }

    /// The targets of a `for`.
    fn targets(&mut self) -> Read<()> {
        loop {
            let starred = self.eat("*");
            let target = self.binary(5)?;
            if !target.assignable() || starred && matches!(target, Expr::Starred(_)) {
                return Err(Unreadable);
            }
            if !self.eat(",") || self.is("in") {
                return Ok(());
            }
        }
    }

    fn comprehension(&mut self) -> Read<()> {
        while self.comprehends() {
            self.eat("async");
            self.need("for")?;
            self.targets()?;
            self.need("in")?;
            self.binary(1)?;
            while self.eat("if") {
                self.binary(1)?;
            }
        }
        Ok(())
    }

    /// Of a `def` or a `lambda`, up to `end`.
    fn parameters(&mut self, end: &str, annotated: bool) -> Read<()> {
        while !self.is(end) {
            if !self.eat("/") {
                let starred = self.eat("*") || self.eat("**");
                if self.kind() == Kind::Name {
                    self.bump();
                    if annotated && self.eat(":") {
                        self.eat("*");
                        self.test()?;
                    }
                    if self.eat("=") {
                        self.test()?;
                    }
                } else if !starred {
                    return Err(Unreadable);
                }
            }
            if !self.eat(",") {
                break;
            }
        }
        Ok(())
    }
}
