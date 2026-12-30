//! `answer.py` `Voice` (G7): speaks one answer while it is being written. What is ready goes out together, the next
//! words are synthesized meanwhile, and nobody else's answer comes in between (`floor`). Needs `mind` (G6) and `speak`
//! (G3). `Lines` and what is counted of a voice's words are `velody_logic::answer`.

use std::cell::{Cell, RefCell};
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::rc::{Rc, Weak};
use std::task::Poll;

use velody_logic::answer::voice as rules;
use velody_serve::{Cancel, Stop, Task, Turn};

use crate::actions::{ActionsRef, phones};
use crate::gateway::Core;
use crate::log;
use crate::passed::{Quiet, VoiceHow};
use crate::phone::{Line, PhoneRef, Role, Words};
use crate::spawn::{self, Tasks};
use crate::speak;

pub struct Voice {
    /// Characters taken on.
    pub said: Cell<usize>,
    /// The last sentence taken on.
    pub last: RefCell<String>,
    /// With `waits`: nobody else speaks and the first sound is there,
    pub at_hand: Cancel,
    /// and it may begin.
    pub go: Cancel,
    /// No news to a boss who comes back later.
    pub passing: Cell<bool>,
    /// Tell the rest when a lost phone is back.
    keep: bool,
    /// Looked at when a sound would begin, as she may have waited long for that: `true`, and it does not.
    quiet: Option<Quiet>,
    /// While it says so, no sound of it begins (`spawn::hold_back`).
    pub holds: RefCell<Option<spawn::Hold>>,
    core: Rc<Core>,
    actions: ActionsRef,
    phone: PhoneRef,
    /// The words as the rules hold them: what is taken on, what is ready, whether more will come.
    words: RefCell<rules::Voice>,
    /// Python's `_changed`, a new one for each wait.
    changed: RefCell<Cancel>,
    task: RefCell<Option<Task>>,
    /// What the task that speaks came to; nothing while it runs, and for one that was cancelled.
    outcome: RefCell<Option<Result<bool, String>>>,
    /// The phone, what it is given to say as it will stand in the conversation, and how often that stood there before.
    line: RefCell<Option<(PhoneRef, String, usize)>>,
    /// It has passed `go` and has begun what it says, up to the first wait of it.
    on_air: Cancel,
    me: Weak<Self>,
}

impl Voice {
    #[must_use]
    pub fn new(actions: &ActionsRef, phone: &PhoneRef, how: VoiceHow) -> Rc<Self> {
        let go = Cancel::new();
        if !how.waits {
            go.cancel();
        }
        let core = Rc::clone(&actions.borrow().core);
        Rc::new_cyclic(|me| Self {
            said: Cell::new(0),
            last: RefCell::default(),
            at_hand: Cancel::new(),
            go,
            passing: Cell::new(how.passing),
            keep: how.keep,
            quiet: how.quiet,
            holds: RefCell::default(),
            core,
            actions: Rc::clone(actions),
            phone: Rc::clone(phone),
            words: RefCell::default(),
            changed: RefCell::new(Cancel::new()),
            task: RefCell::default(),
            outcome: RefCell::default(),
            line: RefCell::default(),
            on_air: Cancel::new(),
            me: me.clone(),
        })
    }

    /// One more sentence to say.
    pub fn add(&self, sentence: &str) {
        {
            let mut words = self.words.borrow_mut();
            if !words.add(&self.core.phrases, sentence) {
                return;
            }
            self.said.set(usize::try_from(words.said).unwrap_or(usize::MAX));
            self.last.borrow_mut().clone_from(&words.last);
        }
        self.wake();
        if self.task.borrow().is_none() {
            self.start();
        } else if let Some(synthesize) = self.core.deps.synthesize.clone() {
            // kept by the synthesizer's cache
            let breath = self.core.phrases.breaths(&self.last.borrow()).into_iter().next();
            if let Some(breath) = breath {
                self.background().spawn("voice made ahead", move |_| async move {
                    drop(synthesize(breath).await); // then she is slower, no more
                    Ok(())
                });
            }
        }
    }

    /// Nothing more will be written.
    pub fn close(&self) {
        self.words.borrow_mut().close();
        self.wake();
    }

