//! `answer.py`: one utterance of his on its way to an answer. Here are the shared types; the mind's calls are in
//! `mind` (G6), doing and saying an answer in `act` and `voice` (G7). What the rules decide is `velody_logic::answer`.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use indexmap::IndexMap;
use serde_json::{Map, Value};
use velody_serve::{Stop, Task};

use crate::actions::ActionsRef;
use crate::agent_jobs::Job;
use crate::deps::Later;
use crate::device::Song;
use crate::handover::Handed;
use crate::phone::{self, Button, PhoneRef};
use crate::promise::Promise;
use crate::spawn::TaskRef;
use crate::speech::Speech;
use crate::teaching::Teaching;

pub mod act;
pub mod mind;
pub mod voice;

use voice::Voice;

/// What a button does, for the phone it is pressed on; `false` when it could not be done and may be agreed to again.
pub type Deed = Rc<dyn Fn(PhoneRef, Option<phone::Answer>) -> Later<Result<bool, Refused>>>;
pub type TurnRef = Rc<RefCell<Turn>>;
pub type QuestionRef = Rc<RefCell<Question>>;
pub type AnswerRef = Rc<RefCell<Answer>>;

/// `answer.Refused`: why an action did not pass its checks, as the mind is told; or what else ended the check.
#[derive(Debug)]
pub enum Refused {
    No(String),
    Stop(Stop),
}

impl From<Stop> for Refused {
    fn from(stop: Stop) -> Self {
        Self::Stop(stop)
    }
}

/// What a check gives: done with it, or he has to settle it first.
pub enum Checked {
    Ready(Ready),
    Ask(QuestionRef),
}

/// Why an utterance has no answer (`RoleError`, `ValueError`): no model gave one.
#[derive(Debug)]
pub enum Unanswered {
    Mind(String),
    Stop(Stop),
}

impl From<Stop> for Unanswered {
    fn from(stop: Stop) -> Self {
        Self::Stop(stop)
    }
}

/// `answer.Answer`: carries one utterance from his words to the end of its answer. `mind` (G6) writes it, `act` (G7)
/// does and says it.
pub struct Answer {
    pub actions: ActionsRef,
    pub session: PhoneRef,
    pub turn: TurnRef,
    /// The request being written.
    pub step: Option<TurnRef>,
    pub refusals: Vec<String>,
    pub questions: Vec<(TurnRef, QuestionRef)>,
    /// As the model is sent them.
    pub messages: Vec<Value>,
    /// What was done, but said in words that do not fit it.
    pub reworded: Vec<(TurnRef, String)>,
    /// From here on the mind takes its time.
    pub careful: bool,
    /// The last call was answered by a model that does not think.
    pub unsure: bool,
    /// The mind has been asked for what it left open.
    pub rested: bool,
    /// What the mind has written in the last call (`_raw`).
    pub raw: String,
    /// Bridges a long wait, once (`_word`),
    pub word: Option<Task>,
    /// and what it says, from its first sound on (`_bridge`).
    pub bridge: String,
}
/// The same question about another order.
pub type Remake = Rc<dyn Fn(&str) -> Question>;
/// Who has to hear of a no in his words.
pub type Refusal = Rc<dyn Fn() -> Later<Result<(), Stop>>>;

/// An action that passed its checks.
pub struct Ready {
    pub run: Deed,
    /// It is heard itself, so it waits until the answer has been said.
    pub after_words: bool,
    /// An order somebody acts on, to the letter.
    pub told: String,
    /// What has come of it, when its template does not tell.
    pub done: String,
    /// The same with another order, as a question.
    pub remake: Option<Remake>,
    /// What he is asked first when the mind asks him nothing.
    pub propose: Option<QuestionRef>,
    /// He has told her to do it: whatever she asks beside it is not put to him.
    pub settled: bool,
    /// What she says about it tells him something, so he hears it in a live talk, too.
    pub aloud: bool,
}

