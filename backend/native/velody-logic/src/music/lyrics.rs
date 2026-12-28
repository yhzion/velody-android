//! The words of a song: read from what the web and the store of lyrics give, and which of several versions is right.

use super::names::{apart, called, clean_title, run_of, tokens, without_noise};
use super::search::{alike, clean_artist, consonants, pattern};
use crate::py::{
    diff::Matcher,
    num::{self, NumError},
    re::{Flags, Re, ReError},
    text,
};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::sync::LazyLock;

type Result<T, E = ReError> = std::result::Result<T, E>;
pub type Names = BTreeSet<String>;

/// So many ways to call a song are tried.
const LYRIC_NAMES: usize = 6;
/// So many other names of a song, as the web's pages give them, is the store asked under.
const OTHER_NAMES: usize = 2;
/// Fewer are a snippet, not the words of a song.
const WEB_LINES: usize = 4;
/// Of their text two versions of the same words have in common, however they break their lines; other songs below 0.1.
const AGREE: f64 = 0.7;
/// So much of its consonants a romanisation has in common with the original, measured 0.74 to 0.78; other songs up to 0.37.
const ROMANISED: f64 = 0.55;

// ---------------------------------------------------------------- one line

/// A line as it is sung: without the markup it was published in. Empty when nobody sings it: a section label, a credit.
pub fn lyric(line: &str) -> Result<String> {
    let escaped = pattern!(r"\\([\[\]()*_#.!-])", Flags::EMPTY).sub(r"\1", line)?;
    let text = linked()?.sub(r"\1", text::strip(&escaped))?;
    let text = pattern!(r"(?<!\w)[*_]{1,3}|[*_]{1,3}(?!\w)|</?(?:b|i|em|strong|br)\s*/?>", Flags::EMPTY).sub("", &text)?;
    // nor who sings it
    let text = pattern!(r"^\s*\[[^\]]{1,20}\]\s*(?=\w)", Flags::EMPTY).sub("", &text)?;
    let text = text::split(&text).join(" ");
    let bracketed = pattern!(r"^[\[【<][^\]】>]*[\]】>][:.]?$", Flags::EMPTY);
    let label = pattern!(
        r"^(?:\((?:(?:(?:pre|post)[\s-]*)?(?:verse|chorus|hook|bridge|break|drop|intro|outro|interlude|refrain|instrumental|solo|rap|part)|전주|간주|후주|후렴|벌스|코러스|브릿지|인트로|아웃트로)\b[^)]*\)|(?:(?:(?:pre|post)[\s-]*)?(?:verse|chorus|hook|bridge|break|drop|intro|outro|interlude|refrain|instrumental|solo|rap|part)|전주|간주|후주|후렴|벌스|코러스|브릿지|인트로|아웃트로)(?:\s*\d+\s*:?|\s*:)(?:\s*[x×]\s*\d+)?|(?:pre|post)[\s-]*chorus|chorus|verse|outro|interlude|refrain|instrumental|전주|간주|후주|후렴)$",
        Flags::IGNORECASE
    );
    let credit =
        pattern!(r"^(?:작사|작곡|편곡|노래|가수|lyrics?|music|composed|written|produced|arranged)\s*(?:by)?\s*[:：]", Flags::IGNORECASE);
    if !text.chars().any(|c| c == '_' || text::is_alnum(c)) {
        return Ok(String::new());
    }
    for unsung in [bracketed, label, credit] {
        if unsung.match_(&text)?.is_some() {
            return Ok(String::new());
        }
    }
    Ok(text)
}

/// A line of lyrics that somebody has explained.
fn linked() -> Result<&'static Re> {
    Ok(pattern!(r"\[([^\]]+)\]\(https?://genius\.com/\d[^)]*\)", Flags::EMPTY))
}

/// A line with a time.
fn timed_line() -> Result<&'static Re> {
    Ok(pattern!(r"^((?:\[\d{1,3}:\d{1,2}(?:[.:]\d{1,3})?\])+)\s*(.*)$", Flags::EMPTY))
}

/// A line of a song, with its time where that is known.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t_ms: Option<i128>,
    pub text: String,
}

