//! How titles and artists are written, and whether an upload is a song.

use crate::py::{
    re::{Flags, Re, ReError},
    text,
};
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

pub const SAME_LENGTH_S: f64 = 4.0;
/// The American shop: it finds a singer by the Korean name, too, and the Korean one tells nothing.
pub const SHOP: &str = "https://itunes.apple.com/";

/// The name of an album without what the shop adds to it: " - EP", " - Single", " - the 2nd album".
pub fn without_edition(name: &str) -> Result<String, ReError> {
    static EDITION: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"\s+-\s+(?:EP|Single|the\b.*\balbum)$", Flags::IGNORECASE));
    EDITION.as_ref().map_err(Clone::clone)?.sub("", name)
}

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
    together: Re,
    parted: Re,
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
        together: insensitive(r"\s*(?:,|&|\bx\b|\bfeat\b\.?|\bft\b\.?)\s*")?,
        parted: plain(r"\s+[-–—|:]\s+|[|ㅣ]")?,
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

/// Where one of the names stands as whole words, however they are spaced.
pub fn run_of(tokens: &[String], names: &BTreeSet<String>) -> Option<Range<usize>> {
    for (from, _) in tokens.iter().enumerate() {
        let mut name = String::new();
        for (at, word) in tokens.iter().enumerate().skip(from) {
            name.push_str(word);
            if names.contains(&name) {
                return Some(from..at.saturating_add(1));
            }
        }
    }
    None
}

/// The scripts that letters are of: LATIN, HANGUL, CJK.
pub fn scripts(value: &str) -> BTreeSet<&'static str> {
    value.chars().filter_map(text::script).collect()
}

/// Whether this video is that song: `None` when its own title names another; else how sure the artist is: 2 named there,
/// 1 written in another script there (아이유 for IU), 0 somebody else.
pub fn fits(name: &str, channel_name: &str, title: &str, artist: &str) -> Result<Option<u8>, ReError> {
    let p = patterns()?;
    let channel = BTreeSet::from([bare(channel_name)?]);
    let mut singers = called(artist)?;
    for one in p.together.split(artist)?.into_iter().flatten() {
        singers.extend(called(&one)?);
    }
    let wanted = called(title)?;
    let mut parts = Vec::new();
    for part in p.parted.split(&without_noise(&clean_title(name)?)?)?.into_iter().flatten() {
        let tokens = tokens(&part)?;
        if !tokens.is_empty() {
            parts.push((called(&part)?, part, tokens));
        }
    }
    let mut band: Vec<&str> = parts
        .iter()
        .filter(|(names, ..)| !names.is_disjoint(&singers) || !names.is_disjoint(&channel))
        .map(|(_, part, _)| part.as_str())
        .collect();
    if let ([(names, first, _), (_, second, _), ..], true) = (parts.as_slice(), band.is_empty()) {
        // "band - song" is how it is mostly written; the other way round the song stands there alone
        band.push(if names.is_disjoint(&wanted) { first } else { second });
    }
    let mut songs: Vec<_> = parts.iter().filter(|(_, part, _)| !band.contains(&part.as_str())).collect();
    if songs.is_empty() {
        songs = parts.iter().collect();
    }
    let (mut named, mut rest) = (false, None);
    for (_, _, tokens) in songs {
        let mut tokens = tokens.clone();
        // "IU 좋은 날": the band stands before the song
        for (names, his) in [(&singers, true), (&channel, false)] {
            if let Some(at) = run_of(&tokens, names)
                && at.len() < tokens.len()
                && names.is_disjoint(&wanted)
            {
                named |= his;
                drop(tokens.drain(at));
            }
        }
        if let Some(at) = run_of(&tokens, &wanted) {
            drop(tokens.drain(at));
            rest = Some(if band.is_empty() { tokens.join(" ") } else { band.join(" ") });
            break;
        }
    }
    let Some(rest) = rest else {
        return Ok(None);
    };
    let there = |name: &String| channel.iter().any(|c| name == c || text::len_chars(name) > 2 && c.contains(name.as_str()));
    if singers.is_empty() || named || run_of(&tokens(&rest)?, &singers).is_some() || singers.iter().any(there) {
        return Ok(Some(2));
    }
    let (others, his) = (scripts(if rest.is_empty() { channel_name } else { &rest }), scripts(artist));
    Ok(Some(u8::from(!others.is_subset(&his) && (band.is_empty() || others.is_disjoint(&his)))))
}
