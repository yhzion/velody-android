//! Pure reckoning of `backend/speech.py`: what was said by him, and whether
//! he may want her to speak to people.

use crate::phrases::Patterns as PhrasePatterns;
use crate::py::{
    diff,
    re::{Flags, Re, ReError},
    text, value,
};
use serde::Deserialize;
use serde_json::Value;
use std::borrow::Cow;
use std::sync::LazyLock;

const SKILL: &str = include_str!("../../../skills/korean_wit.md");
const COMMON: [&str; 8] = ["ai", "it", "ok", "pc", "mbti", "pt", "mz", "tv"];

fn re(pattern: &str) -> Result<Re, String> {
    Re::new(pattern, Flags::EMPTY).map_err(|e| e.to_string())
}

/// The patterns of the speech rules, compiled once by the door.
pub struct Patterns {
    his: Re,
    people: Re,
    speak: Re,
    write: Re,
    seam: Re,
    greets: Re,
    foreign: Re,
    titled: Re,
}

impl Patterns {
    pub fn load() -> Result<Self, String> {
        Ok(Self {
            his: re(r"모임|자리|행사|잔치|파티|축하|기념|인사|시작|사람|여러분|분들")?,
            people: re(r"직원|친구|여러분|손님|학생|팀원|우리\s*팀|애들|아이들|사람들|신랑|신부|하객|분들|다들|가족|회의|앞에서|앞인데")?,
            speak: re(r"인사|소개|한\s*마디|한\s*말씀|축하|응원|덕담|격려|힘\s*(?:이|나)|분위기")?,
            write: re(r"초안|원고|메시지|문자|메일|편지|카드|써\s*[줘주]|적어|보내|보낼|전해|찾아|틀어|뭐라고|무슨\s*말")?,
            seam: re(
                r"찾아\s*보|찾아봤|조사|검색|알아\s*보니|알아봤|자료를 보|자료에 따르|자료에서|기사를|기사에|뉴스에|들었는데|라면서요|다면서요|보스",
            )?,
            greets: re(r"안녕하세요|안녕하십니까|(?:저는|제 이름은|제가)\s*벨로디|처음 뵙")?,
            foreign: re(r"[A-Za-z][A-Za-z0-9&.-]+")?,
            titled: re(
                r"[가-힣A-Za-z0-9]+(?:대학교|대학|장관|표창|대상|훈장|그룹|전자|은행|연구원|연구소|재단|공사|협회|위원회|사령부|디펜스|에어로스페이스)",
            )?,
        })
    }
}

/// `re.sub(r"[^0-9a-z가-힣]", "", text.lower())`
pub fn plain(text: &str) -> String {
    text::lower(text).chars().filter(|c| c.is_ascii_digit() || c.is_ascii_lowercase() || ('\u{ac00}'..='\u{d7a3}').contains(c)).collect()
}

fn his(patterns: &Patterns, word: &str, whole: &str) -> Result<bool, ReError> {
    // what he has described in other words
    if patterns.his.match_(word)?.is_some() {
        return Ok(true);
    }
    let letters: Vec<char> = word.chars().collect();
    let (Some(first), Some(last)) = (letters.first(), letters.last()) else {
        return Ok(false);
    };
    let begins: String = letters.iter().take(2).collect();
    // "오신" of "오셨는데"
    if whole.contains(&begins) || "신은는한던할".contains(*last) && whole.contains(*first) {
        return Ok(true);
    }
    if letters.len() <= 2 {
        return Ok(false);
    }
    let whole: Vec<char> = whole.chars().collect();
    let near = |part: &[char]| diff::Matcher::new(&letters, part, true).ratio() >= 0.7;
    Ok(if whole.len() < letters.len() { near(&whole) } else { whole.windows(letters.len()).any(near) })
}

