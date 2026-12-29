//! The rules of `backend/handover.py`: a request handed over while the boss may still go on with his sentence (#88).
//! The tasks that work for a request, and the future they wait on, belong to who runs them: here stands what is decided.

use crate::phrases;
use crate::py::diff;
use crate::py::re::{Flags, Re, ReError};
use crate::py::text;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

/// So long after its answer a request is done again when he corrects a word of it, in seconds.
pub const CORRECTS_S: f64 = 120.0;
/// Of their single sounds: 홍영주 and 송영주 have 0.88 in common, 서울 and 수원 0.4.
const ALIKE: f64 = 0.7;
const NO: &str = r"^\s*(?:아니(?:야|요|아)?|아냐|아뇨)[\s,.]+";

/// Something Velody says, as it stands in the conversation from its first sound on, and how much of it he has heard.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Said {
    pub text: String,
    /// The pieces he has heard to their end.
    pub before: String,
    /// The one being played.
    pub piece: String,
    /// How much of that one.
    pub share: f64,
}

impl Said {
    pub fn heard(&self, words: &phrases::Patterns) -> String {
        text::strip(&format!("{} {}", self.before, words.so_far(&self.piece, self.share))).to_owned()
    }

    pub fn given(&self) -> bool {
        self.before == self.text
    }

    pub fn give(&mut self) {
        self.before.clone_from(&self.text);
        self.piece.clear();
    }
}

/// Sound that is recognised as one, and the words found in it. A longer one takes the place of its beginning.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stretch<F> {
    pub frames: Vec<F>,
    /// So many of them are done with.
    #[serde(default)]
    pub skip: i64,
    /// So many of them have been recognised.
    #[serde(default)]
    pub read: i64,
    #[serde(default)]
    pub text: String,
}

impl<F> Stretch<F> {
    pub fn new(words: &str) -> Self {
        Self { frames: Vec::new(), skip: 0, read: 0, text: words.to_owned() }
    }
}

/// What he is saying, from its first sound until he cannot go on with it any more. Every stretch stands once in `kept`;
/// the order in which they are said, and the ones that are meant, name it by its place there. `H`: the request made of it.
#[derive(Debug)]
pub struct Sentence<F, H> {
    pub kept: Vec<Stretch<F>>,
    pub stretches: Vec<usize>,
    /// The one his next piece belongs to.
    pub current: Option<usize>,
    pub stop_word: Option<usize>,
    /// Good night, said after a request.
    pub farewell: Option<usize>,
    pub handed: Option<H>,
    /// When the last words of it were recognised.
    pub heard_at: f64,
    /// Its end is looked for sooner, and its pieces are recognised together.
    pub quick: bool,
    /// When he started to say its first words.
    pub began: f64,
    /// Music or a video played meanwhile.
    pub over_sound: bool,
    /// How often a sound without words has made the wait for more of it begin again.
    pub waited: i64,
    /// It has words that have not been handed over.
    pub fresh: bool,
    /// ... and they stop what was handed over before.
    pub stopped: bool,
    /// What he is told about it, unless he goes on.
    pub reply: String,
    pub settled: bool,
}

impl<F, H> Default for Sentence<F, H> {
    fn default() -> Self {
        Self {
            kept: Vec::new(),
            stretches: Vec::new(),
            current: None,
            stop_word: None,
            farewell: None,
            handed: None,
            heard_at: 0.0,
            quick: false,
            began: 0.0,
            over_sound: false,
            waited: 0,
            fresh: false,
            stopped: false,
            reply: String::new(),
            settled: false,
        }
    }
}

impl<F, H> Sentence<F, H> {
    /// Keeps a stretch and says where it is.
    pub fn keep(&mut self, stretch: Stretch<F>) -> usize {
        self.kept.push(stretch);
        self.kept.len().saturating_sub(1)
    }

    fn words(&self) -> impl Iterator<Item = &str> {
        let said = self.stretches.iter().filter(|&&at| self.farewell != Some(at));
        said.filter_map(|&at| self.kept.get(at)).map(|one| one.text.as_str()).filter(|words| !words.is_empty())
    }

    /// What he has said since she began to answer, or since he stopped her; without a farewell after it.
    pub fn text(&self) -> String {
        self.words().collect::<Vec<_>>().join(" ")
    }

    /// Whether words of his are in it: a sound may belong to them.
    pub fn open(&self) -> bool {
        self.handed.is_some() || self.words().next().is_some()
    }

