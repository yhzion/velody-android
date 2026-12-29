//! The rules of `backend/actions.py`: what is in view, what takes the place of what, what repeats or echoes, and what a
//! phone's screen reads of it all. Running an action (the model, the agent, the stage, the phone) is not here.

pub mod changes;
pub mod checks;
pub mod offers;
pub mod pill;
pub mod songs;
pub mod turns;
pub mod words;

use crate::py::re::{Flags, Re, ReError};
use crate::{answer, consent, py::text};
use serde::Deserialize;

/// Why a rule of this module has no answer.
#[derive(Debug)]
pub enum Wrong {
    Pattern(ReError),
    Consent(consent::Wrong),
    Answer(answer::Wrong),
    /// An action that must not be done; the reason goes back to the model, which tells the boss.
    Refused(String),
    /// A key that is not there: Python's `KeyError`.
    Missing,
    /// No first button: Python's `IndexError`.
    NoButton,
    /// Something that only a button may do, with no button pressed: Python's `PermissionError`.
    NotPressed,
    /// A wish of nothing: Python's `StopIteration`.
    NoWish,
}

impl From<ReError> for Wrong {
    fn from(wrong: ReError) -> Self {
        Self::Pattern(wrong)
    }
}

impl From<consent::Wrong> for Wrong {
    fn from(wrong: consent::Wrong) -> Self {
        Self::Consent(wrong)
    }
}

impl From<answer::Wrong> for Wrong {
    fn from(wrong: answer::Wrong) -> Self {
        Self::Answer(wrong)
    }
}

fn refused(why: &str) -> Wrong {
    Wrong::Refused(why.to_owned())
}

/// A job of the boss's agent, as much of it as these rules read.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Job {
    pub id: String,
    pub state: String,
    pub order: String,
    /// What it asks his button for; "" when it asks for nothing.
    pub waits: String,
    pub launched: bool,
    pub private: bool,
    pub at: f64,
    pub ended: f64,
    pub read: Vec<String>,
    pub result: String,
}

/// The patterns of the module, with those of the parts whose rules it uses.
pub struct Patterns {
    pub answer: answer::Patterns,
    pub consent: consent::Patterns,
    not_a_letter: Re,
    google: Re,
    switch: Re,
    again: Re,
    not_this: Re,
    only: Re,
    beside: Re,
    object_particle: Re,
    particle: Re,
    marks: Re,
    artist_parts: Re,
    word: Re,
    korean: Re,
    bracket_parts: Re,
    songs: Re,
    next_song: Re,
    brackets: Re,
    plea: Re,
    part: Re,
    sentence_end: Re,
    front: Re,
    clause: Re,
    link: Re,
    claims: [(songs::Claim, Re); 6],
    larger: Re,
    smaller: Re,
    color: Re,
    of_the_app: Re,
    long_word: Re,
    tab_state: Re,
    verb: Re,
    which: Re,
    any_song: Re,
    permits: Re,
}

fn re(pattern: &str) -> Result<Re, String> {
    Re::new(pattern, Flags::EMPTY).map_err(|wrong| wrong.to_string())
}

