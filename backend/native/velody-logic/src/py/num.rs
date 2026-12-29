//! Python's numbers and formats: `round`, `f`-`g`/`%` formatting, `int`/`float`
//! parsing, `repr`, and `json.dumps`.

/// A number whose JSON type survives storage or `round(n, digits)` with nonnegative digits.
#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
#[serde(untagged)]
pub enum Scalar {
    Integer(i64),
    Unsigned(u64),
    Float(f64),
}

impl Default for Scalar {
    fn default() -> Self {
        Self::Float(0.0)
    }
}

impl Scalar {
    pub fn of(value: &serde_json::Value) -> Option<Self> {
        if let Some(n) = value.as_i64() {
            Some(Self::Integer(n))
        } else if let Some(n) = value.as_u64() {
            Some(Self::Unsigned(n))
        } else if let Some(b) = value.as_bool() {
            Some(Self::Integer(i64::from(b)))
        } else {
            value.as_f64().map(Self::Float)
        }
    }

    pub fn number(self) -> f64 {
        match self {
            Self::Integer(n) => n as f64,
            Self::Unsigned(n) => n as f64,
            Self::Float(n) => n,
        }
    }

    pub fn rounded(self, digits: u32) -> Result<Self, NumError> {
        match self {
            Self::Float(n) => round_to(n, i64::from(digits)).map(Self::Float),
            Self::Integer(_) | Self::Unsigned(_) => Ok(self),
        }
    }
}

#[derive(Debug)]
pub enum NumError {
    Value,
    Overflow,
}

impl std::fmt::Display for NumError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self)
    }
}
impl std::error::Error for NumError {}

/// Normalize a Python sequence index, counting negative indices from the end.
pub(crate) fn index(n: i64, len: usize) -> Option<usize> {
    if n < 0 { len.checked_sub(usize::try_from(n.unsigned_abs()).ok()?) } else { usize::try_from(n).ok().filter(|&n| n < len) }
}

/// Select an item by Python's nonnegative remainder, or none for an empty slice.
pub(crate) fn cyclic<T>(items: &[T], seed: i64) -> Option<&T> {
    let len = i128::try_from(items.len()).ok()?;
    let n = i128::from(seed).checked_rem_euclid(len)?;
    items.get(usize::try_from(n).ok()?)
}

/// Truncate to a bounded integer. Finite values outside i128 saturate, so
/// callers can still clamp them to slice bounds or reject them as indices.
pub(crate) fn trunc(x: f64) -> Result<i128, NumError> {
    if x.is_nan() {
        return Err(NumError::Value);
    }
    if x.is_infinite() {
        return Err(NumError::Overflow);
    }
    Ok(x as i128)
}

/// `numpy`'s `astype(float32)`: the closest there is.
pub fn to_f32(x: f64) -> f32 {
    x as f32
}

/// `numpy`'s `astype(int16)` of a number that fits: the fraction is cut off.
pub fn to_i16(x: f32) -> i16 {
    x as i16
}

/// Python's `divmod` of whole numbers, which rounds down. `None`: divided by nothing, or too large.
pub fn divmod(x: i128, y: i128) -> Option<(i128, i128)> {
    let (q, r) = (x.checked_div(y)?, x.checked_rem(y)?);
    if r != 0 && r.signum() != y.signum() { Some((q.checked_sub(1)?, r.checked_add(y)?)) } else { Some((q, r)) }
}

/// ... and of floats; `y` is not 0.
pub fn float_divmod(x: f64, y: f64) -> (f64, f64) {
    let mut r = x % y;
    let mut q = (x - r) / y;
    if r == 0.0 {
        r = 0_f64.copysign(y);
    } else if (r < 0.0) != (y < 0.0) {
        r += y;
        q -= 1.0;
    }
    // q is a whole number but for the last digit
    let whole = q.floor();
    (
        if q == 0.0 {
            0_f64.copysign(x / y)
        } else if q - whole > 0.5 {
            whole + 1.0
        } else {
            whole
        },
        r,
    )
}

