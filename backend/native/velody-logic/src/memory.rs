//! The seven patterns of `backend/memory.py`, with Python's Unicode word and space classes.

use regex::RegexSet;

const BEFORE: &str = r"(?:^|[^\p{L}\p{N}_])";
/// Python's `\s` for `str`: the regex crate's `\s` and U+001C..U+001F.
const SPACE: &str = r"[\s\x1c-\x1f]";
// Sweeping Python re.IGNORECASE over every code point for each ASCII letter yields only four extras:
// i: İ (U+0130), ı (U+0131); k: K (U+212A); s: ſ (U+017F). The crate already folds K and ſ.
const I: &str = "iİı";

pub struct Patterns(RegexSet);

impl Patterns {
    /// Keep `BEFORE` outside `(?i)`: folding `\p{L}` would make U+0345 (a combining mark
    /// that folds with Greek iota) count as a word character, unlike Python's `\b`.
    pub fn load() -> Result<Self, String> {
        RegexSet::new([
            r"sk-[A-Za-z0-9_-]{4,}".to_owned(),
            r"ghp_[A-Za-z0-9]{4,}".to_owned(),
            format!(r"{BEFORE}(?i:xox[a-z0-9{I}-]{{2,}})"),
            format!(r"{BEFORE}AKIA[0-9A-Z]{{8,}}"),
            format!(r"{BEFORE}[0-9a-fA-F]{{40,}}(?:$|[^\p{{L}}\p{{N}}_])"),
            format!(r"비밀{SPACE}*번호"),
            // `word\b\s*[:=]`: the delimiters and spaces are not word characters.
            format!(r"{BEFORE}(?i:password|passwd|ap[{I}][_-]?key|secret[_-]?key|access[_-]?token){SPACE}*[:=]"),
        ])
        .map(Self)
        .map_err(|wrong| wrong.to_string())
    }

    pub fn is_secret(&self, text: &str) -> bool {
        self.0.is_match(text)
    }
}

#[cfg(test)]
mod tests {
    use super::Patterns;

    #[test]
    fn secret_patterns_keep_python_case_and_word_boundaries() {
        let patterns = Patterns::load().expect("compile secret patterns");
        let cases = [
            ("api_key:", true),
            ("apİ_key:", true),
            ("apı_key:", true),
            ("xoxı-", true),
            ("\u{0345}xoxo-", true),
            ("ιxoxo-", false),
            ("\u{0345}password:", true),
            ("ιpassword:", false),
        ];
        let mut wrong = Vec::new();
        for (text, expected) in cases {
            let actual = patterns.is_secret(text);
            if actual != expected {
                wrong.push(format!("{text:?}: {actual}, expected {expected}"));
            }
        }
        assert_eq!(wrong, Vec::<String>::new(), "secret patterns must preserve Python Unicode case and word boundaries");
    }
}