    /// Nothing more of this is wanted; words already being spoken end by themselves (`Voice.drop`).
    pub fn discard(&self) {
        self.words.borrow_mut().discard();
        self.wake();
    }

    /// False when the phone went away before the end; the rest is told when it is back.
    ///
    /// # Errors
    /// What speaking raises.
    pub async fn done(&self) -> Result<bool, Stop> {
        self.close();
        let task = self.task.borrow().clone();
        let Some(task) = task else { return Ok(true) };
        spawn::wait(task.done()).await?; // a cancel of whoever waits leaves her speaking
        match &*self.outcome.borrow() {
            Some(Ok(all)) => Ok(*all),
            Some(Err(why)) => Err(Stop::Failed(why.clone().into())),
            None => Err(Stop::Cancelled),
        }
    }

    /// He needs to hear no more of it: she stops in the middle of a word, or does not begin.
    pub fn hush(&self) {
        self.discard();
        let task = self.task.borrow().clone();
        let Some(task) = task.filter(|task| !task.is_done()) else { return };
        if self.spoken() {
            let phone = self.line.borrow().as_ref().map(|(phone, ..)| Rc::clone(phone));
            let Some(phone) = phone else { return };
            let clock = self.core.clock.clone();
            self.background().spawn("voice cut", move |_| async move {
                // a clip that is just beginning forgets that it was stopped
                while !task.is_done() && phone.borrow().clip_playing {
                    phone.borrow_mut().stop_clip();
                    spawn::wait(clock.sleep(0.05)).await?;
                }
                Ok(())
            });
        } else {
            task.cancel(); // it waits for the voice, or for another answer to end
        }
    }

    /// Whether anything of it has been said.
    #[must_use]
    pub fn begun(&self) -> bool {
        self.seen().begun().unwrap_or(false)
    }

    /// Whether he has heard it, but for its last word at most.
    #[must_use]
    pub fn whole(&self) -> bool {
        self.seen().whole().unwrap_or(false)
    }

    /// Lets one that waits begin, and returns when it has run up to the first wait of what it says (`go.set()` and
    /// `await asyncio.sleep(0)` of the Python).
    pub(crate) async fn begin(&self) -> Result<(), Stop> {
        let at_the_gate = self.at_hand.is_cancelled() && !self.go.is_cancelled();
        self.go.cancel();
        if at_the_gate {
            spawn::wait(self.on_air.cancelled()).await?;
        } else {
            spawn::wait(self.core.clock.sleep(0.0)).await?;
        }
        Ok(())
    }

    /// Whether the conversation holds these words since they were given to the phone.
    fn spoken(&self) -> bool {
        self.line
            .borrow()
            .as_ref()
            .is_some_and(|(phone, text, before)| phone.borrow().transcript.iter().filter(|line| is(line, text)).nth(*before).is_some())
    }

    /// The voice as the rules read it: its task, and the lines of the conversation that are its own.
    fn seen(&self) -> rules::Voice {
        let task = self.task.borrow().as_ref().map(|task| {
            let outcome = self.outcome.borrow();
            let done = task.is_done();
            rules::Task {
                done,
                cancelled: done && outcome.is_none(),
                failed: matches!(*outcome, Some(Err(_))),
                result: outcome.as_ref().and_then(|outcome| outcome.as_ref().ok().copied()),
            }
        });
        let line = self.line.borrow().as_ref().map(|(phone, text, before)| rules::Given {
            transcript: phone
                .borrow()
                .transcript
                .iter()
                .filter(|line| is(line, text))
                .map(|line| line.for_mind(&self.core.phrases))
                .collect(),
            line: (Role::Assistant.as_str().to_owned(), text.clone()),
            before: i64::try_from(*before).unwrap_or(i64::MAX),
        });
        rules::Voice { task, line, ..rules::Voice::default() }
    }

    fn wake(&self) {
        self.changed.borrow().cancel();
    }

    fn background(&self) -> Rc<Tasks> {
        Rc::clone(&self.actions.borrow().background)
    }

