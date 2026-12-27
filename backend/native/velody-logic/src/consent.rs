//! The patterns of `backend/consent.py`, matched with `crate::py::re`.

use crate::py::{diff, re::Flags, re::Re, re::ReError, text};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

const VOWELS: &str = "ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ";

/// Why there is no answer. A caller must not take it for a no, and never for a yes.
#[derive(Clone, Debug)]
pub enum Wrong {
    Pattern(ReError),
    /// The source of the patterns does not hold what is read from it.
    Source,
    /// A place outside the text, or of no letter.
    Place,
    Value,
    /// A question of this kind has no such answer.
    Kind,
    /// A question that is told of, where one that waits is needed.
    Heard,
}

impl From<ReError> for Wrong {
    fn from(wrong: ReError) -> Self {
        Self::Pattern(wrong)
    }
}

pub type Result<T, E = Wrong> = std::result::Result<T, E>;

macro_rules! regex {
    ($pattern:expr) => {{
        static RE: LazyLock<Result<Re>> = LazyLock::new(|| Re::new($pattern, Flags::EMPTY).map_err(Wrong::from));
        RE.as_ref().map_err(Wrong::clone)?
    }};
}

fn find_words(pattern: &Re, text: &str) -> Result<Vec<String>> {
    Ok(pattern.finditer(text)?.iter().filter_map(|m| m.group(0).map(str::to_owned)).collect())
}

fn hit(pattern: &Re, s: &str) -> Result<bool> {
    Ok(pattern.search(s)?.is_some())
}

fn full(pattern: &Re, s: &str) -> Result<bool> {
    Ok(pattern.fullmatch(s)?.is_some())
}

fn sub(pattern: &Re, repl: &str, s: &str) -> Result<String> {
    Ok(pattern.sub(repl, s)?)
}

fn py_char(s: &str, index: i64) -> Result<char> {
    let at = if index < 0 { i64::try_from(text::len_chars(s)).unwrap_or(i64::MAX).saturating_add(index) } else { index };
    s.chars().nth(usize::try_from(at).map_err(|_before| Wrong::Place)?).ok_or(Wrong::Place)
}

pub struct Patterns {
    pub(crate) phrases: crate::phrases::Patterns,
}

impl Patterns {
    pub fn load() -> std::result::Result<Self, String> {
        Ok(Self { phrases: crate::phrases::Patterns::load()? })
    }
}

fn word_words(s: &str) -> Result<Vec<String>> {
    find_words(regex!(r"[0-9a-z]+|[가-힣]+"), s)
}

pub fn _syllable(char: char) -> (i64, i64, i64) {
    let code = (char as i64).saturating_sub(0xAC00);
    (code.div_euclid(588), code.rem_euclid(588).div_euclid(28), code.rem_euclid(28))
}

pub fn infinitive(stem: &str) -> Result<String> {
    if stem.ends_with('하') {
        return Ok(format!("{}해", text::slice_chars(stem, None, Some(-1))));
    }
    let last = stem.chars().last().ok_or(Wrong::Place)?;
    let (lead, vowel, last_final) = _syllable(last);
    let name = py_char(VOWELS, vowel)?;
    if last_final != 0 {
        return Ok(format!("{}{}", stem, if "ㅏㅑㅗ".contains(name) { "아" } else { "어" }));
    }
    let into: char = match name {
        'ㅣ' => 'ㅕ',
        'ㅜ' => 'ㅝ',
        'ㅗ' => 'ㅘ',
        'ㅡ' => {
            if text::len_chars(stem) > 1 && "ㅏㅗ".contains(py_char(VOWELS, _syllable(py_char(stem, -2)?).1)?) {
                'ㅏ'
            } else {
                'ㅓ'
            }
        }
        other => other,
    };
    let index = VOWELS.chars().position(|c| c == into).ok_or(Wrong::Value)?;
    let code =
        0xAC00i64.saturating_add(lead.saturating_mul(588)).saturating_add(i64::try_from(index).unwrap_or(i64::MAX).saturating_mul(28));
    let mut out = text::slice_chars(stem, None, Some(-1));
    out.push(u32::try_from(code).ok().and_then(char::from_u32).ok_or(Wrong::Value)?);
    Ok(out)
}

pub fn _finished(done: &str) -> BTreeSet<String> {
    let mut forms: BTreeSet<String> =
        ["", "요", "줘", "줘요", "주세요", "주십시오", "라", "도돼", "도돼요"].iter().map(|end| format!("{done}{end}")).collect();
    if done.ends_with('해') {
        let noun = text::slice_chars(done, None, Some(-1));
        for end in [
            "하자",
            "할게",
            "할게요",
            "하세요",
            "하십시오",
            "합시다",
            "하면돼",
            "하면돼요",
            "하라고해",
            "하라고해줘",
            "하라고전해",
            "하라고전해줘",
            "부탁해",
            "부탁해요",
            "부탁드려요",
        ] {
            forms.insert(format!("{noun}{end}"));
        }
    }
    forms
}

pub const SPOKEN: &[(&str, &str)] = &[("벨로디", "velody"), ("벨로", "velo"), ("렉스", "rex")];

fn spoken(word: &str) -> &str {
    SPOKEN.iter().find(|(key, _)| *key == word).map_or(word, |(_, value)| value)
}

pub fn named(name: &[String], tabs: &[String]) -> Result<bool> {
    if name.is_empty() {
        return Ok(false);
    }
    let words: Vec<&str> = name.iter().map(|word| spoken(word)).collect();
    let original = name.join("");
    let combined = words.join("");
    let mut having = 0usize;
    for tab in tabs {
        let label = word_words(&text::lower(tab.split_once(" / ").map_or(tab, |(head, _)| head)))?.join("");
        if label == original || label == combined {
            return Ok(true);
        }
        let title = word_words(&text::lower(tab))?;
        if words.iter().all(|word| title.iter().any(|part| part == word)) {
            having = having.saturating_add(1);
        }
    }
    Ok(having == 1
        && words
            .iter()
            .any(|word| !["작업", "세션", "탭", "창", "개발", "확인", "적용", "정리", "문제", "이동", "진행", "shell"].contains(word)))
}

