//! The words of the reader: a text cut into names, constants, signs and the ends and indentation of lines, as
//! Python cuts it.

use super::value::Value;
use crate::py::text;

/// Python's text cannot be read; which of its complaints it was does not matter to anybody.
#[derive(Debug)]
pub(super) struct Unreadable;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Name,
    Sign, // an operator or one of Python's keywords
    Text,
    Bytes,
    Format, // an f-string or a t-string
    Constant,
    Newline,
    Indent,
    Dedent,
    End,
}

#[derive(Debug)]
pub(super) struct Token {
    pub(super) kind: Kind,
    pub(super) word: String, // the name, the sign or the text
    pub(super) value: Value, // of a number
}

impl Token {
    fn new(kind: Kind, word: impl Into<String>) -> Self {
        Self { kind, word: word.into(), value: Value::None }
    }
}

const KEYWORDS: &str = " False None True and as assert async await break class continue def del elif else except finally for from global if import in is lambda nonlocal not or pass raise return try while with yield ";
/// The longer signs first.
const SIGNS: [&str; 48] = [
    "**=", "//=", "<<=", ">>=", "...", "==", "!=", "<=", ">=", "->", "<<", ">>", "**", "//", "+=", "-=", "*=", "/=", "%=", "&=", "|=",
    "^=", "@=", ":=", "(", ")", "[", "]", "{", "}", ",", ":", ";", ".", "=", "<", ">", "+", "-", "*", "/", "%", "~", "&", "|", "^", "@",
    "!",
];

fn starts_name(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}
fn in_name(c: char) -> bool {
    starts_name(c) || text::decimal_digit(c).is_some() || matches!(c, '\u{300}'..='\u{36f}' | '\u{b7}' | '\u{203f}' | '\u{2040}')
}

pub(super) struct Lexer {
    chars: Vec<char>,
    at: usize,
    brackets: Vec<char>,
    fields: usize, // of f-strings, one inside another
}