impl Patterns {
    /// # Errors
    /// When a pattern cannot be translated.
    pub fn load() -> Result<Self, String> {
        use songs::Claim;
        Ok(Self {
            answer: answer::Patterns::load()?,
            consent: consent::Patterns::load()?,
            not_a_letter: re(r"[^0-9a-z가-힣]+")?,
            google: Re::new(r"구글|google|지메일|gmail", Flags::IGNORECASE).map_err(|wrong| wrong.to_string())?,
            switch: re(r"(?:음악|노래|소리)\S*\s*(?:좀\s*|다\s*|이제\s*)?(?:꺼|끄|멈|정지|그만|중지)")?,
            again: re(
                r"(?=.*(?:다시|또|한번더|처음|반복))(?:.*(?:틀어|재생).*|(?=.*(?:들려|들을|듣|해줘|해주세요|처음부터다시|다시처음부터))(?:이|그|방금|노래|음악|곡|거|좀|한번|더|또|다시|처음|부터|으로|반복|들려|들을|듣|고싶어|래|해|줘|주세요|요)+)",
            )?,
            not_this: re(r"다른|말고|아까|전에|저번|지난번|어제")?,
            only: re(r"만(?=\s|$|[요.])|한\s*곡|하나만")?,
            // What may stand beside the song and its singer in a wish that leaves nothing open.
            beside: re(
                r"(?:음악|노래|곡|좀|한|번|한번|다시|처음부터|처음|부터|지금|바로|이제|그럼|그|이|틀어\S*|들려\S*|들어\S*|재생\S*|줘요?|주세요|줄래요?|해)[을를의에은는이가]?",
            )?,
            object_particle: re(r"(?<=[가-힣]{2})[을를]$")?,
            particle: re(r"(?<=[가-힣]{2})[의에은는이가]$")?,
            marks: re(r"[.,!?~…]")?,
            artist_parts: re(r"\s*[()\[\],&]\s*")?,
            word: re(r"\w+")?,
            korean: re(r"[가-힣]")?,
            bracket_parts: re(r"\s*[()\[\]]\s*")?,
            songs: re(r#""songs"\s*:\s*\["#)?,
            next_song: re(r"\A[\s,]*(?=\{)")?,
            brackets: re(r"\s*[(\[].*?[)\]]")?,
            plea: re(
                r"(?:\s+|^)(?:좀|부탁(?:해요?|드려요)?|해\s*(?:보\s*)?(?:줘요?|주세요|봐요?)?|알려\s*(?:줘요?|주세요|드려요)?|줘요?|주세요|[가-힣]{0,7}(?:아|어|여|해|러|려|겨|내|워|쳐|져|혀|펴|켜|써)\s*(?:줘요?|주세요|드려요|달라))[.!?…]*\s*$",
            )?,
            part: re(r"(?:은|는|을|를|으로|로)$")?,
            sentence_end: re(r"[.!?](?=\s|$)")?,
            front: re(r"^(?:에이전트|벨로디)(?:한테|에게)(?:는)?\s+")?,
            clause: re(r"\s+[가-힣]{1,9}(?:하게|하고|하여|하며|하도록)\s|\s+(?:위해|위해서|말고|한 뒤|한 후)\s")?,
            link: re(r"(?:아서|어서|여서|해서|하여|하고|하며|으러)$")?,
            claims: [
                (Claim::Usual, re(r"원래|처음|되돌|초기")?),
                (Claim::Translation, re(r"번역|한글|한국어")?),
                (Claim::Letters, re(r"크기|크게|작게|키[우웠워]|커졌|줄[이였여일]")?),
                (Claim::Color, re(r"색")?),
                (Claim::Text, re(r"배경|장면|분위기|조명")?),
                (Claim::Away, re(r"비[켜킬켰]|가리|가려|물러")?),
            ],
            permits: re(r"허용|허락|켜|(?:읽|봐|보|알)[가-힣]*도\s*(?:돼|되|괜찮|좋)|읽게\s*해")?,
            larger: re(r"작게|줄[이였여일]")?,
            smaller: re(r"키[우웠워]|크게")?,
            color: re(r"#[0-9a-fA-F]{6}|usual")?,
            of_the_app: re(r"바꾼|바뀐|고친|변경|벨로디|앱")?,
            long_word: re(r"[가-힣a-z0-9]{2,}")?,
            tab_state: re(r"\s*\(\w+\)(?:\s·.*|:.*)?$")?,
            verb: re(r"\s*(?:좀\s*)?(?:틀어|들려|들어)\s*(?:줘|줄래|주세요)?\W*$")?,
            which: re(r"추천|골라|고른|뭐|뭘|무슨|어떤|어느|목록|리스트|알려|보여|몇|\?")?,
            any_song: re(
                r"(?:음악|노래|곡|아무(?:거나|나)?|내가|제가|좋아하는|좋은|한|하나|좀|거|이?나|[을를로도]|틀어|골라|들려|듣고|싶어|줘|주세요|줄래|봐|\W)+",
            )?,
        })
    }

    /// `_norm`: the letters and digits alone, to compare what was said.
    ///
    /// # Errors
    /// When the pattern fails.
    pub fn norm(&self, said: &str) -> Result<String, ReError> {
        self.not_a_letter.sub("", &text::lower(said))
    }

    /// Whether the words speak of the account that is his own and not the company's (`_GOOGLE_RE`).
    ///
    /// # Errors
    /// When the pattern fails.
    pub fn of_google(&self, words: &str) -> Result<bool, ReError> {
        Self::hit(&self.google, words)
    }

    /// Whether the words hold the order to switch the music off (`_SWITCH_RE`): lyrics do not.
    ///
    /// # Errors
    /// When the pattern fails.
    pub fn switches_off(&self, words: &str) -> Result<bool, ReError> {
        Self::hit(&self.switch, words)
    }

    fn hit(pattern: &Re, words: &str) -> Result<bool, ReError> {
        Ok(pattern.search(words)?.is_some())
    }

    fn full(pattern: &Re, words: &str) -> Result<bool, ReError> {
        Ok(pattern.fullmatch(words)?.is_some())
    }
}