#[derive(Debug)]
pub enum Wrong {
    Pattern(ReError),
    Number(NumError),
}
impl From<ReError> for Wrong {
    fn from(e: ReError) -> Self {
        Self::Pattern(e)
    }
}
impl From<NumError> for Wrong {
    fn from(e: NumError) -> Self {
        Self::Number(e)
    }
}

pub fn parse_lrc(lrc: &str) -> Result<Vec<Line>, Wrong> {
    let (line, tag) = (timed_line()?, pattern!(r"\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]", Flags::EMPTY));
    let mut lines = Vec::new();
    for raw in text::splitlines(lrc) {
        let Some(m) = line.match_(text::strip(&raw))? else {
            continue;
        };
        let words = lyric(m.group(2).unwrap_or_default())?;
        if words.is_empty() {
            continue;
        }
        for at in tag.finditer(m.group(1).unwrap_or_default())? {
            let part = |n| at.group(n).filter(|digits| !digits.is_empty());
            let number = |n| part(n).map_or(Ok(0.0), num::float_of);
            let digits = i32::try_from(part(3).map_or(0, text::len_chars)).unwrap_or_default();
            let seconds = number(1)? * 60.0 + number(2)? + number(3)? / 10_f64.powi(digits);
            lines.push(Line { t_ms: Some(num::round(seconds * 1000.0)?), text: words.clone() });
        }
    }
    lines.sort_by_key(|line| line.t_ms);
    Ok(lines)
}

pub fn plain_lines(words: &str) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    for raw in text::splitlines(words) {
        let raw = text::strip(&raw);
        let line = match timed_line()?.match_(raw)? {
            Some(m) => m.group(2).unwrap_or_default().to_owned(),
            None if pattern!(r"^\[[A-Za-z]{1,10}:[^\]]*\]$", Flags::EMPTY).match_(raw)?.is_some() => continue,
            None => raw.to_owned(),
        };
        let line = lyric(&line)?;
        if !line.is_empty() {
            lines.push(line);
        }
    }
    Ok(lines)
}

// ---------------------------------------------------------------- what a song is asked for by

