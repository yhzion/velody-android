//! Python number and text formats needed by figures: `g` formats, fixed
//! formats, `round`, and whitespace splitting. A later `py` module may
//! replace these; keep the names `general`, `comma_general`, `round_to`,
//! `fixed`, `split`.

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
    reason = "pure reckoning over figure coordinates and canvas indices; bounds come from the parsed figure and the byte-for-byte parity tests"
)]

/// Python's `str.split()` whitespace: Unicode whitespace plus 0x1c-0x1f,
/// which Python also treats as whitespace.
pub fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python `s.split()`: split on runs of whitespace, dropping empties.
pub fn split(s: &str) -> Vec<String> {
    s.split(is_py_space).filter(|p| !p.is_empty()).map(str::to_owned).collect()
}

/// Shortest decimal digits and decimal exponent for a finite float, from
/// Rust's shortest round-trip rendering (`{:e}`), as Python's repr uses.
fn digits_exp(x: f64) -> (String, i32) {
    // `{:e}` gives e.g. "1.5e2" or "3e-5".
    let text = format!("{x:e}");
    let (mant, exp) = match text.split_once('e') {
        Some((m, e)) => (m, e.parse::<i32>().unwrap_or(0)),
        None => (text.as_str(), 0),
    };
    let mut digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }
    (digits, exp)
}

/// Python `repr` of a float (shortest round-trip, fixed below exponent 16
/// and above -5).
pub fn repr_float(x: f64) -> String {
    if x.is_nan() {
        return "nan".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".to_owned() } else { "-inf".to_owned() };
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0.0".to_owned() } else { "0.0".to_owned() };
    }
    let (digits, exp) = digits_exp(x);
    let sign = if x.is_sign_negative() { "-" } else { "" };
    let d: Vec<char> = digits.chars().collect();
    if (-4..16).contains(&exp) {
        // fixed notation
        let mut out = String::from(sign);
        if exp >= 0 {
            let int_len = (exp + 1) as usize;
            if d.len() > int_len {
                out.push_str(&d[..int_len].iter().collect::<String>());
                out.push('.');
                out.push_str(&d[int_len..].iter().collect::<String>());
            } else {
                out.push_str(&d.iter().collect::<String>());
                for _ in d.len()..int_len {
                    out.push('0');
                }
                out.push_str(".0");
            }
        } else {
            out.push_str("0.");
            for _ in 0..(-exp - 1) {
                out.push('0');
            }
            out.push_str(&d.iter().collect::<String>());
        }
        out
    } else {
        let mut out = String::from(sign);
        out.push(d[0]);
        if d.len() > 1 {
            out.push('.');
            out.push_str(&d[1..].iter().collect::<String>());
        }
        out.push('e');
        if exp >= 0 {
            out.push('+');
        } else {
            out.push('-');
        }
        let a = exp.abs().to_string();
        if a.len() < 2 {
            out.push('0');
        }
        out.push_str(&a);
        out
    }
}

/// Round a float to `places` decimal digits, half-even on the exact binary
/// value, as Python `round(x, places)` does; returns the nearest float to
/// the rounded decimal.
pub fn round_to(x: f64, places: i32) -> f64 {
    if !x.is_finite() {
        return x;
    }
    if places >= 0 {
        let p = places as usize;
        // Rust `{:.*}` formatting is correctly rounded; parsing it back
        // gives the float nearest the rounded decimal.
        let text = format!("{x:.p$}");
        text.parse::<f64>().unwrap_or(x)
    } else {
        let scale = 10f64.powi(-places);
        let text = format!("{:.0}", x / scale);
        let v: f64 = text.parse().unwrap_or(0.0);
        v * scale
    }
}

/// Python `f"{x:.{n}g}"`: `n` significant digits (0 counts as 1), trailing
/// zeros dropped, exponent form when the exponent is below -4 or at least
/// `n`. Half-even rounding via Rust's correctly rounded formatting.
pub fn general(x: f64, n: i32) -> String {
    general_inner(x, n, false)
}

