//! The passage and the hymn that are announced in a service, from `backend/scripture.py`. The words of a passage come from a file and never
//! from a model; who reads the file gives them.

use crate::py::{
    num,
    raised::{Raised, Result, re},
    re::{Flags, Re, ReError},
    text,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// The version the words come from: the card names it.
pub const FROM: &str = "개역한글";
/// Verses on one card.
const MOST: usize = 12;
/// So many hymns are in the 새찬송가.
const HYMNS: i64 = 645;
/// "유다서 3절"
const ONE_CHAPTER: [i64; 5] = [31, 57, 63, 64, 65];

const BOOKS: [&str; 66] = [
    "창세기 창",
    "출애굽기 출",
    "레위기 레",
    "민수기 민",
    "신명기 신",
    "여호수아 수",
    "사사기 삿",
    "룻기 룻",
    "사무엘상 삼상",
    "사무엘하 삼하",
    "열왕기상 왕상",
    "열왕기하 왕하",
    "역대상 대상 역대기상",
    "역대하 대하 역대기하",
    "에스라 스",
    "느헤미야 느",
    "에스더 에",
    "욥기 욥",
    "시편 시",
    "잠언 잠",
    "전도서 전",
    "아가 아가서",
    "이사야 사 이사야서",
    "예레미야 렘 예레미야서",
    "예레미야애가 애 애가",
    "에스겔 겔 에스겔서",
    "다니엘 단 다니엘서",
    "호세아 호 호세아서",
    "요엘 욜 요엘서",
    "아모스 암 아모스서",
    "오바댜 옵 오바댜서",
    "요나 욘 요나서",
    "미가 미 미가서",
    "나훔 나 나훔서",
    "하박국 합 하박국서",
    "스바냐 습 스바냐서",
    "학개 학 학개서",
    "스가랴 슥 스가랴서",
    "말라기 말 말라기서",
    "마태복음 마",
    "마가복음 막",
    "누가복음 눅",
    "요한복음 요",
    "사도행전 행",
    "로마서 롬",
    "고린도전서 고전",
    "고린도후서 고후",
    "갈라디아서 갈",
    "에베소서 엡",
    "빌립보서 빌",
    "골로새서 골",
    "데살로니가전서 살전",
    "데살로니가후서 살후",
    "디모데전서 딤전",
    "디모데후서 딤후",
    "디도서 딛",
    "빌레몬서 몬",
    "히브리서 히",
    "야고보서 약",
    "베드로전서 벧전",
    "베드로후서 벧후",
    "요한일서 요일 요한1서",
    "요한이서 요이 요한2서",
    "요한삼서 요삼 요한3서",
    "유다서 유",
    "요한계시록 계 계시록",
];

fn book_of(name: &str) -> Option<i64> {
    BOOKS.iter().zip(1_i64..).find(|(names, _)| names.split(' ').any(|one| one == name)).map(|(_, n)| n)
}

/// "이십삼" is 23, "백오" 105, "사공오" 405.
pub fn number(spoken: &str) -> Result<i64> {
    let digit = |c| {
        let found = "영일이삼사오육칠팔구".chars().zip(0_i64..).find(|(one, _)| *one == c).map(|(_, n)| n);
        found.or(match c {
            '공' => Some(0),
            '륙' => Some(6),
            _ => None,
        })
    };
    let huge = || Raised::Python("OverflowError");
    if text::isdigit_all(spoken) || !spoken.contains(['십', '백']) {
        let whole = if text::isdigit_all(spoken) {
            spoken.to_owned()
        } else {
            spoken.chars().map(|c| digit(c).map(|n| n.to_string()).ok_or(Raised::Python("KeyError"))).collect::<Result<String>>()?
        };
        let found = num::int_of(&whole).map_err(|wrong| match wrong {
            num::NumError::Value => Raised::Python("ValueError"),
            num::NumError::Overflow => huge(),
        })?;
        return i64::try_from(found).map_err(|_too_large| huge());
    }
    let (mut total, mut held) = (0_i64, 0_i64);
    for c in spoken.chars() {
        if matches!(c, '십' | '백') {
            let times = if c == '십' { 10 } else { 100 };
            total = total.checked_add(Some(held).filter(|held| *held != 0).unwrap_or(1).saturating_mul(times)).ok_or_else(huge)?;
            held = 0;
        } else {
            held = digit(c).ok_or(Raised::Python("KeyError"))?;
        }
    }
    total.checked_add(held).ok_or_else(huge)
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Passage {
    pub book: i64,
    pub chapter: i64,
    #[serde(default = "one")]
    pub first: i64,
    /// None: to the end of the chapter.
    #[serde(default)]
    pub last: Option<i64>,
}

fn one() -> i64 {
    1
}

impl Passage {
    pub fn name(&self) -> Result<String> {
        let names = num::cyclic(&BOOKS, self.book.saturating_sub(1)).filter(|_| (-65..=66).contains(&self.book));
        let book = names.and_then(|names| names.split(' ').next()).ok_or(Raised::Python("IndexError"))?;
        let chapter = format!("{book} {}{}", self.chapter, if self.book == 19 { '편' } else { '장' });
        let first = self.first;
        Ok(match self.last {
            None if first == 1 => chapter,
            Some(last) if last == first => format!("{chapter} {first}절"),
            Some(last) if last != 0 => format!("{chapter} {first}-{last}절"),
            _ => format!("{chapter} {first}절부터"),
        })
    }
}

/// "43:3" -> its verses. Empty when the file is not there: then no passage is shown, and nothing is made up.
pub type Bible = BTreeMap<String, Vec<String>>;

/// Only whole names are heard: "사 장" or "아가 이 절" is anything but Isaiah. The recogniser writes them with or without spaces:
/// "고린도 전서", "요한 계시록".
fn place() -> Result<&'static Re> {
    static PLACE: LazyLock<Result<Re, ReError>> = LazyLock::new(|| {
        let short = Re::new(r"[가-힣][상하전후일이삼]", Flags::EMPTY)?;
        let between = Re::new(r"(?<=[가-힣])(?=[가-힣])", Flags::EMPTY)?;
        let mut names = Vec::new();
        for name in BOOKS.iter().flat_map(|names| names.split(' ')) {
            if text::len_chars(name) > 1 && short.fullmatch(name)?.is_none() && !names.contains(&name) {
                names.push(name);
            }
        }
        names.sort_by_key(|name| std::cmp::Reverse(text::len_chars(name)));
        let books = names.iter().map(|name| between.sub(r"\\s?", name)).collect::<Result<Vec<_>, _>>()?.join("|");
        let number = r"(?:\d{1,3}|[일이삼사오육륙칠팔구십백]+)";
        let to = r"(?:부터|에서|[-~–])";
        Re::new(
            &format!(
                r"(?P<book>{books})(?:서)?(?:\s*(?:말씀|의|은|는))?\s*(?:제\s*)?(?:(?P<chapter>{number})\s*[장편](?:\s*(?:말씀|의))?\s*,?)?(?:\s*(?P<first>{number})\s*절?\s*(?:{to}|에서부터)\s*(?:(?P<till>{number})\s*장\s*)?(?P<last>{number})\s*절|\s*(?P<one>{number})\s*절(?:\s*(?P<on>이하|부터))?)?"
            ),
            Flags::EMPTY,
        )
    });
    Ok(PLACE.as_ref().map_err(Clone::clone)?)
}

fn verses_in(bible: &Bible, passage: &Passage) -> usize {
    bible.get(&format!("{}:{}", passage.book, passage.chapter)).map_or(0, Vec::len)
}

/// Ask for the text only when a chapter or a verse in a single-chapter book was named.
pub fn passages<'a>(said: &str, bible: impl Fn() -> &'a Bible) -> Result<Vec<Passage>> {
    let mut found: Vec<Passage> = Vec::new();
    for m in place()?.finditer(said)? {
        let [name, chapter, first, till, last, single, on] = [1, 2, 3, 4, 5, 6, 7].map(|group| m.group(group));
        let name: String = name.unwrap_or_default().chars().filter(|c| !text::is_space(*c)).collect();
        let Some(book) = book_of(&name) else { continue };
        if chapter.is_none() && !(ONE_CHAPTER.contains(&book) && (single.is_some() || first.is_some())) {
            continue;
        }
        let chapter = chapter.map_or(Ok(1), number)?;
        let from = first.or(single).map_or(Ok(1), number)?;
        let to = match last {
            Some(last) if till.is_none() => Some(number(last)?),
            _ => (single.is_some() && on.is_none()).then_some(from),
        };
        let mut passage = Passage { book, chapter, first: from, last: to };
        let verses = i64::try_from(verses_in(bible(), &passage)).unwrap_or(i64::MAX);
        if !(1..=verses).contains(&from) || to.is_some_and(|to| to < from) {
            continue;
        }
        passage.last = to.map(|to| to.min(verses));
        if !found.contains(&passage) {
            found.push(passage);
        }
    }
    Ok(found)
}

