//! The rules of `backend/answer.py`: what the mind is told, how what it writes is read, and what may be said of it.
//! Running an answer (the model, the voice, the stage) is not here.

pub mod claims;
pub mod flow;
pub mod reader;
mod system;
pub mod talk;
pub mod voice;

pub use system::system;

use crate::py::re::{Flags, Re, ReError};
use crate::{phrases, py::text};
use serde::Deserialize;
use serde_json::Value;

/// How much of an answer is spoken; what is longer is on the screen.
pub const SAY_CHARS: usize = 320;

/// Why a rule has no answer.
#[derive(Debug)]
pub enum Wrong {
    Pattern(ReError),
    /// A template that no table knows: Python's `KeyError`.
    Template,
}

impl From<ReError> for Wrong {
    fn from(wrong: ReError) -> Self {
        Self::Pattern(wrong)
    }
}

/// A line of the conversation: what was said, and of Velody's also how far he has heard it.
#[derive(Clone, Debug, Deserialize)]
#[serde(from = "Written")]
pub struct Line {
    pub text: String,
    /// `None`: a line of which nothing else is known; he has all of it.
    pub heard: Option<String>,
    /// As the mind reads it: with where she was cut off.
    pub told: Option<String>,
    /// Whether he has heard it to its end.
    pub given: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Written {
    Text(String),
    Known {
        #[serde(default)]
        text: String,
        #[serde(default)]
        heard: String,
        #[serde(default)]
        told: String,
        #[serde(default = "yes")]
        given: bool,
    },
}

const fn yes() -> bool {
    true
}

impl From<Written> for Line {
    fn from(written: Written) -> Self {
        match written {
            Written::Text(text) => Self { text, heard: None, told: None, given: true },
            Written::Known { text, heard, told, given } => Self { text, heard: Some(heard), told: Some(told), given },
        }
    }
}

impl Line {
    #[must_use]
    pub fn heard(&self) -> &str {
        self.heard.as_deref().unwrap_or(&self.text)
    }
}

/// The request he goes on with, when she had begun to answer it.
#[derive(Clone, Debug, Deserialize)]
pub struct Follows {
    pub answers: Vec<Line>,
    pub all_words: String,
}

/// One utterance of the boss on its way to an answer, and each request in it: what the rules read of Python's `Turn`.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Turn {
    pub template: String,
    pub ask: String,
    pub words: String,
    pub turns: Vec<(String, Line)>,
    pub part: bool,
    pub heard: String,
    pub touched: bool,
    pub overheard: bool,
    pub unsure: bool,
    pub sounded: bool,
    pub said: String,
    pub reply_to: String,
    pub choices: String,
    pub follows: Option<Follows>,
    pub corrected: bool,
    pub requests: i64,
    pub steps: Vec<Turn>,
    pub facts: Vec<Value>,
    pub mood: bool,
    pub songs: Value,
    pub request: i64,
    pub done: String,
    pub began: bool,
    pub answered: bool,
    pub dropped: bool,
    pub found: bool,
    pub action: Value,
    pub say: String,
    pub whole: bool,
    pub promised: bool,
    pub backed: bool,
    pub taken: i64,
    /// The facts the mind had before it.
    pub read: String,
    /// When he spoke.
    pub at: f64,
    /// The orders of this utterance so far.
    pub sent: Vec<String>,
    pub question: Value,
}

impl Default for Turn {
    fn default() -> Self {
        Self {
            template: String::new(),
            ask: String::new(),
            words: String::new(),
            turns: Vec::new(),
            part: false,
            heard: String::new(),
            touched: false,
            overheard: false,
            unsure: false,
            sounded: false,
            said: String::new(),
            reply_to: String::new(),
            choices: String::new(),
            follows: None,
            corrected: false,
            requests: 1,
            steps: Vec::new(),
            facts: Vec::new(),
            mood: false,
            songs: Value::Null,
            request: 0,
            done: String::new(),
            began: false,
            answered: false,
            dropped: false,
            found: false,
            action: Value::Null,
            say: String::new(),
            whole: false,
            promised: false,
            backed: false,
            taken: 0,
            read: String::new(),
            at: 0.0,
            sent: Vec::new(),
            question: Value::Null,
        }
    }
}