pub fn _acts(words: &[String], stems: &[String], tells: bool) -> Result<BTreeMap<usize, &'static str>> {
    acts(words, stems.iter().map(String::as_str), tells)
}

fn acts<'a>(words: &[String], stems: impl Iterator<Item = &'a str> + Clone, tells: bool) -> Result<BTreeMap<usize, &'static str>> {
    let mut found = BTreeMap::new();
    if words.is_empty() {
        return Ok(found);
    }
    for stem in stems {
        let done = infinitive(stem)?;
        let last = _syllable(py_char(stem, -1)?).2;
        let closed = if last == 0 || last == 8 { stem.to_owned() } else { format!("{stem}으") };
        let on = [format!("{stem}고"), format!("{done}서")];
        let last = if tells {
            vec![format!("{closed}라고"), format!("{closed}라구"), format!("{done}달라고")]
        } else {
            ["", "줘", "주세요", "줘요", "요", "라"].map(|end| format!("{done}{end}")).to_vec()
        };
        for (n, word) in words.iter().enumerate() {
            if on.contains(word) {
                found.insert(n, "on");
            } else if last.contains(word) {
                found.insert(n, "last");
            }
        }
    }
    Ok(found)
}

pub fn _glued(words: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in words {
        if out.last().is_some() && ["줘", "줘요", "주세요", "주라고", "달라고"].contains(&word.as_str()) {
            if let Some(last) = out.last_mut() {
                last.push_str(word);
            }
        } else {
            out.push(word.clone());
        }
    }
    out
}

const SOURCE: &str = include_str!("../../../consent.py");
const PLAIN: &str = r#"0-9A-Za-z가-힣\s.,?!'\"‘’“”()~%:·…+\-"#;

fn vocabulary(name: &str) -> Result<Vec<&'static str>> {
    let declaration = format!("\n{name} = ");
    let rest = SOURCE.split_once(&declaration).ok_or(Wrong::Source)?.1;
    let closing = if rest.starts_with('(') { ')' } else { '}' };
    let body = rest.split_once(closing).ok_or(Wrong::Source)?.0;
    Ok(body.split('"').skip(1).step_by(2).collect())
}

macro_rules! vocab {
    ($name:literal) => {{
        static WORDS: LazyLock<Result<Vec<&'static str>>> = LazyLock::new(|| vocabulary($name));
        WORDS.as_ref().map_err(Wrong::clone)?
    }};
}

fn particle(word: &str) -> Result<String> {
    sub(regex!(r"(?:을|를|이|가|은|는|의|에|에서|에는|에도|으로|로|까지|부터|와|과|랑)$"), "", word)
}

fn quote_tail(word: &str) -> Result<bool> {
    hit(regex!(r"(?:라고|라구)$"), word)
}

fn tells_tail(word: &str) -> Result<bool> {
    full(regex!(r"(?:해|해줘|해주세요|전해|전해줘|전해주세요|말해줘|말해|시켜|시켜줘)요?"), word)
}