    fn start(&self) {
        let Some(voice) = self.me.upgrade() else { return };
        // the place is taken as the task is made, so answers speak in the order they were begun
        let floor = phones::floor(&self.phone);
        let task = self.background().spawn("voice", move |_| {
            let place = floor.enter();
            // also for one that is cancelled before it ever runs, whoever waits for it is let go
            let at_hand = voice.at_hand.clone().drop_guard();
            let on_air = voice.on_air.clone().drop_guard();
            async move {
                let _over = (at_hand, on_air);
                match voice.speak(place).await {
                    Ok(all) => {
                        *voice.outcome.borrow_mut() = Some(Ok(all));
                        Ok(())
                    }
                    Err(Stop::Failed(why)) => {
                        *voice.outcome.borrow_mut() = Some(Err(why.to_string()));
                        Err(Stop::Failed(why))
                    }
                    Err(Stop::Cancelled) => Err(Stop::Cancelled),
                }
            }
        });
        *self.task.borrow_mut() = Some(task);
    }

    /// What is ready, as one; "" when nothing more will come.
    async fn more(&self) -> Result<String, Stop> {
        loop {
            let changed = {
                let mut words = self.words.borrow_mut();
                if !words.ready.is_empty() || words.closed {
                    let ready = words.ready.join(" ");
                    words.ready.clear();
                    return Ok(ready);
                }
                let changed = Cancel::new();
                *self.changed.borrow_mut() = changed.clone();
                changed
            };
            spawn::wait(changed.cancelled()).await?;
        }
    }

    async fn get_ready(&self, words: &str) -> Result<(), Stop> {
        if let Some(synthesize) = self.core.deps.synthesize.clone()
            && let Some(breath) = self.core.phrases.breaths(&self.core.phrases.spoken(words)).into_iter().next()
        {
            // a failure is only logged: `speak` asks again, and shows the words when that fails too
            match synthesize(breath).await {
                Ok(_) => {}
                Err(Stop::Cancelled) => return Err(Stop::Cancelled),
                Err(Stop::Failed(why)) => {
                    log::spared("the voice of the first words, made ahead", false, Err::<(), _>(why));
                }
            }
        }
        speak::let_boss_finish(&phones::phone(&self.actions, &self.phone), f64::INFINITY).await
    }

    async fn speak(&self, place: impl Future<Output = Turn>) -> Result<bool, Stop> {
        if let Some(holds) = self.holds.borrow().clone() {
            spawn::hold_back(holds);
        }
        let floor = spawn::wait(place).await?;
        let mut words = loop {
            let words = self.more().await?;
            if words.is_empty() {
                return Ok(true);
            }
            if !self.go.is_cancelled() {
                self.get_ready(&words).await?;
                self.at_hand.cancel();
                spawn::wait(self.go.cancelled()).await?;
            }
            if self.quiet.as_ref().is_some_and(|quiet| quiet()) {
                self.discard();
                return Ok(false);
            }
            let phone = phones::phone(&self.actions, &self.phone);
            let line = self.core.phrases.spoken(&words);
            let (before, closed) = {
                let phone = phone.borrow();
                (phone.transcript.iter().filter(|one| is(one, &line)).count(), phone.closed)
            };
            *self.line.borrow_mut() = Some((Rc::clone(&phone), line, before));
            if closed {
                break words;
            }
            let told = {
                let mut report = pin!(speak::report(&phone, &words, true, false));
                let first = poll_fn(|context| Poll::Ready(report.as_mut().poll(context))).await;
                self.on_air.cancel();
                match first {
                    Poll::Ready(told) => told?,
                    Poll::Pending => report.await?,
                }
            };
            if !told {
                break words;
            }
            let heard = self.core.phrases.normalize(&phone.borrow().said).chars().count();
            if heard < self.core.phrases.normalize(&words).chars().count() {
                self.discard(); // the boss spoke into it: he has heard enough
            }
        };
        drop(floor); // what is left of an answer is kept, not spoken now
        loop {
            let more = self.more().await?;
            if more.is_empty() {
                break;
            }
            words.push(' ');
            words.push_str(&more);
        }
        if self.keep {
            phones::missed(&self.actions, &self.phone, &words, self.passing.get()).await?;
        }
        Ok(false)
    }
}

/// Whether `line` is Velody's and reads `text`, as Python's `said == line` of two pairs.
fn is(line: &Line, text: &str) -> bool {
    line.role == Role::Assistant
        && match &line.words {
            Words::Plain(said) => said == text,
            Words::Spoken(said) => said.borrow().text == text,
        }
}
