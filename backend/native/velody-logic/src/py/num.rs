//! Python's numbers and formats: `round`, `f`-`g`/`%` formatting, `int`/`float`
//! parsing, `repr`, and `json.dumps`.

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

pub fn round_half_even(x: f64) -> i128 {
    if !x.is_finite() {
        return if x > 0.0 {
            i128::MAX
        } else if x < 0.0 {
            i128::MIN
        } else {
            0
        };
    }
    let floor = x.floor();
    let diff = x - floor;
    let rounded = if diff > 0.5 || (diff == 0.5 && floor % 2.0 != 0.0) { floor + 1.0 } else { floor };
    rounded as i128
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
    if !x.is_finite() {
        return Ok(x);
    }
    // Round the exact binary value: expand it to 30 decimal places, then
    // round that digit string half-even at `ndigits`. Scaling in f64 first
    // (x * 10**n) loses the half cases, e.g. round(0.15, 1) must be 0.1.
    let s = format!("{x:.30}");
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.as_str()),
    };
    let (int_part, frac_part) = match s.split_once('.') {
        Some((a, b)) => (a, b),
        None => (s, ""),
    };
    let int_digits = int_part.len() as i64;
    // Keep int_digits + ndigits digits of the combined digit string.
    let keep = int_digits + ndigits;
    let digits: String = int_part.chars().chain(frac_part.chars()).collect();
    let rounded: String = if keep < 0 {
        "0".to_owned()
    } else if keep == 0 {
        // Only a zero or a leading digit decides.
        if digits.chars().next().is_some_and(|c| c > '5')
            || (digits.starts_with('5') && digits.get(1..).is_some_and(|r| r.chars().any(|c| c != '0')))
        {
            "1".to_owned()
        } else {
            "0".to_owned()
        }
    } else if (keep as usize) >= digits.len() {
        digits.clone()
    } else {
        let (head, tail) = digits.split_at(keep as usize);
        let mut head = head.to_owned();
        let first = tail.chars().next().unwrap_or('0');
        let up = first > '5'
            || (first == '5' && (tail[1..].chars().any(|c| c != '0') || head.chars().last().is_some_and(|c| (c as u32) % 2 == 1)));
        if up {
            let mut bytes: Vec<u8> = head.bytes().collect();
            let mut i = bytes.len();
            loop {
                if i == 0 {
                    bytes.insert(0, b'1');
                    break;
                }
                i -= 1;
                if bytes[i] == b'9' {
                    bytes[i] = b'0';
                } else {
                    bytes[i] += 1;
                    break;
                }
            }
            head = String::from_utf8(bytes).unwrap_or_else(|_| "0".to_owned());
        }
        head
    };
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if keep < int_digits {
        // ndigits negative: pad zeros on the right.
        out.push_str(&rounded);
        out.push_str(&"0".repeat((int_digits - keep) as usize));
    } else if (keep as usize) > int_digits as usize {
        let frac_len = (keep - int_digits) as usize;
        if rounded.len() > frac_len {
            out.push_str(&rounded[..rounded.len() - frac_len]);
            out.push('.');
            out.push_str(&rounded[rounded.len() - frac_len..]);
        } else {
            out.push_str(&rounded);
            out.push('.');
            out.push_str(&"0".repeat(frac_len - rounded.len()));
        }
    } else {
        out.push_str(&rounded);
    }
    out.parse::<f64>().map_err(|_error| NumError::Value)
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
                value = value.checked_mul(10).and_then(|v| v.checked_add(d as i128)).ok_or(NumError::Overflow)?;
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
    Ok(if neg { -value } else { value })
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

pub fn json_dumps(v: &serde_json::Value, ensure_ascii: bool, compact: bool, sort_keys: bool) -> String {
    let (item_sep, key_sep) = if compact { (",", ":") } else { (", ", ": ") };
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
    let mut out = String::new();
    write_value(v, ensure_ascii, sort_keys, item_sep, key_sep, &mut out);
    out
}

pub fn int_value(v: i128) -> serde_json::Value {
    if let Ok(i) = i64::try_from(v) {
        serde_json::json!(i)
    } else if v >= 0 {
        serde_json::json!(u64::try_from(v).unwrap_or(0))
    } else {
        serde_json::Value::String(v.to_string())
    }
}