fn run_prefix(word: &str) -> Result<bool> {
    for stem in vocab!("_RUNS") {
        if word.starts_with(stem) || word.starts_with(&infinitive(stem)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Known {
    pub tab: String,
    pub says: BTreeSet<String>,
}

pub fn known(clause: &str, kind: &str, tabs: &[String], anywhere: bool) -> Result<Option<Known>> {
    if clause.contains('?') {
        return Ok(None);
    }
    let lowered = text::lower(clause);
    let replaced = sub(regex!(r"((?:라고|라구)(?:\s.*)?\s)(전?)하고\s*$"), r"\1\2해", &lowered)?;
    let mut words = _glued(&word_words(&replaced)?);
    words.retain(|word| !["에", "을", "를", "의", "에서"].contains(&word.as_str()));
    let leads = vocab!("_LEADS");
    let skip = words.iter().take_while(|word| leads.contains(&word.as_str())).count();
    words.drain(..skip);
    let mut tab = String::new();
    if kind == "order" {
        let mut at_tab = None;
        for (at, word) in words.iter().enumerate() {
            if full(regex!(r"[가-힣0-9a-z]*(?:탭|세션)(?:에|에게|한테|에다|에다가|에서|은|도|에는|에도)?"), word)? {
                at_tab = Some((at, word));
                break;
            }
        }
        if let Some((at, word)) = at_tab {
            let inside = sub(regex!(r"(?:탭|세션)[가-힣]*$"), "", word)?;
            let mut begin = 0;
            for (n, before) in words.iter().take(at).enumerate().rev() {
                if hit(regex!(r"(?:라고|자고)$"), before)? {
                    begin = n.saturating_add(1);
                    break;
                }
            }
            let mut name = words.get(begin..at).ok_or(Wrong::Place)?.to_vec();
            if !inside.is_empty() {
                name.push(inside);
            }
            if !anywhere && !named(&name, tabs)? {
                return Ok(None);
            }
            tab = name.concat();
            words.drain(begin..=at);
        } else if !anywhere {
            return Ok(None);
        }
    }
    let mut tail = words.iter().rev();
    let tells = match (tail.next(), tail.next()) {
        (Some(last), Some(prev)) => quote_tail(prev)? && tells_tail(last)?,
        _ => false,
    };
    if tells {
        words.pop();
    }
    let (first, second) = match kind {
        "order" => (vocab!("_LOOKS"), vocab!("_RUNS")),
        "build" => (vocab!("_BUILDS"), vocab!("_REMOVES")),
        _ => return Err(Wrong::Kind),
    };
    let acts = acts(&words, first.iter().chain(second).copied(), tells)?;
    let last = words.len().saturating_sub(1);
    if acts.get(&last) != Some(&"last") {
        return Ok(None);
    }
    let how = vocab!("_HOW");
    let run_of = vocab!("_RUN_OF");
    let mut says = BTreeSet::new();
    let mut build_object = false;
    let mut seen_run_of = false;
    for (n, word) in words.iter().enumerate() {
        if let Some(&act) = acts.get(&n) {
            if kind == "order"
                && run_prefix(word)?
                && !(seen_run_of
                    && n.checked_sub(1)
                        .and_then(|prev| words.get(prev))
                        .is_some_and(|prev| run_of.contains(&prev.as_str()) || how.contains(&prev.as_str())))
            {
                return Ok(None);
            }
            if n < last && act == "last" {
                return Ok(None);
            }
            says.insert(head(word));
        } else {
            let bare = particle(word)?;
            if !(text::isdigit_all(word) || how.contains(&word.as_str()) || full(regex!(r"\d+"), &bare)?) {
                if kind == "build" {
                    let app = vocab!("_OF_THE_APP");
                    if !app.contains(&word.as_str()) && !app.contains(&bare.as_str()) {
                        return Ok(None);
                    }
                } else {
                    let follows = acts.range(n.saturating_add(1)..).next().and_then(|(&m, _)| words.get(m)).map_or("", String::as_str);
                    if run_prefix(follows)? {
                        if !run_of.contains(&bare.as_str()) && !["단위", "통합", "전체", "하던", "거", "일"].contains(&bare.as_str())
                        {
                            return Ok(None);
                        }
                    } else {
                        let about = vocab!("_ABOUT_WORK");
                        if !(about.contains(&word.as_str())
                            || about.contains(&bare.as_str())
                            || (text::len_chars(word) <= 8
                                && full(regex!(r"[가-힣0-9a-z]+(?:을|를|의|에서|까지|부터)|[가-힣]+[는은]지|[가-힣]*인지"), word)?))
                        {
                            return Ok(None);
                        }
                    }
                }
            }
            build_object |= !how.contains(&word.as_str()) && !["그", "이"].contains(&word.as_str());
            if !["좀", "이제", "빨리", "얼른"].contains(&word.as_str()) {
                says.insert(if bare.is_empty() { word.clone() } else { bare });
            }
        }
        seen_run_of |= run_of.contains(&word.as_str());
    }
    Ok((kind != "build" || build_object).then_some(Known { tab, says }))
}

fn head(word: &str) -> String {
    text::slice_chars(word, None, Some(2))
}

pub fn known_chart(words: &str) -> Result<bool> {
    let found = _glued(&word_words(&sub(regex!(r"조사한\s*(?:뒤|다음)에|그\s*(?=곡|노래)"), "", &text::lower(words))?)?);
    let Some((last, before)) = found.split_last() else { return Ok(false) };
    if !full(regex!(r"(?:틀어|들려)(?:줘|줘요|주세요)?"), last)? || words.contains('?') {
        return Ok(false);
    }
    let chart = vocab!("_OF_CHARTS");
    let how = vocab!("_HOW");
    for word in before {
        if !(text::isdigit_all(word)
            || how.contains(&word.as_str())
            || chart.contains(&word.as_str())
            || chart.contains(&particle(word)?.as_str()))
        {
            return Ok(false);
        }
    }
    Ok(true)
}

const SEARCHES: &str = r"(?:조사|검색|조회(?!\s?수)|알아[보봐내볼]|찾아)";

fn search_tail(s: &str) -> Result<Option<usize>> {
    let pattern = regex!(&format!(
        r"(?:(?:^|\s)(?:깊이|자세히|꼼꼼히|한번|한\s번|좀|더))*(?:^|\s)(?:{SEARCHES}|알려)[가-힣]*(?:\s(?:(?:{SEARCHES}|알려)|봐|보고|정리|요약)[가-힣]*)*(?:\s(?:줘|줄래|주세요|달라고))?[\s.!]*$"
    ));
    Ok(pattern.search(s)?.and_then(|m| m.byte_span(0)).map(|(start, _)| start))
}

pub fn searched(words: &str, order: &str) -> Result<String> {
    let Some(start) = search_tail(order)? else { return Ok(String::new()) };
    if !hit(regex!(&format!(r"(?:{SEARCHES}|알려)")), words)? || hit(regex!(r"지\s?(?:마|말)|말고|필요\s?없"), words)? {
        return Ok(String::new());
    }
    let thing = text::strip_of(order.get(..start).ok_or(Wrong::Place)?, " ,.");
    Ok(if !thing.is_empty() && only_a_thing(thing)? { thing.to_owned() } else { String::new() })
}

fn first_pattern() -> String {
    let final_n: String = (0xAC04..0xD7A4).step_by(28).filter_map(char::from_u32).collect();
    format!(r"(?![년간분])[{final_n}]\s?(?:뒤|다음|후)에?(?=\s|$)|(?<![년일달주칠간분])\s(?:뒤|후)에?(?=\s|$)|[가-힣]{{2}}후(?=\s|$)")
}

pub fn looks_up(words: &str, order: &str) -> Result<bool> {
    for said in [words, order] {
        let said = text::rstrip_of(said, " .!?");
        let Some(start) = search_tail(said)? else { return Ok(false) };
        let before = said.get(..start).ok_or(Wrong::Place)?;
        if hit(
            regex!(
                r"(?:탭|세션)(?:에게|한테|에다|에(?![가-힣])(?!\s*(?:대해|관해)))|(?:라|다|자|냐)고\s*(?:좀\s*)?(?:해|하|전|말해|시켜|부탁)"
            ),
            said,
        )? || hit(regex!(&first_pattern()), before)?
            || !only_a_thing(text::strip_of(&sub(regex!(r"에\s?(?:대|관)해서?(?=\s|$)"), "", before)?, " ,."))?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn plain(order: &str) -> Result<bool> {
    full(regex!(&format!("[{PLAIN}]*")), order)
}

pub fn only_a_thing(order: &str) -> Result<bool> {
    if !plain(order)? {
        return Ok(false);
    }
    let words = _glued(&word_words(&text::lower(order))?);
    if !acts(&words, vocab!("_RUNS").iter().chain(vocab!("_BUILDS")).chain(vocab!("_REMOVES")).copied(), false)?.is_empty() {
        return Ok(false);
    }
    for word in words {
        if hit(regex!(r"(?:고|(?<!대해)(?<!관해)(?<!에)서|줘|해|[려켜춰쳐겨져워꺼])$"), &word)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn harmless(kind: &str, order: &str) -> Result<bool> {
    if !plain(order)? {
        return Ok(false);
    }
    if kind == "chart" {
        return known_chart(order);
    }
    if kind == "build" {
        let words = _glued(&word_words(&text::lower(order))?);
        let acts = acts(&words, vocab!("_BUILDS").iter().copied(), false)?;
        if acts.get(&words.len().saturating_sub(1)) == Some(&"last") {
            let mut independent = false;
            for (n, word) in words.iter().enumerate() {
                if !acts.contains_key(&n)
                    && hit(
                        regex!(
                            r"(?:고|(?<!대해)(?<!관해)서|면|며|[하리우]자|라|다|줘|해|돼|게|던|든지|려고|려워|[려켜춰쳐겨져워꺼아어여])$"
                        ),
                        word,
                    )?
                {
                    independent = true;
                    break;
                }
            }
            if !independent {
                return Ok(true);
            }
        }
    }
    Ok(known(order, kind, &[], true)?.is_some())
}

pub fn button_only(kind: &str, order: &str) -> Result<bool> {
    Ok(matches!(kind, "change" | "update") || matches!(kind, "order" | "build") && !harmless(kind, order)?)
}

impl Patterns {
    pub fn asks(&self, words: &str) -> Result<bool> {
        Ok(self.phrases.asks(words) || hit(regex!(r"(?:까|까요|나요|되나|될지|려나)[.!,\s]*$"), words)?)
    }

    pub fn wonders(&self, words: &str) -> Result<bool> {
        Ok(self.asks(words)?
            || hit(
                regex!(
                    r"(?:까|까요|나요|[해까]\s*말아|[않하되있없었았했겠좋은던시가오보주렸졌]나|도\s*[돼되]|안\s*[돼되]|면\s*안\s*[돼되]|될지|될는지|려나|은지|을지|ㄹ지|할지)(?:요)?[.!?,\s]*$|[까나]\s*(?:말까|하는데|싶|봐)"
                ),
                words,
            )?)
    }

    pub fn held_back(&self, words: &str) -> Result<bool> {
        let put_off = regex!(r"\s*(?:나중에|다음에|이따가?)\s+([가-힣]+)").match_(words)?;
        if put_off.and_then(|m| m.group(1)).and_then(|w| w.chars().last()).is_some_and(|c| _syllable(c).2 != 8) {
            return Ok(true);
        }
        if text::rstrip_of(words, " .,!? ").ends_with("말고") || self.phrases.takes_back(words, 0) {
            return Ok(true);
        }
        for part in std::iter::once(words).chain(self.parts(words)?.iter().map(String::as_str)) {
            if self.wonders(part)?
                || hit(
                    regex!(
                        r"(?:지\s?마(?:라|세요|요)?|필요\s?없(?:어요?|는데|겠다)|[줘래]\s*말고|수\s?있(?:어|나|니|어요|나요)|모르겠(?:어요?|네|다)|취소\s?해(?:\s?줘|\s?주세요)?)[\s.,!?]*$"
                    ),
                    part,
                )?
                || self.refuses(part)?
                || hit(regex!(r"(?:^|\s)(?:내일|이따가?|나중에|다음에)(?:\s*(?:다시|할게|하자|할래|해|해\s?줘))?요?[\s.,!?]*$"), part)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn _all_of_it(&self, words: &str) -> Result<Vec<String>> {
        let polite = vocab!("_POLITE");
        let now = vocab!("_AT_ONCE");
        Ok(_glued(&word_words(&text::lower(&self.phrases.without_call(words)))?)
            .into_iter()
            .filter(|word| !polite.contains(&word.as_str()) && !now.contains(&word.as_str()))
            .collect())
    }

    pub fn agrees(&self, words: &str, part: bool) -> Result<bool> {
        let mut words = words;
        if part && let Some((start, _)) = regex!(r"[\s,.]+(?:그리고|또)\s").search(words)?.and_then(|m| m.byte_span(0)) {
            words = words.get(..start).ok_or(Wrong::Place)?;
        }
        if text::rstrip(words).ends_with('?') || text::rstrip_of(words, " .!…").ends_with(" 좀") {
            return Ok(false);
        }
        let rest = self._all_of_it(words)?;
        if rest.is_empty() {
            return Ok(matches!(self.phrases.normalize(words).as_str(), "알겠어" | "알겠습니다"));
        }
        let yes = vocab!("_YES");
        let thus = vocab!("_THUS");
        let remaining: Vec<_> = rest
            .iter()
            .skip_while(|word| yes.contains(&word.as_str()))
            .filter(|word| !thus.contains(&word.as_str()))
            .map(String::as_str)
            .collect();
        Ok(matches!(remaining.as_slice(), [] | ["해"]) || do_forms()?.contains(&remaining.concat()))
    }

    pub fn refuses(&self, words: &str) -> Result<bool> {
        let rest = self._all_of_it(words)?;
        let nos = vocab!("_NOS");
        Ok(!rest.is_empty() && rest != ["해"] && rest.iter().all(|word| nos.contains(&word.as_str())))
    }

    pub fn approves_aloud(&self, words: &str) -> Result<bool> {
        let said = text::normalize("NFC", words).map_err(|_form| Wrong::Value)?;
        Ok(self.phrases.called(&said)
            && !text::rstrip(&said).ends_with('?')
            && vocab!("_APPROVES").contains(&self.phrases.normalize(&self.phrases.without_call(&said)).as_str()))
    }

    pub fn quotes_approval(&self, text: &str) -> bool {
        self.phrases.normalize(text).contains(&self.phrases.normalize("벨로디, 승인"))
    }
}

pub fn several(words: &str) -> Result<bool> {
    let said = text::split(words);
    let mut count = 0usize;
    for (n, word) in said.iter().enumerate() {
        let word = text::strip_of(word, ".,!?");
        if full(regex!(r"[가-힣]*(?:줘요?|주세요|줄래요?)"), word)?
            || n.saturating_add(1) == said.len()
                && full(regex!(r"[가-힣]*(?:지워|비워|없애|꺼|켜|돌려|보내|열어|닫아|옮겨|바꿔|해|해라|해봐)"), word)?
        {
            count = count.saturating_add(1);
        }
    }
    Ok(count > 1)
}

fn do_forms() -> Result<&'static BTreeSet<String>> {
    static FORMS: LazyLock<Result<BTreeSet<String>>> = LazyLock::new(|| {
        let (_, definition) = SOURCE.split_once("\n_DO = ").ok_or(Wrong::Source)?;
        let (stems, extras) = definition.split_once("} | {").ok_or(Wrong::Source)?;
        let mut forms = BTreeSet::new();
        for stem in stems.split('"').skip(1).step_by(2) {
            forms.extend(_finished(&infinitive(stem)?));
        }
        forms.extend(extras.split_once('}').ok_or(Wrong::Source)?.0.split('"').skip(1).step_by(2).map(str::to_owned));
        Ok(forms)
    });
    FORMS.as_ref().map_err(Wrong::clone)
}

pub fn _telling(s: &str) -> Result<Vec<String>> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for word in word_words(&text::lower(s))? {
        if !full(
            regex!(
                r"(?:[그이저](?:거|것|걸|게|건|렇게|대로)?[는은도를만]?|아까|방금|거기|다른|거|것|걸|게|대로|응|네|어|음|아|자|좀|더|꼭|그럼|그래|그리고|근데|그런데|대신|이제|지금|바로|벨로디야?|보스|해|하고|하면|하자|할래|해봐|해라|해줘요?|해주세요|줘요?|줄래|주세요|달라고?|봐줘?)"
            ),
            &word,
        )? && seen.insert(word.clone())
        {
            out.push(word);
        }
    }
    Ok(out)
}

impl Patterns {
    pub fn parts(&self, words: &str) -> Result<Vec<String>> {
        let said = self.phrases.without_call(words);
        let pieces = regex!(r"(?:^|[\s,.?!]+)(?:아\s+|그리고\s+)?(?:그리고|또|그\s*다음에?|그러고\s*나서|그리고\s*나서|그런\s*다음에?|참|아\s*맞다|아\s*참|그럼|그러면|근데|그런데)[\s,]+").split(&said)?;
        let mut out = Vec::new();
        for piece in pieces.iter().flatten() {
            let mut part = String::new();
            for word in text::split(piece) {
                if !part.is_empty() {
                    part.push(' ');
                }
                part.push_str(word);
                if hit(regex!(r"[,.?!…]$|(?<![라다자냐])고$|(?:면서|한\s*다음에|한\s*뒤에)$"), word)?
                    || self.phrases.asks(&part)
                        && hit(regex!(r"(?:야|까|까요|니|나요|(?<![는은을할한인까])지|죠|어때요?|돼요?|예요|에요)[?.!,]*$"), word)?
                {
                    if !_telling(&part)?.is_empty() {
                        out.push(std::mem::take(&mut part));
                    } else {
                        part.clear();
                    }
                }
            }
            if !_telling(&part)?.is_empty() {
                out.push(part);
            }
        }
        Ok(out)
    }
}

pub fn forbids(words: &str, deed: &str) -> Result<bool> {
    const AFTER: &str = r"(?:줘요?|주세요|줄래요?)[\s.,!?]+(?:아니\S*\s+)?(?:그냥\s?)?(?:됐어요?|그만(?:해|둬)?|(?:놔|냅)?둬요?|취소(?:해|야|할게)?(?:\s?줘)?|하지\s?(?:마(?:라|세요|요)?|말아\S*))";
    let re = match deed {
        "add" => regex!(&format!(
            r"(?:(?<!잊)(?<!버리)(?<!까먹)(?<!놓치)(?<!빼먹)(?<!거르)(?<!늦)(?<!까)지\s?(?:마(?:라|세요|요)?|말아(?:라|요|\s?줘|\s?주세요)?|말고)|지\s?않아도\s?[돼되]\S*|안\s?(?:해\s?)?(?:줘도|해도)\s?[돼되]\S*|필요\s?없(?:어요?|는데|다)|{AFTER})[\s.,!?]*$"
        )),
        "cancel" => regex!(&format!(
            r"(?:(?:(?:취소|삭제)(?:는|를)?\s?(?:하|시키)|지우|없애|빼)지\s?(?:마(?:라|세요|요)?|말아\S*|말고)|(?:취소|삭제)\s?(?:안\s?해요?|말고)|{AFTER})[\s.,!?]*$"
        )),
        "move" => regex!(&format!(r"(?:(?:바꾸|옮기|미루|당기|변경하|하)지\s?(?:마(?:라|세요|요)?|말아\S*|말고)|{AFTER})[\s.,!?]*$")),
        _ => return Err(Wrong::Kind),
    };
    hit(re, words)
}

pub fn points(s: &str) -> Result<bool> {
    hit(
        regex!(
            r"(?<![가-힣])(?:[그이저](?:거|것|걸|게|건|렇게|대로)|그\s|그때|아까|방금|거기|똑같이|마찬가지로|다른\s*거|이\s*(?:명령|설치|방법|글|페이지|내용|지시|링크|주소|안내|문서))|(?:는|은|한|온|킨|힌|준|던)\s*대로|[라다]는\s*[거것]|^\s*(?:끝나면|다\s*되면)"
        ),
        s,
    )
}

fn doing(word: &str) -> Result<bool> {
    full(regex!(r"(?:진행|실행|시작|처리|설치|적용|부탁|계속|기억|시켜|시키|돌려|돌리|전해|전하|말해|말하|알려|틀어).*"), word)
}

pub fn names_something(s: &str) -> Result<bool> {
    for word in _telling(s)? {
        if !doing(&word)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn verb(word: &str) -> Result<bool> {
    full(regex!(r"[가-힣]*(?:[아어워여해려쳐져켜꺼내개줘봐]|라|라고|자|자고|게|게요|고|지|지마|말고|마|줄래|주세요)"), word)
}

pub fn names_object(order: &str) -> Result<bool> {
    let tables = [vocab!("_SCRAP"), vocab!("_HOW"), vocab!("_YES"), vocab!("_THUS"), vocab!("_POLITE"), vocab!("_NOS")];
    let forms = do_forms()?;
    for word in _telling(order)? {
        if !tables.iter().any(|table| table.contains(&word.as_str())) && !forms.contains(&word) && !verb(&word)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn names_all(sentence: &str, thing: &str) -> Result<bool> {
    let told = _telling(thing)?;
    if told.is_empty() {
        return Ok(false);
    }
    let sentence = _telling(sentence)?;
    for word in told {
        if !_sounds_like(&word, &sentence)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn says_all(order: &str) -> Result<bool> {
    if names_object(order)? {
        for word in word_words(order)? {
            if verb(&word)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub fn strange(order: &str, words: &str) -> Result<bool> {
    let allowed: BTreeSet<char> = words.chars().collect();
    Ok(sub(regex!(&format!("[{PLAIN}]")), "", order)?.chars().any(|c| !allowed.contains(&c)))
}

fn sound(word: &str) -> Result<std::borrow::Cow<'_, str>> {
    if word >= "가" { Ok(text::normalize("NFD", &head(word)).map_err(|_form| Wrong::Value)?.into()) } else { Ok(word.into()) }
}

pub fn _sounds_like(word: &str, words: &[String]) -> Result<bool> {
    let word = sound(word)?;
    for other in words {
        if diff::ratio(&word, &sound(other)?, true) >= 0.65 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn bids(words: &str) -> Result<bool> {
    hit(regex!(r"(?!.*말아)(?:(?:라|다|자)고\s*(?:좀\s*)?(?:해|전해|말해|시켜|부탁)|줬으면)[가-힣\s]*[.!\s]*$"), words)
}

impl Patterns {
    pub fn requests_in(&self, words: &str) -> Result<usize> {
        let found = self.parts(words)?;
        for part in &found {
            if self.phrases.needs_checking(text::rstrip_of(part, " ,.!")) || self.asks(part)? || bids(part)? {
                return Ok(found.len());
            }
        }
        Ok(found.len().min(1))
    }
}

pub fn _leaves_clear(beside: &str) -> Result<bool> {
    let said = text::strip_of(beside, " ,.!");
    Ok(full(
        regex!(
            r"(?:지금|오늘|내일|서울|바깥|밖에?|\s)*(?:몇\s*시|며칠|무슨\s*요일|날씨|기온|비\s*[와오])(?:는|가)?\s*(?:어때|어떠니|야|지|니|예요|이야|이지|나)?(?:요)?\??"
        ),
        said,
    )? || full(
        regex!(
            r"(?:(?:음악|노래|소리|화면|날씨|시간|불)[가-힣]*\s*(?:좀\s*|다\s*)?(?:끄|꺼\s*주|틀|틀어\s*주|치우|치워\s*주|알려\s*주|비우)고|(?:그거\s*|이거\s*)?(?:기억하고|기억해\s*주고))$|(?:음악|노래|소리|화면|날씨|시간)[가-힣]*\s*(?:좀\s*)?(?:꺼|틀어|치워|알려|비워)(?:\s*(?:줘|주세요))?$|(?:그거\s*|이거\s*)?기억해(?:\s*줘)?$"
        ),
        said,
    )?)
}

pub fn about_tabs(s: &str) -> bool {
    s.contains('탭') || s.contains("세션")
}

const ENDS: &str = " .,!?…~";

pub fn _pieces(s: &str) -> Vec<String> {
    let lowered = text::lower(s);
    let words: Vec<_> = text::split(text::strip_of(&lowered, ENDS)).into_iter().map(str::to_owned).collect();
    _glued(&words).into_iter().filter(|word| !matches!(word.as_str(), "좀" | "이제")).collect()
}

pub fn _names(order: &str, tab: &str, others: &[String]) -> Result<Option<(usize, usize)>> {
    let words = _pieces(order);
    let tabs = [tab.to_owned()];
    let other_words = others.iter().map(|other| word_words(&text::lower(other))).collect::<Result<Vec<_>>>()?;
    for (at, word) in words.iter().enumerate() {
        let found = regex!(r"([0-9a-z가-힣]*?)(?:탭|세션)(?:에|에게|한테|에다|에다가|에서|을|를|은|는|도|이|가|에는|에도|으로)?")
            .fullmatch(text::strip_of(word, ENDS))?;
        let Some(inside) = found.and_then(|m| m.group(1)) else { continue };
        for begin in at.saturating_sub(4)..=at {
            let mut name = Vec::new();
            for piece in words.get(begin..at).ok_or(Wrong::Place)?.iter().map(String::as_str).chain([inside]) {
                name.extend(word_words(piece)?);
            }
            if named(&name, &tabs)?
                && !named(&name, others)?
                && !other_words.iter().any(|other| name.iter().all(|word| other.contains(word)))
            {
                return Ok(Some((begin, at.saturating_add(1))));
            }
        }
    }
    Ok(None)
}

pub fn names_tab(order: &str, tab: &str, others: &[String]) -> Result<bool> {
    Ok(_names(order, tab, others)?.is_some())
}

impl Patterns {
    pub fn handed_on(&self, order: &str, tab: &str, others: &[String]) -> Result<Vec<String>> {
        let mut rest = if tab.is_empty() {
            let found = regex!(r"(?:.*\s)?(?:새|새로운|새로)\s*(?:탭|세션)(?:을|를|에|에서)?(?:\s*하나)?(?:\s*(?:만들|열)[가-힣]*)?\s")
                .match_(order)?;
            let Some((_, end)) = found.and_then(|m| m.byte_span(0)) else { return Ok(Vec::new()) };
            _pieces(order.get(end..).ok_or(Wrong::Place)?)
        } else if let Some((begin, end)) = _names(order, tab, others)? {
            let words = _pieces(order);
            let ahead = words.get(..begin).ok_or(Wrong::Place)?;
            let skip = usize::from(ahead.first().is_some_and(|first| {
                self.phrases.without_call(first).is_empty() && (ahead.len() == 1 || first.ends_with(|c| ENDS.contains(c)))
            }));
            ahead.iter().skip(skip).chain(words.iter().skip(end)).cloned().collect()
        } else {
            return Ok(Vec::new());
        };
        let leads = vocab!("_LEADS");
        let skip = rest.iter().take_while(|word| leads.contains(&text::strip_of(word, ENDS))).count();
        rest.drain(..skip);
        let mut tail = rest.iter().rev();
        if let (Some(last), Some(prev)) = (tail.next(), tail.next())
            && hit(regex!(r"[라자다][고구]$"), prev)?
            && tells_tail(last)?
        {
            rest.pop();
        }
        let Some((last, before)) = rest.split_last() else { return Ok(Vec::new()) };
        let last = text::strip_of(last, ENDS);
        let ways = if let Some(stem) = last.strip_suffix("달라고") {
            vec![format!("{stem}줘"), last.to_owned()]
        } else if hit(regex!(r"[자다]고$"), last)? {
            vec![text::slice_chars(last, None, Some(-1)), last.to_owned()]
        } else if hit(regex!(r"라[고구]$"), last)? && text::len_chars(last) > 2 && !last.contains('말') {
            let stem = text::slice_chars(last, None, Some(-2));
            let root = stem.strip_suffix('으').filter(|root| !root.is_empty()).unwrap_or(&stem);
            let done = infinitive(root)?;
            [format!("{done} 줘"), last.to_owned()].into_iter().chain(_finished(&done)).collect()
        } else {
            vec![last.to_owned()]
        };
        Ok(ways.iter().map(|way| before.iter().map(String::as_str).chain([way.as_str()]).collect::<Vec<_>>().join(" ")).collect())
    }

    pub fn same_words(&self, order: &str, body: &str, tab: &str, others: &[String]) -> Result<bool> {
        if !full(regex!(r"[0-9A-Za-z가-힣 .,!]+"), body)? {
            return Ok(false);
        }
        let body = _pieces(body);
        Ok(self.handed_on(order, tab, others)?.iter().any(|way| _pieces(way) == body))
    }
}

pub fn closes(order: &str) -> Result<bool> {
    Ok(hit(regex!(r"닫아|닫고|종료해"), order)? && !hit(regex!(r"말|않|안\s"), order)?)
}

const TURNS_READ: usize = 8;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Line {
    Text(String),
    Heard { heard: String },
}

pub type Turn = (String, Line);

impl Line {
    fn text(&self) -> Result<&str> {
        match self {
            Self::Text(line) => Ok(line),
            Self::Heard { .. } => Err(Wrong::Heard),
        }
    }

    fn heard(&self) -> &str {
        match self {
            Self::Text(line) => line,
            Self::Heard { heard } => heard,
        }
    }
}

fn heads(line: &str) -> Result<BTreeSet<String>> {
    Ok(_telling(line)?.iter().map(|word| head(word)).collect())
}

fn sounds_count(told: &[String], line: &str) -> Result<usize> {
    let words = _telling(line)?;
    let mut score = 0usize;
    for word in told {
        score = score.saturating_add(usize::from(_sounds_like(word, &words)?));
    }
    Ok(score)
}

impl Patterns {
    pub fn own_search(&self, words: &str, order: &str, turns: &[Turn], hers: bool) -> Result<String> {
        let thing = searched(words, order)?;
        if thing.is_empty() {
            return Ok(String::new());
        }
        let own = self.own_words(words, order)?;
        let own = if own.is_empty() { words } else { &own };
        let about: BTreeSet<_> = heads(&thing)?.difference(&heads(words)?).cloned().collect();
        let mut before = Vec::new();
        let mut best = (1, "");
        for (who, line) in turns.iter().rev().take(TURNS_READ) {
            if who != "user" {
                continue;
            }
            let line = line.text()?;
            if !names_object(line)? {
                continue;
            }
            before.push(line);
            if hit(regex!(SEARCHES), line)? {
                let share = about.intersection(&heads(line)?).count();
                if share > best.0 {
                    best = (share, line);
                }
            }
        }
        if best.0 > 1 {
            return Ok(format!("{}. {own}", text::rstrip_of(best.1, " .,!?")));
        }
        if names_object(own)? {
            return Ok(own.to_owned());
        }
        if !hers {
            return Ok(String::new());
        }
        let mut heard = Vec::new();
        for (who, line) in turns.iter().skip(turns.len().saturating_sub(2)) {
            if who != "user" {
                let sentences = self.phrases.sentences(line.heard());
                heard.push(sentences.iter().skip(sentences.len().saturating_sub(2)).map(String::as_str).collect::<Vec<_>>().join(" "));
            }
        }
        for line in before.into_iter().chain(heard.iter().map(String::as_str)) {
            if names_object(line)?
                && !line.contains('\'')
                && (self.asks(line)? || hit(regex!(SEARCHES), line)? || about.intersection(&heads(line)?).count() > 1)
            {
                return Ok(format!("{}. {own}", text::rstrip_of(line, " .,!?")));
            }
        }
        Ok(String::new())
    }

    pub fn own_words(&self, words: &str, order: &str) -> Result<String> {
        let found = self.parts(words)?;
        let told = heads(order)?;
        let mut meant = None;
        for (n, part) in found.iter().enumerate() {
            if !told.is_disjoint(&heads(part)?) {
                meant = Some((meant.map_or(n, |(first, _)| first), n));
            }
        }
        if meant.is_none() {
            let told = _telling(order)?;
            let mut best = 0;
            for (n, part) in found.iter().enumerate() {
                let score = sounds_count(&told, part)?;
                if score > best {
                    best = score;
                    meant = Some((n, n));
                }
            }
        }
        let Some((first, last)) = meant else { return Ok(String::new()) };
        let clause = found.get(first..=last).ok_or(Wrong::Place)?.join(" ");
        let clause = text::rstrip_of(&clause, " ,");
        if names_object(clause)? { self._mended(clause, order) } else { Ok(String::new()) }
    }

    pub fn _mended(&self, his: &str, order: &str) -> Result<String> {
        let ours = text::split(his);
        let theirs = text::split(text::rstrip_of(order, " .!"));
        if ours.len() != theirs.len() {
            return Ok(his.to_owned());
        }
        for (a, b) in ours.iter().zip(&theirs) {
            if a != b
                && (text::len_chars(a) != text::len_chars(b)
                    || !full(regex!("[가-힣]+"), &format!("{a}{b}"))?
                    || diff::ratio(
                        &text::normalize("NFD", a).map_err(|_form| Wrong::Value)?,
                        &text::normalize("NFD", b).map_err(|_form| Wrong::Value)?,
                        true,
                    ) < 0.65)
            {
                return Ok(his.to_owned());
            }
        }
        Ok(if self.phrases.misquotes(order, his, true) { his.to_owned() } else { theirs.join(" ") })
    }

    pub fn clause_of(&self, words: &str, order: &str) -> Result<String> {
        let told = _telling(order)?;
        let mut best = None;
        for part in self.parts(words)? {
            let score = sounds_count(&told, &part)?;
            if best.as_ref().is_none_or(|(before, _)| score > *before) {
                best = Some((score, part));
            }
        }
        Ok(best.map_or_else(|| words.to_owned(), |(_, part)| part))
    }
}

fn same_sounds(one: &[String], other: &[String]) -> Result<bool> {
    for (a, b) in [(one, other), (other, one)] {
        for word in a {
            if !_sounds_like(word, b)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub fn same_search(one: &str, other: &str) -> Result<bool> {
    fn named_in(order: &str) -> Result<Vec<String>> {
        let mut names = Vec::new();
        for word in _telling(order)? {
            if !full(regex!(&format!(r"{SEARCHES}.*|알려.*|정리.*|요약.*|깊이|자세히|꼼꼼히")), &word)? {
                names.push(word);
            }
        }
        Ok(names)
    }
    let (one, other) = (named_in(one)?, named_in(other)?);
    Ok(!one.is_empty() && !other.is_empty() && same_sounds(&one, &other)?)
}

pub fn _same(mine: &Known, other: &Known) -> Result<bool> {
    if spoken(&mine.tab) != spoken(&other.tab) {
        return Ok(false);
    }
    let words = |known: &Known| known.says.iter().filter(|word| word.as_str() != "벨로디").cloned().collect::<Vec<_>>();
    same_sounds(&words(mine), &words(other))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Verdict {
    pub does: String,
    pub order: String,
}

fn verdict(does: &str, order: &str) -> Verdict {
    Verdict { does: does.to_owned(), order: order.to_owned() }
}

impl Patterns {
    #[allow(clippy::too_many_arguments, reason = "matches Python's keyword arguments")]
    pub fn weigh(&self, words: &str, order: &str, kind: &str, turns: &[Turn], read: &str, part: bool, tabs: &[String]) -> Result<Verdict> {
        let mut history = vec![words];
        for (who, line) in turns {
            if who == "user" {
                history.push(line.text()?);
            }
        }
        let order = if strange(order, &history.join(" "))? { words } else { order };
        let found = self.parts(words)?;
        let mut clause = self.clause_of(words, order)?;
        if kind == "memory" {
            return self._remembered(words, &clause, order, turns, read, part);
        }
        if self.wonders(&clause)? && !bids(text::rstrip_of(&clause, " ,.!"))? {
            return Ok(verdict("refuse", ""));
        }
        if !words.is_empty() && self.asks(words)? {
            let mut commanded = false;
            for phrase in &found {
                if bids(text::rstrip_of(phrase, " ,.!"))? || self.phrases.requests(phrase) {
                    commanded = true;
                    break;
                }
            }
            if !commanded {
                return Ok(verdict("refuse", ""));
            }
        }
        let without = self.phrases.without_call(words);
        let mut mine = None;
        for (n, said) in std::iter::once((None, without.as_str())).chain(found.iter().enumerate().map(|(n, p)| (Some(n), p.as_str()))) {
            let said = text::rstrip_of(said, " ,.!");
            if let Some(his) = known(said, kind, tabs, false)? {
                let mut clear = true;
                if let Some(n) = n {
                    for (m, beside) in found.iter().enumerate() {
                        if m != n && !_leaves_clear(beside)? {
                            clear = false;
                            break;
                        }
                    }
                }
                if clear {
                    mine = Some(his);
                    clause = said.to_owned();
                    break;
                }
            }
        }
        if let Some(mine) = mine
            && let Some(other) = known(order, kind, tabs, false)?
        {
            if _same(&mine, &other)?
                && !self.phrases.misquotes(order, &clause, true)
                && !self.phrases.misquotes(&clause, order, true)
                && (turns.is_empty() || !points(&clause)?)
            {
                return Ok(verdict("run", &clause));
            }
            if mine.tab == other.tab {
                return Ok(verdict("ask", &clause));
            }
        }
        if kind == "order" && about_tabs(&clause) && says_all(&clause)? && found.len() == 1 && self.phrases.misquotes(order, &clause, true)
        {
            return Ok(verdict("ask", &clause));
        }
        Ok(verdict("ask", order))
    }

    pub fn _remembered(&self, words: &str, clause: &str, order: &str, turns: &[Turn], read: &str, part: bool) -> Result<Verdict> {
        if self.asks(clause)? && !self.phrases.requests(clause) {
            return Ok(verdict(if points(clause)? { "ask" } else { "refuse" }, order));
        }
        let said = _telling(clause)?;
        let mut added = Vec::new();
        let told = _telling(order)?;
        for word in &told {
            if !_sounds_like(word, &said)? {
                added.push(word);
            }
        }
        let last = turns.iter().rev().find(|(who, _)| who == "assistant");
        let asked_before = match last {
            Some((_, line)) => text::rstrip(line.text()?).ends_with('?'),
            None => false,
        };
        let mut talk = heads(read)?;
        for (_, line) in turns.iter().rev().take(TURNS_READ) {
            talk.extend(heads(line.text()?)?);
        }
        if !names_object(clause)?
            || !added.is_empty() && asked_before
            || !turns.is_empty() && points(clause)? && (!added.is_empty() || points(order)?)
        {
            return Ok(verdict("ask", order));
        }
        for word in added {
            if doing(word)? && talk.contains(&head(word)) {
                return Ok(verdict("ask", order));
            }
        }
        let mut own = !strange(order, words)?;
        if own {
            for word in _telling(&sub(regex!(r"\d[\d,]*[가-힣]{0,3}"), " ", order)?)? {
                let mut has = false;
                for other in &said {
                    if text::len_chars(&word) <= text::len_chars(other).saturating_add(2)
                        && _sounds_like(&word, std::slice::from_ref(other))?
                    {
                        has = true;
                        break;
                    }
                }
                if !has {
                    own = false;
                    break;
                }
            }
        }
        let mut exact = own && !self.phrases.misquotes(order, words, true);
        if part {
            return Ok(verdict("run", if exact { order } else { clause }));
        }
        if exact {
            for word in _telling(words)? {
                if !_sounds_like(&word, &told)? {
                    exact = false;
                    break;
                }
            }
        }
        Ok(verdict("run", if exact { order } else { words }))
    }
}