    /// She begins to answer what he has said so far; what he adds is a request of its own.
    pub fn answered(&mut self) {
        if let Some(current) = self.current.and_then(|at| self.kept.get_mut(at)) {
            current.skip = current.read;
            current.text.clear();
        }
        self.stretches = self.current.into_iter().collect();
    }

    /// The first `size` frames of the stretch at `at`, and all before them, are `said`. False when it is not one of them.
    pub fn cut(&mut self, at: usize, size: i64, said: impl IntoIterator<Item = usize>) -> bool {
        let Some(from) = self.stretches.iter().position(|&one| one == at) else {
            return false;
        };
        let Some(stretch) = self.kept.get_mut(at) else {
            return false;
        };
        stretch.skip = size;
        stretch.text.clear();
        self.stretches.splice(..from, said);
        true
    }

    /// `words`, the last thing he said, stop all that he has said before.
    pub fn stop(&mut self, at: usize, size: i64, words: &str, reply: &str) -> bool {
        let word = self.keep(Stretch::new(words));
        self.stop_word = Some(word);
        let done = self.cut(at, size, [word]);
        if done {
            self.stopped = true;
            reply.clone_into(&mut self.reply);
        }
        done
    }

    /// `words`, the last thing he said, are a farewell; what he said `before` stands.
    pub fn closes(&mut self, at: usize, size: i64, before: &str, words: &str) -> bool {
        let farewell = self.keep(Stretch::new(words));
        self.farewell = Some(farewell);
        let before = self.keep(Stretch::new(before));
        self.cut(at, size, [before, farewell])
    }
}

/// What has become of the question whether what a request was made of was his whole sentence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Whole {
    #[default]
    Waiting,
    Over,
    TakenBack,
}

/// Whether nothing of what he said is to be waited for; `None`: a request that did not come through the microphone.
pub fn is_over(whole: Option<Whole>) -> bool {
    whole.is_none_or(|whole| whole == Whole::Over)
}

pub fn withdrawn(whole: Option<Whole>) -> bool {
    whole == Some(Whole::TakenBack)
}

/// The request was taken back: the task that works for it stops.
#[derive(Debug, PartialEq, Eq)]
pub struct TakenBack;

#[derive(Debug, PartialEq, Eq)]
pub enum Settling {
    /// It was over or taken back before.
    Nothing,
    /// Everything that waited is done now.
    Now,
    /// A second net: one sentence of his is acted on once. The request is taken back, and its tasks stop.
    Twice,
}

/// One request, from the moment it is handed over. `S`: a thing said, which a server shares with the voice that says it.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Handed<S = Said> {
    /// As it was recognised.
    pub text: String,
    /// When he started to say it.
    pub began: f64,
    /// Music or a video played meanwhile.
    pub over_sound: bool,
    /// The request he goes on with, when she had begun to answer it.
    pub follows: Option<Box<Handed<S>>>,
    /// `text` with the known corrections.
    pub words: String,
    /// What was spoken for it before the window had passed.
    pub said: Vec<S>,
    /// Taken back before everything asked for in it had been answered.
    pub undone: bool,
    /// It only stops another one, and this is what he is told.
    pub reply: String,
    /// Its caption on the phone.
    pub seq: Option<i64>,
    /// Its line in the transcript.
    pub line: Option<(String, String)>,
    #[serde(skip)]
    pub whole: Whole,
}

/// The request that replaces one he went on with.
#[derive(Debug)]
pub struct GoesOn<S = Said> {
    /// Without what it follows: the caller puts that in.
    pub next: Handed<S>,
    /// It follows the one it replaces, which she has begun to answer; else what that one followed.
    pub follows_this: bool,
    /// The tasks of the one it replaces are to be stopped.
    pub stop: bool,
}

impl<S: Default> Handed<S> {
    /// All the requests it goes on from, the first first, and then this one.
    fn chain(&self) -> Vec<&Handed<S>> {
        let mut chain: Vec<&Handed<S>> = std::iter::successors(Some(self), |one| one.follows.as_deref()).collect();
        chain.reverse();
        chain
    }

    /// All he has said, from the request it follows on.
    pub fn all_words(&self) -> String {
        self.chain().iter().map(|one| one.words.as_str()).collect::<Vec<_>>().join(" ")
    }

    pub fn answers(&self) -> impl Iterator<Item = &S> {
        self.chain().into_iter().flat_map(|one| &one.said)
    }

