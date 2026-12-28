//! What an answer may do (`actions.py`, the checks): the decisions that need no phone, agent or stage. The gateway looks
//! up what they read and does what they say.

use serde_json::Value;

use super::offers::{ORDER_CHARS, SCRAP_S};
use super::songs::Wish;
use super::{Patterns, Wrong, refused};
use crate::answer::{Line, Turn, claims};
use crate::consent;
use crate::py::{re::ReError, text, value};

/// The conversation before a request, as `consent` reads it.
pub(super) fn talk_of(turn: &Turn) -> Vec<consent::Turn> {
    turn.turns.iter().map(|(role, line)| (role.clone(), consent::Line::Text(line.text.clone()))).collect()
}

/// The same with only what he has heard of her lines: words of hers that were cut off may not be acted on.
fn heard_talk(turn: &Turn) -> Vec<consent::Turn> {
    let line = |(role, line): &(String, Line)| {
        let words =
            if role == "user" { consent::Line::Text(line.text.clone()) } else { consent::Line::Heard { heard: line.heard().to_owned() } };
        (role.clone(), words)
    };
    turn.turns.iter().map(line).collect()
}

/// Whether an order of the mind's is one for a tab: it speaks of one, or only adds to the last order that did ("개발
/// 서버에만"). To look something up is no order to a tab, though a tab or "탭" is spoken of. `last`: the last order for his
/// agent and when it was given.
///
/// # Errors
/// When a pattern fails.
pub fn for_a_tab(words: &str, order: &str, at: f64, last: Option<(&str, f64)>) -> Result<bool, Wrong> {
    let (before, when) = last.unwrap_or(("", 0.0));
    let adds = at - when < SCRAP_S && consent::about_tabs(before) && !consent::says_all(words)?;
    Ok((adds || consent::about_tabs(&format!("{order} {words}"))) && !consent::looks_up(words, order)?)
}

/// An order for his agent: what is wanted done, and how it stands in his own words, "" when it does not.
#[derive(Debug, PartialEq, Eq)]
pub struct Worded {
    pub order: String,
    pub told: String,
}

impl Worded {
    /// What is sent: his words, or else the mind's.
    #[must_use]
    pub fn said(&self) -> &str {
        if self.told.is_empty() { &self.order } else { &self.told }
    }
}

/// Reads an order of the mind's for his agent against his words. `instead`: the request corrects an older one; `hers`:
/// what she has said may be searched for; `at_work`: the orders that are being worked on; `turn.sent`: those of this
/// utterance so far.
///
/// # Errors
/// [`Wrong::Refused`] with what the mind is told.
pub fn agent_words(patterns: &Patterns, turn: &Turn, instead: bool, order: &str, hers: bool, at_work: &[String]) -> Result<Worded, Wrong> {
    let mut order = text::strip(order).to_owned();
    // What he tells her to look up is looked up without a question, in words he has said or heard; his mail is not among them.
    let search = patterns.consent.own_search(&turn.words, &order, &heard_talk(turn), hers)?;
    let told = if instead && !patterns.answer.phrases.requests(&turn.words) {
        String::new() // "송영주 송씨야" is no order by itself
    } else if search.is_empty() {
        patterns.consent.own_words(&turn.words, &order)?
    } else {
        search.clone()
    };
    let (written, his) = (patterns.norm(&order)?, patterns.norm(&told)?);
    for before in at_work {
        let norm = patterns.norm(before)?;
        let same = norm == written
            || norm == his
            || !search.is_empty() && (consent::same_search(&search, before)? || consent::same_search(&order, before)?);
        if same {
            return Err(refused("그것은 이미 맡겨서 하는 중이다. 묻지 말고 그렇다고, 끝나는 대로 알려 주겠다고 답한다"));
        }
    }
    if told.is_empty() && !turn.words.is_empty() && patterns.consent.wonders(&turn.words)? {
        return Err(refused("보스는 물었을 뿐 시키지 않았다. 그 물음에 답한다"));
    }
    if told.is_empty() && consent::strange(&patterns.answer.phrases.spoken(&order), &turn.words)? {
        order.clone_from(&turn.words);
    }
    if told.is_empty() && (!consent::names_object(&order)? || order.chars().count() > ORDER_CHARS) {
        return Err(refused("무엇을 하면 되는지 보스의 말에 없다. 한 문장으로 말해 달라고 한다"));
    }
    let worded = Worded { order, told };
    let now = patterns.norm(worded.said())?;
    for before in &turn.sent {
        if patterns.norm(before)? == now {
            return Err(refused("한 문장에 든 두 부탁이 같은 말로 적혀서 하나만 했다. 나머지 하나를 따로 말해 달라고 한다"));
        }
    }
    Ok(worded)
}