/// Python's built-in `sum` of floats, which is compensated (Neumaier).
pub fn sum(values: impl IntoIterator<Item = f64>) -> f64 {
    let (mut high, mut low) = (0.0_f64, 0.0_f64);
    for value in values {
        let next = high + value;
        low += if high.abs() >= value.abs() { (high - next) + value } else { (value - next) + high };
        high = next;
    }
    if low != 0.0 && low.is_finite() { high + low } else { high }
}

/// `round(numpy.float64, digits)`: numpy scales, rounds and scales back, where Python's own `round` looks at every digit.
pub fn round_numpy(x: f64, digits: i32) -> f64 {
    let scale = 10_f64.powi(digits);
    (x * scale).round_ties_even() / scale
}

pub fn round_half_even(x: f64) -> i128 {
    x.round_ties_even() as i128
}

pub fn round(x: f64) -> Result<i128, NumError> {
    if x.is_nan() {
        return Err(NumError::Value);
    }
    if x.is_infinite() {
        return Err(NumError::Overflow);
    }
    Ok(round_half_even(x))
}

pub fn round_to(x: f64, ndigits: i64) -> Result<f64, NumError> {
    // Outside these binary64 bounds the nearest result is the input or signed zero.
    if !x.is_finite() || x == 0.0 || ndigits > 323 {
        return Ok(x);
    }
    if ndigits < -308 {
        return Ok(0.0_f64.copysign(x));
    }
    // Round once, from the binary value. Neither scaling in f64 nor formatting to a
    // fixed intermediate precision preserves the side of a decimal halfway point.
    let text = if ndigits >= 0 {
        let precision = ndigits as usize;
        format!("{x:.precision$}")
    } else {
        let places = (-ndigits) as usize;
        let whole = format!("{:.0}", x.abs().floor());
        if whole.len() > places {
            let precision = whole.len() - places - 1;
            format!("{x:.precision$e}")
        } else {
            // There is no significant digit to retain. Exactly half rounds to zero.
            let above_half = whole.len() == places
                && (whole.as_bytes()[0] > b'5' || (whole.starts_with('5') && (x.fract() != 0.0 || whole[1..].bytes().any(|b| b != b'0'))));
            if !above_half {
                return Ok(0.0_f64.copysign(x));
            }
            format!("1e{places}")
        }
    };
    let rounded = text.parse::<f64>().map_err(|_error| NumError::Value)?;
    if rounded.is_finite() { Ok(rounded.copysign(x)) } else { Err(NumError::Overflow) }
}

fn digits_and_exp(x: f64) -> (String, i32) {
    // Shortest digits that round-trip, as Python's repr uses: the first
    // precision whose rounded scientific form parses back to `x`.
    for p in 0..=17 {
        let s = format!("{x:.p$e}");
        if s.parse::<f64>().is_ok_and(|v| v == x) {
            let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
            let exp: i32 = exp.parse().unwrap_or(0);
            let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
            return (digits, exp);
        }
    }
    let s = format!("{x:e}");
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    (digits, exp)
}

fn fixed_from_digits(digits: &str, exp: i32) -> String {
    if digits == "0" {
        return "0.0".to_owned();
    }
    if exp >= 0 {
        if (digits.len() as i32) > exp {
            let (whole, frac) = digits.split_at((exp + 1) as usize);
            if frac.is_empty() { format!("{whole}.0") } else { format!("{whole}.{frac}") }
        } else {
            format!("{digits}{}.0", "0".repeat((exp - digits.len() as i32 + 1) as usize))
        }
    } else {
        format!("0.{}{}", "0".repeat((-exp - 1) as usize), digits)
    }
}