pub fn comma_general(x: f64, n: i32) -> String {
    general_inner(x, n, true)
}

fn general_inner(x: f64, n: i32, comma: bool) -> String {
    if x.is_nan() {
        return "nan".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".to_owned() } else { "-inf".to_owned() };
    }
    let prec = if n <= 0 { 1 } else { n as usize };
    if x == 0.0 {
        let s = if x.is_sign_negative() { "-0" } else { "0" };
        return s.to_owned();
    }
    // Round to `prec` significant digits in scientific form.
    let text = format!("{x:.prec$e}", prec = prec - 1);
    let (mant, exp_s) = match text.split_once('e') {
        Some((m, e)) => (m, e),
        None => (text.as_str(), "0"),
    };
    let exp: i32 = exp_s.parse().unwrap_or(0);
    let mut digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    // Drop trailing zeros, keeping at least one digit.
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }
    let sign = if mant.starts_with('-') { "-" } else { "" };
    let d: Vec<char> = digits.chars().collect();
    if exp < -4 || exp >= prec as i32 {
        let mut out = String::from(sign);
        out.push(d[0]);
        if d.len() > 1 {
            out.push('.');
            out.push_str(&d[1..].iter().collect::<String>());
        }
        out.push('e');
        if exp >= 0 {
            out.push('+');
        } else {
            out.push('-');
        }
        let a = exp.abs().to_string();
        if a.len() < 2 {
            out.push('0');
        }
        out.push_str(&a);
        out
    } else {
        let mut out = String::from(sign);
        if exp >= 0 {
            let int_len = (exp + 1) as usize;
            if d.len() > int_len {
                let int_part: String = d[..int_len].iter().collect();
                out.push_str(&insert_commas(&int_part, comma));
                out.push('.');
                out.push_str(&d[int_len..].iter().collect::<String>());
            } else {
                let mut int_part: String = d.iter().collect();
                for _ in d.len()..int_len {
                    int_part.push('0');
                }
                out.push_str(&insert_commas(&int_part, comma));
            }
        } else {
            out.push_str("0.");
            for _ in 0..(-exp - 1) {
                out.push('0');
            }
            out.push_str(&d.iter().collect::<String>());
        }
        out
    }
}

fn insert_commas(int_part: &str, comma: bool) -> String {
    if !comma || int_part.len() <= 3 {
        return int_part.to_owned();
    }
    let mut out = String::new();
    for (i, c) in int_part.chars().enumerate() {
        if i > 0 && (int_part.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Python `f"{x:.{n}f}"`.
pub fn fixed(x: f64, n: usize) -> String {
    format!("{x:.n$}")
}

/// Python `round(x)` with no ndigits: nearest integer, half-even.
pub fn round_half_even_int(x: f64) -> i128 {
    if !x.is_finite() {
        return 0; // callers guard; Python would raise
    }
    let floor = x.floor();
    let frac = x - floor;
    let f = floor as i128;
    if frac > 0.5 || (frac == 0.5 && f % 2 != 0) { f + 1 } else { f }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(general(2.0, 4), "2");
        assert_eq!(general(12345.0, 4), "1.234e+04");
        assert_eq!(general(0.0001, 4), "0.0001");
        assert_eq!(general(0.00001, 4), "1e-05");
        assert_eq!(comma_general(1234.5, 10), "1,234.5");
        assert_eq!(comma_general(1000.0, 10), "1,000");
        assert_eq!(repr_float(1.0), "1.0");
        assert_eq!(repr_float(1e16), "1e+16");
        assert_eq!(repr_float(0.0001), "0.0001");
        assert_eq!(repr_float(0.00001), "1e-05");
        assert_eq!(round_to(2.5, 0), 2.0);
        assert_eq!(round_to(3.5, 0), 4.0);
        assert_eq!(round_to(2.55, 1), 2.5);
        assert_eq!(round_half_even_int(2.5), 2);
        assert_eq!(round_half_even_int(3.5), 4);
        assert_eq!(split(" a\tb  c\n"), vec!["a", "b", "c"]);
    }
}
