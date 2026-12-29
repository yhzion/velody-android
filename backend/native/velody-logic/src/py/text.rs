//! Python's `str` methods, under their Python names.
//! Whitespace is Python's `str.isspace`: Unicode whitespace plus U+001C..U+001F,
//! which Rust's `is_whitespace` misses.

use super::chars;
use std::borrow::Cow;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug)]
pub struct TextError(pub &'static str);

impl std::fmt::Display for TextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for TextError {}

/// `decode("utf-8", "ignore")`
pub fn utf8_ignore(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(said) => Cow::Borrowed(said),
        Err(_) => Cow::Owned(bytes.utf8_chunks().map(|chunk| chunk.valid()).collect()),
    }
}

pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

fn within(runs: &[(u32, u32)], c: char) -> bool {
    let c = u32::from(c);
    let after = runs.partition_point(|&(first, _)| first <= c);
    after.checked_sub(1).and_then(|at| runs.get(at)).is_some_and(|&(_, last)| c <= last)
}

/// `unicodedata.decimal`: a run of the table holds the digits 0 to 9, once or several times.
pub fn decimal_digit(c: char) -> Option<u32> {
    let c = u32::from(c);
    let after = chars::DECIMAL.partition_point(|&(first, _)| first <= c);
    let &(first, last) = chars::DECIMAL.get(after.checked_sub(1)?)?;
    (c <= last).then(|| (c - first) % 10)
}

/// `isalnum` of one character: with `_`, what `\w` finds.
pub fn is_alnum(c: char) -> bool {
    within(chars::ALNUM, c)
}

/// The sound of a kana, as its name ends: か is ka.
pub fn kana(c: char) -> Option<&'static str> {
    let at = u32::from(c).checked_sub(0x3040)?;
    chars::KANA.get(usize::try_from(at).ok()?).copied()
}

/// `urllib.parse.quote_plus`.
pub fn quote_plus(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => out.push(char::from(b)),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `unicodedata.name(c).split(" ")[0]` of a letter: LATIN, HANGUL, CJK.
pub fn script(c: char) -> Option<&'static str> {
    if !within(chars::ALPHA, c) {
        return None;
    }
    let after = chars::SCRIPTS.partition_point(|&(first, _)| first <= u32::from(c));
    chars::SCRIPTS.get(after.checked_sub(1)?).map(|&(_, word)| word)
}

pub fn is_digit(c: char) -> bool {
    within(chars::DIGIT, c)
}

pub fn strip(s: &str) -> &str {
    strip_chars(s, None)
}
pub fn lstrip(s: &str) -> &str {
    lstrip_chars(s, None)
}
pub fn rstrip(s: &str) -> &str {
    rstrip_chars(s, None)
}

fn is_strippable(c: char, chars: Option<&str>) -> bool {
    match chars {
        Some(cs) => cs.contains(c),
        None => is_space(c),
    }
}
pub fn strip_of<'a>(s: &'a str, chars: &str) -> &'a str {
    strip_chars(s, Some(chars))
}
pub fn lstrip_of<'a>(s: &'a str, chars: &str) -> &'a str {
    lstrip_chars(s, Some(chars))
}
pub fn rstrip_of<'a>(s: &'a str, chars: &str) -> &'a str {
    rstrip_chars(s, Some(chars))
}
fn strip_chars<'a>(s: &'a str, chars: Option<&str>) -> &'a str {
    let start = s.char_indices().take_while(|(_, c)| is_strippable(*c, chars)).last().map(|(i, c)| i + c.len_utf8()).unwrap_or(0);
    let end = s.char_indices().rev().take_while(|(_, c)| is_strippable(*c, chars)).last().map(|(i, _)| i).unwrap_or(s.len());
    s.get(start..end).unwrap_or("")
}
fn lstrip_chars<'a>(s: &'a str, chars: Option<&str>) -> &'a str {
    let start = s.char_indices().take_while(|(_, c)| is_strippable(*c, chars)).last().map(|(i, c)| i + c.len_utf8()).unwrap_or(0);
    s.get(start..).unwrap_or("")
}
fn rstrip_chars<'a>(s: &'a str, chars: Option<&str>) -> &'a str {
    let end = s.char_indices().rev().take_while(|(_, c)| is_strippable(*c, chars)).last().map(|(i, _)| i).unwrap_or(s.len());
    s.get(..end).unwrap_or("")
}

