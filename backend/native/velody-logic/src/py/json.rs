//! Python's `json.loads` and `json.dumps(ensure_ascii=False)` for values that
//! cannot round-trip through serde_json: large integers, non-finite floats, and surrogate escapes.

use std::collections::HashMap;

use super::num;

// UTF-16 units keep Python's lone surrogate escapes until the text has to become UTF-8.
#[derive(Clone, PartialEq, Eq, Hash)]
struct JsonText(Vec<u16>);

impl JsonText {
    fn write(&self, out: &mut String) -> Option<()> {
        out.push_str(&serde_json::to_string(&String::from_utf16(&self.0).ok()?).ok()?);
        Some(())
    }
}

enum JsonNumber<'a> {
    Integer(&'a str),
    Float(f64),
}

/// A value read from JSON text with Python's value semantics.
pub struct Json<'a>(Value<'a>);

enum Value<'a> {
    Null,
    Bool(bool),
    Number(JsonNumber<'a>),
    String(JsonText),
    Array(Vec<Json<'a>>),
    Object(Vec<(JsonText, Json<'a>)>),
}

impl Json<'_> {
    /// Whether the value is a Python dict.
    pub fn is_object(&self) -> bool {
        matches!(&self.0, Value::Object(_))
    }

    /// Look up a dict key. A duplicate keeps its first position and its last value.
    pub fn get(&self, name: &str) -> Option<&Self> {
        let Value::Object(fields) = &self.0 else { return None };
        fields.iter().find(|(key, _)| key.0.iter().copied().eq(name.encode_utf16())).map(|(_, value)| value)
    }

    // Find the same field in the unrounded parse, not just another field with the same float value.
    fn corresponding(&self, root: &serde_json::Value, field: &serde_json::Value) -> Option<&Self> {
        if std::ptr::eq(root, field) {
            return Some(self);
        }
        match &self.0 {
            Value::Array(items) => items.iter().zip(root.as_array()?).find_map(|(item, child)| item.corresponding(child, field)),
            Value::Object(items) => items.iter().find_map(|(name, item)| {
                let key = String::from_utf16(&name.0).ok()?;
                item.corresponding(root.get(&key)?, field)
            }),
            Value::Number(_) | Value::String(_) | Value::Bool(_) | Value::Null => None,
        }
    }

    fn repr(&self) -> String {
        match &self.0 {
            Value::Number(JsonNumber::Integer(text)) => (*text).to_owned(),
            Value::Number(JsonNumber::Float(n)) => num::float_str(*n),
            Value::String(text) => super::text::repr_str(&String::from_utf16_lossy(&text.0)),
            Value::Array(items) => format!("[{}]", items.iter().map(Json::repr).collect::<Vec<_>>().join(", ")),
            Value::Object(items) => {
                let pairs = items.iter().map(|(key, value)| {
                    let key = super::text::repr_str(&String::from_utf16_lossy(&key.0));
                    format!("{key}: {}", value.repr())
                });
                format!("{{{}}}", pairs.collect::<Vec<_>>().join(", "))
            }
            Value::Bool(_) | Value::Null => super::value::repr(&self.serde()),
        }
    }

    /// Python's `bool()`.
    pub fn truthy(&self) -> bool {
        match &self.0 {
            Value::Null => false,
            Value::Bool(value) => *value,
            Value::Number(JsonNumber::Integer(text)) => *text != "0",
            Value::Number(JsonNumber::Float(value)) => *value != 0.0,
            Value::String(text) => !text.0.is_empty(),
            Value::Array(items) => !items.is_empty(),
            Value::Object(fields) => !fields.is_empty(),
        }
    }

    /// The nearest value of `serde_json` for code that goes on with one. What it cannot hold is replaced by what compares as
    /// in Python: infinity by the largest float, minus infinity and NaN by the smallest; a lone surrogate by U+FFFD.
    pub fn serde(&self) -> serde_json::Value {
        use serde_json::{Number, Value as Serde};
        let float = |value: f64| {
            let value = if value.is_finite() {
                value
            } else if value > 0.0 {
                f64::MAX
            } else {
                f64::MIN
            };
            Number::from_f64(value).map_or(Serde::Null, Serde::Number)
        };
        match &self.0 {
            Value::Null => Serde::Null,
            Value::Bool(value) => Serde::Bool(*value),
            Value::Number(JsonNumber::Integer(text)) => text
                .parse::<i64>()
                .map(Serde::from)
                .or_else(|_large| text.parse::<u64>().map(Serde::from))
                .unwrap_or_else(|_larger| text.parse::<f64>().map_or(Serde::Null, float)),
            Value::Number(JsonNumber::Float(value)) => float(*value),
            Value::String(text) => Serde::String(String::from_utf16_lossy(&text.0)),
            Value::Array(items) => Serde::Array(items.iter().map(Json::serde).collect()),
            Value::Object(fields) => {
                Serde::Object(fields.iter().map(|(key, value)| (String::from_utf16_lossy(&key.0), value.serde())).collect())
            }
        }
    }

    /// `json.dumps(..., ensure_ascii=False)`, encoded as UTF-8. A lone surrogate cannot be encoded.
    pub fn render(&self) -> Option<String> {
        let mut out = String::new();
        self.write(&mut out)?;
        Some(out)
    }

    fn write(&self, out: &mut String) -> Option<()> {
        match &self.0 {
            Value::Null => out.push_str("null"),
            Value::Bool(true) => out.push_str("true"),
            Value::Bool(false) => out.push_str("false"),
            Value::Number(number) => write_number(number, out),
            Value::String(text) => text.write(out)?,
            Value::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index != 0 {
                        out.push_str(", ");
                    }
                    item.write(out)?;
                }
                out.push(']');
            }
            Value::Object(fields) => {
                out.push('{');
                for (index, (key, value)) in fields.iter().enumerate() {
                    if index != 0 {
                        out.push_str(", ");
                    }
                    key.write(out)?;
                    out.push_str(": ");
                    value.write(out)?;
                }
                out.push('}');
            }
        }
        Some(())
    }
}