    /// A task may work for it, or say something for it, only as long as it is not taken back.
    pub fn may_work(&self) -> Result<(), TakenBack> {
        if self.whole == Whole::TakenBack { Err(TakenBack) } else { Ok(()) }
    }

    /// `words` is about to be heard for it. What answers half a sentence is not said any more once he has gone on.
    pub fn speaks(&mut self, words: S) -> Result<(), TakenBack> {
        self.may_work()?;
        if self.whole == Whole::Waiting {
            self.said.push(words);
        }
        Ok(())
    }

    /// The window has passed. `settled`: whether what its sentence says has been acted on.
    pub fn settle(&mut self, settled: &mut bool) -> Settling {
        if self.whole != Whole::Waiting {
            return Settling::Nothing;
        }
        if *settled {
            self.withdraw();
            return Settling::Twice;
        }
        *settled = true;
        self.whole = Whole::Over;
        Settling::Now
    }

    /// Whether it is taken back now, so that the tasks that work for it are to be stopped.
    pub fn withdraw(&mut self) -> bool {
        let waiting = self.whole == Whole::Waiting;
        if waiting {
            self.whole = Whole::TakenBack;
        }
        waiting
    }

    /// The sentence is `text` now, or, when she has begun to answer this request, he has said `text` as well. Takes this request
    /// back and returns the one that replaces it. It is as old as his first words, and what played over them makes it unsure.
    pub fn goes_on(&mut self, text: String, over_sound: bool) -> GoesOn<S> {
        let stop = self.withdraw();
        let follows_this = !self.said.is_empty();
        let next = Handed {
            text,
            began: self.began,
            over_sound: self.over_sound || over_sound,
            seq: if follows_this { None } else { self.seq },
            ..Handed::default()
        };
        GoesOn { next, follows_this, stop }
    }
}

/// Whether one word may have been heard for the other.
pub fn alike(one: &str, other: &str) -> bool {
    let sounds = |word: &str| word.nfd().collect::<String>();
    diff::ratio(&sounds(one), &sounds(other), false) >= ALIKE
}

/// How `word` stands in `request`: as it is, or as something that sounds like it.
pub fn heard_as<'a>(word: &'a str, request: &'a str) -> &'a str {
    if request.contains(word) {
        return word;
    }
    let letters = word.chars().count();
    let head = |one: &'a str| one.char_indices().nth(letters).map_or(one, |(end, _)| one.get(..end).unwrap_or(one));
    text::split(request).into_iter().map(head).find(|head| head.chars().count() == letters && alike(head, word)).unwrap_or("")
}

/// A word he corrects: the wrong one, the right one, and what he wants now.
pub type Amended = (String, String, String);

pub struct Patterns {
    no: Re,
    insists: Re,
    twice: Re,
    hangul: Re,
}

impl Patterns {
    pub fn load() -> Result<Self, String> {
        let re = |pattern| Re::new(pattern, Flags::EMPTY).map_err(|wrong| wrong.to_string());
        Ok(Self {
            no: re(NO)?,
            insists: re(r"(?:이라니까|라니까|이라고|라고)요?$")?,
            // "송영주 말고 송영주": both were heard as the right one
            twice: re(r"([가-힣]{2,})\s*말고\s*\1")?,
            hangul: re("[가-힣]+")?,
        })
    }