pub fn split(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in s.char_indices() {
        if is_space(c) {
            if let Some(st) = start.take() {
                out.push(s.get(st..i).unwrap_or(""));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(st) = start {
        out.push(s.get(st..).unwrap_or(""));
    }
    out
}

pub fn splitlines(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let cs: Vec<(usize, char)> = s.char_indices().collect();
    let mut i = 0usize;
    while i < cs.len() {
        let (byte, c) = cs[i];
        if c == '\r' || c == '\n' || matches!(c, '\u{b}' | '\u{c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}') {
            out.push(s.get(start..byte).unwrap_or("").to_owned());
            if c == '\r' && i + 1 < cs.len() && cs[i + 1].1 == '\n' {
                i += 1;
            }
            start = cs[i].0 + cs[i].1.len_utf8();
            i += 1;
        } else {
            i += 1;
        }
    }
    if start < s.len() {
        out.push(s.get(start..).unwrap_or("").to_owned());
    }
    out
}

// Rust can know case pairs for characters unassigned in the reference Python.
fn push_lower(out: &mut String, c: char) {
    if within(chars::LOWER, c) {
        out.extend(c.to_lowercase());
    } else {
        out.push(c);
    }
}

pub fn lower(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (at, c) in s.char_indices() {
        if c == 'Σ' {
            let (before, after) = (&s[..at], &s[at + c.len_utf8()..]);
            let ends = letter_first(before.chars().rev()) && !letter_first(after.chars());
            out.push(if ends { 'ς' } else { 'σ' });
        } else {
            push_lower(&mut out, c);
        }
    }
    out
}

/// Whether the first character that counts for a sigma is a letter with a case.
fn letter_first(mut chars: impl Iterator<Item = char>) -> bool {
    chars.find(|&c| !within(chars::PASSED_OVER, c)).is_some_and(|c| within(chars::CASED, c))
}

pub fn upper(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if !within(chars::UPPER, c) {
            out.push(c);
        } else {
            out.extend(c.to_uppercase());
        }
    }
    out
}

pub fn casefold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match chars::FOLDED.binary_search_by_key(&u32::from(c), |&(c, _)| c) {
            Ok(at) => out.push_str(chars::FOLDED[at].1),
            Err(_) => push_lower(&mut out, c),
        }
    }
    out
}

pub fn isdecimal(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| within(chars::DECIMAL, c))
}
pub fn isascii(s: &str) -> bool {
    s.is_ascii()
}
pub fn isspace(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_space)
}
pub fn isalpha(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| within(chars::ALPHA, c))
}
pub fn isalnum(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| within(chars::ALNUM, c))
}
pub fn isprintable(s: &str) -> bool {
    s.chars().all(|c| within(chars::PRINTABLE, c))
}

pub fn partition(s: &str, sep: &str) -> Result<(String, String, String), TextError> {
    if sep.is_empty() {
        return Err(TextError("empty separator"));
    }
    match s.find(sep) {
        Some(i) => Ok((s[..i].to_owned(), sep.to_owned(), s[i + sep.len()..].to_owned())),
        None => Ok((s.to_owned(), String::new(), String::new())),
    }
}
pub fn rpartition(s: &str, sep: &str) -> Result<(String, String, String), TextError> {
    if sep.is_empty() {
        return Err(TextError("empty separator"));
    }
    match s.rfind(sep) {
        Some(i) => Ok((s[..i].to_owned(), sep.to_owned(), s[i + sep.len()..].to_owned())),
        None => Ok((String::new(), String::new(), s.to_owned())),
    }
}

pub fn slice_chars(s: &str, a: Option<i64>, b: Option<i64>) -> String {
    let cs: Vec<char> = s.chars().collect();
    let n = cs.len() as i64;
    let clamp = |v: i64| -> usize { if v < 0 { (n + v).max(0) as usize } else { v.min(n) as usize } };
    let start = a.map_or(0, clamp);
    let end = b.map_or(n as usize, clamp);
    if end <= start { String::new() } else { cs[start..end].iter().collect() }
}