/// The patterns of the module. Those of `phrases` are with them: the rules use both.
pub struct Patterns {
    pub phrases: phrases::Patterns,
    declines: Re,
    promise: Re,
    condition: Re,
    denied: Re,
    asking: Re,
    done: Re,
    stopped: Re,
    handed: Re,
    at_once: Re,
    time: Re,
    settles: Re,
    deed: Re,
    deeds: Vec<(&'static str, Re)>,
    key: Re,
    string: Re,
    sentence_end: Re,
    named_day: Re,
    work: Re,
}

fn re(pattern: &str) -> Result<Re, String> {
    Re::new(pattern, Flags::EMPTY).map_err(|wrong| wrong.to_string())
}

/// What she does herself, in the past tense or under way. Facts are told in the past, too: only these words claim a deed.
const DEEDS: [(&str, &str); 6] = [
    ("hand", r"전했|전달했|전해\s*(?:드렸|뒀|놨)|보냈|맡겼|시켰|부탁했|요청했|접수했|지시했|얘기했"),
    ("clear", r"치웠|비웠|치워\s*(?:드렸|뒀|놨)"),
    ("memory", r"기억했|기억해\s*(?:뒀|놨)|저장했|적어\s*(?:뒀|놨)"),
    ("update", r"업데이트했|업데이트해\s*(?:드렸|뒀)|적용했|돌려보냈|승인했"),
    ("music", r"틀었|틀어\s*(?:드렸|뒀|놨)|재생했|껐|꺼\s*(?:드렸|뒀)|멈췄"),
    (
        "other",
        r"맞췄|지웠|예약했|바꿨|고쳤|추가했|실행했|재시작했|등록했|설정했|만들었|닫았|열었|취소했|처리했|진행했|완료했|켰|해\s*(?:드렸|뒀|놨)",
    ),
];

impl Patterns {
    /// # Errors
    /// When a pattern cannot be translated.
    pub fn load() -> Result<Self, String> {
        let ways = DEEDS.iter().map(|(_, way)| *way).collect::<Vec<_>>().join("|");
        Ok(Self {
            phrases: phrases::Patterns::load()?,
            declines: re(r"아니|아뇨|말고|말자|말래|지\s*마|않|안\s|나중|다음에|취소|싫|그만|다른|바꿔|됐어|둬|두기|둘래")?,
            promise: re(r"([가-힣])게요?$|(?:하|드리|두|보|놓)겠습니다$")?,
            condition: re(r"(?:시|으|주|하|되|라|다)면\s")?,
            denied: re(r"(?:^|\s)(?:못|안)\s|못했|않았|없었|알았|몰랐")?,
            asking: re(r"(?:골라|여쭤|물어|질문)\s*(?:드릴|볼|할)게요?|여쭐게요?|객관식")?,
            done: re(r"([가-힣])(?:어요|습니다|죠|네요|답니다|고요|어)$")?,
            stopped: re(r"멈|중단|취소|그만")?,
            handed: re(
                r"전해|전했|전달|맡|시켰|시켜|알렸|알려|보냈|부탁|넘겼|시작했|말했|말해|적어|얘기|이야기|접수|넣었|요청|지시|라고\s*(?:했|해)",
            )?,
            at_once: re(r"지금|바로|당장")?,
            time: re(crate::consent::TIME_RE)?,
            settles: re(r"돌려|돌릴|되돌|취소|거절|거부|없던|없앨|없앴|반려|적용(?!하지|\s*안)")?,
            deed: re(&format!(
                r"(?:{ways})(?:어요|습니다|죠|네요|답니다|고요|어)$|(?:진행|처리|전달|실행|적용|업데이트|재시작)(?:을|를)?\s*(?:하고\s*있|중이|했)[가-힣]*$"
            ))?,
            deeds: DEEDS.iter().map(|(kind, way)| Ok((*kind, re(way)?))).collect::<Result<_, String>>()?,
            key: re(r#"\A[\s,]*"((?:[^"\\]|\\.)*)"\s*:\s*"#)?,
            string: re(r#"\A(?:[^"\\]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*"#)?,
            sentence_end: re(r"[.!?…]\s+")?,
            named_day: re(r"오늘|내일|모레|글피|주말|(?:이번|다음)\s*주|[월화수목금토일]요일")?,
            work: re(
                r"서버|탭|세션|파일|폴더|디비|데이터베이스|서비스|배포|브랜치|깃|로그(?!인)|저장소|도커|백업|프로세스|커밋|푸시|컨테이너|클러스터",
            )?,
        })
    }

    /// The first of the sentences: one action, one sentence, as what else is claimed beside it has no action behind it.
    #[must_use]
    pub fn first_sentence(&self, say: &str) -> String {
        self.phrases.sentences(say).into_iter().next().unwrap_or_default()
    }
}

/// `text[-limit:]`: the last `limit` characters; all of it for 0.
fn tail(line: &str, limit: i64) -> String {
    text::slice_chars(line, Some(limit.saturating_neg()), None)
}
