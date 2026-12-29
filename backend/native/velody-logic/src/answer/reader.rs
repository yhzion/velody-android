//! Reading JSON objects while they are being written, and Python's `JSONDecoder.raw_decode`.

use super::Patterns;
use crate::py::re::ReError;

/// How deep a value may be nested before it is taken for none.
const DEEP: usize = 950;

/// A value of JSON as Python reads it: also with what `serde_json` cannot hold, a number that is none and a whole number of any size.
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    /// A whole number beyond 64 bits, as it is written.
    Big(String),
    Float(f64),
    Text(String),
    List(Vec<Json>),
    /// In the order of the text; a key that comes again keeps its place and takes the later value.
    Object(Vec<(String, Json)>),
}

impl Json {
    /// A value that `serde_json` has read. `{"$float": "nan" | "inf" | "-inf"}` is how the ledger of editions and the door write
    /// a number that is none.
    #[must_use]
    pub fn of(value: &serde_json::Value) -> Json {
        use serde_json::Value;
        match value {
            Value::Null => Json::Null,
            Value::Bool(is) => Json::Bool(*is),
            Value::Number(n) => {
                if let Some(x) = n.as_i64() {
                    Json::Int(x)
                } else if let Some(x) = n.as_f64().filter(|_| n.is_f64()) {
                    Json::Float(x)
                } else {
                    Json::Big(n.to_string())
                }
            }
            Value::String(text) => Json::Text(text.clone()),
            Value::Array(items) => Json::List(items.iter().map(Json::of).collect()),
            Value::Object(map) => {
                let special = map.get("$float").filter(|_| map.len() == 1).and_then(Value::as_str);
                match special {
                    Some("nan") => Json::Float(f64::NAN),
                    Some("inf") => Json::Float(f64::INFINITY),
                    Some("-inf") => Json::Float(f64::NEG_INFINITY),
                    _ => Json::Object(map.iter().map(|(key, value)| (key.clone(), Json::of(value))).collect()),
                }
            }
        }
    }
}

/// One thing that has been read: the key, the value, and whether it is complete. ("", null) marks the end of an object.
pub type Read = (String, Json, bool);

/// Reads JSON objects while they are being written.
#[derive(Default)]
pub struct ObjectReader {
    text: String,
    /// The byte up to which the text has been dealt with.
    at: usize,
    inside: bool,
}

impl ObjectReader {
    /// A reader that has got so far; `at` counts characters. `None` when `at` is beyond the text.
    #[must_use]
    pub fn resume(text: String, at: usize, inside: bool) -> Option<Self> {
        let at = text.char_indices().map(|(byte, _)| byte).chain([text.len()]).nth(at)?;
        Some(Self { text, at, inside })
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The characters that have been dealt with.
    #[must_use]
    pub fn at(&self) -> usize {
        self.text.get(..self.at).map_or(0, |read| read.chars().count())
    }

    /// Whether an object has begun and not ended.
    #[must_use]
    pub fn inside(&self) -> bool {
        self.inside
    }

    /// Takes a piece in and returns every (key, value) that is complete by it, and ("say", words so far, not complete) as it grows.
    ///
    /// # Errors
    /// When a pattern fails.
    pub fn feed(&mut self, patterns: &Patterns, piece: &str) -> Result<Vec<Read>, ReError> {
        self.text.push_str(piece);
        let mut read = Vec::new();
        while let Some(left) = self.text.get(self.at..) {
            if !self.inside {
                let Some(start) = left.find('{') else { break };
                self.at = self.at.saturating_add(start).saturating_add(1);
                self.inside = true;
            }
            let Some(left) = self.text.get(self.at..) else { break };
            let rest = left.trim_start_matches([' ', '\t', '\r', '\n', ',']);
            if rest.starts_with('}') {
                self.at = self.at.saturating_add(left.len().saturating_sub(rest.len())).saturating_add(1);
                self.inside = false;
                read.push((String::new(), Json::Null, true));
                continue;
            }
            let Some(found) = patterns.key.search(left)? else { break };
            let (Some((_, end)), Some(key)) = (found.byte_span(0), found.group(1)) else { break };
            let Some(after) = left.get(end..).filter(|after| !after.is_empty()) else { break };
            if key == "say"
                && let Some(said) = after.strip_prefix('"')
            {
                let words = patterns.string.search(said)?.and_then(|m| m.group(0)).unwrap_or_default();
                let closed = said.get(words.len()..).is_some_and(|rest| rest.starts_with('"'));
                let quoted = format!("\"{words}\"");
                let Some((words_said, _)) = raw_decode(&quoted, false) else { break };
                read.push((key.to_owned(), words_said, closed));
                if !closed {
                    break;
                }
                // behind the quote that opens them and the one that closes them
                self.at = self.at.saturating_add(end).saturating_add(words.len()).saturating_add(2);
                continue;
            }
            let Some((value, long)) = raw_decode(after, false) else { break };
            let goes_on = |rest: &str| !rest.starts_with([',', '}', ']', ' ', '\t', '\r', '\n']);
            let number = after.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | 'N' | 'I'));
            if number && after.get(long..).is_some_and(goes_on) {
                break; // a number may go on
            }
            let key = key.to_owned();
            self.at = self.at.saturating_add(end).saturating_add(long);
            read.push((key, value, true));
        }
        Ok(read)
    }
}

