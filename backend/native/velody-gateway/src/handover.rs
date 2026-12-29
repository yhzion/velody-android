//! `backend/handover.py` around its ported rules (`velody_logic::handover`): one request of his with the tasks that work
//! for it, and what he is saying. Read the head of the Python: a request is answered from the first transcript on, but
//! touches nothing until his sentence is known to be whole.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use velody_logic::handover as rules;
use velody_serve::{Cancel, Cancelled, until};

use crate::log;
use crate::phone::Line;
use crate::spawn::{self, TaskRef};

/// One model frame of his voice (3200 samples at 24 kHz), shared by all that keep it.
pub type Frame = Rc<[f32]>;
/// Something she says: the voice that plays it writes how far he has heard, the conversation reads it.
pub type SaidRef = Rc<RefCell<rules::Said>>;
pub type SentenceRef = Rc<RefCell<Sentence>>;

/// What he is saying, from its first sound until he cannot go on with it any more.
#[derive(Debug, Default)]
pub struct Sentence {
    /// Its stretches, words and times. `rule.settled` is not used here: the requests made of it share [`Self::settled`].
    pub rule: rules::Sentence<Frame, Rc<Handed>>,
    /// One sentence of his is acted on once.
    pub settled: Rc<Cell<bool>>,
}

/// One request, from the moment it is handed over. Everything done for it runs in its context ([`Handed::enter`]).
#[derive(Debug)]
pub struct Handed {
    /// What the rules decide of it. `rule.follows` and `rule.line` are not used here: see [`Self::follows`], [`Self::line`].
    pub rule: RefCell<rules::Handed<SaidRef>>,
    /// The request he goes on with, when she had begun to answer it.
    pub follows: Option<Rc<Handed>>,
    /// Its line in the transcript.
    pub line: RefCell<Option<Rc<Line>>>,
    /// Of its sentence.
    settled: Rc<Cell<bool>>,
    /// The window has passed, or it is taken back: `whole` is done.
    decided: Cancel,
    tasks: RefCell<Vec<TaskRef>>,
}

impl Handed {
    /// `text`, as it was recognised; `began`, when he started to say it; `over_sound`, music or a video played
    /// meanwhile. `sentence`: what it was made of; a request of its own, as a farewell, takes a new one.
    #[must_use]
    pub fn new(text: String, began: f64, over_sound: bool, sentence: &Sentence) -> Rc<Self> {
        let rule = rules::Handed { text, began, over_sound, ..rules::Handed::default() };
        Self::of(rule, None, Rc::clone(&sentence.settled))
    }

    fn of(rule: rules::Handed<SaidRef>, follows: Option<Rc<Self>>, settled: Rc<Cell<bool>>) -> Rc<Self> {
        Rc::new(Self {
            rule: RefCell::new(rule),
            follows,
            line: RefCell::default(),
            settled,
            decided: Cancel::new(),
            tasks: RefCell::default(),
        })
    }

    /// The running task works for this request from here on, and so does whatever it starts.
    ///
    /// # Errors
    ///
    /// When it is taken back, or outside a task: what nobody could stop is not worked for it.
    pub fn enter(self: &Rc<Self>) -> Result<(), Cancelled> {
        self.rule.borrow().may_work().map_err(|_taken| Cancelled)?;
        let task = spawn::works_for(self).ok_or(Cancelled)?;
        let mut tasks = self.tasks.borrow_mut();
        if !tasks.contains(&task) {
            tasks.push(task);
        }
        Ok(())
    }

    /// All he has said, from the request it follows on.
    #[must_use]
    pub fn all_words(&self) -> String {
        match &self.follows {
            Some(older) => format!("{} {}", older.all_words(), self.rule.borrow().words),
            None => self.rule.borrow().words.clone(),
        }
    }

    /// What was spoken for it, and for those it follows.
    #[must_use]
    pub fn answers(&self) -> Vec<SaidRef> {
        let mut answers = self.follows.as_ref().map_or_else(Vec::new, |older| older.answers());
        answers.extend(self.rule.borrow().said.iter().map(Rc::clone));
        answers
    }