/// (title, artist) pairs to try: the upload's own, then the title and the artist that an upload's title is made of.
pub fn candidates(title: &str, artist: &str) -> Result<Vec<(String, String)>> {
    let mut clean = clean_title(title)?;
    if clean.is_empty() {
        text::strip(title).clone_into(&mut clean);
    }
    let by = clean_artist(artist)?;
    let quoted = pattern!(r#"(.+?)\s+['‘"“](.+)['’"”]"#, Flags::EMPTY).fullmatch(&clean)?;
    let dash = clean.split_once(" - ");
    let halves = match (dash, &quoted) {
        (Some((left, right)), _) => Some((text::strip(left), text::strip(right))),
        (None, Some(m)) => m.group(1).zip(m.group(2)),
        (None, None) => None,
    };
    let mut pairs = vec![(clean.clone(), by.clone())];
    if let Some((left, right)) = halves.filter(|(left, right)| !left.is_empty() && !right.is_empty()) {
        let singers = apart(left)?;
        pairs.push((right.to_owned(), left.to_owned()));
        pairs.extend(singers.iter().map(|name| (right.to_owned(), name.clone())));
        let singer = singers.first().map_or(left, String::as_str);
        pairs.extend(apart(right)?.into_iter().map(|name| (name, singer.to_owned())));
        if quoted.is_none() {
            pairs.push((left.to_owned(), right.to_owned()));
        }
    } else {
        pairs.extend(apart(&clean)?.into_iter().map(|name| (name, by.clone())));
    }
    let mut out: Vec<(String, String)> = Vec::new();
    for pair in pairs {
        if !pair.0.is_empty() && !out.contains(&pair) {
            out.push(pair);
        }
    }
    out.truncate(LYRIC_NAMES);
    Ok(out)
}

/// How the web is asked for a song.
pub fn web_identity(title: &str, artist: &str) -> Result<(String, String)> {
    let mut pairs = candidates(title, artist)?;
    let at = pairs.iter().position(|(title, _)| !title.contains(" - ")).unwrap_or(0);
    Ok(if at < pairs.len() { pairs.swap_remove(at) } else { (text::strip(title).to_owned(), text::strip(artist).to_owned()) })
}

fn joined(parts: [&str; 3]) -> String {
    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Title, artist, then the Korean word for lyrics.
pub fn web_query(title: &str, artist: &str) -> String {
    joined([text::strip(title), text::strip(artist), "가사"])
}

/// What the web is asked, one after the other, until a page is found.
pub fn web_queries(title: &str, artist: &str) -> Vec<String> {
    let (clean, by) = (text::strip(title), text::strip(artist));
    let mut queries: Vec<String> = Vec::new();
    for query in [web_query(title, artist), joined([clean, by, "lyrics"]), joined([by, clean, ""])] {
        if !query.is_empty() && !queries.contains(&query) {
            queries.push(query);
        }
    }
    queries
}

/// Where the store has the words of exactly this song.
pub fn store_url(title: &str, artist: &str, duration_ms: f64) -> Result<String, NumError> {
    let q = text::quote_plus;
    let mut url = format!("https://lrclib.net/api/get?track_name={}&artist_name={}", q(title), q(artist));
    if duration_ms > 0.0 {
        url.push_str(&format!("&duration={}", num::round(duration_ms / 1000.0)?));
    }
    Ok(url)
}

// ---------------------------------------------------------------- the pages of the web

/// What stands between the lyrics on a web page and is none of them.
pub fn is_boilerplate(line: &str) -> Result<bool> {
    let line = text::strip(line);
    if line.is_empty()
        || ["```", "* "].iter().any(|start| line.starts_with(start))
        || ["가사", "프린트", "[전체선택]"].iter().any(|word| line.contains(word))
        || text::upper(line) == "MZ"
    {
        return Ok(true);
    }
    let bare = linked()?.sub("", line)?;
    let around = pattern!(r"sign in to view|advertisement\b|you might also like|\d+ ?embed$", Flags::IGNORECASE);
    Ok(bare.contains("http")
        || bare.contains("](")
        || pattern!(r"\s-\s*\d{1,2}:\d{2}\s*$", Flags::EMPTY).search(line)?.is_some()
        || around.match_(line)?.is_some())
}

/// The lyrics in the excerpts of web pages, page by page. A page counts only when its title or a heading on it is one of the
/// `names` of the song: a search for a song that nobody knows brings others by the same artist.
pub fn from_reference(reference: &str, names: &Names) -> Result<Vec<Vec<String>>> {
    let rows = text::splitlines(reference);
    let mut rows = rows.iter().map(|row| text::strip(row)).filter(|row| !row.is_empty()).peekable();
    let heading = pattern!(r"^(?:#+\s*)?(?:가사|lyrics)\s*:?$|^#+\s*(?:가사|lyrics)\b|^#+.*\blyrics$|\s가사$", Flags::IGNORECASE);
    let header = pattern!(r"\s-\s(?:지니|Genie|멜론|Melon|벅스|Bugs|FLO)(?:\s|$)", Flags::IGNORECASE);
    let mut found: Vec<Vec<String>> = Vec::new();
    let (mut reading, mut ours) = (false, true); // the last one found is this page's own, from its heading on
    while let Some(row) = rows.next() {
        let titled = rows.peek().is_some_and(|next| next.starts_with("http")); // here another page begins
        if !names.is_empty() && (titled || row.starts_with('#')) {
            ours = run_of(&tokens(row)?, names).is_some() || ours && !titled;
        }
        let begun = reading && found.last().is_some_and(|lines| !lines.is_empty());
        if !titled && heading.search(row)?.is_some() {
            if !begun && ours {
                found.push(Vec::new());
                reading = true;
            }
            continue;
        }
        if !reading {
            continue;
        }
        if titled || begun && (row.starts_with('#') || header.search(row)?.is_some()) {
            reading = false; // the next page, or what follows the lyrics on this one
        } else if !row.starts_with('#') && !is_boilerplate(row)? {
            let line = lyric(&pattern!(r"</?\s*MZ\s*>|\[/?\s*MZ\s*\]", Flags::IGNORECASE).sub("", row)?)?;
            // in quotes above the first line stands the title
            let title = !begun && pattern!(r#"[*_]*["“].*["”][*_]*"#, Flags::EMPTY).fullmatch(row)?.is_some();
            if !line.is_empty()
                && !title
                && let Some(lines) = found.last_mut()
            {
                lines.push(line);
            }
        }
    }
    found.retain(|lines| lines.len() >= WEB_LINES);
    Ok(found)
}

/// What else the song is called, as the titles of the web's pages write it: "체포하겠어 (You’re Under Arrest)" has it in brackets
/// right beside the song's own name. Nothing else in brackets: not a language or "lyrics", nor the singer's other name, which
/// stands right after the singer: "ILLIT (아일릿) '체포하겠어 (You’re Under Arrest)’", "Red Velvet (레드벨벳) (レッドベルベット) Psycho (사이코)".
pub fn otherwise(page: &str, names: &Names, artist: &str) -> Result<Vec<String>> {
    let singer = called(artist)?;
    let beside = pattern!(
        r"\b(?:english|japanese|korean|chinese|translation|romanized|romanisation|colou?r|coded|ver(?:sion)?|remix|instrumental|karaoke|speed|slowed)\b|번역|발음|리믹스|노래방",
        Flags::IGNORECASE
    );
    let says = |part: &str, names: &Names| -> Result<bool> { Ok(run_of(&tokens(part)?, names).is_some()) };
    let rows = text::splitlines(page);
    let rows: Vec<&str> = rows.iter().map(|row| text::strip(row)).filter(|row| !row.is_empty()).collect();
    let mut out: Vec<(String, String)> = Vec::new();
    for pair in rows.windows(2) {
        let &[title, address] = pair else {
            continue;
        };
        if !address.starts_with("http") {
            continue; // the title of a page has its address after it
        }
        let mut theirs = singer.clone();
        if let Some((end, _)) = pattern!(r"\s+[-–—]\s+", Flags::EMPTY).search(title)?.and_then(|m| m.byte_span(0))
            && let Some(band) = title.get(..end)
            && !says(band, names)?
        {
            theirs.extend(called(band)?);
        }
        let between = |from: usize, to: usize| title.get(from..to).unwrap_or_default();
        // where each pair of brackets begins and ends, what is in it, and the first of those that follow one another without a word
        let mut groups: Vec<(usize, usize, &str, usize)> = Vec::new();
        for m in pattern!(r"[(\[]([^()\[\]]+)[)\]]", Flags::EMPTY).finditer(title)? {
            if let (Some((start, end)), Some(inside)) = (m.byte_span(0), m.group(1)) {
                let first = match groups.last() {
                    Some((_, before, _, first)) if tokens(between(*before, start))?.is_empty() => *first,
                    _ => groups.len(),
                };
                groups.push((start, end, inside, first));
            }
        }
        for (k, &(start, end, inside, first)) in groups.iter().enumerate() {
            // with the brackets the song's own name may stand in
            let before = between(first.checked_sub(1).and_then(|last| groups.get(last)).map_or(0, |last| last.1), start);
            let after = between(end, k.checked_add(1).and_then(|next| groups.get(next)).map_or(title.len(), |next| next.0));
            if !says(before, names)? && !says(after, names)? {
                continue; // only right beside the song's own name
            }
            let other = without_noise(inside)?;
            let other = text::strip_of(&other, " -–—|:,.!?#'\"“”‘’");
            let words = tokens(other)?;
            if words.is_empty() || beside.search(other)?.is_some() || run_of(&words, names).is_some() || run_of(&words, &theirs).is_some() {
                continue;
            }
            let mut named = false; // brackets that hold the song's own name are its names
            for group in groups.iter().take(k.saturating_add(1)).skip(first) {
                named = named || says(group.2, names)?;
            }
            let head = tokens(between(0, groups.get(first).map_or(0, |group| group.0)))?;
            let ends = |n: &usize| {
                let tail = head.get(head.len().saturating_sub(*n)..).unwrap_or_default();
                run_of(tail, &singer).is_some_and(|run| run.end == *n)
            };
            if !named && (1..=head.len().min(4)).any(|n| ends(&n)) {
                continue; // the singer's other name: it stands right after the singer
            }
            let key = words.concat();
            if out.iter().all(|(known, _)| *known != key) {
                out.push((key, other.to_owned()));
            }
        }
    }
    out.truncate(OTHER_NAMES);
    Ok(out.into_iter().map(|(_, other)| other).collect())
}

// ---------------------------------------------------------------- who has them, and who agrees

/// The words of a song as one contributor has written them.
#[derive(Clone, Deserialize)]
pub struct Version {
    /// "LRCLIB", "the web", "the video", "its subtitles".
    pub by: String,
    /// Seconds by which their recording differs in length from this one.
    pub gap: f64,
    pub lines: Vec<Line>,
    /// Those with the same words letter by letter count as one.
    #[serde(default = "one")]
    pub copies: i64,
}
const fn one() -> i64 {
    1
}

/// The lines of a song, and what speaks for them.
#[derive(Serialize)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    pub check: Check,
}
#[derive(Serialize)]
pub struct Check {
    pub by: Vec<String>,
    /// By a second hand.
    pub confirmed: bool,
    pub script: &'static str,
    pub agreement: f64,
}

pub fn bare(line: &str) -> String {
    text::lower(line).chars().filter(|c| text::is_alnum(*c)).collect()
}

/// How much of the larger, or of whatever `whole` says, is in both. Both are sorted and have everything once.
pub fn overlap<T: Ord>(one: &[T], other: &[T], whole: fn(usize, usize) -> usize) -> f64 {
    let both = one.iter().filter(|x| other.binary_search(x).is_ok()).count();
    both as f64 / whole(one.len(), other.len()).max(1) as f64
}

fn once<T: Ord>(things: impl IntoIterator<Item = T>) -> Vec<T> {
    things.into_iter().collect::<BTreeSet<_>>().into_iter().collect()
}

/// Every run of `N` letters; a shorter text is one, filled up with nothing.
fn runs<const N: usize>(letters: &[char]) -> Vec<[char; N]> {
    if letters.len() < N {
        let mut all = ['\0'; N];
        all.iter_mut().zip(letters).for_each(|(to, from)| *to = *from);
        return vec![all];
    }
    once(letters.windows(N).filter_map(|run| run.try_into().ok()))
}

/// Letters that a romanisation does not have.
fn is_own(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}' | '\u{0400}'..='\u{04ff}' | '\u{0e00}'..='\u{0e7f}')
}

impl Version {
    fn bare(&self) -> String {
        self.lines.iter().map(|line| bare(&line.text)).collect()
    }

    fn timed(&self) -> bool {
        self.lines.first().is_some_and(|line| line.t_ms.is_some())
    }

    /// Whether a good part of the lines is in letters that a romanisation does not have.
    fn own(&self) -> bool {
        let own = self.lines.iter().filter(|line| line.text.contains(is_own)).count();
        own as f64 >= 0.3 * self.lines.len() as f64
    }

    /// Its consonants in fours, as a romanisation of it would have them. Han says nothing about its sound.
    fn sounds(&self) -> Vec<[char; 4]> {
        let own = self.own();
        let mut out = String::new();
        for line in self.lines.iter().filter(|line| !own || line.text.contains(is_own)) {
            for c in text::lower(&line.text).chars() {
                if let Some((first, last)) = consonants(c) {
                    if !first.is_empty() && out.ends_with(['s', 'j']) {
                        out.pop(); // 맛 is mat, 맛이 is masi
                        out.push('t');
                    }
                    out.extend([first, " ", last]);
                } else if let Some(kana) = text::kana(c) {
                    out.push_str(kana);
                } else if c.is_ascii_alphabetic() {
                    out.push(c);
                }
            }
        }
        let mut out = out.replace("ng", "n").replace("ch", "j");
        out.retain(|c| !text::is_space(c) && !matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'w' | 'y' | 'h'));
        let letters = alike(&out, "gdblzcq", "ktprskk");
        if letters.len() < 4 { Vec::new() } else { runs(&letters) }
    }
}