impl Lexer {
    pub(super) fn new(source: &str) -> Self {
        let chars = if source.contains('\r') { source.replace("\r\n", "\n").replace('\r', "\n") } else { source.to_owned() };
        Self { chars: chars.chars().collect(), at: 0, brackets: Vec::new(), fields: 0 }
    }
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at.saturating_add(ahead)).copied()
    }
    fn skip(&mut self, n: usize) {
        self.at = self.at.saturating_add(n);
    }
    fn eat(&mut self, c: char) -> bool {
        let is = self.peek(0) == Some(c);
        if is {
            self.skip(1);
        }
        is
    }
    fn starts(&self, s: &str) -> bool {
        s.chars().enumerate().all(|(i, c)| self.peek(i) == Some(c))
    }

    /// All words of a text, with `Indent` and `Dedent` around the indented lines.
    pub(super) fn all(mut self) -> Result<Vec<Token>, Unreadable> {
        if self.chars.contains(&'\0') {
            return Err(Unreadable);
        }
        let mut out: Vec<Token> = Vec::new();
        let mut indents = vec![0_usize];
        let mut fresh = true; // at the start of a line that means something
        loop {
            if fresh {
                let mut column = 0_usize;
                while let Some(c @ (' ' | '\t' | '\x0c')) = self.peek(0) {
                    column = match c {
                        ' ' => column.saturating_add(1),
                        '\t' => (column | 7).saturating_add(1),
                        _ => 0,
                    };
                    self.skip(1);
                }
                match self.peek(0) {
                    Some('\n') => {
                        self.skip(1);
                        continue;
                    }
                    Some('#') => {
                        self.comment();
                        continue;
                    }
                    Some(_) => {}
                    None => break,
                }
                if indents.last().is_some_and(|&last| column > last) {
                    indents.push(column);
                    out.push(Token::new(Kind::Indent, ""));
                }
                while indents.last().is_some_and(|&last| column < last) {
                    indents.pop();
                    out.push(Token::new(Kind::Dedent, ""));
                }
                if indents.last() != Some(&column) || indents.len() > 100 {
                    return Err(Unreadable);
                }
            }
            let Some(token) = self.token()? else { break };
            fresh = token.kind == Kind::Newline;
            out.push(token);
        }
        if !self.brackets.is_empty() {
            return Err(Unreadable);
        }
        if out.last().is_some_and(|t| t.kind != Kind::Newline) {
            out.push(Token::new(Kind::Newline, ""));
        }
        out.extend(indents.iter().skip(1).map(|_| Token::new(Kind::Dedent, "")));
        out.push(Token::new(Kind::End, ""));
        Ok(out)
    }

    fn comment(&mut self) {
        while self.peek(0).is_some_and(|c| c != '\n') {
            self.skip(1);
        }
    }

    fn token(&mut self) -> Result<Option<Token>, Unreadable> {
        loop {
            let Some(c) = self.peek(0) else { return Ok(None) };
            match c {
                ' ' | '\t' | '\x0c' => self.skip(1),
                '#' => self.comment(),
                '\\' if self.peek(1) == Some('\n') && self.peek(2).is_some() => self.skip(2),
                '\n' => {
                    self.skip(1);
                    if self.brackets.is_empty() {
                        return Ok(Some(Token::new(Kind::Newline, "")));
                    }
                }
                _ => break,
            }
        }
        let c = self.peek(0).ok_or(Unreadable)?;
        if c.is_ascii_digit() || c == '.' && self.peek(1).is_some_and(|c| c.is_ascii_digit()) {
            return self.number().map(Some);
        }
        if c == '"' || c == '\'' {
            return self.string("").map(Some);
        }
        if starts_name(c) {
            let mut word = String::new();
            while let Some(c) = self.peek(0).filter(|&c| in_name(c)) {
                word.push(c);
                self.skip(1);
            }
            let prefix = word.to_ascii_lowercase();
            if matches!(self.peek(0), Some('"' | '\''))
                && matches!(&*prefix, "r" | "u" | "b" | "br" | "rb" | "f" | "fr" | "rf" | "t" | "tr" | "rt")
            {
                return self.string(&prefix).map(Some);
            }
            if !word.is_ascii() {
                word = text::normalize("NFKC", &word).map_err(|_cause| Unreadable)?;
            }
            let keyword = KEYWORDS.split(' ').any(|k| k == word);
            return Ok(Some(Token::new(if keyword { Kind::Sign } else { Kind::Name }, word)));
        }
        let sign = SIGNS.iter().find(|s| self.starts(s)).ok_or(Unreadable)?;
        self.skip(sign.len());
        match *sign {
            "(" | "[" | "{" => {
                self.brackets.push(c);
                if self.brackets.len() > 200 {
                    return Err(Unreadable);
                }
            }
            ")" | "]" | "}" => {
                let open = match c {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                if self.brackets.pop() != Some(open) {
                    return Err(Unreadable);
                }
            }
            _ => {}
        }
        Ok(Some(Token::new(Kind::Sign, *sign)))
    }

    /// Digits of a kind, with single `_` between them.
    fn digits(&mut self, radix: u32, out: &mut String) -> Result<(), Unreadable> {
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_digit(radix));
        while let Some(c) = self.peek(0) {
            if c == '_' {
                if !digit(self.peek(1)) {
                    return Err(Unreadable);
                }
            } else if c.is_digit(radix) {
                out.push(c);
            } else {
                break;
            }
            self.skip(1);
        }
        Ok(())
    }

    fn number(&mut self) -> Result<Token, Unreadable> {
        let radix = match (self.peek(0), self.peek(1)) {
            (Some('0'), Some('x' | 'X')) => 16,
            (Some('0'), Some('o' | 'O')) => 8,
            (Some('0'), Some('b' | 'B')) => 2,
            _ => 10,
        };
        let mut digits = String::new();
        let value = if radix == 10 {
            self.digits(10, &mut digits)?;
            let mut float = false;
            if self.eat('.') {
                float = true;
                digits.push('.');
                if self.peek(0) == Some('_') {
                    return Err(Unreadable);
                }
                self.digits(10, &mut digits)?;
            }
            let sign = usize::from(matches!(self.peek(1), Some('+' | '-')));
            if matches!(self.peek(0), Some('e' | 'E')) && self.peek(sign.saturating_add(1)).is_some_and(|c| c.is_ascii_digit()) {
                float = true;
                digits.push('e');
                digits.extend(self.peek(1).filter(|_| sign == 1));
                self.skip(sign.saturating_add(1));
                self.digits(10, &mut digits)?;
            }
            if matches!(self.peek(0), Some('j' | 'J')) {
                self.skip(1);
                Value::Point(super::shapes::Pt::default()) // any complex constant is refused
            } else if float {
                Value::Float(digits.parse().map_err(|_cause| Unreadable)?)
            } else {
                let zero = digits.bytes().all(|b| b == b'0');
                if !zero && (digits.starts_with('0') || digits.len() > 4300) {
                    return Err(Unreadable);
                }
                if zero { Value::Int(0) } else { digits.parse().map_or_else(|_| Value::Huge(digits.as_str().into()), Value::Int) }
            }
        } else {
            self.skip(2);
            if self.peek(0) == Some('_') {
                self.skip(1);
            }
            self.digits(radix, &mut digits)?;
            if digits.is_empty() || self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
                return Err(Unreadable);
            }
            Value::Int(i128::from_str_radix(&digits, radix).unwrap_or(i128::MAX))
        };
        // `1if x else 2` is read; `1abc` is not.
        let word = ["and", "else", "for", "in", "not", "or", "is", "if"].iter().any(|w| self.starts(w));
        if self.peek(0).is_some_and(in_name) && !word {
            return Err(Unreadable);
        }
        Ok(Token { kind: Kind::Constant, word: String::new(), value })
    }

    fn string(&mut self, prefix: &str) -> Result<Token, Unreadable> {
        let raw = prefix.contains('r');
        let bytes = prefix.contains('b');
        let format = prefix.contains('f') || prefix.contains('t');
        let quote = self.peek(0).ok_or(Unreadable)?;
        let close: &str = match (quote, self.peek(1) == Some(quote) && self.peek(2) == Some(quote)) {
            ('"', true) => "\"\"\"",
            ('"', false) => "\"",
            (_, true) => "'''",
            (_, false) => "'",
        };
        self.skip(close.len());
        let mut out = String::new();
        while !self.starts(close) {
            let c = self.peek(0).ok_or(Unreadable)?;
            self.skip(1);
            if c == '\n' && close.len() == 1 || bytes && !c.is_ascii() {
                return Err(Unreadable);
            }
            if format && (c == '{' || c == '}') {
                if !self.eat(c) {
                    if c == '}' {
                        return Err(Unreadable);
                    }
                    self.field()?;
                }
            } else if c == '\\' && raw {
                out.push('\\');
                if let Some(next) = self.peek(0).filter(|&n| !(format && (n == '{' || n == '}'))) {
                    out.push(next);
                    self.skip(1);
                }
            } else if c == '\\' && !(format && matches!(self.peek(0), Some('{' | '}'))) {
                self.escape(bytes, &mut out)?;
            } else {
                out.push(c);
            }
        }
        self.skip(close.len());
        let kind = if format {
            Kind::Format
        } else if bytes {
            Kind::Bytes
        } else {
            Kind::Text
        };
        Ok(Token::new(kind, out))
    }

    fn escape(&mut self, bytes: bool, out: &mut String) -> Result<(), Unreadable> {
        let e = self.peek(0).ok_or(Unreadable)?;
        self.skip(1);
        let hex = match e {
            'x' => 2,
            'u' if !bytes => 4,
            'U' if !bytes => 8,
            _ => 0,
        };
        if hex > 0 {
            let mut n = 0_u32;
            for _ in 0..hex {
                let digit = self.peek(0).and_then(|c| c.to_digit(16)).ok_or(Unreadable)?;
                n = n.saturating_mul(16).saturating_add(digit);
                self.skip(1);
            }
            if n > 0x10_FFFF {
                return Err(Unreadable);
            }
            out.push(char::from_u32(n).unwrap_or('\u{fffd}'));
            return Ok(());
        }
        match e {
            '\n' => {}
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            'a' => out.push('\x07'),
            'b' => out.push('\x08'),
            'f' => out.push('\x0c'),
            'v' => out.push('\x0b'),
            '\\' | '\'' | '"' => out.push(e),
            '0'..='7' => {
                let mut n = e.to_digit(8).unwrap_or_default();
                for _ in 0..2 {
                    let Some(digit) = self.peek(0).and_then(|c| c.to_digit(8)) else { break };
                    n = n.saturating_mul(8).saturating_add(digit);
                    self.skip(1);
                }
                out.push(char::from_u32(n).unwrap_or('\u{fffd}'));
            }
            // Python keeps what it does not know, backslash and all. `\N{...}` stays as written: no table of names.
            _ => out.extend(['\\', e]),
        }
        Ok(())
    }

    /// A `{...}` of an f-string, after its `{`: an expression, then `=`, `!r` and a format of its own.
    fn field(&mut self) -> Result<(), Unreadable> {
        self.fields = self.fields.saturating_add(1);
        if self.fields > 3 {
            return Err(Unreadable);
        }
        let base = self.brackets.len();
        self.brackets.push('{'); // lines may break in here
        let mut inner = Vec::new();
        loop {
            while matches!(self.peek(0), Some(' ' | '\t' | '\n' | '\x0c')) {
                self.skip(1);
            }
            let next = self.peek(1);
            let ends = match self.peek(0) {
                Some('}' | ':') => true,
                Some('!' | '=') => next != Some('='),
                _ => false,
            };
            if ends && self.brackets.len() == base.saturating_add(1) {
                break;
            }
            inner.push(self.token()?.ok_or(Unreadable)?);
        }
        inner.push(Token::new(Kind::Newline, ""));
        inner.push(Token::new(Kind::End, ""));
        super::read::field(&inner)?;
        self.eat('=');
        while matches!(self.peek(0), Some(' ' | '\t' | '\n')) {
            self.skip(1);
        }
        if self.eat('!') {
            if !matches!(self.peek(0), Some('r' | 's' | 'a')) {
                return Err(Unreadable);
            }
            self.skip(1);
        }
        if self.eat(':') {
            loop {
                let c = self.peek(0).ok_or(Unreadable)?;
                if c == '}' {
                    break;
                }
                self.skip(1);
                if c == '{' {
                    self.field()?;
                }
            }
        }
        if !self.eat('}') {
            return Err(Unreadable);
        }
        self.brackets.pop();
        self.fields = self.fields.saturating_sub(1);
        Ok(())
    }
}
