//! A small parser for exactly what `Figure` accepts: names, numbers
//! (`1_000`, `1e3`, `.5`), strings, calls with keywords, `+ - * / ** %`
//! and friends, chained comparisons, `and`/`or`, lists, tuples, and
//! assignment with several names. Anything else Python parses becomes a
//! node the evaluator rejects; anything Python cannot parse is a
//! `SyntaxError`, which `add` turns into "it cannot be read".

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

use super::shapes::{Fault, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mult,
    Div,
    FloorDiv,
    Mod,
    Pow,
    BitOr,
    BitXor,
    BitAnd,
    Shl,
    Shr,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UnOp {
    USub,
    UAdd,
    Invert,
    Not,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CmpOp {
    Eq,
    NotEq,
    Lt,
    Gt,
    LtE,
    GtE,
    In,
    NotIn,
    Is,
    IsNot,
}

#[derive(Clone, Debug)]
pub enum Expr {
    Const(Const),
    Name(String),
    List(Vec<Expr>),
    Tuple(Vec<Expr>),
    Unary(UnOp, Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    BoolOp(bool, Vec<Expr>), // true = and
    Compare(Box<Expr>, Vec<CmpOp>, Vec<Expr>),
    Call(Box<Expr>, Vec<CallArg>, Vec<Keyword>),
    Subscript(Box<Expr>, Box<Expr>),
    Attr(Box<Expr>, String),
    Starred(Box<Expr>),
    Dict(Vec<(Option<Expr>, Expr)>),
    Set(Vec<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    Named(String, Box<Expr>),
    Lambda,
    Comp,
    Other,
}

#[derive(Clone, Debug)]
pub enum CallArg {
    Pos(Box<Expr>),
    Star(Box<Expr>),
    StarStar(Box<Expr>),
}

#[derive(Clone, Debug)]
pub struct Keyword {
    pub arg: Option<String>,
    pub value: Expr,
}

#[derive(Clone, Debug)]
pub enum Const {
    Int(i128),
    Float(f64),
    Str(String),
    Bool(bool),
    None,
    Bytes,
    Ellipsis,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Expr(Expr),
    Assign(Vec<Target>, Expr),
    Other,
}

#[derive(Clone, Debug)]
pub enum Target {
    Name(String),
    Tuple(Vec<Target>),
    List(Vec<Target>),
    Other,
}

fn syntax() -> Fault {
    Fault::Other("SyntaxError", String::new())
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Int(i128),
    Float(f64),
    Str(String),
    Bytes,
    FStr,
    Name(String),
    Op(String),
    Newline,
    Eof,
}

fn is_name_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}
fn is_name_char(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

fn lex_number(chars: &[char], i: &mut usize) -> Result<Tok, Fault> {
    let start = *i;
    // base-prefixed integers
    if chars[*i] == '0' && *i + 1 < chars.len() && matches!(chars[*i + 1], 'x' | 'X' | 'o' | 'O' | 'b' | 'B') {
        let radix = match chars[*i + 1] {
            'x' | 'X' => 16,
            'o' | 'O' => 8,
            _ => 2,
        };
        *i += 2;
        let mut val: i128 = 0;
        let mut any = false;
        while *i < chars.len() && (chars[*i].is_ascii_alphanumeric() || chars[*i] == '_') {
            let c = chars[*i];
            if c == '_' {
                *i += 1;
                continue;
            }
            let d = c.to_digit(radix).ok_or_else(syntax)?;
            any = true;
            val = val.checked_mul(radix as i128).and_then(|v| v.checked_add(d as i128)).unwrap_or(i128::MAX);
            *i += 1;
        }
        if !any {
            return Err(syntax());
        }
        return Ok(Tok::Int(val));
    }
    let mut is_float = false;
    let mut seen_digit = false;
    while *i < chars.len() && (chars[*i].is_ascii_digit() || chars[*i] == '_') {
        if chars[*i] != '_' {
            seen_digit = true;
        }
        *i += 1;
    }
    if *i < chars.len()
        && chars[*i] == '.'
        && (*i + 1 >= chars.len() || !matches!(chars[*i + 1], '.' | ' ' | '\t' | '\n' | ',' | ')' | ']' | '}' | ';'))
    {
        // `1.` or `1.5`; a following `.` would be an attribute, not a float.
        if *i + 1 < chars.len() && chars[*i + 1] == '.' {
            // handled by caller as attribute; do not consume
        } else {
            is_float = true;
            *i += 1;
            while *i < chars.len() && (chars[*i].is_ascii_digit() || chars[*i] == '_') {
                *i += 1;
            }
        }
    }
    if *i < chars.len() && (chars[*i] == 'e' || chars[*i] == 'E') {
        let mut j = *i + 1;
        if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
            j += 1;
        }
        if j < chars.len() && chars[j].is_ascii_digit() {
            is_float = true;
            *i = j;
            while *i < chars.len() && (chars[*i].is_ascii_digit() || chars[*i] == '_') {
                *i += 1;
            }
        }
    }
    let text: String = chars[start..*i].iter().collect();
    if !seen_digit && !is_float {
        return Err(syntax());
    }
    // Leading zeros in decimal integers are a syntax error in Python.
    let cleaned: String = text.chars().filter(|c| *c != '_').collect();
    if !is_float {
        let digits = cleaned.strip_prefix('-').unwrap_or(&cleaned);
        if digits.len() > 1 && digits.starts_with('0') {
            return Err(syntax());
        }
        return Ok(Tok::Int(cleaned.parse::<i128>().unwrap_or(i128::MAX)));
    }
    let _ = seen_digit;
    Ok(Tok::Float(cleaned.parse::<f64>().unwrap_or(0.0)))
}

fn lex_string(chars: &[char], i: &mut usize) -> Result<Tok, Fault> {
    // prefixes already consumed by caller? handled here from *i at quote/prefix
    let mut prefix = String::new();
    while *i < chars.len()
        && (chars[*i] == 'r'
            || chars[*i] == 'R'
            || chars[*i] == 'b'
            || chars[*i] == 'B'
            || chars[*i] == 'u'
            || chars[*i] == 'U'
            || chars[*i] == 'f'
            || chars[*i] == 'F')
        && *i + 1 < chars.len()
        && (chars[*i + 1] == '\'' || chars[*i + 1] == '"')
    {
        prefix.push(chars[*i]);
        *i += 1;
    }
    let quote = chars.get(*i).copied().ok_or_else(syntax)?;
    if quote != '\'' && quote != '"' {
        return Err(syntax());
    }
    let triple = *i + 2 < chars.len() && chars[*i + 1] == quote && chars[*i + 2] == quote;
    if triple {
        *i += 3;
    } else {
        *i += 1;
    }
    let raw = prefix.chars().any(|c| c == 'r' || c == 'R');
    let is_bytes = prefix.chars().any(|c| c == 'b' || c == 'B');
    let is_f = prefix.chars().any(|c| c == 'f' || c == 'F');
    if is_f {
        // F-strings: skip to the closing quote (handles braces naively).
        let mut depth = 0i32;
        while *i < chars.len() {
            let c = chars[*i];
            if !raw && c == '\\' {
                *i += 2;
                continue;
            }
            if c == '{' {
                depth += 1;
            }
            if c == '}' && depth > 0 {
                depth -= 1;
            }
            if depth == 0 && c == quote && (!triple || (*i + 2 < chars.len() && chars[*i + 1] == quote && chars[*i + 2] == quote)) {
                *i += if triple { 3 } else { 1 };
                return Ok(Tok::FStr);
            }
            if !triple && c == '\n' {
                return Err(syntax());
            }
            *i += 1;
        }
        return Err(syntax());
    }
    let mut out = String::new();
    loop {
        let c = chars.get(*i).copied().ok_or_else(syntax)?;
        if triple {
            if c == quote && *i + 2 < chars.len() && chars[*i + 1] == quote && chars[*i + 2] == quote {
                *i += 3;
                break;
            }
        } else if c == quote {
            *i += 1;
            break;
        }
        if !triple && c == '\n' {
            return Err(syntax());
        }
        if c == '\\' && !raw {
            *i += 1;
            let e = chars.get(*i).copied().ok_or_else(syntax)?;
            *i += 1;
            match e {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                '\\' => out.push('\\'),
                '\'' => out.push('\''),
                '"' => out.push('"'),
                '0'..='7' => {
                    let mut v = e as u32 - 48;
                    for _ in 0..2 {
                        if let Some(&d) = chars.get(*i) {
                            if ('0'..='7').contains(&d) {
                                v = v * 8 + d as u32 - 48;
                                *i += 1;
                            } else {
                                break;
                            }
                        }
                    }
                    out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
                }
                'x' => {
                    let mut v = 0u32;
                    for _ in 0..2 {
                        let d = chars.get(*i).and_then(|c| c.to_digit(16)).ok_or_else(syntax)?;
                        v = v * 16 + d;
                        *i += 1;
                    }
                    out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
                }
                'u' => {
                    let mut v = 0u32;
                    for _ in 0..4 {
                        let d = chars.get(*i).and_then(|c| c.to_digit(16)).ok_or_else(syntax)?;
                        v = v * 16 + d;
                        *i += 1;
                    }
                    out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
                }
                'U' => {
                    let mut v = 0u32;
                    for _ in 0..8 {
                        let d = chars.get(*i).and_then(|c| c.to_digit(16)).ok_or_else(syntax)?;
                        v = v * 16 + d;
                        *i += 1;
                    }
                    out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
                }
                'a' => out.push('\x07'),
                'b' => out.push('\x08'),
                'f' => out.push('\x0c'),
                'v' => out.push('\x0b'),
                '\n' => {}
                other => out.push(other),
            }
            continue;
        }
        out.push(c);
        *i += 1;
    }
    Ok(if is_bytes { Tok::Bytes } else { Tok::Str(out) })
}

fn tokenize(src: &str) -> Result<Vec<Tok>, Fault> {
    let chars: Vec<char> = src.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0usize;
    let mut paren_depth = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == ' ' || c == '\t' || c == '\r' {
            i += 1;
            continue;
        }
        if c == '\\' && i + 1 < chars.len() && chars[i + 1] == '\n' {
            i += 2;
            continue;
        }
        if c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '\n' {
            i += 1;
            if paren_depth == 0 {
                toks.push(Tok::Newline);
            }
            continue;
        }
        if c == '\'' || c == '"' || is_name_start(c) && i + 1 < chars.len() && (chars[i + 1] == '\'' || chars[i + 1] == '"') {
            toks.push(lex_string(&chars, &mut i)?);
            continue;
        }
        if c.is_ascii_digit() || c == '.' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit() {
            toks.push(lex_number(&chars, &mut i)?);
            continue;
        }
        if is_name_start(c) {
            let start = i;
            while i < chars.len() && is_name_char(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            toks.push(Tok::Name(word));
            continue;
        }
        let three = chars[i..].iter().take(3).collect::<String>();
        let two = chars[i..].iter().take(2).collect::<String>();
        let op = if ["**=", "//=", "..."].contains(&three.as_str()) {
            i += 3;
            three
        } else if ["==", "!=", "<=", ">=", "->", "<<", ">>", "**", "//", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", ":="]
            .contains(&two.as_str())
        {
            i += 2;
            two
        } else if "()[]{},:;.=<>+-*/%~&|^@".contains(c) {
            i += 1;
            c.to_string()
        } else {
            return Err(syntax());
        };
        if op == "(" || op == "[" || op == "{" {
            paren_depth += 1;
        }
        if (op == ")" || op == "]" || op == "}") && paren_depth > 0 {
            paren_depth -= 1;
        }
        toks.push(Tok::Op(op));
        continue;
    }
    toks.push(Tok::Eof);
    Ok(toks)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Tok {
        self.toks.get(self.pos).unwrap_or(&Tok::Eof)
    }
    fn peek2(&self) -> &Tok {
        self.toks.get(self.pos + 1).unwrap_or(&Tok::Eof)
    }
    fn bump(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos < self.toks.len() {
            self.pos += 1;
        }
        t
    }
    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Tok::Op(o) if o == op)
    }
    fn is_name(&self, name: &str) -> bool {
        matches!(self.peek(), Tok::Name(n) if n == name)
    }
    fn eat_op(&mut self, op: &str) -> bool {
        if self.is_op(op) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect_op(&mut self, op: &str) -> Result<(), Fault> {
        if self.eat_op(op) { Ok(()) } else { Err(syntax()) }
    }
    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Tok::Newline) {
            self.pos += 1;
        }
    }

    fn parse_program(&mut self) -> Result<Vec<Stmt>, Fault> {
        let mut out = Vec::new();
        self.skip_newlines();
        while !matches!(self.peek(), Tok::Eof) {
            out.push(self.parse_statement()?);
            // statement ends at newline, `;`, or EOF
            loop {
                if self.eat_op(";") {
                    if matches!(self.peek(), Tok::Eof) {
                        break;
                    }
                    out.push(self.parse_statement()?);
                } else {
                    break;
                }
            }
            self.skip_newlines();
        }
        Ok(out)
    }

    fn parse_eval(&mut self) -> Result<Expr, Fault> {
        self.skip_newlines();
        let e = self.parse_expr()?;
        self.skip_newlines();
        if !matches!(self.peek(), Tok::Eof) {
            return Err(syntax());
        }
        Ok(e)
    }

    fn parse_statement(&mut self) -> Result<Stmt, Fault> {
        // Compound statements and declarations: valid Python, but _do
        // rejects every one. Consume the header and its indented block.
        if matches!(self.peek(), Tok::Name(n) if ["if", "for", "while", "def", "class", "return", "import", "from", "try", "with", "del", "raise", "assert", "pass", "break", "continue", "global", "nonlocal", "yield", "async"].contains(&n.as_str()))
        {
            self.skip_compound()?;
            return Ok(Stmt::Other);
        }
        if self.is_op("pass") {
            return Err(syntax());
        }
        // Lookahead for assignment: parse a target-ish expression, then
        // decide. Assignment targets are only names/tuples/lists.
        let save = self.pos;
        if let Ok(targets) = self.try_parse_targets() {
            if self.is_op("=") {
                self.bump();
                let mut all = vec![targets];
                // Chained `a = b = value`: another target followed by `=`.
                loop {
                    let save2 = self.pos;
                    if let Ok(t) = self.try_parse_targets() {
                        if self.is_op("=") {
                            self.bump();
                            all.push(t);
                            continue;
                        }
                    }
                    self.pos = save2;
                    break;
                }
                let value = self.parse_expr()?;
                if all.len() == 1 {
                    return Ok(Stmt::Assign(all.into_iter().next().unwrap_or_default(), value));
                }
                return Ok(Stmt::Other);
            }
        }
        if matches!(self.peek(), Tok::Op(o) if o == "." || o == "[") {
            // `x.y = ...` / `x[0] = ...`: valid Python, rejected by _do.
            let mut depth = 0i32;
            let mut found = false;
            while !matches!(self.peek(), Tok::Newline | Tok::Eof) {
                if matches!(self.peek(), Tok::Op(o) if o == "(" || o == "[" || o == "{") {
                    depth += 1;
                }
                if matches!(self.peek(), Tok::Op(o) if o == ")" || o == "]" || o == "}") {
                    depth -= 1;
                }
                if depth == 0 && self.is_op("=") {
                    found = true;
                    break;
                }
                self.pos += 1;
            }
            if found {
                self.bump();
                let value = self.parse_expr()?;
                return Ok(Stmt::Assign(vec![Target::Other], value));
            }
            self.pos = save;
        }
        // Augmented / annotated assignment falls to Other.
        if self.try_parse_targets().is_ok() {
            if matches!(self.peek(), Tok::Op(o) if ["+=", "-=", "*=", "/=", "%=", "//=", "**=", "&=", "|=", "^=", "<<=", ">>="].contains(&o.as_str()))
                || self.is_op(":")
            {
                self.skip_to_line_end();
                return Ok(Stmt::Other);
            }
        }
        self.pos = save;
        let e = self.parse_expr()?;
        // `x = ...` handled above; an expression followed by `=` is a
        // syntax error in Python (e.g. `1 = 2`).
        if self.is_op("=") {
            return Err(syntax());
        }
        Ok(Stmt::Expr(e))
    }

    fn skip_to_line_end(&mut self) {
        while !matches!(self.peek(), Tok::Newline | Tok::Eof) {
            self.pos += 1;
        }
    }

    fn skip_compound(&mut self) -> Result<(), Fault> {
        // Skip header to `:`, then the indented block (all lines until a
        // line at the same depth would need indentation tracking; here we
        // skip until a statement at top level is ambiguous, so consume
        // lines while they are indented relative to the first block line).
        // The tokenizer dropped indentation, so we consume everything
        // until EOF or a `;`/newline sequence that starts a fresh simple
        // statement is not distinguishable. For the cases that reach
        // here, consuming the whole rest is safe: _do rejects the first
        // node before any following statement would run.
        while !matches!(self.peek(), Tok::Eof) {
            self.pos += 1;
        }
        Ok(())
    }

    fn try_parse_targets(&mut self) -> Result<Vec<Target>, Fault> {
        let first = self.parse_target()?;
        let mut targets = vec![first];
        while self.eat_op(",") {
            if matches!(self.peek(), Tok::Op(o) if o == "=" || o == ";" ) || matches!(self.peek(), Tok::Newline | Tok::Eof) {
                break;
            }
            targets.push(self.parse_target()?);
        }
        if targets.len() > 1 { Ok(vec![Target::Tuple(targets)]) } else { Ok(targets) }
    }

    fn parse_target(&mut self) -> Result<Target, Fault> {
        if let Tok::Name(n) = self.peek().clone() {
            if [
                "True", "False", "None", "and", "or", "not", "in", "is", "if", "else", "for", "while", "lambda", "await", "yield", "from",
                "import", "as", "def", "class", "return", "pass", "break", "continue", "global", "nonlocal", "assert", "del", "raise",
                "try", "except", "finally", "with", "async",
            ]
            .contains(&n.as_str())
            {
                return Err(syntax());
            }
            self.bump();
            return Ok(Target::Name(n));
        }
        if self.eat_op("(") {
            let mut items = Vec::new();
            if !self.is_op(")") {
                loop {
                    items.push(self.parse_target()?);
                    if !self.eat_op(",") {
                        break;
                    }
                    if self.is_op(")") {
                        break;
                    }
                }
            }
            self.expect_op(")")?;
            if items.len() == 1 {
                return Ok(items.into_iter().next().unwrap_or(Target::Other));
            }
            return Ok(Target::Tuple(items));
        }
        if self.eat_op("[") {
            let mut items = Vec::new();
            if !self.is_op("]") {
                loop {
                    items.push(self.parse_target()?);
                    if !self.eat_op(",") {
                        break;
                    }
                    if self.is_op("]") {
                        break;
                    }
                }
            }
            self.expect_op("]")?;
            return Ok(Target::List(items));
        }
        if self.is_op("*") {
            self.bump();
            let _parsed = self.parse_target()?;
            return Ok(Target::Other);
        }
        // subscript / attribute target: valid Python, rejected by _do.
        self.pos += 1;
        Ok(Target::Other)
    }

    fn parse_expr(&mut self) -> Result<Expr, Fault> {
        let first = self.parse_conditional()?;
        if !self.is_op(",") {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.eat_op(",") {
            if matches!(self.peek(), Tok::Newline | Tok::Eof) || matches!(self.peek(), Tok::Op(o) if o == ")" || o == "]" || o == "}") {
                break;
            }
            items.push(self.parse_conditional()?);
        }
        Ok(Expr::Tuple(items))
    }

    fn parse_expr_single(&mut self) -> Result<Expr, Fault> {
        self.parse_conditional()
    }

    fn parse_conditional(&mut self) -> Result<Expr, Fault> {
        let e = self.parse_or()?;
        if self.is_name("if") {
            self.bump();
            let cond = self.parse_or()?;
            if !self.is_name("else") {
                return Err(syntax());
            }
            self.bump();
            let els = self.parse_conditional()?;
            return Ok(Expr::If(Box::new(e), Box::new(cond), Box::new(els)));
        }
        Ok(e)
    }

    fn parse_or(&mut self) -> Result<Expr, Fault> {
        let mut parts = vec![self.parse_and()?];
        while self.is_name("or") {
            self.bump();
            parts.push(self.parse_and()?);
        }
        Ok(if parts.len() == 1 { parts.pop().unwrap_or(Expr::Other) } else { Expr::BoolOp(false, parts) })
    }

    fn parse_and(&mut self) -> Result<Expr, Fault> {
        let mut parts = vec![self.parse_not()?];
        while self.is_name("and") {
            self.bump();
            parts.push(self.parse_not()?);
        }
        Ok(if parts.len() == 1 { parts.pop().unwrap_or(Expr::Other) } else { Expr::BoolOp(true, parts) })
    }

    fn parse_not(&mut self) -> Result<Expr, Fault> {
        if self.is_name("not") {
            self.bump();
            return Ok(Expr::Unary(UnOp::Not, Box::new(self.parse_not()?)));
        }
        self.parse_compare()
    }

    fn parse_compare(&mut self) -> Result<Expr, Fault> {
        let left = self.parse_bitor()?;
        let mut ops = Vec::new();
        let mut comps = Vec::new();
        loop {
            let op = if self.is_op("==") {
                self.bump();
                Some(CmpOp::Eq)
            } else if self.is_op("!=") {
                self.bump();
                Some(CmpOp::NotEq)
            } else if self.is_op("<=") {
                self.bump();
                Some(CmpOp::LtE)
            } else if self.is_op(">=") {
                self.bump();
                Some(CmpOp::GtE)
            } else if self.is_op("<") {
                self.bump();
                Some(CmpOp::Lt)
            } else if self.is_op(">") {
                self.bump();
                Some(CmpOp::Gt)
            } else if self.is_name("in") {
                self.bump();
                Some(CmpOp::In)
            } else if self.is_name("is") {
                self.bump();
                if self.is_name("not") {
                    self.bump();
                    Some(CmpOp::IsNot)
                } else {
                    Some(CmpOp::Is)
                }
            } else if self.is_name("not") && matches!(self.peek2(), Tok::Name(n) if n == "in") {
                self.bump();
                self.bump();
                Some(CmpOp::NotIn)
            } else {
                None
            };
            if let Some(op) = op {
                ops.push(op);
                comps.push(self.parse_bitor()?);
            } else {
                break;
            }
        }
        if ops.is_empty() { Ok(left) } else { Ok(Expr::Compare(Box::new(left), ops, comps)) }
    }

    fn bin_level(&mut self, sub: fn(&mut Parser) -> Result<Expr, Fault>, ops: &[&str]) -> Result<Expr, Fault> {
        let mut left = sub(self)?;
        loop {
            let op = ops.iter().find(|op| self.is_op(op)).copied();
            if let Some(op) = op {
                self.bump();
                let right = sub(self)?;
                let bo = match op {
                    "+" => BinOp::Add,
                    "-" => BinOp::Sub,
                    "*" => BinOp::Mult,
                    "/" => BinOp::Div,
                    "//" => BinOp::FloorDiv,
                    "%" => BinOp::Mod,
                    "|" => BinOp::BitOr,
                    "^" => BinOp::BitXor,
                    "&" => BinOp::BitAnd,
                    "<<" => BinOp::Shl,
                    ">>" => BinOp::Shr,
                    _ => return Err(syntax()),
                };
                left = Expr::Bin(bo, Box::new(left), Box::new(right));
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_bitor(&mut self) -> Result<Expr, Fault> {
        self.bin_level(Self::parse_bitxor, &["|"])
    }
    fn parse_bitxor(&mut self) -> Result<Expr, Fault> {
        self.bin_level(Self::parse_bitand, &["^"])
    }
    fn parse_bitand(&mut self) -> Result<Expr, Fault> {
        self.bin_level(Self::parse_shift, &["&"])
    }
    fn parse_shift(&mut self) -> Result<Expr, Fault> {
        self.bin_level(Self::parse_add, &["<<", ">>"])
    }
    fn parse_add(&mut self) -> Result<Expr, Fault> {
        self.bin_level(Self::parse_mul, &["+", "-"])
    }
    fn parse_mul(&mut self) -> Result<Expr, Fault> {
        self.bin_level(Self::parse_unary, &["*", "/", "//", "%"])
    }

    fn parse_unary(&mut self) -> Result<Expr, Fault> {
        if self.is_op("-") {
            self.bump();
            return Ok(Expr::Unary(UnOp::USub, Box::new(self.parse_unary()?)));
        }
        if self.is_op("+") {
            self.bump();
            return Ok(Expr::Unary(UnOp::UAdd, Box::new(self.parse_unary()?)));
        }
        if self.is_op("~") {
            self.bump();
            return Ok(Expr::Unary(UnOp::Invert, Box::new(self.parse_unary()?)));
        }
        self.parse_power()
    }

    fn parse_power(&mut self) -> Result<Expr, Fault> {
        let base = self.parse_atom()?;
        if self.is_op("**") {
            self.bump();
            let exp = self.parse_unary()?;
            return Ok(Expr::Bin(BinOp::Pow, Box::new(base), Box::new(exp)));
        }
        Ok(base)
    }

    fn parse_atom(&mut self) -> Result<Expr, Fault> {
        let mut e = self.parse_primary()?;
        loop {
            if self.is_op("(") {
                e = self.parse_call(e)?;
            } else if self.is_op("[") {
                self.bump();
                if self.is_op("]") {
                    self.bump();
                    return Err(syntax());
                }
                if self.is_op(":") {
                    self.skip_brackets();
                    e = Expr::Other;
                    break;
                }
                let inner = self.parse_expr_single()?;
                if self.is_op(":") {
                    self.skip_brackets();
                    e = Expr::Other;
                    break;
                }
                self.expect_op("]")?;
                let idx = inner;
                e = Expr::Subscript(Box::new(e), Box::new(idx));
            } else if self.is_op(".") {
                self.bump();
                if let Tok::Name(n) = self.bump() {
                    e = Expr::Attr(Box::new(e), n);
                } else {
                    return Err(syntax());
                }
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn skip_brackets(&mut self) {
        let mut depth = 1;
        while depth > 0 {
            match self.bump() {
                Tok::Op(o) if o == "[" => depth += 1,
                Tok::Op(o) if o == "]" => depth -= 1,
                Tok::Eof => return,
                _ => {}
            }
        }
    }

    fn parse_call(&mut self, func: Expr) -> Result<Expr, Fault> {
        self.expect_op("(")?;
        let mut args = Vec::new();
        let mut kwargs = Vec::new();
        if !self.is_op(")") {
            loop {
                if self.is_op("**") {
                    self.bump();
                    args.push(CallArg::StarStar(Box::new(self.parse_expr_single()?)));
                } else if self.is_op("*") {
                    self.bump();
                    args.push(CallArg::Star(Box::new(self.parse_expr_single()?)));
                } else if let Tok::Name(n) = self.peek().clone() {
                    if matches!(self.peek2(), Tok::Op(o) if o == "=") {
                        self.bump();
                        self.bump();
                        kwargs.push(Keyword { arg: Some(n), value: self.parse_expr_single()? });
                    } else {
                        args.push(CallArg::Pos(Box::new(self.parse_expr_single()?)));
                    }
                } else {
                    args.push(CallArg::Pos(Box::new(self.parse_expr_single()?)));
                }
                if !self.eat_op(",") {
                    break;
                }
                if self.is_op(")") {
                    break;
                }
            }
        }
        self.expect_op(")")?;
        Ok(Expr::Call(Box::new(func), args, kwargs))
    }

    fn parse_primary(&mut self) -> Result<Expr, Fault> {
        match self.bump() {
            Tok::Int(v) => Ok(Expr::Const(Const::Int(v))),
            Tok::Float(v) => Ok(Expr::Const(Const::Float(v))),
            Tok::Str(s) => Ok(Expr::Const(Const::Str(s))),
            Tok::Bytes => Ok(Expr::Const(Const::Bytes)),
            Tok::FStr => Ok(Expr::Other),
            Tok::Name(n) => match n.as_str() {
                "True" => Ok(Expr::Const(Const::Bool(true))),
                "False" => Ok(Expr::Const(Const::Bool(false))),
                "None" => Ok(Expr::Const(Const::None)),
                "lambda" => {
                    // Skip parameters to the `:` at depth 0, then the body.
                    let mut depth = 0i32;
                    loop {
                        match self.bump() {
                            Tok::Op(o) if o == "(" || o == "[" || o == "{" => depth += 1,
                            Tok::Op(o) if o == ")" || o == "]" || o == "}" => depth -= 1,
                            Tok::Op(o) if o == ":" && depth == 0 => break,
                            Tok::Eof => return Err(syntax()),
                            _ => {}
                        }
                    }
                    let _parsed = self.parse_expr()?;
                    Ok(Expr::Lambda)
                }
                "await" => {
                    let _parsed = self.parse_unary()?;
                    Ok(Expr::Other)
                }
                "yield" => {
                    if !matches!(self.peek(), Tok::Op(_) | Tok::Newline | Tok::Eof) {
                        let _parsed = self.parse_expr();
                    }
                    Ok(Expr::Other)
                }
                _ if [
                    "and", "or", "not", "in", "is", "if", "else", "for", "while", "def", "class", "return", "pass", "break", "continue",
                    "global", "nonlocal", "assert", "del", "raise", "try", "except", "finally", "with", "async", "from", "import", "as",
                ]
                .contains(&n.as_str()) =>
                {
                    Err(syntax())
                }
                _ => Ok(Expr::Name(n)),
            },
            Tok::Op(o) => match o.as_str() {
                "(" => {
                    if self.is_op(")") {
                        self.bump();
                        return Ok(Expr::Tuple(Vec::new()));
                    }
                    let first = self.parse_expr_single()?;
                    if self.eat_op(",") {
                        let mut items = vec![first];
                        if !self.is_op(")") {
                            loop {
                                if self.is_op("*") {
                                    self.bump();
                                    items.push(Expr::Starred(Box::new(self.parse_expr_single()?)));
                                } else {
                                    items.push(self.parse_expr_single()?);
                                }
                                if !self.eat_op(",") {
                                    break;
                                }
                                if self.is_op(")") {
                                    break;
                                }
                            }
                        }
                        self.expect_op(")")?;
                        Ok(Expr::Tuple(items))
                    } else {
                        self.expect_op(")")?;
                        Ok(first)
                    }
                }
                "[" => {
                    if self.is_op("]") {
                        self.bump();
                        return Ok(Expr::List(Vec::new()));
                    }
                    let first = self.parse_expr_single()?;
                    if self.is_name("for") {
                        self.skip_brackets();
                        return Ok(Expr::Comp);
                    }
                    let mut items = vec![first];
                    while self.eat_op(",") {
                        if self.is_op("]") {
                            break;
                        }
                        if self.is_op("*") {
                            self.bump();
                            items.push(Expr::Starred(Box::new(self.parse_expr_single()?)));
                        } else {
                            items.push(self.parse_expr_single()?);
                        }
                    }
                    self.expect_op("]")?;
                    Ok(Expr::List(items))
                }
                "{" => {
                    if self.is_op("}") {
                        self.bump();
                        return Ok(Expr::Dict(Vec::new()));
                    }
                    let first = self.parse_expr_single()?;
                    if self.is_op(":") {
                        self.bump();
                        let mut entries = vec![(Some(first), self.parse_expr_single()?)];
                        while self.eat_op(",") {
                            if self.is_op("}") {
                                break;
                            }
                            let k = self.parse_expr_single()?;
                            self.expect_op(":")?;
                            entries.push((Some(k), self.parse_expr_single()?));
                        }
                        self.expect_op("}")?;
                        Ok(Expr::Dict(entries))
                    } else {
                        if self.is_name("for") {
                            self.skip_brackets();
                            return Ok(Expr::Comp);
                        }
                        let mut items = vec![first];
                        while self.eat_op(",") {
                            if self.is_op("}") {
                                break;
                            }
                            items.push(self.parse_expr_single()?);
                        }
                        self.expect_op("}")?;
                        Ok(Expr::Set(items))
                    }
                }
                "..." => Ok(Expr::Const(Const::Ellipsis)),
                _ => Err(syntax()),
            },
            _ => Err(syntax()),
        }
    }
}

pub fn parse_statements(src: &str) -> Result<Vec<Stmt>, Fault> {
    let toks = tokenize(src)?;
    let mut p = Parser { toks, pos: 0 };
    p.parse_program()
}

pub fn parse_expression(src: &str) -> Result<Expr, Fault> {
    let toks = tokenize(src)?;
    let mut p = Parser { toks, pos: 0 };
    p.parse_eval()
}

/// Convert a parsed constant to a `Value` when `_value` accepts it.
pub fn const_value(c: &Const) -> Option<Value> {
    match c {
        Const::Int(v) => Some(Value::Int(*v)),
        Const::Float(v) => Some(Value::Float(*v)),
        Const::Str(s) => Some(Value::Str(s.clone())),
        Const::Bool(b) => Some(Value::Bool(*b)),
        _ => None,
    }
}