/// Its verses, each with its number; at most `MOST`.
pub fn verses<'a>(passage: &Passage, bible: &'a Bible) -> Vec<(i64, &'a str)> {
    let all = bible.get(&format!("{}:{}", passage.book, passage.chapter)).map_or(&[][..], Vec::as_slice);
    let last = passage.last.filter(|last| *last != 0).unwrap_or(i64::MAX).min(i64::try_from(all.len()).unwrap_or(i64::MAX));
    let skipped = usize::try_from(passage.first.saturating_sub(1)).unwrap_or_default();
    (passage.first..=last).zip(all.iter().skip(skipped)).map(|(n, verse)| (n, verse.as_str())).take(MOST).collect()
}

/// The number of the hymn that is announced in `said`. In `worship` "310장 부르시겠습니다" is one as well.
pub fn hymn(said: &str, worship: bool) -> Result<Option<i64>> {
    let announced = re!(r"(?:(?:새\s?)?찬송가?|찬양)\s*(?:은|는|을|를)?\s*(?:제\s*)?(?P<n>\d{1,3}|[일이삼사오육륙칠팔구십백]+)\s*장");
    let bare = re!(r"(?P<n>\d{1,3}|[일이삼사오육륙칠팔구십백]+)\s*장\s*(?:을|를)?\s*(?:함께\s*|다\s*같이\s*)?(?:찬송|찬양|부르)");
    let mut found = announced.finditer(said)?;
    if worship {
        found.extend(bare.finditer(said)?);
    }
    for m in found {
        let n = number(m.group(1).unwrap_or_default())?;
        if (1..=HYMNS).contains(&n) {
            return Ok(Some(n));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::{Bible, Passage, passages, verses};

    #[test]
    fn a_meeting_does_not_cache_an_absent_bible() {
        let loaded = std::cell::OnceCell::new();
        let before = passages("재료 비용은 2000원이고 요한복음 이야기는 나중에", || loaded.get_or_init(Bible::new));
        assert_eq!(before.ok(), Some(Vec::new()));
        assert!(loaded.get().is_none());
        let found = passages("요한복음 3장 1절", || loaded.get_or_init(|| [("43:3".to_owned(), vec!["첫 구절".to_owned()])].into()));
        assert_eq!(found.ok(), Some(vec![Passage { book: 43, chapter: 3, first: 1, last: Some(1) }]));
    }

    /// Python reads its Bible from a file that the judge's home does not have.
    #[test]
    fn passages_are_named_as_far_as_they_exist() {
        let chapter = |n: u32| (1..=n).map(|n| format!("{n}절 말씀")).collect::<Vec<_>>();
        let bible: Bible = [("43:3", 36), ("19:23", 6), ("65:1", 25)].map(|(at, n)| (at.to_owned(), chapter(n))).into();
        let names = |said| passages(said, || &bible).map(|found| found.iter().filter_map(|one| one.name().ok()).collect::<Vec<_>>()).ok();
        assert_eq!(names("요한복음 삼 장 십육 절"), Some(vec!["요한복음 3장 16절".to_owned()]));
        assert_eq!(names("시편 23편 말씀과 유다서 3절"), Some(vec!["시편 23편".to_owned(), "유다서 1장 3절".to_owned()]));
        assert_eq!(names("요한 복음 3장 16절부터 99절, 요한복음 3장 40절"), Some(vec!["요한복음 3장 16-36절".to_owned()]));
        assert_eq!(names("아가 이 절"), Some(Vec::new()));
        let passage = Passage { book: 43, chapter: 3, first: 35, last: None };
        assert_eq!(verses(&passage, &bible), [(35, "35절 말씀"), (36, "36절 말씀")]);
    }
}