    /// When `said` corrects a word of `request`. `pair`: the wrong and the right word, if he says both ("홍영주 말고 송영주").
    /// `None` when it corrects nothing of it, or when only the mind can tell what he means.
    pub fn amended(
        &self,
        words: &phrases::Patterns,
        said: &str,
        request: &str,
        pair: Option<(&str, &str)>,
    ) -> Result<Option<Amended>, ReError> {
        let said = words.without_call(said);
        // "홍영주 말고 송영주 앨범 알려줘" says itself what he wants
        let asks = words.requests(&said) || words.asks(&said);
        let replaced = |wrong: &str, right: &str| (wrong.to_owned(), right.to_owned(), request.replace(wrong, right));
        if let Some((meant, right)) = pair {
            let wrong = heard_as(meant, request);
            if wrong.is_empty() || wrong == right {
                return Ok(None);
            }
            // "오늘 말고 내일"; but "조용한 노래 말고 신나는 거" is more than a word for a word
            if !alike(meant, right) {
                if asks {
                    return Ok(None);
                }
                let (meant, right) = (regex::escape(meant), regex::escape(right));
                let only = format!(r"(?:{NO})?\s*{meant}\S*\s*(?:말고|아니\S*)[\s,]*{right}\S*\s*");
                if Re::new(&only, Flags::EMPTY)?.fullmatch(&said)?.is_none() {
                    return Ok(None);
                }
            }
            return Ok(Some(if asks { (wrong.to_owned(), right.to_owned(), said) } else { replaced(wrong, right) }));
        }
        let without = self.no.sub("", &said)?;
        let rest = text::rstrip_of(&without, " .!?");
        if asks || text::split(rest).len() > 4 {
            return Ok(None);
        }
        let corrects = rest != text::rstrip_of(&said, " .!?") || self.insists.search(rest)?.is_some() || self.twice.search(rest)?.is_some();
        if !corrects {
            return Ok(None);
        }
        for word in text::split(rest) {
            let right = self.insists.sub("", text::strip_of(word, " ,.!?"))?;
            // "아니 좋아" is no name. A comma after it counts as a sign that it is meant, as `word` still has it: kept from Python.
            if right.chars().count() < if right == word { 3 } else { 2 } || self.hangul.fullmatch(&right)?.is_none() {
                continue;
            }
            let wrong = heard_as(&right, request);
            if !wrong.is_empty() && wrong != right {
                return Ok(Some(replaced(wrong, &right)));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{Handed, Said, Sentence, Settling, Stretch, Whole, is_over, withdrawn};

    fn sentence(words: &[&str]) -> Sentence<(), ()> {
        let mut sentence = Sentence::default();
        for one in words {
            let at = sentence.keep(Stretch::new(one));
            sentence.stretches.push(at);
        }
        sentence
    }

    // The door cannot say that a stretch of a case is one of the sentence's own, so what cuts one off is judged here.
    #[test]
    fn a_stop_word_takes_the_place_of_all_said_before_it() {
        let mut heard = sentence(&["불 켜", "그만"]);
        assert!(heard.stop(1, 7, "그만해", "알겠어요"));
        assert_eq!((heard.text(), heard.stopped, heard.reply.as_str()), ("그만해".to_owned(), true, "알겠어요"));
        assert_eq!(heard.kept.get(1).map(|cut| (cut.skip, cut.text.as_str())), Some((7, "")));
        assert_eq!(heard.stretches.len(), 2);
    }

    #[test]
    fn a_farewell_stands_after_the_request_and_is_not_part_of_it() {
        let mut heard = sentence(&["앞말", "불 꺼 잘 자"]);
        assert!(heard.closes(1, 3, "불 꺼", "잘 자"));
        assert_eq!((heard.text().as_str(), heard.stretches.len(), heard.open()), ("불 꺼", 3, true));
        assert!(!heard.cut(9, 0, []));
    }

    // Python reads the request of the running task there, which no case can say.
    #[test]
    fn only_a_request_that_is_over_is_waited_for_no_longer() {
        let states = [None, Some(Whole::Waiting), Some(Whole::Over), Some(Whole::TakenBack)];
        assert_eq!(states.map(is_over), [true, false, true, false]);
        assert_eq!(states.map(withdrawn), [false, false, false, true]);
    }

    #[test]
    fn going_on_follows_only_an_answer_that_was_heard() {
        let said = |one: &str| Said { text: one.to_owned(), ..Said::default() };
        let mut first: Handed = Handed { words: "하나".to_owned(), seq: Some(4), began: 1.0, ..Handed::default() };
        let again = first.goes_on("하나 둘".to_owned(), true);
        assert!(again.stop && !again.follows_this && again.next.over_sound);
        assert_eq!((again.next.seq, again.next.began), (Some(4), 1.0));
        first = Handed { words: "하나".to_owned(), seq: Some(4), ..Handed::default() };
        assert_eq!(first.speaks(said("첫째")), Ok(()));
        let again = first.goes_on("둘".to_owned(), false);
        assert!(again.follows_this);
        let mut next = again.next;
        next.follows = Some(Box::new(first));
        "둘".clone_into(&mut next.words);
        assert_eq!((next.seq, next.all_words().as_str(), next.answers().count()), (None, "하나 둘", 1));
        let mut settled = false;
        assert_eq!(next.settle(&mut settled), Settling::Now);
        assert_eq!((next.settle(&mut settled), next.whole, next.withdraw()), (Settling::Nothing, Whole::Over, false));
    }
}