impl Question {
    /// With Python's defaults: it is about an action, and nothing has been said or read of it.
    #[must_use]
    pub fn new(text: String, buttons: Vec<Button>, pressed: Vec<Option<Deed>>) -> Self {
        Self {
            text,
            buttons,
            pressed,
            does: None,
            waits: "action".to_owned(),
            button: false,
            counted: false,
            shown_as: None,
            shown: None,
            quiet: None,
            hushed: false,
            kind: String::new(),
            hint: String::new(),
            repeated: false,
            say: String::new(),
            until: 0.0,
            voice: None,
            readings: 0,
            read: false,
            heard: String::new(),
            told: String::new(),
            remake: None,
            refused: None,
        }
    }

    /// Whether words of his have answered it that `Actions._ask` has not taken yet.
    #[must_use]
    pub fn unread(&self) -> bool {
        let answer = self.shown.as_ref().and_then(|shown| shown.answered.get());
        answer.and_then(Option::as_ref).is_some_and(|answer| answer.pressed.is_none())
    }
}

/// What the boss has to settle on the screen before anything is done. A clone shares what it does.
#[derive(Clone)]
pub struct Question {
    pub text: String,
    pub buttons: Vec<Button>,
    /// What each button does; `None`: it is read as his words.
    pub pressed: Vec<Option<Deed>>,
    /// What a yes to it does, by button or voice.
    pub does: Option<Deed>,
    /// Which offer it is about.
    pub waits: String,
    /// Only its button does it (`Actions.by_button`); then `does` is `None`: no words lead there.
    pub button: bool,
    /// ... but for these the number or the words of a button said aloud press it, too: that changes nothing by itself.
    pub counted: bool,
    /// The id under which it is on the screen.
    pub shown_as: Option<String>,
    /// The question on the phone that puts it now. A copy of this one is not on the screen yet: it takes `None`.
    pub shown: Option<Rc<phone::Question>>,
    /// Whether it may not be put or read any more (`Actions._ask`),
    pub quiet: Option<Rc<dyn Fn() -> bool>>,
    /// ... and that is why it was not.
    pub hushed: bool,
    /// What is at stake (`consent.button_only`), when the code itself asks; "" for the mind's own questions.
    pub kind: String,
    /// Spoken in place of `text`: how to decide it.
    pub hint: String,
    /// It has been said a second time.
    pub repeated: bool,
    /// Spoken once it is agreed.
    pub say: String,
    /// When it expires, however often other words come in between; counted from when she has read it aloud.
    pub until: f64,
    /// The `Voice` that reads it aloud.
    pub voice: Option<Rc<Voice>>,
    /// How often she has begun to.
    pub readings: u32,
    /// He has heard it to its end: only then do words agree to it.
    pub read: bool,
    /// How it was put by voice, when that has been done already.
    pub heard: String,
    /// The order in it, to the letter.
    pub told: String,
    /// The same question about another order.
    pub remake: Option<Remake>,
    pub refused: Option<Refusal>,
}

/// One job of the agent while it is started; `None`: there is no job.
pub type Starting = Rc<Promise<Option<Rc<RefCell<Job>>>>>;

/// One look-up under way (an entry of `Turn.finding`): its task, and what it found or why it failed.
pub struct Finding {
    pub task: Task,
    pub found: Rc<Promise<Result<Map<String, Value>, String>>>,
}

/// What the requests of one utterance have done so far, whichever of them it was: Python's `replace` gives each step
/// the same lists.
#[derive(Default)]
pub struct Utterance {
    /// The orders sent.
    pub sent: Vec<String>,
    /// The songs she is making for it.
    pub sings: Vec<String>,
    /// One of them has stopped the music: the phone says so only later.
    pub stops: bool,
    /// The agent's jobs that came of it, one future each; `None`: there is no job.
    pub given: Vec<Starting>,
    /// The lessons, with the task that prepares each.
    pub lessons: Vec<(Rc<RefCell<Teaching>>, Task)>,
    /// The questions it has put to him, to be told from others. A question's buttons hold the request, so it holds them weakly.
    pub asked: Vec<Weak<RefCell<Question>>>,
}

