//! Shared title and artist vocabulary from `backend/music.py`.

use crate::py::{
    re::{Flags, Re, ReError},
    text,
};
use std::collections::BTreeSet;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

pub const SAME_LENGTH_S: f64 = 4.0;

struct Patterns {
    token: Re,
    feat_paren: Re,
    feat_bracket: Re,
    feat_tail: Re,
    bracket_noise: Re,
    official: Re,
    called: Re,
    apart_find: Re,
    apart_outer: Re,
    noise: Re,
    mn: regex::Regex,
}

static PATTERNS: LazyLock<Result<Patterns, ReError>> = LazyLock::new(|| {
    let plain = |p| Re::new(p, Flags::EMPTY);
    let insensitive = |p| Re::new(p, Flags::IGNORECASE);
    Ok(Patterns {
        token: plain(r"[^\W_]+")?,
        feat_paren: insensitive(r"\(\s*(?:feat|ft)\.?[^)]*\)")?,
        feat_bracket: insensitive(r"\[\s*(?:feat|ft)\.?[^\]]*\]")?,
        feat_tail: insensitive(r"\b(?:feat|ft)\.?\s+.*$")?,
        bracket_noise: insensitive(
            r"[\(\[][^\)\]]*(?:official|audio|video|m/v|\bmv\b|lyrics?|가사|performance|dance|practice|choreography|teaser|color coded|\blive\b|han/rom/eng|rom/eng|kor/eng)[^\)\]]*[\)\]]",
        )?,
        official: insensitive(r"\b(?:official audio|official video|official mv|music video|lyrics?|m/v|mv)\b")?,
        called: insensitive(r"[(\[]\s*with\b.*|[(\[]?\b(?:feat|ft|prod)\b\.?.*")?,
        apart_find: plain(r"[(\[]([^)\]]+)[)\]]")?,
        apart_outer: plain(r"\s*[(\[][^)\]]*[)\]]\s*")?,
        noise: insensitive(r"\b(?:official|audio|video|lyrics?|mv|m v|hd|4k|eng|rom|han|sub)\b|가사|해석|번역|자막|뮤비|발음|듣기")?,
        mn: regex::Regex::new(r"\p{Mn}").map_err(|e| ReError { pos: 0, msg: e.to_string() })?,
    })
});

fn patterns() -> Result<&'static Patterns, ReError> {
    PATTERNS.as_ref().map_err(Clone::clone)
}

pub(crate) fn findall(p: &Re, text: &str, group: usize) -> Result<Vec<String>, ReError> {
    Ok(p.finditer(text)?.into_iter().filter_map(|m| m.group(group).map(str::to_owned)).collect())
}

pub fn tokens(value: &str) -> Result<Vec<String>, ReError> {
    let p = patterns()?;
    let bare: String = value.nfkd().filter(|c| !p.mn.is_match(c.encode_utf8(&mut [0; 4]))).nfc().collect();
    let mut lower = text::lower(&bare);
    lower.retain(|c| !matches!(c, '\'' | '’' | '‘' | '`'));
    findall(&p.token, &lower, 0)
}

pub fn bare(value: &str) -> Result<String, ReError> {
    Ok(tokens(value)?.concat())
}

pub fn apart(name: &str) -> Result<Vec<String>, ReError> {
    let p = patterns()?;
    let outer = p.apart_outer.sub(" ", name)?;
    let inner = findall(&p.apart_find, name, 1)?;
    Ok(std::iter::once(outer.as_str())
        .chain(inner.iter().map(String::as_str))
        .map(text::strip)
        .filter(|part| !part.is_empty() && *part != name)
        .map(str::to_owned)
        .collect())
}

pub fn called(name: &str) -> Result<BTreeSet<String>, ReError> {
    let stripped = patterns()?.called.sub("", name)?;
    let parts = apart(&stripped)?;
    let mut out = BTreeSet::new();
    for n in std::iter::once(name).chain(parts.iter().map(String::as_str)) {
        let normalized = bare(n)?;
        if !normalized.is_empty() {
            out.insert(normalized);
        }
    }
    Ok(out)
}

pub fn clean_title(title: &str) -> Result<String, ReError> {
    let p = patterns()?;
    let mut cleaned = p.feat_paren.sub(" ", title)?;
    for pattern in [&p.feat_bracket, &p.feat_tail, &p.bracket_noise, &p.official] {
        cleaned = pattern.sub(" ", &cleaned)?;
    }
    let cleaned = cleaned.replace("가사", " ");
    let cleaned = text::split(&cleaned).join(" ");
    Ok(text::strip(text::strip_of(&cleaned, " -–—|")).to_owned())
}

pub fn without_noise(value: &str) -> Result<String, ReError> {
    patterns()?.noise.sub(" ", value)
}