pub fn find(s: &str, sub: &str) -> i64 {
    if sub.is_empty() {
        return 0;
    }
    match s.find(sub) {
        Some(i) => s[..i].chars().count() as i64,
        None => -1,
    }
}
pub fn rfind(s: &str, sub: &str) -> i64 {
    if sub.is_empty() {
        return s.chars().count() as i64;
    }
    match s.rfind(sub) {
        Some(i) => s[..i].chars().count() as i64,
        None => -1,
    }
}
pub fn count(s: &str, sub: &str) -> i64 {
    if sub.is_empty() {
        return s.chars().count() as i64 + 1;
    }
    s.matches(sub).count() as i64
}

pub fn split_on(s: &str, sep: &str, maxsplit: i64) -> Result<Vec<String>, TextError> {
    if sep.is_empty() {
        return Err(TextError("empty separator"));
    }
    let mut out = Vec::new();
    let mut rest = s;
    let mut done: i64 = 0;
    loop {
        if maxsplit >= 0 && done >= maxsplit {
            break;
        }
        match rest.find(sep) {
            Some(i) => {
                out.push(rest[..i].to_owned());
                rest = &rest[i + sep.len()..];
                done += 1;
            }
            None => break,
        }
    }
    out.push(rest.to_owned());
    Ok(out)
}
pub fn rsplit_on(s: &str, sep: &str, maxsplit: i64) -> Result<Vec<String>, TextError> {
    if sep.is_empty() {
        return Err(TextError("empty separator"));
    }
    let mut out = Vec::new();
    let mut rest = s;
    let mut done: i64 = 0;
    loop {
        if maxsplit >= 0 && done >= maxsplit {
            break;
        }
        match rest.rfind(sep) {
            Some(i) => {
                out.push(rest[i + sep.len()..].to_owned());
                rest = &rest[..i];
                done += 1;
            }
            None => break,
        }
    }
    out.push(rest.to_owned());
    out.reverse();
    Ok(out)
}

pub fn normalize(form: &str, s: &str) -> Result<String, TextError> {
    Ok(match form {
        "NFC" => s.nfc().collect(),
        "NFD" => s.nfd().collect(),
        "NFKC" => s.nfkc().collect(),
        "NFKD" => s.nfkd().collect(),
        _ => return Err(TextError("unknown normalization form")),
    })
}

pub fn len_chars(s: &str) -> usize {
    s.chars().count()
}