pub fn agreement(one: &Version, other: &Version) -> f64 {
    let letters = |v: &Version| runs::<5>(&v.bare().chars().collect::<Vec<_>>());
    overlap(&letters(one), &letters(other), usize::max)
}

/// Whether these Latin letters are Korean or Japanese: of the lines without English at least a quarter have such words, in 16 songs
/// of seven other languages none.
pub fn romanised(lines: &[Line]) -> Result<bool> {
    let english = pattern!(
        r"\b(?:the|and|you|your|to|i'm|my|it's|in|of|is|that|we|for|don't|can't|with|all|know|but|just|this|what|like)\b",
        Flags::EMPTY
    );
    let korean = pattern!(
        r"\b(?:neun|eun|eul|reul|geu|nae|naega|neo|neoui|neol|nan|naui|uri|modeun|hana|jigeum|eopseo|\w*(?:eo|eu|ae)\w*(?:neun|eul|reul|go|ji|seo|ge|yo|da)|\w{2,}(?:haneun|hago|eoyo|jima|neun|reul|ege|jana|eoseo|eojin|gesseo))\b",
        Flags::EMPTY
    );
    let japanese = pattern!(r"\b(?:wa|wo|ga|ni|kimi|boku|watashi|kokoro|sora|yume|\w+(?:nai|teru|tai|kara|masu|shite))\b", Flags::EMPTY);
    let mut rest = Vec::new();
    for line in lines {
        let words = text::lower(&line.text).replace('’', "'");
        if english.search(&words)?.is_none() {
            rest.push(words);
        }
    }
    if rest.len() < 4 {
        return Ok(false);
    }
    for words in [korean, japanese] {
        let mut have = 0_u32;
        for line in &rest {
            have = have.saturating_add(u32::from(words.search(line)?.is_some()));
        }
        if f64::from(have) >= 0.2 * rest.len() as f64 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the song is sung in a language with letters of its own. Where some have it in Latin letters too, that is a romanisation
/// if it sounds the same, and otherwise the few have a translation of what the many have. `None`: only a romanisation is known.
pub fn native<'a>(versions: impl IntoIterator<Item = &'a Version>) -> Result<Option<bool>> {
    let (own, latin): (Vec<_>, Vec<_>) = versions.into_iter().partition(|v| v.own());
    if own.is_empty() {
        for v in &latin {
            if !romanised(&v.lines)? {
                return Ok(Some(false));
            }
        }
        return Ok(if latin.is_empty() { Some(false) } else { None });
    }
    let sounds = |versions: &[&Version]| versions.iter().map(|v| v.sounds()).collect::<Vec<_>>();
    let (theirs, romans) = (sounds(&own), sounds(&latin));
    let same = theirs.iter().any(|a| romans.iter().any(|b| overlap(a, b, usize::min) >= ROMANISED));
    if latin.is_empty() || same {
        return Ok(Some(true));
    }
    let copies = |versions: &[&Version]| versions.iter().map(|v| v.copies).fold(0, i64::saturating_add);
    Ok(Some(copies(&own) > copies(&latin)))
}

/// Its lines, each as most of these versions have it.
pub fn majority(version: &Version, others: &[&Version]) -> Vec<Line> {
    let letters = |v: &Version| v.lines.iter().map(|line| bare(&line.text)).collect::<Vec<_>>();
    let mine = letters(version);
    // for each line what is written there, how often, and how one has spelt it
    let mut votes: Vec<Vec<(String, u32, Option<&str>)>> = mine.iter().map(|text| vec![(text.clone(), 1, None)]).collect();
    for other in others {
        let theirs = letters(other);
        for (a, b) in Matcher::new(&mine, &theirs, false).pairs() {
            let (Some(votes), Some(text), Some(line)) = (votes.get_mut(a), theirs.get(b), other.lines.get(b)) else {
                continue;
            };
            if let Some((_, count, spelt)) = votes.iter_mut().find(|(known, ..)| known == text) {
                *count = count.saturating_add(1);
                spelt.get_or_insert(&line.text);
            } else {
                votes.push((text.clone(), 1, Some(&line.text)));
            }
        }
    }
    let mut lines = version.lines.clone();
    for (line, votes) in lines.iter_mut().zip(&votes) {
        let own = votes.first().map_or(0, |(_, count, _)| *count);
        let mut most = own;
        for (_, count, spelt) in votes {
            if *count > most
                && let Some(spelt) = spelt
            {
                most = *count;
                (*spelt).clone_into(&mut line.text);
            }
        }
    }
    lines
}

/// What was found as the different words it is, the best first: confirmed by a second hand, then with times, then of the same length.
pub fn agreed(mut found: Vec<Version>) -> Result<Vec<Lyrics>> {
    struct Known {
        version: Version,
        bare: String,
        letters: Vec<[char; 5]>,
    }
    found.sort_by(|a, b| b.timed().cmp(&a.timed()).then(a.gap.partial_cmp(&b.gap).unwrap_or(Ordering::Equal)));
    let mut versions: Vec<Known> = Vec::new();
    for version in found {
        let bare = version.bare();
        match versions.iter_mut().find(|known| known.bare == bare) {
            Some(known) => known.version.copies = known.version.copies.saturating_add(version.copies),
            None => versions.push(Known { letters: runs(&bare.chars().collect::<Vec<_>>()), version, bare }),
        }
    }
    let all = || versions.iter().map(|known| &known.version);
    let store = || all().filter(|v| v.by == "LRCLIB");
    // its romanisation is not what he can read; the web or the video may have the words themselves
    let native = if store().next().is_some() { native(store())? } else { native(all())? }.unwrap_or(true);
    versions.retain(|known| known.version.own() == native);

    let agree = |a: &Known, b: &Known| overlap(&a.letters, &b.letters, usize::max);
    let friends: Vec<Vec<&Known>> = versions
        .iter()
        .enumerate()
        .map(|(i, v)| versions.iter().enumerate().filter(|(j, w)| i != *j && agree(v, w) >= AGREE).map(|(_, w)| w).collect())
        .collect();
    let mut ranked: Vec<(&Known, &Vec<&Known>)> = versions.iter().zip(&friends).collect();
    let rank = |(v, friends): &(&Known, &Vec<&Known>)| {
        let v = &v.version;
        let hands = friends.iter().map(|w| w.version.copies).fold(v.copies, i64::saturating_add);
        (friends.is_empty(), v.gap > 15.0, !v.timed(), v.gap > 3.0, std::cmp::Reverse(hands))
    };
    ranked.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a.0.version.gap.partial_cmp(&b.0.version.gap).unwrap_or(Ordering::Equal)));

    let (mut best, mut taken) = (Vec::new(), Vec::<&Known>::new());
    for (known, friends) in ranked {
        if taken.iter().any(|before| agree(known, before) >= AGREE) {
            continue;
        }
        taken.push(known);
        let mut by: Vec<(&str, u32)> = Vec::new();
        for v in std::iter::once(&known).chain(friends) {
            match by.iter_mut().find(|(name, _)| *name == v.version.by) {
                Some((_, times)) => *times = times.saturating_add(1),
                None => by.push((&v.version.by, 1)),
            }
        }
        let others: Vec<&Version> = friends.iter().map(|v| &v.version).collect();
        let lines = majority(&known.version, &others);
        let has = |letters: fn(char) -> bool| lines.iter().any(|line| line.text.contains(letters));
        let closest = friends.iter().map(|v| agree(known, v)).fold(0.0, f64::max);
        best.push(Lyrics {
            check: Check {
                by: by.into_iter().map(|(name, n)| if n > 1 { format!("{name} x{n}") } else { name.to_owned() }).collect(),
                confirmed: !friends.is_empty(),
                script: if has(|c| ('\u{ac00}'..='\u{d7a3}').contains(&c)) {
                    "Hangul"
                } else if has(|c| ('\u{3040}'..='\u{30ff}').contains(&c)) {
                    "kana"
                } else if has(|c| ('\u{3400}'..='\u{9fff}').contains(&c)) {
                    "Han"
                } else {
                    "Latin"
                },
                agreement: num::round_to(closest, 2).unwrap_or(closest),
            },
            lines,
        });
    }
    Ok(best)
}