fn write_number(number: &JsonNumber<'_>, out: &mut String) {
    match number {
        JsonNumber::Integer(value) => out.push_str(value),
        JsonNumber::Float(value) if value.is_nan() => out.push_str("NaN"),
        JsonNumber::Float(value) if value.is_infinite() => {
            out.push_str(if value.is_sign_negative() { "-Infinity" } else { "Infinity" });
        }
        JsonNumber::Float(value) => out.push_str(&num::float_str(*value)),
    }
}

/// Python's representation of a rejected field. A JSON integer too wide for serde can be nested in a list or dict.
pub(crate) fn field_repr(source: &str, root: &serde_json::Value, field: &serde_json::Value) -> String {
    if (field.is_f64() || field.is_array() || field.is_object())
        && let Some(original) = parse(source)
        && let Some(exact) = original.corresponding(root, field)
    {
        return exact.repr();
    }
    super::value::repr(field)
}

/// Read one complete `str` as Python's `json.loads` does, with a worker stack depth limit.
pub fn parse(text: &str) -> Option<Json<'_>> {
    let mut reader = JsonReader(text);
    let value = reader.value(0)?;
    reader.space();
    reader.0.is_empty().then_some(value)
}

/// The value at the start of `text`, whatever follows it (`JSONDecoder.raw_decode`).
pub fn parse_first(text: &str) -> Option<Json<'_>> {
    JsonReader(text).value(0)
}

struct JsonReader<'a>(&'a str);