    /// `said` is about to be heard for it. What answers half a sentence is not said any more once he has gone on.
    ///
    /// # Errors
    ///
    /// When it is taken back.
    pub fn speaks(&self, said: &SaidRef) -> Result<(), Cancelled> {
        self.rule.borrow_mut().speaks(Rc::clone(said)).map_err(|_taken| Cancelled)
    }

    /// The window has passed: everything that waited is done, once.
    pub fn settle(&self) {
        let mut settled = self.settled.get();
        let settling = self.rule.borrow_mut().settle(&mut settled);
        self.settled.set(settled);
        match settling {
            rules::Settling::Nothing => {}
            rules::Settling::Now => self.decided.cancel(),
            rules::Settling::Twice => {
                let text = velody_logic::py::text::slice_chars(&self.rule.borrow().text, None, Some(80));
                tracing::error!(target: log::GATEWAY, "a sentence was to be acted on a second time: {}", velody_logic::py::text::repr_str(&text));
                self.stop();
            }
        }
    }

    /// Nothing more is done for it: its tasks are cancelled, and whoever waits for its sentence is told.
    pub fn withdraw(&self) {
        if self.rule.borrow_mut().withdraw() {
            self.stop();
        }
    }

    fn stop(&self) {
        self.decided.cancel();
        for task in self.tasks.borrow().iter() {
            task.cancel();
        }
    }

    /// The sentence is `text` now, or, when she has begun to answer this request, he has said `text` as well. Takes
    /// this request back and returns the one that replaces it.
    #[must_use]
    pub fn goes_on(self: &Rc<Self>, text: String, over_sound: bool) -> Rc<Self> {
        let replaced = self.rule.borrow_mut().goes_on(text, over_sound);
        if replaced.stop {
            self.stop();
        }
        let follows = if replaced.follows_this { Some(Rc::clone(self)) } else { self.follows.clone() };
        Self::of(replaced.next, follows, Rc::clone(&self.settled))
    }

    /// Returns once nothing that works for it now is left. Whoever waited for what these tasks have let go is let in first:
    /// `asyncio.wait` gives up its turn, also when all are done, and else the next request overtakes them.
    pub async fn gone(&self) {
        let tasks = self.tasks.borrow().clone();
        if tasks.is_empty() {
            return;
        }
        for task in tasks {
            task.done().await;
        }
        tokio::task::yield_now().await;
    }

    /// Whether nothing of what he said is to be waited for.
    #[must_use]
    pub fn is_over(&self) -> bool {
        rules::is_over(Some(self.rule.borrow().whole))
    }

    #[must_use]
    pub fn withdrawn(&self) -> bool {
        rules::withdrawn(Some(self.rule.borrow().whole))
    }

    /// Returns once what he said is known to be his whole sentence.
    ///
    /// # Errors
    ///
    /// When he goes on with it, or `cancel` comes first.
    pub async fn sentence_over(&self, cancel: &Cancel) -> Result<(), Cancelled> {
        until(cancel, self.decided.cancelled()).await?;
        if self.withdrawn() { Err(Cancelled) } else { Ok(()) }
    }
}

/// Whether nothing of what he said is to be waited for, for the request of the running task.
#[must_use]
pub fn is_over() -> bool {
    spawn::current().is_none_or(|handed| handed.is_over())
}

/// Whether the request of the running task has been taken back.
#[must_use]
pub fn withdrawn() -> bool {
    spawn::current().is_some_and(|handed| handed.withdrawn())
}

/// `sentence_over()` for the request of the running task.
///
/// # Errors
///
/// When he goes on with it, or `cancel` comes first.
pub async fn sentence_over(cancel: &Cancel) -> Result<(), Cancelled> {
    let Some(handed) = spawn::current() else { return Ok(()) };
    let over = handed.sentence_over(cancel).await;
    if over.is_err() && handed.withdrawn() {
        spawn::heard(); // this is the cancel: the one that may follow from who waits for this task is the same
    }
    over
}