pub fn float_str(x: f64) -> String {
    if x.is_nan() {
        return "nan".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".to_owned() } else { "-inf".to_owned() };
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0.0".to_owned() } else { "0.0".to_owned() };
    }
    let (digits, exp) = digits_and_exp(x.abs());
    let sign = if x.is_sign_negative() { "-" } else { "" };
    if !(-4..16).contains(&exp) {
        if digits.len() > 1 {
            format!("{sign}{}.{}e{:+03}", digits.chars().next().unwrap_or('0'), digits.get(1..).unwrap_or(""), exp)
        } else {
            format!("{sign}{}e{:+03}", digits, exp)
        }
    } else {
        format!("{sign}{}", fixed_from_digits(&digits, exp))
    }
}

pub fn fixed(x: f64, n: usize) -> String {
    if x.is_nan() {
        return "nan".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".to_owned() } else { "-inf".to_owned() };
    }
    format!("{:.*}", n, x)
}

pub fn general(x: f64, n: usize) -> String {
    if x.is_nan() {
        return "nan".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".to_owned() } else { "-inf".to_owned() };
    }
    if n == 0 {
        return general(x, 1);
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0".to_owned() } else { "0".to_owned() };
    }
    let prec = n - 1;
    let s = format!("{:.*e}", prec, x.abs());
    let (mant, exp_s) = match s.split_once('e') {
        Some(v) => v,
        None => return s,
    };
    let exp: i32 = exp_s.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let sign = if x.is_sign_negative() { "-" } else { "" };
    if exp < -4 || exp >= n as i32 {
        let mantissa = if digits.len() > 1 { format!("{}.{}", &digits[..1], &digits[1..]) } else { digits.to_owned() };
        format!("{sign}{mantissa}e{exp:+03}")
    } else if exp >= 0 {
        if (digits.len() as i32) > exp {
            let (whole, frac) = digits.split_at((exp + 1) as usize);
            if frac.is_empty() { format!("{sign}{whole}") } else { format!("{sign}{whole}.{frac}") }
        } else {
            format!("{sign}{digits}{}", "0".repeat((exp - digits.len() as i32 + 1) as usize))
        }
    } else {
        format!("{sign}0.{}{}", "0".repeat((-exp - 1) as usize), digits)
    }
}

pub fn percent(x: f64, n: usize) -> String {
    if x.is_nan() {
        return "nan%".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf%".to_owned() } else { "-inf%".to_owned() };
    }
    format!("{:.*}%", n, x * 100.0)
}

pub fn comma(n: i64) -> String {
    let sign = if n < 0 { "-" } else { "" };
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(sign);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn comma_general(x: f64, n: usize) -> String {
    let s = general(x, n);
    if s.contains('e') {
        return s;
    }
    let (sign, rest) = if let Some(r) = s.strip_prefix('-') { ("-", r) } else { ("", s.as_str()) };
    let (whole, frac) = match rest.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (rest, None),
    };
    let mut grouped = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    match frac {
        Some(f) => format!("{sign}{grouped}.{f}"),
        None => format!("{sign}{grouped}"),
    }
}

pub fn int_of(s: &str) -> Result<i128, NumError> {
    // Not `strip`: `int` and `float` do not pass over U+001C to U+001F.
    let trimmed = s.trim_matches(char::is_whitespace);
    if trimmed.is_empty() {
        return Err(NumError::Value);
    }
    let cs: Vec<char> = trimmed.chars().collect();
    let mut i = 0usize;
    let mut neg = false;
    if matches!(cs.first(), Some('+') | Some('-')) {
        neg = *cs.first().unwrap_or(&'+') == '-';
        i += 1;
    }
    let mut value: i128 = 0;
    let mut any_digit = false;
    let mut prev_underscore = true; // leading underscore is an error
    while i < cs.len() {
        let c = cs[i];
        if c == '_' {
            if prev_underscore {
                return Err(NumError::Value);
            }
            prev_underscore = true;
            i += 1;
            continue;
        }
        match super::text::decimal_digit(c) {
            Some(d) => {
                let digit = if neg { -i128::from(d) } else { i128::from(d) };
                value = value.checked_mul(10).and_then(|v| v.checked_add(digit)).ok_or(NumError::Overflow)?;
                any_digit = true;
                prev_underscore = false;
            }
            None => return Err(NumError::Value),
        }
        i += 1;
    }
    if !any_digit || prev_underscore {
        return Err(NumError::Value);
    }
    Ok(value)
}

