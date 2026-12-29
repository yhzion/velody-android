//! What waits for his yes: how long, what his words make of it, and whether an order goes out at once or is put to him.

use super::{Patterns, Wrong, checks::talk_of, refused, words::by_word};
use crate::answer::{Turn, claims::Button, claims::read_question};
use crate::consent::{self, button_only, names_object, points, says_all, several};
use crate::py::{re::ReError, text};
use serde::Deserialize;

pub const ALLOW: &str = "네, 읽어도 돼";
pub const APPLY: &str = "이 변경을 적용하기";
pub const UPDATE: &str = "새 버전을 지금 받기";
/// What the two buttons of an order say.
pub const YES_NO: [(&str, &str); 2] = [("네", "네, 이대로 하기"), ("아니요", "아니요, 하지 않기")];
/// After his yes to an order she has just read to the letter.
pub const AGREED: &str = "네, 그렇게 할게요.";

pub const PRESS: &str = "화면의 버튼을 누르거나, 제 이름을 부르고 승인이라고 해 주세요.";
pub const TOUCH_ONLY: &str = "화면의 버튼을 눌러 주세요."; // where the word does not count: over a song, or when the first button is no yes
pub const PICK: &str = "번호로 말씀하시거나 화면의 버튼을 눌러 주세요.";
const READINGS: i64 = 2; // so often she begins to read an order, whatever cuts her
pub(super) const SCRAP_S: f64 = 180.0; // a scrap of an order belongs to the last one for this long
pub const ORDER_CHARS: usize = 120; // an order longer than this is no short question

/// How long an offer of this kind stays: "action" the last question with buttons, "dev" a change of the app, "update".
///
/// # Errors
/// [`Wrong::Missing`] for a kind that is not known.
pub fn expired(kind: &str, at: f64, now: f64) -> Result<bool, Wrong> {
    let stays = match kind {
        "action" => 180.0,
        "update" => 900.0,
        "dev" => 6.0 * 3600.0,
        _ => return Err(Wrong::Missing),
    };
    Ok(now - at > stays)
}

/// What the rules read of a question that waits.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Waiting {
    pub text: String,
    pub buttons: Vec<Said>,
    /// Which offer it is about.
    pub waits: String,
    /// Only its button does it.
    pub button: bool,
    /// ... but for these the number or the words of a button said aloud press it, too.
    pub counted: bool,
    /// What is at stake, when the code itself asks; "" for the mind's own questions.
    pub kind: String,
    /// Spoken in place of `text`.
    pub hint: String,
    pub repeated: bool,
    pub until: f64,
    pub readings: i64,
    /// He has heard it to its end.
    pub read: bool,
    pub heard: String,
    pub told: String,
}

/// A button as the rules read it.
#[derive(Clone, Debug, Deserialize)]
pub struct Said {
    pub label: String,
    pub answer: String,
}

impl Default for Waiting {
    fn default() -> Self {
        Self {
            text: String::new(),
            buttons: Vec::new(),
            waits: "action".to_owned(),
            button: false,
            counted: false,
            kind: String::new(),
            hint: String::new(),
            repeated: false,
            until: 0.0,
            readings: 0,
            read: false,
            heard: String::new(),
            told: String::new(),
        }
    }
}

/// Whether she has yet to read it aloud.
#[must_use]
pub const fn to_read(read: bool, readings: i64) -> bool {
    !read && readings < READINGS
}

/// Which of its buttons his words name, where words may: by its number, and of a choice that was read to him by its own words, too.
#[must_use]
pub fn choice(patterns: &Patterns, question: &Waiting, words: &str) -> Option<i64> {
    if !question.kind.is_empty() && !question.counted {
        return None;
    }
    let phrases = &patterns.answer.phrases;
    let named = || {
        let said = phrases.normalize(words);
        let at = question.buttons.iter().position(|button| phrases.normalize(&button.label) == said)?;
        i64::try_from(at).ok()
    };
    phrases.nth_choice(words, true).or_else(|| question.counted.then(named).flatten())
}

/// Whether he says the very order that was put to him, with or without a yes before it.
///
/// # Errors
/// When a pattern fails.
pub fn repeats(patterns: &Patterns, words: &str, told: &str) -> Result<bool, Wrong> {
    let said = patterns.norm(&patterns.answer.phrases.without_call(words))?;
    let told = patterns.norm(told)?;
    let rest = said.strip_suffix(&told).unwrap_or(&said);
    Ok((rest != said) && (rest.is_empty() || patterns.consent.agrees(rest, false)?))
}