/// Whether every word of `text` comes from `words`.
pub fn said_by_him(patterns: &Patterns, text: &str, words: &str) -> Result<bool, ReError> {
    let whole = plain(words);
    for piece in text::split(text) {
        let word = plain(piece);
        if !word.is_empty() && !his(patterns, &word, &whole)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether he may want her to speak to people.
pub fn likely(patterns: &Patterns, words: &str) -> Result<bool, ReError> {
    Ok(patterns.people.search(words)?.is_some() && patterns.speak.search(words)?.is_some() && patterns.write.search(words)?.is_none())
}

/// What a model reads of the skill: without what was checked, and without the numbers of its sources.
pub fn skill() -> &'static str {
    static READ: LazyLock<String> = LazyLock::new(|| {
        let marks = regex::Regex::new(r" \[[0-9,]+\]$").ok();
        let skill = SKILL.split_once("\n## Checked").map_or(SKILL, |(head, _)| head);
        let without = |line| marks.as_ref().map_or(Cow::Borrowed(line), |marks| marks.replace(line, ""));
        skill.split('\n').map(without).collect::<Vec<_>>().join("\n")
    });
    &READ
}

/// The lines of one section of the skill.
pub fn part(title: &str) -> Vec<String> {
    let mut lines = skill().split('\n').skip_while(|line| line.strip_prefix("## ") != Some(title));
    lines.next();
    lines
        .take_while(|line| !line.starts_with("## "))
        .map(|line| text::strip(line).to_owned())
        .filter(|line| !line.is_empty())
        .map(|line| line.strip_prefix("- ").map(str::to_owned).unwrap_or(line))
        .collect()
}

/// A sentence that a model has written for people.
#[derive(Deserialize)]
pub struct Line {
    #[serde(default)]
    pub say: Option<String>,
    /// What it rests on, word for word, and the number of the source it stands in.
    #[serde(default)]
    pub quote: Option<String>,
    #[serde(default)]
    pub n: Value,
}
/// Something that was read about them.
#[derive(Deserialize)]
pub struct Source {
    pub title: String,
    pub text: String,
}
impl Source {
    fn whole(&self) -> String {
        format!("{} {}", self.title, self.text)
    }
}

/// Why a sentence must not be said, as far as a program can tell; `None` when nothing speaks against it. `known`: what he has said
/// himself.
pub fn faults(
    patterns: &Patterns,
    phrases: &PhrasePatterns,
    line: &Line,
    sources: &[Source],
    known: &str,
    year: i16,
) -> Result<Option<String>, ReError> {
    let said = |words: &str| Ok(Some(words.to_owned()));
    let say = line.say.as_deref().unwrap_or_default();
    if text::strip(say).is_empty() {
        return said("empty");
    }
    if let Some(found) = patterns.seam.search(say)? {
        return Ok(Some(format!("tells where it comes from: {}", found.group(0).unwrap_or_default())));
    }
    if patterns.greets.search(say)?.is_some() {
        return said("greets again");
    }
    let known = format!("{known} {year} {}", year.saturating_add(1));
    let mut rests_on = known.clone();
    let quote = plain(line.quote.as_deref().unwrap_or_default());
    if !quote.is_empty() {
        let at = value::int(&line.n).and_then(|n| usize::try_from(n.checked_sub(1)?).ok());
        let source = at.and_then(|at| sources.get(at)).map(Source::whole);
        let Some(source) = source.filter(|source| text::len_chars(&quote) >= 2 && plain(source).contains(&quote)) else {
            return said("its quote does not stand in its source");
        };
        rests_on.push(' ');
        rests_on.push_str(&source);
    }
    if phrases.misquotes(say, &rests_on, false) {
        return said("a number that was not found");
    }
    let whole = sources.iter().map(Source::whole).chain([known]).map(|text| plain(&text)).collect::<String>();
    let foreign = patterns
        .foreign
        .finditer(say)?
        .into_iter()
        .filter(|m| m.group(0).is_some_and(|name| !COMMON.contains(&text::lower(name).as_str())));
    for found in foreign.chain(patterns.titled.finditer(say)?) {
        let name = found.group(0).unwrap_or_default();
        if !whole.contains(&plain(name)) {
            return Ok(Some(format!("a name that was not found: {name}")));
        }
    }
    Ok(None)
}