pub fn float_of(s: &str) -> Result<f64, NumError> {
    let trimmed = s.trim_matches(char::is_whitespace);
    if trimmed.is_empty() {
        return Err(NumError::Value);
    }
    let lower = trimmed.to_ascii_lowercase();
    let (neg, body) = match lower.strip_prefix('-') {
        Some(r) => (true, r),
        None => match lower.strip_prefix('+') {
            Some(r) => (false, r),
            None => (false, lower.as_str()),
        },
    };
    if body == "inf" || body == "infinity" {
        return Ok(if neg { f64::NEG_INFINITY } else { f64::INFINITY });
    }
    if body == "nan" {
        return Ok(f64::NAN);
    }
    // Validate and normalize: digits (Unicode decimal), one '.', one exponent,
    // '_' only between two digits.
    let cs: Vec<char> = trimmed.chars().collect();
    let mut start = 0usize;
    if matches!(cs.first(), Some('+') | Some('-')) {
        start = 1;
    }
    let mut norm = String::new();
    let mut seen_dot = false;
    let mut seen_exp = false;
    let mut any_digit = false;
    let mut prev_digit = false;
    let mut i = start;
    while i < cs.len() {
        let c = cs[i];
        if c == '_' {
            if !prev_digit || i + 1 >= cs.len() || super::text::decimal_digit(cs[i + 1]).is_none() {
                return Err(NumError::Value);
            }
            prev_digit = false;
            i += 1;
            continue;
        }
        if let Some(d) = super::text::decimal_digit(c) {
            norm.push(char::from_digit(d, 10).unwrap_or('0'));
            any_digit = true;
            prev_digit = true;
            i += 1;
            continue;
        }
        match c {
            '.' if !seen_dot && !seen_exp => {
                seen_dot = true;
                norm.push('.');
                prev_digit = false;
            }
            'e' | 'E' if !seen_exp && any_digit => {
                seen_exp = true;
                norm.push('e');
                prev_digit = false;
                i += 1;
                if matches!(cs.get(i), Some('+') | Some('-')) {
                    norm.push(cs.get(i).copied().unwrap_or('+'));
                    i += 1;
                }
                continue;
            }
            _ => return Err(NumError::Value),
        }
        i += 1;
    }
    if !any_digit {
        return Err(NumError::Value);
    }
    if seen_exp {
        // exponent needs at least one digit
        let after: Vec<char> = norm.split('e').nth(1).unwrap_or("").chars().collect();
        if after.is_empty() || after.iter().all(|c| *c == '+' || *c == '-') {
            return Err(NumError::Value);
        }
    }
    if neg {
        norm.insert(0, '-');
    }
    norm.parse::<f64>().map_err(|_error| NumError::Value)
}

pub fn repr_num(x: f64) -> String {
    float_str(x)
}