pub fn repr_str(s: &str) -> String {
    let use_double = s.contains('\'') && !s.contains('"');
    let quote = if use_double { '"' } else { '\'' };
    let mut out = String::from(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str(r"\\"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if !within(chars::PRINTABLE, c) => {
                let v = c as u32;
                if v < 0x100 {
                    out.push_str(&format!(r"\x{v:02x}"));
                } else if v < 0x10000 {
                    out.push_str(&format!(r"\u{v:04x}"));
                } else {
                    out.push_str(&format!(r"\U{v:08x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn html_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        if let Some(number) = after.strip_prefix('#') {
            let (radix, digits) = number.strip_prefix(['x', 'X']).map_or((10, number), |hex| (16, hex));
            let take = digits.chars().take_while(|c| c.is_digit(radix)).count();
            if take != 0 {
                out.extend(numbered(u32::from_str_radix(&digits[..take], radix).unwrap_or(u32::MAX)));
                rest = digits[take..].strip_prefix(';').unwrap_or(&digits[take..]);
                continue;
            }
        } else if let Some((value, tail)) = named(after) {
            out.push_str(value);
            rest = tail;
            continue;
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// A complete `&name;` wins. Only legacy names may end before the semicolon, as in `&notit;`.
fn named(after: &str) -> Option<(&'static str, &str)> {
    static LEGACY: &[&str] = &[
        "AElig", "AMP", "Aacute", "Acirc", "Agrave", "Aring", "Atilde", "Auml", "COPY", "Ccedil", "ETH", "Eacute", "Ecirc", "Egrave",
        "Euml", "GT", "Iacute", "Icirc", "Igrave", "Iuml", "LT", "Ntilde", "Oacute", "Ocirc", "Ograve", "Oslash", "Otilde", "Ouml", "QUOT",
        "REG", "THORN", "Uacute", "Ucirc", "Ugrave", "Uuml", "Yacute", "aacute", "acirc", "acute", "aelig", "agrave", "amp", "aring",
        "atilde", "auml", "brvbar", "ccedil", "cedil", "cent", "copy", "curren", "deg", "divide", "eacute", "ecirc", "egrave", "eth",
        "euml", "frac12", "frac14", "frac34", "gt", "iacute", "icirc", "iexcl", "igrave", "iquest", "iuml", "laquo", "lt", "macr", "micro",
        "middot", "nbsp", "not", "ntilde", "oacute", "ocirc", "ograve", "ordf", "ordm", "oslash", "otilde", "ouml", "para", "plusmn",
        "pound", "quot", "raquo", "reg", "sect", "shy", "sup1", "sup2", "sup3", "szlig", "thorn", "times", "uacute", "ucirc", "ugrave",
        "uml", "uuml", "yacute", "yen", "yuml",
    ];
    let lookup = |name: &str| {
        let names = &html_escape::NAMED_ENTITIES;
        let index = names.binary_search_by(|&(key, _)| key.cmp(name.as_bytes())).ok()?;
        Some(names[index].1)
    };
    let (name, tail) = after.split_at(after.bytes().take_while(u8::is_ascii_alphanumeric).count());
    if let Some(rest) = tail.strip_prefix(';')
        && let Some(value) = lookup(name)
    {
        // html-escape stores only the first character of these two negated membership signs.
        let value = match name {
            "notinE" => "\u{22f9}\u{338}",
            "notindot" => "\u{22f5}\u{338}",
            _ => value,
        };
        return Some((value, rest));
    }
    let prefix = LEGACY.iter().copied().filter(|prefix| name.starts_with(prefix)).max_by_key(|prefix| prefix.len())?;
    Some((lookup(prefix)?, &after[prefix.len()..]))
}

/// The character that `html.unescape` gives for a number; none for those it drops.
fn numbered(n: u32) -> Option<char> {
    // what Windows has written where the standard has controls
    const WINDOWS: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•',
        '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    match n {
        0 => Some('\u{fffd}'),
        0x0d => Some('\r'),
        0x80..=0x9f => WINDOWS.get(n as usize - 0x80).copied(),
        0x1..=0x8 | 0xb | 0xe..=0x1f | 0x7f | 0xfdd0..=0xfdef => None,
        n if n <= 0x10ffff && n & 0xfffe == 0xfffe => None,
        n => Some(char::from_u32(n).unwrap_or('\u{fffd}')),
    }
}

pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"@%_+=:,./-".contains(&b)) {
        return s.to_owned();
    }
    // Python shlex.quote: wrap in single quotes, `'` becomes `'"'"'`.
    let mut out = String::from("'");
    for c in s.chars() {
        if c == '\'' {
            out.push_str("'\"'\"'");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

pub fn isdigit_all(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_digit)
}

#[cfg(test)]
mod tests {
    use super::html_unescape;

    #[test]
    fn complete_names_win_over_legacy_prefixes() {
        assert_eq!(html_unescape("A&notin;B&centerdot;&timesbar;&gtrless;"), "A∉B·⨱≷");
        assert_eq!(html_unescape("&notindot;&notinE;"), "\u{22f5}\u{338}\u{22f9}\u{338}");
        assert_eq!(html_unescape("&notin &notit; &copycat; &NOTIN; &nosuch; &lt &amp;"), "¬in ¬it; ©cat; &NOTIN; &nosuch; < &");
    }

    #[test]
    fn numeric_and_named_references_are_read_only_once() {
        assert_eq!(html_unescape("&#38;notin;&amp;notin;&#x80;&#0;&#X41&#xD800;&#11;&#x;"), "&notin;&notin;€\u{fffd}A\u{fffd}&#x;");
    }
}