/// Whether a job stays as shut in as his mail and calendar: its order asks for them (`needs`), it goes on from a job that
/// has read them or wanted them changed (`about_after`), or he points at what stood there (`private_last`).
///
/// # Errors
/// When a pattern fails.
pub fn agent_private(words: &str, needs: bool, about_after: bool, private_last: bool) -> Result<bool, Wrong> {
    Ok(needs || about_after || private_last && consent::points(words)?)
}

/// What becomes of an order for his agent.
#[derive(Debug, PartialEq, Eq)]
pub enum Work {
    /// What it asks to have read is shut: he is asked for his leave, and this is what he wanted it for.
    MayRead(String),
    /// It stands in his own words and goes out at once.
    Run(String),
    /// It is put to him to the letter. `button`: only its button does it.
    Ask { told: String, button: bool },
}

/// `confides_mail`: she has told him from his mail or calendar a moment ago. `barred`: whether what the order asks to
/// have read is shut to the job.
///
/// # Errors
/// [`Wrong::Refused`] with what the mind is told.
pub fn agent_work(
    patterns: &Patterns,
    worded: &Worded,
    overheard: bool,
    private: bool,
    confides_mail: bool,
    barred: impl FnOnce(&str) -> Result<bool, Wrong>,
) -> Result<Work, Wrong> {
    if worded.told.is_empty() && !private && confides_mail {
        // not even to be read on a button
        return Err(refused(
            "보스의 메일이나 일정에 있던 것을 인터넷에서 찾거나 화면에 띄우지 않는다. 무엇을 할지 보스가 직접 말해 달라고 한다",
        ));
    }
    if barred(worded.said())? {
        return Ok(Work::MayRead(worded.said().to_owned()));
    }
    if !worded.told.is_empty() && !overheard {
        return Ok(Work::Run(worded.told.clone()));
    }
    // He only points at something, and a page may have worded it, or a song may have said it.
    let told = text::rstrip_of(&patterns.answer.phrases.spoken(worded.said()), " .!").to_owned();
    let button = !consent::harmless("order", &told)?;
    Ok(Work::Ask { told, button })
}

/// Which thing that waits the mind means: "action", "dev" or "update". Python looks the word up in a dict, which a list
/// or a map fails.
///
/// # Errors
/// [`Wrong::Refused`], or [`Wrong::Missing`] for a list or a map.
pub fn decision_target(target: Option<&Value>) -> Result<&'static str, Wrong> {
    match target {
        None => Ok("action"),
        Some(Value::Array(_) | Value::Object(_)) => Err(Wrong::Missing),
        Some(target) => match target.as_str() {
            Some("pending" | "action") => Ok("action"),
            Some("dev") => Ok("dev"),
            Some("update") => Ok("update"),
            _ => Err(refused("무엇에 대한 대답인지 틀리게 적혀서 할 수 없었다")),
        },
    }
}