fn json_escape(s: &str, ascii: bool, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str(r#"\""#),
            '\\' => out.push_str(r"\\"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            '\u{8}' => out.push_str(r"\b"),
            '\u{c}' => out.push_str(r"\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!(r"\u{:04x}", c as u32)),
            c if ascii && (c as u32) >= 0x7f => {
                let v = c as u32;
                if v <= 0xffff {
                    out.push_str(&format!(r"\u{v:04x}"));
                } else {
                    let v = v - 0x10000;
                    out.push_str(&format!(r"\u{:04x}\u{:04x}", 0xd800 + (v >> 10), 0xdc00 + (v & 0x3ff)));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Puts `json.dumps` of a text behind `out`: everything beyond ASCII is escaped.
pub fn json_ascii(text: &str, out: &mut String) {
    json_escape(text, true, out);
}

/// `json.dumps(object, ensure_ascii=False)`, of an object that is not wrapped in a value first.
pub fn json_dumps_object(object: &serde_json::Map<String, serde_json::Value>) -> String {
    let mut out = String::from("{");
    for (i, (key, value)) in object.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        json_escape(key, false, &mut out);
        out.push_str(": ");
        write_value(value, false, false, ", ", ": ", &mut out);
    }
    out.push('}');
    out
}

fn write_value(v: &serde_json::Value, ascii: bool, sort: bool, item_sep: &str, key_sep: &str, out: &mut String) {
    match v {
        serde_json::Value::Null => out.push_str("null"),
        serde_json::Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push_str(&i.to_string());
            } else if let Some(u) = n.as_u64() {
                out.push_str(&u.to_string());
            } else if let Some(f) = n.as_f64() {
                if f.is_nan() {
                    out.push_str("NaN");
                } else if f.is_infinite() {
                    out.push_str(if f > 0.0 { "Infinity" } else { "-Infinity" });
                } else {
                    out.push_str(&float_str(f));
                }
            } else {
                out.push_str(&n.to_string());
            }
        }
        serde_json::Value::String(s) => json_escape(s, ascii, out),
        serde_json::Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(item_sep);
                }
                write_value(x, ascii, sort, item_sep, key_sep, out);
            }
            out.push(']');
        }
        serde_json::Value::Object(m) => {
            let mut entries: Vec<(&String, &serde_json::Value)> = m.iter().collect();
            if sort {
                entries.sort_by(|a, b| a.0.cmp(b.0));
            }
            out.push('{');
            for (i, (k, val)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push_str(item_sep);
                }
                json_escape(k, ascii, out);
                out.push_str(key_sep);
                write_value(val, ascii, sort, item_sep, key_sep, out);
            }
            out.push('}');
        }
    }
}

pub fn json_dumps(v: &serde_json::Value, ensure_ascii: bool, compact: bool, sort_keys: bool) -> String {
    let (item_sep, key_sep) = if compact { (",", ":") } else { (", ", ": ") };
    let mut out = String::new();
    write_value(v, ensure_ascii, sort_keys, item_sep, key_sep, &mut out);
    out
}

/// `json.dumps(v, ensure_ascii=False, indent=indent)`.
#[must_use]
pub fn json_dumps_indented(v: &serde_json::Value, indent: usize) -> String {
    fn write(v: &serde_json::Value, indent: usize, depth: usize, out: &mut String) {
        let line = |out: &mut String, depth: usize| {
            out.push('\n');
            out.extend(std::iter::repeat_n(' ', indent.saturating_mul(depth)));
        };
        let inner = depth.saturating_add(1);
        match v {
            serde_json::Value::Array(items) if !items.is_empty() => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    line(out, inner);
                    write(item, indent, inner, out);
                }
                line(out, depth);
                out.push(']');
            }
            serde_json::Value::Object(fields) if !fields.is_empty() => {
                out.push('{');
                for (i, (key, value)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    line(out, inner);
                    json_escape(key, false, out);
                    out.push_str(": ");
                    write(value, indent, inner, out);
                }
                line(out, depth);
                out.push('}');
            }
            serde_json::Value::Array(_) => out.push_str("[]"),
            serde_json::Value::Object(_) => out.push_str("{}"),
            serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) | serde_json::Value::String(_) => {
                write_value(v, false, false, ", ", ": ", out);
            }
        }
    }
    let mut out = String::new();
    write(v, indent, 0, &mut out);
    out
}

pub fn int_value(v: i128) -> serde_json::Value {
    if let Ok(i) = i64::try_from(v) {
        serde_json::json!(i)
    } else if let Ok(u) = u64::try_from(v) {
        serde_json::json!(u)
    } else {
        serde_json::Value::String(v.to_string())
    }
}