/// One utterance of the boss on its way to an answer, and each request in it (`steps`). `Default` is the empty turn.
#[derive(Default)]
pub struct Turn {
    /// What the rules read of it (`template`, `ask`, `words`, `turns`, `say`, `facts` and so on). Its `steps`, `sent`
    /// and `follows` are filled from the fields below before a rule reads them.
    pub rule: velody_logic::answer::Turn,
    /// Touched, and not offered by the gateway itself.
    pub strange: bool,
    /// Typed or injected: they did not come through the microphone.
    pub unheard: bool,
    /// Said while a question waited, and not taken as the reply to it.
    pub no_answer: bool,
    /// Which of the requests still being worked on it corrects, from 1.
    pub instead: usize,
    /// The older request that is done again with the word he has corrected,
    pub redoes: Option<Rc<RefCell<Turn>>>,
    /// and the task that takes it back; nothing is done before.
    pub taking: Option<Task>,
    /// The question on the screen that these words answer.
    pub on: Option<Rc<RefCell<Question>>>,
    pub utterance: Rc<RefCell<Utterance>>,
    /// When the answer was over.
    pub ended: f64,
    /// The agent's jobs, as the mind was shown them,
    pub jobs: Vec<Rc<RefCell<Job>>>,
    /// and the queue jobs numbered immediately after them.
    pub queued: Vec<Map<String, Value>>,
    /// The ids of what is booked for later, as the mind numbers it.
    pub booked: Vec<String>,
    /// What is true of what was carried out, though the mind could not know it when it wrote its say: he hears it now.
    pub later: String,
    /// Nothing is to be said of it: a later request has taken its place while it was carried out.
    pub quiet: bool,
    /// The request he goes on with, when she had begun to answer it.
    pub follows: Option<Rc<Handed>>,
    /// Those requests, as the mind was shown them.
    pub others: Vec<Rc<RefCell<Turn>>>,
    /// One `Turn` for each request the mind counts in it.
    pub steps: Vec<Rc<RefCell<Turn>>>,
    /// What to say while the facts are looked for.
    pub wait: String,
    /// The two songs of which he may mean one or the other.
    pub either: Vec<Song>,
    /// The songs found for it, by the numbers the mind knows them by (`turn.songs`).
    pub songs: IndexMap<i64, Song>,
    /// The song he has asked for by its name, as she calls it: the first one found is that one without a doubt.
    pub clear: String,
    /// He wants to see the dance of the song.
    pub dance: bool,
    /// The answer on the screen.
    pub moment: String,
    pub task: Option<TaskRef>,
    pub voice: Option<Rc<Voice>>,
    /// The order that was carried out.
    pub told: String,
    /// Who is there and what she is to say to them, as the mind wrote it,
    pub speech: Value,
    /// and the speech itself, until it begins.
    pub talk: Option<Rc<Speech>>,
    /// Which of the lessons he has had this is,
    pub kept: i64,
    /// and he wants it in another way.
    pub anew: bool,
    /// He has been told that a lesson is prepared.
    pub announced: bool,
    /// More facts have been asked for.
    pub again: bool,
    /// The look-ups for them, one task each.
    pub finding: Vec<Finding>,
    /// What is to be drawn of them once his sentence is over; each gives the id of the answer on the screen.
    pub draws: Vec<Box<dyn FnOnce() -> String>>,
    pub screen: Value,
}

impl Turn {
    /// `turn.songs.update(enumerate(tracks, len(turn.songs) + 1))`: another search of the same request may have numbered
    /// its songs already. The rules read them in `rule.songs`.
    pub fn add_songs(&mut self, tracks: &[Song]) {
        let first = i64::try_from(self.songs.len()).map_or(i64::MAX, |held| held.saturating_add(1));
        for (number, track) in (first..).zip(tracks) {
            self.songs.insert(number, Rc::clone(track));
        }
        let told = self.songs.iter().map(|(number, track)| (number.to_string(), Value::Object(track.borrow().clone())));
        self.rule.songs = Value::Object(told.collect());
    }
}