/// The value at the start of `text` and how many bytes it takes; `None` where Python raises `ValueError`. `strict`: no control
/// character may stand in a string. Half of a character, which no Rust text holds, is left out.
#[must_use]
pub fn raw_decode(text: &str, strict: bool) -> Option<(Json, usize)> {
    let mut scan = Scan { left: text, strict };
    let value = scan.value(0)?;
    Some((value, text.len().saturating_sub(scan.left.len())))
}

struct Scan<'a> {
    left: &'a str,
    strict: bool,
}

impl Scan<'_> {
    fn take(&mut self, token: &str) -> bool {
        let rest = self.left.strip_prefix(token);
        self.left = rest.unwrap_or(self.left);
        rest.is_some()
    }

    fn space(&mut self) {
        self.left = self.left.trim_start_matches([' ', '\n', '\r', '\t']);
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth >= DEEP {
            return None;
        }
        if self.take("\"") {
            return self.string().map(Json::Text);
        }
        if self.take("{") {
            return self.object(depth.saturating_add(1));
        }
        if self.take("[") {
            return self.array(depth.saturating_add(1));
        }
        for (word, value) in [("null", Json::Null), ("true", Json::Bool(true)), ("false", Json::Bool(false))] {
            if self.take(word) {
                return Some(value);
            }
        }
        for (word, value) in [("NaN", f64::NAN), ("Infinity", f64::INFINITY), ("-Infinity", f64::NEG_INFINITY)] {
            if self.take(word) {
                return Some(Json::Float(value));
            }
        }
        self.number()
    }

    fn object(&mut self, depth: usize) -> Option<Json> {
        let mut fields: Vec<(String, Json)> = Vec::new();
        self.space();
        if self.take("}") {
            return Some(Json::Object(fields));
        }
        loop {
            self.take("\"").then_some(())?;
            let key = self.string()?;
            self.space();
            self.take(":").then_some(())?;
            self.space();
            let value = self.value(depth)?;
            match fields.iter_mut().find(|(had, _)| *had == key) {
                Some((_, had)) => *had = value,
                None => fields.push((key, value)),
            }
            self.space();
            if self.take("}") {
                return Some(Json::Object(fields));
            }
            self.take(",").then_some(())?;
            self.space();
        }
    }

    fn array(&mut self, depth: usize) -> Option<Json> {
        let mut items = Vec::new();
        self.space();
        if self.take("]") {
            return Some(Json::List(items));
        }
        loop {
            items.push(self.value(depth)?);
            self.space();
            if self.take("]") {
                return Some(Json::List(items));
            }
            self.take(",").then_some(())?;
            self.space();
        }
    }

    /// The four digits of a `\u`.
    fn unit(&mut self) -> Option<u32> {
        let (hex, rest) = self.left.split_at_checked(4)?;
        hex.bytes().all(|byte| byte.is_ascii_hexdigit()).then_some(())?;
        self.left = rest;
        u32::from_str_radix(hex, 16).ok()
    }

    fn string(&mut self) -> Option<String> {
        let mut out = String::new();
        loop {
            let mut chars = self.left.chars();
            let c = chars.next()?;
            self.left = chars.as_str();
            match c {
                '"' => return Some(out),
                '\\' => {
                    let mut chars = self.left.chars();
                    let escape = chars.next()?;
                    self.left = chars.as_str();
                    out.push(match escape {
                        '"' | '\\' | '/' => escape,
                        'b' => '\u{8}',
                        'f' => '\u{c}',
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        'u' => {
                            let mut code = self.unit()?;
                            if (0xD800..0xDC00).contains(&code) && self.left.starts_with("\\u") {
                                let high = self.left;
                                self.take("\\u");
                                let low = self.unit()?;
                                if (0xDC00..0xE000).contains(&low) {
                                    code = 0x10000_u32.saturating_add((code & 0x3FF) << 10).saturating_add(low & 0x3FF);
                                } else {
                                    self.left = high;
                                }
                            }
                            match char::from_u32(code) {
                                Some(c) => c,
                                None => continue,
                            }
                        }
                        _ => return None,
                    });
                }
                '\0'..='\u{1f}' if self.strict => return None,
                c => out.push(c),
            }
        }
    }

    fn digits(&mut self) -> bool {
        let rest = self.left.trim_start_matches(|c: char| c.is_ascii_digit());
        let any = rest.len() < self.left.len();
        self.left = rest;
        any
    }

    fn number(&mut self) -> Option<Json> {
        let start = self.left;
        self.take("-");
        if !self.take("0") {
            self.digits().then_some(())?;
        }
        let mut float = false;
        let whole = self.left;
        if self.take(".") {
            if self.digits() {
                float = true;
            } else {
                self.left = whole;
            }
        }
        let before = self.left;
        if self.take("e") || self.take("E") {
            if !self.take("+") {
                self.take("-");
            }
            if self.digits() {
                float = true;
            } else {
                self.left = before;
            }
        }
        let text = start.get(..start.len().checked_sub(self.left.len())?)?;
        if !float {
            // Python's default limit on the digits of a whole number that is read from text.
            (text.trim_start_matches('-').len() <= 4300).then_some(())?;
            return Some(text.parse().map_or_else(|_beyond| Json::Big(text.to_owned()), Json::Int));
        }
        text.parse().ok().map(Json::Float)
    }
}
