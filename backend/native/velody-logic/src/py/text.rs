//! Python's `str` methods, under their Python names.
//! Whitespace is Python's `str.isspace`: Unicode whitespace plus U+001C..U+001F,
//! which Rust's `is_whitespace` misses.

use super::chars;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug)]
pub struct TextError(pub &'static str);

impl std::fmt::Display for TextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for TextError {}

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

pub fn lower(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (at, c) in s.char_indices() {
        if c == 'Σ' {
            let (before, after) = (&s[..at], &s[at + c.len_utf8()..]);
            let ends = letter_first(before.chars().rev()) && !letter_first(after.chars());
            out.push(if ends { 'ς' } else { 'σ' });
        } else {
            out.extend(c.to_lowercase());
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
        if within(chars::NO_UPPER, c) {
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
            Err(_) => out.extend(c.to_lowercase()),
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
    // Python's html.unescape also accepts legacy named entities without
    // `;` (e.g. `&lt`, `&copy`, `&notit;` -> `¬it;`). The crate needs `;`,
    // so complete the longest legacy prefix first.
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
    let mut pre = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        pre.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let name_len = after.chars().take_while(|c| c.is_ascii_alphanumeric()).map(char::len_utf8).sum::<usize>();
        let name = &after[..name_len];
        let mut best: Option<&str> = None;
        for &cand in LEGACY {
            if name.starts_with(cand) && best.is_none_or(|b: &str| cand.len() > b.len()) {
                best = Some(cand);
            }
        }
        if let Some(cand) = best {
            pre.push('&');
            pre.push_str(cand);
            pre.push(';');
            rest = after[cand.len()..].strip_prefix(';').unwrap_or(&after[cand.len()..]);
        } else {
            pre.push('&');
            rest = after;
        }
    }
    pre.push_str(rest);
    // Numeric references: Python maps 0, surrogates and values above
    // U+10FFFF to U+FFFD (the crate leaves `&#0;` alone).
    let mut decoded = String::with_capacity(pre.len());
    let mut rest = pre.as_str();
    while let Some(i) = rest.find("&#") {
        decoded.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let (hex, digits) = if after.starts_with('x') || after.starts_with('X') { (true, &after[1..]) } else { (false, after) };
        let take = digits.chars().take_while(|c| if hex { c.is_ascii_hexdigit() } else { c.is_ascii_digit() }).count();
        if take > 0 && digits.get(take..take + 1) == Some(";") {
            let v = if hex { u32::from_str_radix(&digits[..take], 16) } else { digits[..take].parse::<u32>() };
            decoded.push(match v.ok().and_then(char::from_u32) {
                Some(c) if c != '\0' => c,
                _ => '\u{fffd}',
            });
            rest = &digits[take + 1..];
        } else {
            decoded.push_str("&#");
            rest = after;
        }
    }
    decoded.push_str(rest);
    let mut out = String::with_capacity(decoded.len());
    html_escape::decode_html_entities_to_string(&decoded, &mut out);
    out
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

/// Python `difflib.SequenceMatcher.ratio` (with autojunk as in CPython).
pub fn ratio(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    // b2j with autojunk: for len(b) >= 200, elements occurring more than
    // len(b)/100 + 1 times are junk and excluded.
    let mut b2j: std::collections::HashMap<char, Vec<usize>> = std::collections::HashMap::new();
    for (j, &c) in b.iter().enumerate() {
        b2j.entry(c).or_default().push(j);
    }
    let mut junk: std::collections::HashSet<char> = std::collections::HashSet::new();
    if b.len() >= 200 {
        let threshold = b.len() / 100 + 1;
        for (c, idx) in &b2j {
            if idx.len() > threshold {
                junk.insert(*c);
            }
        }
        for c in &junk {
            b2j.remove(c);
        }
    }
    #[allow(clippy::too_many_arguments, reason = "the sequence matcher takes its two slices and their bounds")]
    fn longest(
        a: &[char],
        b: &[char],
        b2j: &std::collections::HashMap<char, Vec<usize>>,
        junk: &std::collections::HashSet<char>,
        alo: usize,
        ahi: usize,
        blo: usize,
        bhi: usize,
    ) -> (usize, usize, usize) {
        let mut best_i = alo;
        let mut best_j = blo;
        let mut best_size = 0usize;
        let mut j2len: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
        for (offset, &ch) in a.get(alo..ahi).unwrap_or(&[]).iter().enumerate() {
            let i = alo.saturating_add(offset);
            let mut new_len: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
            if let Some(js) = b2j.get(&ch) {
                for &j in js {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = j2len.get(&(j - 1)).copied().unwrap_or(0) + 1;
                    new_len.insert(j, k);
                    if k > best_size {
                        best_size = k;
                        best_i = i + 1 - k;
                        best_j = j + 1 - k;
                    }
                }
            }
            j2len = new_len;
        }
        // Extend over junk elements (Python extends through junk).
        while best_i > alo && best_j > blo && junk.contains(&a[best_i - 1]) && a[best_i - 1] == b[best_j - 1] {
            best_i -= 1;
            best_j -= 1;
            best_size += 1;
        }
        while best_i + best_size < ahi
            && best_j + best_size < bhi
            && junk.contains(&a[best_i + best_size])
            && a[best_i + best_size] == b[best_j + best_size]
        {
            best_size += 1;
        }
        (best_i, best_j, best_size)
    }
    #[allow(clippy::too_many_arguments, reason = "the sequence matcher takes its two slices and their bounds")]
    fn collect(
        a: &[char],
        b: &[char],
        b2j: &std::collections::HashMap<char, Vec<usize>>,
        junk: &std::collections::HashSet<char>,
        alo: usize,
        ahi: usize,
        blo: usize,
        bhi: usize,
        out: &mut Vec<(usize, usize, usize)>,
    ) {
        let (i, j, size) = longest(a, b, b2j, junk, alo, ahi, blo, bhi);
        if size > 0 {
            collect(a, b, b2j, junk, alo, i, blo, j, out);
            out.push((i, j, size));
            collect(a, b, b2j, junk, i + size, ahi, j + size, bhi, out);
        }
    }
    let mut blocks = Vec::new();
    collect(&a, &b, &b2j, &junk, 0, a.len(), 0, b.len(), &mut blocks);
    let matches: usize = blocks.iter().map(|x| x.2).sum();
    2.0 * matches as f64 / (a.len() + b.len()) as f64
}

pub fn isdigit_all(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_digit)
}