/// Whether his words are a piece of the question: heard while she reads it, they may be her own voice. A bare no is his all
/// the same.
///
/// # Errors
/// When a pattern fails.
pub fn echoes(patterns: &Patterns, words: &str, question: &str, hint: &str) -> Result<bool, Wrong> {
    let read = format!("{question} {hint}"); // of a choice, what she reads of it stands in the hint
    let norm = |words: &str| -> Result<Vec<String>, ReError> { text::split(words).into_iter().map(|word| patterns.norm(word)).collect() };
    let (said, put, of) = (patterns.norm(words)?, patterns.norm(&read)?, norm(&read)?);
    let mut run = norm(words)?;
    run.retain(|word| !word.is_empty());
    if patterns.consent.refuses(words)? || said.is_empty() {
        return Ok(false);
    }
    let whole = !run.is_empty() && of.windows(run.len()).any(|part| part == run);
    Ok(said.chars().count() > 2 && put.contains(&said) || whole)
}

/// Whether she speaks of the change of the app, and not of something else that waits for an approval. `request`: his words
/// for that change.
///
/// # Errors
/// When a pattern fails.
pub fn names_change(patterns: &Patterns, request: &str, said: &str) -> Result<bool, ReError> {
    let request = text::lower(request);
    let words = patterns.long_word.finditer(&request)?;
    Ok(Patterns::hit(&patterns.of_the_app, said)? || words.iter().filter_map(|m| m.group(0)).any(|word| said.contains(word)))
}

/// What his words, read as a yes or a no by the mind, do to a question that waits.
pub enum Decided {
    /// What waits is taken back.
    Withdraw,
    /// What waits is done. `later`: after the words of the answer, as it is heard itself.
    Run { later: bool },
    /// He is asked once more: the question with these changed.
    Again { hint: &'static str, repeated: bool, heard: String, readings: i64, until: f64 },
}

/// A yes carries out what is harmless; for what only a button does they take an order or an update back, and nothing else.
/// `on_screen`: the question is the one he sees and answers; `songs`: songs wait with it.
///
/// # Errors
/// [`Wrong::NoButton`] for a question without buttons that he is told how to decide.
pub fn decide(
    patterns: &Patterns,
    turn: &Turn,
    question: &Waiting,
    approved: bool,
    on_screen: bool,
    songs: bool,
) -> Result<Decided, Wrong> {
    let asked = !["", "memory"].contains(&question.kind.as_str()); // for these the mind's reading is not enough
    let last = turn.turns.iter().rev().find(|(role, _)| role == "assistant").map(|(_, line)| line);
    let (last, heard_of_it) = last.map_or(("", ""), |line| (line.text.as_str(), line.heard()));
    let put = [&question.text, &question.heard, &question.hint];
    // she has said something else since, and his words may be about that; or he spoke before he had heard it
    let on_screen = on_screen
        && put.iter().any(|put| {
            !put.is_empty() && last.ends_with(put.as_str()) && heard_of_it.contains(put.rsplit_once(' ').map_or("", |(head, _)| head))
        });
    let heard = !turn.sounded || question.kind.is_empty(); // a song or a video may have said it
    // over a song, too: a no that was none changes nothing
    if !approved && question.kind != "change" && !patterns.consent.agrees(&turn.words, false)? {
        return Ok(Decided::Withdraw);
    }
    let early = !question.kind.is_empty() && !question.read && !on_screen; // her voice had not come to its end
    if approved
        && !question.button
        && heard
        && !early
        && (!asked
            || on_screen
                && !turn.unsure
                && (patterns.consent.agrees(&turn.words, turn.part)? || repeats(patterns, &turn.words, &question.told)?))
    {
        return Ok(Decided::Run { later: songs });
    }
    let (hint, silent) = if on_screen && (question.button || turn.unsure) {
        // how to decide it, once
        let hint = if question.counted {
            PICK
        } else {
            let answers: Vec<&str> = question.buttons.iter().map(|button| button.answer.as_str()).collect();
            if by_word(question.button || !question.kind.is_empty(), &answers)? && !turn.sounded { PRESS } else { TOUCH_ONLY }
        };
        (hint, [PICK, PRESS, TOUCH_ONLY].contains(&question.hint.as_str()))
    } else {
        ("", question.repeated && on_screen) // said once more, and then it only stays
    };
    Ok(Decided::Again {
        hint,
        repeated: question.repeated || hint.is_empty(),
        heard: if silent { question.text.clone() } else { String::new() },
        readings: if hint.is_empty() { question.readings } else { 0 },
        until: if silent { question.until } else { 0.0 },
    })
}

/// What an order is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// It goes to a tab.
    Order,
    /// It changes the app.
    Build,
    /// It is to be remembered.
    Memory,
}

impl Kind {
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Order => "order",
            Self::Build => "build",
            Self::Memory => "memory",
        }
    }
}

/// What makes an order of what the mind wrote.
pub struct Order<'a> {
    /// What is wanted done, as the mind wrote it.
    pub written: &'a str,
    pub kind: Kind,
    /// The tabs there are now.
    pub tabs: &'a [String],
    /// The last order for a tab and when it was given.
    pub last: Option<(&'a str, f64)>,
    /// What the question on the screen that these words answer has to the letter, when it still waits.
    pub waiting: Option<&'a str>,
}