/// What `json.loads` says of a text that is no JSON (`Expecting value: line 1 column 1 (char 0)`); `None` when it reads it.
#[must_use]
pub fn loads_error(text: &str) -> Option<String> {
    if text.starts_with('\u{feff}') {
        return Some("Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)".to_owned());
    }
    let chars: Vec<char> = text.chars().collect();
    let mut scan = Scan { chars: &chars, at: 0 };
    scan.space();
    let wrong = match scan.value(0) {
        Ok(()) => {
            scan.space();
            if scan.at == chars.len() {
                return None;
            }
            ("Extra data", scan.at)
        }
        Err(wrong) => wrong,
    };
    let (why, at) = wrong;
    let before = chars.get(..at).unwrap_or(&chars);
    let line = before.iter().filter(|c| **c == '\n').count() + 1;
    let column = before.iter().rposition(|c| *c == '\n').map_or(at + 1, |newline| at - newline);
    Some(format!("{why}: line {line} column {column} (char {at})"))
}

/// CPython's scanner, for the place and the words of its errors alone.
struct Scan<'a> {
    chars: &'a [char],
    at: usize,
}

type Wrong = (&'static str, usize);

impl Scan<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.at += 1;
        }
    }

    fn word(&mut self, word: &str) -> bool {
        let fits = word.chars().enumerate().all(|(i, c)| self.chars.get(self.at + i) == Some(&c));
        if fits {
            self.at += word.len();
        }
        fits
    }

    fn digits(&mut self) -> bool {
        let began = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        self.at > began
    }

    /// `-?(0|[1-9]\d*)(\.\d+)?([eE][+-]?\d+)?`
    fn number(&mut self) -> bool {
        let began = self.at;
        self.word("-");
        if !self.word("0") && !self.digits() {
            self.at = began;
            return false;
        }
        for (marks, signed) in [(['.', '.'], false), (['e', 'E'], true)] {
            let before = self.at;
            if self.peek().is_some_and(|c| marks.contains(&c)) {
                self.at += 1;
                if signed && matches!(self.peek(), Some('+' | '-')) {
                    self.at += 1;
                }
                if !self.digits() {
                    self.at = before;
                }
            }
        }
        true
    }

    fn value(&mut self, depth: usize) -> Result<(), Wrong> {
        let began = self.at;
        match self.peek() {
            Some('"') => {
                self.at += 1;
                self.string()
            }
            Some('{') if depth < 950 => {
                self.at += 1;
                self.object(depth + 1)
            }
            Some('[') if depth < 950 => {
                self.at += 1;
                self.array(depth + 1)
            }
            _ => {
                let found = ["null", "true", "false", "NaN", "Infinity", "-Infinity"].iter().any(|word| self.word(word));
                if found || self.number() { Ok(()) } else { Err(("Expecting value", began)) }
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<(), Wrong> {
        self.space();
        if self.word("}") {
            return Ok(());
        }
        loop {
            if !self.word("\"") {
                return Err(("Expecting property name enclosed in double quotes", self.at));
            }
            self.string()?;
            self.space();
            if !self.word(":") {
                return Err(("Expecting ':' delimiter", self.at));
            }
            self.space();
            self.value(depth)?;
            self.space();
            if self.word("}") {
                return Ok(());
            }
            let comma = self.at;
            if !self.word(",") {
                return Err(("Expecting ',' delimiter", self.at));
            }
            self.space();
            if self.peek() == Some('}') {
                return Err(("Illegal trailing comma before end of object", comma));
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<(), Wrong> {
        self.space();
        if self.word("]") {
            return Ok(());
        }
        loop {
            self.value(depth)?;
            self.space();
            if self.word("]") {
                return Ok(());
            }
            let comma = self.at;
            if !self.word(",") {
                return Err(("Expecting ',' delimiter", self.at));
            }
            self.space();
            if self.peek() == Some(']') {
                return Err(("Illegal trailing comma before end of array", comma));
            }
        }
    }

    /// After the opening quote.
    fn string(&mut self) -> Result<(), Wrong> {
        let quote = self.at - 1;
        let unterminated = Err(("Unterminated string starting at", quote));
        loop {
            match self.peek() {
                None => return unterminated,
                Some('"') => {
                    self.at += 1;
                    return Ok(());
                }
                Some('\\') => {
                    let back = self.at;
                    match self.chars.get(back + 1) {
                        None => return unterminated,
                        Some('u') => {
                            if back + 6 >= self.chars.len() {
                                return Err(("Invalid \\uXXXX escape", back + 1));
                            }
                            if !self.chars.iter().skip(back + 2).take(4).all(char::is_ascii_hexdigit) {
                                return Err(("Invalid \\uXXXX escape", back + 1));
                            }
                            self.at = back + 6;
                        }
                        Some('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') => self.at = back + 2,
                        Some(_) => return Err(("Invalid \\escape", back)),
                    }
                }
                Some(c) if c <= '\u{1f}' => return Err(("Invalid control character at", self.at)),
                Some(_) => self.at += 1,
            }
        }
    }
}

impl<'a> JsonReader<'a> {
    fn space(&mut self) {
        self.0 = self.0.trim_start_matches([' ', '\n', '\r', '\t']);
    }

    fn take(&mut self, token: &str) -> bool {
        if let Some(rest) = self.0.strip_prefix(token) {
            self.0 = rest;
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> Option<Json<'a>> {
        if depth >= 950 {
            return None;
        }
        self.space();
        let value = if self.take("null") {
            Value::Null
        } else if self.take("true") {
            Value::Bool(true)
        } else if self.take("false") {
            Value::Bool(false)
        } else if self.take("\"") {
            Value::String(self.string()?)
        } else if self.take("[") {
            Value::Array(self.array(depth.saturating_add(1))?)
        } else if self.take("{") {
            Value::Object(self.object(depth.saturating_add(1))?)
        } else {
            Value::Number(self.number()?)
        };
        Some(Json(value))
    }

    fn array(&mut self, depth: usize) -> Option<Vec<Json<'a>>> {
        let mut items = Vec::new();
        self.space();
        if self.take("]") {
            return Some(items);
        }
        while !self.0.is_empty() {
            items.push(self.value(depth)?);
            self.space();
            if self.take("]") {
                return Some(items);
            }
            self.take(",").then_some(())?;
        }
        None
    }

    fn object(&mut self, depth: usize) -> Option<Vec<(JsonText, Json<'a>)>> {
        let (mut fields, mut indices) = (Vec::new(), HashMap::new());
        self.space();
        if self.take("}") {
            return Some(fields);
        }
        while !self.0.is_empty() {
            self.space();
            self.take("\"").then_some(())?;
            let key = self.string()?;
            self.space();
            self.take(":").then_some(())?;
            let value = self.value(depth)?;
            if let Some(&index) = indices.get(&key) {
                let (_, previous) = fields.get_mut(index)?;
                *previous = value;
            } else {
                indices.insert(key.clone(), fields.len());
                fields.push((key, value));
            }
            self.space();
            if self.take("}") {
                return Some(fields);
            }
            self.take(",").then_some(())?;
        }
        None
    }

    fn string(&mut self) -> Option<JsonText> {
        let mut units = Vec::new();
        let mut chars = self.0.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '"' => {
                    self.0 = chars.as_str();
                    return Some(JsonText(units));
                }
                '\\' => units.push(match chars.next()? {
                    '"' => 0x22,
                    '\\' => 0x5c,
                    '/' => 0x2f,
                    'b' => 8,
                    'f' => 0xc,
                    'n' => 10,
                    'r' => 13,
                    't' => 9,
                    'u' => {
                        let (hex, rest) = chars.as_str().split_at_checked(4)?;
                        hex.bytes().all(|byte| byte.is_ascii_hexdigit()).then_some(())?;
                        chars = rest.chars();
                        u16::from_str_radix(hex, 16).ok()?
                    }
                    _ => return None,
                }),
                '\0'..='\u{1f}' => return None,
                ch => units.extend_from_slice(ch.encode_utf16(&mut [0; 2])),
            }
        }
        None
    }

    fn number(&mut self) -> Option<JsonNumber<'a>> {
        let start = self.0;
        let special = self.take("NaN") || self.take("Infinity") || self.take("-Infinity");
        let float = special || {
            self.take("-");
            if !self.take("0") {
                self.digits()?;
            }
            let mut float = self.take(".");
            if float {
                self.digits()?;
            }
            if self.take("e") || self.take("E") {
                float = true;
                if !self.take("+") {
                    self.take("-");
                }
                self.digits()?;
            }
            float
        };
        let text = start.get(..start.len().checked_sub(self.0.len())?)?;
        if float {
            Some(JsonNumber::Float(text.parse().ok()?))
        } else if text.trim_start_matches('-').len() <= 4300 {
            // Python's default limit on digits read from text.
            Some(JsonNumber::Integer(if text == "-0" { "0" } else { text }))
        } else {
            None
        }
    }

    fn digits(&mut self) -> Option<()> {
        let rest = self.0.trim_start_matches(|ch: char| ch.is_ascii_digit());
        if rest.len() == self.0.len() {
            return None;
        }
        self.0 = rest;
        Some(())
    }
}

#[cfg(test)]
mod guard_json {
    use super::*;

    #[test]
    fn models_json_is_read_and_written_as_python_does() {
        let rows: &[(&[u8], Option<&str>)] = &[
            (br#"{"mind": NaN}"#, Some("NaN")),
            (br#"{"mind": Infinity}"#, Some("Infinity")),
            (br#"{"mind": -Infinity}"#, Some("-Infinity")),
            (br#"{"mind": 1e400}"#, Some("Infinity")),
            (br#"{"mind": 18446744073709551616}"#, Some("18446744073709551616")),
            (br#"{"mind": -0}"#, Some("0")),
            (br#"{"mind": 9007199254740993.0}"#, Some("9007199254740992.0")),
            (br#"{"mind": 1e-05}"#, Some("1e-05")),
            (br#"{"mind": 1E2}"#, Some("100.0")),
            (br#"{"mind": 1e16}"#, Some("1e+16")),
            (br#"{"mind": 0.1}"#, Some("0.1")),
            (br#"{"mind": -0.0}"#, Some("-0.0")),
            (br#"{"mind": true}"#, Some("true")),
            (br#"{"mind": null}"#, Some("null")),
            (br#"{"mind": "a\"b\\c\nd\te\u0001"}"#, Some(r#""a\"b\\c\nd\te\u0001""#)),
            (br#"{"mind": "\u0000"}"#, Some(r#""\u0000""#)),
            (br#"{"mind": "\ud83c\udfb5"}"#, Some(r#""🎵""#)),
            (br#"{"mind": "made-up/b", "mind": "made-up/c"}"#, Some(r#""made-up/c""#)),
            (br#"{"other": "\ud800", "mind": "x"}"#, Some(r#""x""#)),
            (r#"{"mind": {"z": "\b\f\r\u001f🎵", "a": 1, "z": "\b\f\r\u001f🎵"}}"#.as_bytes(), Some(r#"{"z": "\b\f\r\u001f🎵", "a": 1}"#)),
            (br#"{"mind": ["a", 5, null]}"#, Some(r#"["a", 5, null]"#)),
            (br#"{"mind": "\ud800"}"#, None),
            (b"{\"mind\": \"\xff\"}", None),
            (b"\xef\xbb\xbf{\"mind\": \"made-up/a\"}", None),
            (br#"{"mind": 01}"#, None),
            (b"{\"mind\": \"a\tb\"}", None),
            (br#"{"mind": 1.}"#, None),
            (b"[1]", None),
            (b"42", None),
            (b"null", None),
            (b"{ not json", None),
            (b"", None),
            (b"{}", None),
            (br#"{"other": "x"}"#, None),
        ];
        let mut wrong = Vec::new();
        for &(content, want) in rows {
            let got = std::str::from_utf8(content).ok().and_then(parse).and_then(|doc| doc.get("mind")?.render());
            if got.as_deref() != want {
                wrong.push(format!("{}: {got:?}, wanted {want:?}", String::from_utf8_lossy(content)));
            }
        }
        assert_eq!(wrong, Vec::<String>::new(), "models.json is read and written as Python's json does");
    }
}