/// Without a question on the screen that he answers: the offer that can be meant, "" when none waits. `waits`: whether an
/// offer of that kind does.
pub fn meant_offer(name: &'static str, approved: bool, waits: impl Fn(&str) -> bool) -> &'static str {
    if waits(name) || name == "update" && approved {
        name
    } else if name == "update" {
        "update"
    } else {
        ["dev", "action", "update"].into_iter().find(|kind| waits(kind)).unwrap_or("")
    }
}

/// Whether `words` speak of applying or sending back a change (`_OF_A_CHANGE_RE`).
#[must_use]
pub fn of_a_change(words: &str) -> bool {
    ["적용", "승인", "머지", "돌려보", "반려"].iter().any(|word| words.contains(word))
}

/// Whether she has asked about something else since, so that a bare yes or no is not for the offer. `last`: the question
/// he answers, or her last line; `offered`: how the offer was asked.
#[must_use]
pub fn another_question(last: &str, offered: Option<&str>, touched: bool, words: &str) -> bool {
    let last = text::rstrip(last);
    last.ends_with('?')
        && !touched
        && !last.ends_with(offered.unwrap_or("None")) // `str(None)`
        && !of_a_change(words)
        && !words.contains("업데이트")
}

/// Whether a question of the mind's may be one about a change of the app or a new version. What a tab waits for, or a fact
/// about some version, is another matter. `said`: what the question and its buttons say.
#[must_use]
pub fn may_own(template: &str, said: &str) -> bool {
    let other = ["agent", "job", "allow", "research", "music", "song", "weather", "schedule", "screen", "later"];
    !other.contains(&template) && !said.contains("탭") && !said.contains("세션")
}

#[must_use]
pub fn speaks_of_applying(said: &str) -> bool {
    ["적용", "돌려보", "반영", "승인", "반려"].iter().any(|word| said.contains(word))
}

/// `waits`: a new version has been offered.
#[must_use]
pub fn speaks_of_version(said: &str, waits: bool) -> bool {
    let any = |words: &[&str]| words.iter().any(|word| said.contains(word));
    any(&["업데이트", "버전"]) || waits && any(&["받을", "받아", "받기", "받으", "설치"])
}

/// Whether his own words let her read the means `title`: he names it and permits it, and neither asks nor declines. "메일
/// 봐 줘" asks for mail, and permits nothing.
///
/// # Errors
/// When a pattern fails.
pub fn permits(patterns: &Patterns, title: &str, words: &str) -> Result<bool, ReError> {
    Ok(words.contains(title)
        && Patterns::hit(&patterns.permits, words)?
        && !words.contains('?')
        && !claims::declines(&patterns.answer, words)?)
}

/// What he is told of a wish for the screen of a song: what the stage cannot do of it (`told`) and what it has no deed for
/// (`cannot`); `None` when all of it is done.
#[must_use]
pub fn wish_unmet(wish: &Wish, told: &[String], cannot: Option<&str>) -> Option<String> {
    if told.is_empty() && cannot.is_none() {
        return None;
    }
    let mut all: Vec<&str> = told.iter().map(String::as_str).chain(cannot).collect();
    if wish.changes() > told.len() {
        all.push("나머지는 말한 대로 했다");
    }
    Some(all.join(". "))
}

/// The songs that are to play, by their place in `known`: the numbers of the songs there are. `written` and `only`: what
/// the mind has written; the song he named comes first, then what goes with it, unless he wants that one alone.
///
/// # Errors
/// [`Wrong::Refused`] for a number that no song has, or none at all.
pub fn chosen(patterns: &Patterns, known: &[i64], written: Option<&Value>, only: Option<&Value>, words: &str) -> Result<Vec<usize>, Wrong> {
    let at = |number: &Value| {
        let number = i64::try_from(value::int(number)?).ok()?;
        known.iter().position(|&one| one == number)
    };
    let wrong = || refused("찾은 노래에 없는 번호라서 틀 수 없었다");
    let mut songs: Vec<usize> = match written {
        None => (0..known.len()).collect(),
        Some(Value::Array(numbers)) => numbers.iter().map(at).collect::<Option<_>>().ok_or_else(wrong)?,
        Some(_) => return Err(wrong()),
    };
    if songs.is_empty() {
        return Err(refused("틀 수 있는 노래를 찾지 못했다"));
    }
    if !(only == Some(&Value::Bool(true)) && Patterns::hit(&patterns.only, words)?) {
        songs.extend(0..known.len());
    }
    let mut seen = vec![false; known.len()];
    songs.retain(|&song| seen.get_mut(song).is_some_and(|seen| !std::mem::replace(seen, true)));
    Ok(songs)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn patterns() -> Patterns {
        Patterns::load().expect("the patterns")
    }

    fn heard(words: &str) -> Turn {
        Turn { words: words.to_owned(), heard: words.to_owned(), ..Turn::default() }
    }

    fn why(wrong: Wrong) -> String {
        match wrong {
            Wrong::Refused(why) => why,
            other => format!("{other:?}"),
        }
    }

    /// What has read his mail does not reach the web, also not by way of a button.
    #[test]
    fn what_stood_in_his_mail_is_not_searched_for() {
        let patterns = patterns();
        let worded = Worded { order: "그 사람 검색하기".to_owned(), told: String::new() };
        let open = |_: &str| Ok(false);
        let refused = agent_work(&patterns, &worded, false, false, true, open).map_err(why);
        assert!(refused.is_err_and(|why| why.starts_with("보스의 메일이나 일정에")));
        // a job that is as shut in as the mail is asked about instead
        assert!(matches!(agent_work(&patterns, &worded, false, true, true, open), Ok(Work::Ask { .. })));
    }

    /// Words that are not his, or that a song may have said, begin nothing by themselves.
    #[test]
    fn only_his_own_words_go_out_without_a_question() {
        let patterns = patterns();
        let his = Worded { order: "서버 로그 확인해".to_owned(), told: "서버 로그 확인해".to_owned() };
        let open = |_: &str| Ok(false);
        assert_eq!(agent_work(&patterns, &his, false, false, false, open).ok(), Some(Work::Run(his.told.clone())));
        assert!(matches!(agent_work(&patterns, &his, true, false, false, open), Ok(Work::Ask { .. })));
        assert_eq!(agent_work(&patterns, &his, false, false, false, |_| Ok(true)).ok(), Some(Work::MayRead(his.told)));
    }

    /// She was cut off: what he has not heard her say starts nothing by itself, what he has heard does.
    #[test]
    fn only_what_he_has_heard_her_say_is_looked_up() {
        let patterns = patterns();
        let hers = "임윤찬 공연은 다음 달 서울에서 열려요. 찾아볼까요?";
        let told = |heard: Option<&str>| {
            let mut turn = super::tests::heard("이거 더 자세히 알아봐");
            let line = |text: &str, heard: Option<&str>| Line {
                text: text.to_owned(),
                heard: heard.map(str::to_owned),
                told: None,
                given: heard.is_none(),
            };
            turn.turns = vec![("user".to_owned(), line("그래", None)), ("assistant".to_owned(), line(hers, heard))];
            agent_words(&patterns, &turn, false, "임윤찬 공연 더 자세히 알아보기", true, &[]).expect("no refusal").told
        };
        assert_eq!(told(Some("")), "");
        assert_eq!(told(Some("임윤찬 공연은 다음 달")), "임윤찬 공연은 다음 달. 이거 더 자세히 알아봐");
        assert_eq!(told(None), "임윤찬 공연은 다음 달 서울에서 열려요. 찾아볼까요. 이거 더 자세히 알아봐");
    }

    /// Two requests of one sentence that the mind words alike are done once.
    #[test]
    fn the_same_order_is_not_sent_twice() {
        let patterns = patterns();
        let mut turn = heard("서버 로그 확인해 줘");
        let first = agent_words(&patterns, &turn, false, "서버 로그 확인해 줘", true, &[]).expect("his words");
        turn.sent.push(first.said().to_owned());
        let again = agent_words(&patterns, &turn, false, "서버 로그 확인해 줘", true, &[]).map_err(why);
        assert!(again.is_err_and(|why| why.starts_with("한 문장에 든 두 부탁")));
        let running = [first.said().to_owned()];
        let at_work = agent_words(&patterns, &heard("서버 로그 확인해 줘"), false, "서버 로그 확인해 줘", true, &running).map_err(why);
        assert!(at_work.is_err_and(|why| why.starts_with("그것은 이미 맡겨서")));
    }

    /// A yes answers the question that was asked last, not an older offer.
    #[test]
    fn a_bare_yes_is_not_for_an_older_offer() {
        assert!(another_question("점심 드셨어요?", Some("적용할까요?"), false, "응"));
        assert!(!another_question("그럼 적용할까요?", Some("적용할까요?"), false, "응"));
        assert!(!another_question("점심 드셨어요?", Some("적용할까요?"), false, "그거 적용해"));
        assert!(!another_question("점심 드셨어요?", Some("적용할까요?"), true, "응"));
        // an offer that was never put into words is not what a yes means
        assert!(another_question("점심 드셨어요?", None, false, "응"));
        assert_eq!(meant_offer("action", true, |kind| kind == "dev"), "dev");
        assert_eq!(meant_offer("update", false, |kind| kind == "dev"), "update");
    }

    #[test]
    fn the_means_is_read_only_when_he_permits_it() {
        let patterns = patterns();
        assert!(permits(&patterns, "메일", "메일 읽어도 돼").expect("a rule"));
        assert!(!permits(&patterns, "메일", "메일 봐 줘").expect("a rule"));
        assert!(!permits(&patterns, "메일", "메일 읽어도 돼?").expect("a rule"));
        assert!(!permits(&patterns, "일정", "메일 읽어도 돼").expect("a rule"));
    }

    #[test]
    fn the_song_he_names_comes_first_and_alone_when_he_says_so() {
        let patterns = patterns();
        let known = [1, 2, 3];
        let pick = |songs: Value, only: bool, words: &str| chosen(&patterns, &known, Some(&songs), Some(&json!(only)), words).ok();
        assert_eq!(pick(json!([2]), false, "틀어 줘"), Some(vec![1, 0, 2]));
        assert_eq!(pick(json!([2]), true, "그 곡만 틀어"), Some(vec![1]));
        assert_eq!(pick(json!([2]), true, "틀어 줘"), Some(vec![1, 0, 2])); // the mind's word alone is not enough
        assert_eq!(pick(json!([4]), false, "틀어 줘"), None);
        assert_eq!(pick(json!([1.0]), false, "틀어 줘"), None);
    }

    #[test]
    fn a_target_that_nothing_has_is_refused() {
        assert_eq!(decision_target(None).ok(), Some("action"));
        assert_eq!(decision_target(Some(&json!("pending"))).ok(), Some("action"));
        assert!(matches!(decision_target(Some(&json!("tab"))), Err(Wrong::Refused(_))));
        assert!(matches!(decision_target(Some(&Value::Null)), Err(Wrong::Refused(_))));
    }
}