/// What becomes of an order.
pub enum Owned {
    /// His yes to the order that waits, written as an order.
    Yes,
    /// It stands in his own words and goes out at once.
    Run(String),
    /// It is put to him to the letter, which is then what is done. `button`: only its button does it.
    /// `ran`: it would have gone out at once but for something that is not in the words.
    Ask { told: String, button: bool, ran: bool },
}

/// Refused before anything is looked at.
///
/// # Errors
/// [`Wrong::Refused`].
pub fn takes_orders(written: Option<&str>, strange: bool) -> Result<&str, Wrong> {
    let written = written.filter(|written| !text::strip(written).is_empty());
    let written = written.ok_or_else(|| refused("무엇을 하라는 것인지 적히지 않아서 할 수 없었다"))?;
    if strange {
        return Err(refused("화면의 버튼만으로는 할 수 없는 일이다. 보스가 직접 말해야 한다"));
    }
    Ok(written)
}

/// The question that puts an order to him: whether only its button does it.
///
/// # Errors
/// When a pattern fails.
pub fn only_by_button(kind: Kind, told: &str, unsure: bool) -> Result<bool, Wrong> {
    Ok(button_only(kind.word(), told)? || unsure && kind != Kind::Memory)
}

/// Makes what the mind wrote an order of the boss's: carried out at once when it stands in his own words, and otherwise put
/// to him to the letter.
///
/// # Errors
/// [`Wrong::Refused`] with what the mind is told.
pub fn own(patterns: &Patterns, turn: &Turn, order: &Order<'_>) -> Result<Owned, Wrong> {
    let Order { written, kind, tabs, last, waiting } = *order;
    if let Some(told) = waiting
        && (patterns.consent.agrees(&turn.words, turn.part)? || patterns.norm(written)? == patterns.norm(told)?)
    {
        return Ok(Owned::Yes);
    }
    let talk = talk_of(turn);
    let mut verdict = patterns.consent.weigh(&turn.words, text::strip(written), kind.word(), &talk, &turn.read, turn.part, tabs)?;
    if verdict.does == "refuse" {
        return Err(refused("보스는 물었을 뿐 시키지 않았다. 그 물음에 답한다"));
    }
    // A change of the app is decided when it is applied, by its button: when he says himself what it is, pointing at nothing
    // that was seen or said before, his words begin it without a question before that. Not two orders at once.
    if kind == Kind::Build && verdict.does == "ask" && !turn.sounded && !patterns.consent.held_back(&turn.words)? && !several(&turn.words)?
    {
        let his = patterns.consent.own_words(&turn.words, text::strip(written))?;
        if !his.is_empty() && !points(&his)? {
            verdict = consent::Verdict { does: "run".to_owned(), order: his };
        }
    }
    let runs = verdict.does == "run";
    let mut told = if runs { verdict.order } else { text::rstrip_of(&patterns.answer.phrases.spoken(&verdict.order), " .!").to_owned() };
    if !runs
        && kind == Kind::Order
        && !turn.touched
        && (!says_all(&told)? || points(&told)?)
        && let Some((before, at)) = last
        && !before.is_empty()
        && turn.at - at < SCRAP_S
    {
        told = format!("{}, {told}", text::rstrip_of(before, " .!")); // "개발 서버에만": it changes the order it belongs to
    }
    if !runs && (!names_object(&told)? || told.chars().count() > ORDER_CHARS) {
        return Err(refused("무엇을 하면 되는지 보스의 말에 없다. 한 문장으로 말해 달라고 한다"));
    }
    let now = patterns.norm(&told)?;
    for before in &turn.sent {
        let before = patterns.norm(before)?;
        if before.contains(&now) || now.contains(&before) {
            return Err(refused("한 문장에 든 두 부탁이 같은 말로 적혀서 하나만 했다. 나머지 하나를 따로 말해 달라고 한다"));
        }
    }
    let asks_first = |turn: &Turn| -> Result<bool, Wrong> {
        Ok(kind != Kind::Memory
            && super::words::first_asks(patterns, &turn.say)
            && read_question(&patterns.answer, &turn.question, false)?.is_none())
    };
    if runs && !(turn.unsure && kind != Kind::Memory) && !turn.overheard && !asks_first(turn)? {
        return Ok(Owned::Run(told));
    }
    let button = only_by_button(kind, &told, turn.unsure)?;
    Ok(Owned::Ask { told, button, ran: runs })
}

/// The buttons that put an order to him.
#[must_use]
pub fn yes_no() -> Vec<Button> {
    YES_NO.iter().map(|&(label, answer)| Button { label: label.to_owned(), answer: answer.to_owned() }).collect()
}
