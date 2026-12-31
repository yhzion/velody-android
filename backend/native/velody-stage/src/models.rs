//! Language models behind the stage, through the local OpenCodeX endpoint (`stage/models.py`, `lookup.py` `_said`).
//!
//! Everything that is written on a screen goes through [`Models::speak`]: it decides who may talk to a provider next, and when
//! a model is refused, silent or gone it lets the next one take over at once.
//!
//! All of it runs on the loop thread. [`Models::speak`] makes no task: the calls of a [`Speech`] go on while its `next` is
//! awaited and end when it is dropped, so whoever reads one waits for nothing else between two calls of `next`.
#![allow(dead_code, reason = "some of it is asked by parts that are not collected here; whoever collects the last takes this away")]

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::rc::Rc;
use std::task::Poll;

use serde_json::{Value, json};
use tokio::sync::oneshot;
use velody_logic::lookup::{Error as Unheard, Heard, ModelEvent, Words};
use velody_logic::models as rules;
use velody_logic::streams::AHEAD;
use velody_logic::sys;
use velody_out::net::{ModelStreamReq, OutError, StreamDialect, StreamEvent, model_stream};
use velody_serve::{Cancel, Cancelled, Clock, Queue, Task, TaskSet, WhenFull, until};

/// Why no words came.
#[derive(Debug)]
pub(crate) enum Failed {
    /// The call of the last model that was asked: refused, declined, or lost on the way.
    Call(OutError),
    /// Nobody answered in time (`TimeoutError`).
    Silent,
    /// [`Models::said`] ran out of models or of time.
    Nobody,
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Call(why) => write!(f, "{why}"),
            Self::Silent => f.write_str("no model answers"),
            Self::Nobody => f.write_str("no language model answered"),
        }
    }
}

impl std::error::Error for Failed {}

type Call = Pin<Box<dyn Future<Output = Result<(), OutError>>>>;
/// What carries a request to a model: `velody_out`'s stream, or what a script says in its place.
pub(crate) type Line = Rc<dyn Fn(ModelStreamReq, Cancel, Box<dyn FnMut(StreamEvent)>) -> Call>;

/// One request of a model (the arguments of `stream_model`).
pub(crate) struct Request<'a> {
    pub model: &'a str,
    pub system: &'a str,
    /// A text, or a list of parts with pictures.
    pub user: Value,
    pub max_tokens: u32,
    /// None: the fastest start the provider has.
    pub effort: Option<&'a str>,
    /// Ahead of others at a provider that sells such places.
    pub hurried: bool,
}

/// Who asks for words: a stream of the stage. It is read and told while models are called, so whoever calls
/// [`Process::promoted`] or drops a [`Speech`] has nothing of it borrowed to be changed.
pub(crate) trait Who {
    fn model(&self) -> String;
    fn system(&self) -> String;
    /// What is asked, as things stand: a model that takes over is told what is drawn already.
    fn prompt(&self) -> String;
    fn limit(&self) -> u32;
    /// He waits for its first word.
    fn eager(&self) -> bool;
    /// And it is short.
    fn hurried(&self) -> bool;
    /// Read each time a place is given: it may rise ([`Process::promoted`]).
    fn rank(&self) -> i64;
    fn stop(&self) -> Cancel;
    /// So long it stood in line at a provider: not the model's time.
    fn queued(&self, seconds: f64);
    /// This model is the one that is heard.
    fn spoken_by(&self, model: &str);
}

struct Waiting {
    ticket: u64,
    who: Rc<dyn Who>,
    turn: oneshot::Sender<()>,
}

/// The places at one provider.
struct Gate {
    provider: String,
    places: usize,
    inside: Vec<(u64, Rc<dyn Who>)>,
    waiting: Vec<Waiting>,
    order: u64,
}

impl Gate {
    fn ranks(&self) -> impl ExactSizeIterator<Item = i64> {
        self.inside.iter().map(|(_, who)| who.rank())
    }

    /// Whether one of this rank would be inside at once if he joined now, behind all who wait.
    fn lets_in(&self, rank: i64) -> bool {
        let waiting = self.waiting.iter().map(|one| (one.who.rank(), one.ticket));
        let he = std::iter::once((rank, u64::MAX));
        rules::next_in(self.places, self.ranks(), waiting.chain(he)) == Some(self.waiting.len())
    }

    fn admit(&mut self) {
        loop {
            let inside = self.ranks();
            let waiting = self.waiting.iter().map(|one| (one.who.rank(), one.ticket));
            let Some(at) = rules::next_in(self.places, inside, waiting) else { return };
            let next = self.waiting.remove(at);
            self.inside.push((next.ticket, next.who));
            // Whoever waits holds its `Place`, which leaves the line before it stops listening.
            let _it_listens = next.turn.send(());
        }
    }
}

#[derive(Default)]
struct Tables {
    /// Until when a model is asked last.
    resting: HashMap<String, f64>,
    /// In the order they were first needed.
    gates: Vec<Gate>,
}

struct Shared {
    tables: RefCell<Tables>,
    /// The calls of [`Models::said`], which are read until their next line whoever has left (Python's threads).
    behind: TaskSet,
}

/// `models._resting` and `models._gates`. A clone is the same tables.
#[derive(Clone)]
pub(crate) struct Process(Rc<Shared>);

impl Default for Process {
    fn default() -> Self {
        Self(Rc::new(Shared { tables: RefCell::default(), behind: TaskSet::new(&Cancel::new(), sys::report) }))
    }
}

impl Process {
    /// Waits for the calls that are still read after their asker has left.
    pub(crate) async fn settle(&self) {
        self.0.behind.join().await;
    }

    /// Somebody who was waiting has become more urgent.
    pub(crate) fn promoted(&self) {
        for gate in &mut self.0.tables.borrow_mut().gates {
            gate.admit();
        }
    }

    /// Whether `who` would be inside at the provider of `model` at once. A provider nobody has asked yet has all its places free.
    fn lets_in(&self, model: &str, who: &dyn Who) -> bool {
        let provider = rules::provider(model);
        let tables = self.0.tables.borrow();
        tables.gates.iter().find(|gate| gate.provider == provider).is_none_or(|gate| gate.lets_in(who.rank()))
    }

    /// Takes a place in the line at the provider of `model` now; the receiver hears when it is inside.
    fn enter(&self, model: &str, who: Rc<dyn Who>) -> (Place, oneshot::Receiver<()>) {
        let provider = rules::provider(model);
        let mut tables = self.0.tables.borrow_mut();
        let at = tables.gates.iter().position(|gate| gate.provider == provider).unwrap_or_else(|| {
            let places = rules::places(provider);
            tables.gates.push(Gate { provider: provider.to_owned(), places, inside: Vec::new(), waiting: Vec::new(), order: 0 });
            tables.gates.len().saturating_sub(1)
        });
        let (turn, told) = oneshot::channel();
        let mut ticket = 0;
        if let Some(gate) = tables.gates.get_mut(at) {
            ticket = gate.order;
            gate.order = gate.order.wrapping_add(1);
            gate.waiting.push(Waiting { ticket, who, turn });
            gate.admit();
        }
        (Place { tables: self.clone(), gate: at, ticket }, told)
    }
}

/// A place in a line, or inside; dropping it leaves (`Gate.leave`, and the cancel of `Gate.enter`).
struct Place {
    tables: Process,
    gate: usize,
    ticket: u64,
}

impl Place {
    fn inside(&self) -> bool {
        let tables = self.tables.0.tables.borrow();
        tables.gates.get(self.gate).is_some_and(|gate| gate.inside.iter().any(|(ticket, _)| *ticket == self.ticket))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut tables = self.tables.0.tables.borrow_mut();
        let Some(gate) = tables.gates.get_mut(self.gate) else { return };
        if let Some(at) = gate.waiting.iter().position(|one| one.ticket == self.ticket) {
            gate.waiting.remove(at);
        } else if let Some(at) = gate.inside.iter().position(|(ticket, _)| *ticket == self.ticket) {
            gate.inside.remove(at);
            gate.admit();
        }
    }
}

/// What a call says.
enum Word {
    /// Its turn has come.
    Sent,
    /// The model has accepted it, which is long before its first word if it thinks.
    Taken,
    Text(String),
    End,
    Failed(OutError),
}

/// What the calls have said and nobody has taken yet, each with the number of its call.
type Told = Rc<RefCell<VecDeque<(usize, Word)>>>;

/// One model trying to answer.
struct Voice {
    id: usize,
    model: Rc<str>,
    place: Option<Place>,
    /// None once it is over.
    call: Option<Pin<Box<dyn Future<Output = ()>>>>,
}

/// The next thing any of the calls says; they go on only here.
async fn listen(voices: &mut [Voice], heard: &Told) -> (usize, Word) {
    poll_fn(|cx| {
        if let Some(word) = heard.borrow_mut().pop_front() {
            return Poll::Ready(word);
        }
        for voice in &mut *voices {
            if let Some(call) = &mut voice.call
                && call.as_mut().poll(cx).is_ready()
            {
                voice.call = None;
                voice.place = None;
            }
        }
        heard.borrow_mut().pop_front().map_or(Poll::Pending, Poll::Ready)
    })
    .await
}

/// How long the next word may be waited for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Patience {
    /// Nobody is late before his turn has come.
    Turn,
    Answer,
    Eager,
    Think,
    Silence,
}

impl Patience {
    fn seconds(self) -> Option<f64> {
        match self {
            Self::Turn => None,
            Self::Answer => Some(rules::ANSWER_S),
            Self::Eager => Some(rules::EAGER_S),
            Self::Think => Some(rules::THINK_S),
            Self::Silence => Some(rules::SILENCE_S),
        }
    }
}

/// What [`Speech::next`] gives.
#[derive(Debug)]
pub(crate) enum Said {
    Text(String),
    /// Another model has taken over and starts anew from [`Who::prompt`]: what was read so far is to be forgotten.
    Anew,
}

/// What is being said to one who asked (`speak`).
pub(crate) struct Speech {
    models: Models,
    who: Rc<dyn Who>,
    heard: Told,
    /// Those that may still be called.
    chain: VecDeque<String>,
    voices: Vec<Voice>,
    speaking: Option<usize>,
    patience: Patience,
    eager: bool,
    made: usize,
    /// `Anew` was said: who takes over is called when more is asked for, when the reader has forgotten what it had.
    retake: Option<Option<Failed>>,
    over: bool,
}

impl Speech {
    /// The next words. `Ok(None)`: the model has ended, or the stream was stopped.
    pub(crate) async fn next(&mut self) -> Result<Option<Said>, Failed> {
        if self.over {
            return Ok(None);
        }
        let said = self.go_on().await;
        if !matches!(said, Ok(Some(_))) {
            self.over = true;
            self.voices.clear();
        }
        said
    }

    fn call(&mut self, model: Rc<str>) {
        let id = self.made;
        self.made = id.wrapping_add(1);
        let prompt = self.who.prompt();
        let (place, turn) = self.models.tables.enter(&model, Rc::clone(&self.who));
        let call = Box::pin(voice(self.models.clone(), Rc::clone(&self.who), Rc::clone(&model), prompt, turn, id, Rc::clone(&self.heard)));
        self.voices.push(Voice { id, model, place: Some(place), call: Some(call) });
    }

    fn call_next(&mut self, why: Option<Failed>) -> Result<(), Failed> {
        let next = {
            let who = &*self.who;
            let models = &self.models;
            rules::passing_over(&self.chain, &who.model(), |model| models.tables.lets_in(model, who), |model| models.rests(model))
        };
        match self.chain.remove(next) {
            Some(model) => self.call(model.into()),
            None if self.voices.is_empty() => return Err(why.unwrap_or(Failed::Silent)),
            None => {}
        }
        Ok(())
    }

    async fn go_on(&mut self) -> Result<Option<Said>, Failed> {
        if let Some(why) = self.retake.take()
            && self.voices.is_empty()
        {
            self.patience = Patience::Turn;
            self.call_next(why)?;
        }
        loop {
            let wait = self.patience.seconds().map(|seconds| if self.who.rank() == AHEAD { rules::UNHURRIED_S } else { seconds });
            let word = match wait {
                Some(seconds) => self.models.clock.timeout(seconds, listen(&mut self.voices, &self.heard)).await.ok(),
                None => Some(listen(&mut self.voices, &self.heard).await),
            };
            let Some((id, word)) = word else {
                if self.who.stop().is_cancelled() {
                    return Ok(None);
                }
                // It reasons; the same model asked once more often does not, and whoever speaks first wins.
                if self.patience == Patience::Eager {
                    if let Some(model) = self.voices.last().map(|voice| Rc::clone(&voice.model)) {
                        self.call(model);
                    }
                    self.eager = false;
                    self.patience = Patience::Think;
                    continue;
                }
                // Gone in the middle of a sentence.
                if let Some(speaking) = self.speaking.take() {
                    for voice in self.voices.iter().filter(|voice| voice.id == speaking) {
                        self.models.asked_last(&voice.model, rules::rest_s(None), &"fell silent");
                    }
                    self.voices.clear();
                    self.retake = Some(None);
                    return Ok(Some(Said::Anew));
                }
                if self.chain.is_empty() {
                    return Err(Failed::Silent);
                }
                if self.patience == Patience::Answer
                    && let Some(last) = self.voices.last()
                {
                    self.models.asked_last(&last.model, rules::rest_s(None), &"does not take the call");
                }
                // Their rival may be of the same provider and must not stand in line behind them. Only those inside before the
                // first one leaves give way: whom its leaving lets in has not been seen yet, and one in line stays there.
                let leaving: Vec<Place> = self.voices.iter_mut().filter_map(|voice| voice.place.take_if(|place| place.inside())).collect();
                drop(leaving);
                self.patience = Patience::Turn;
                // If the first one is only slow, whoever speaks first wins.
                self.call_next(None)?;
                continue;
            };
            let Some(at) = self.voices.iter().position(|voice| voice.id == id) else { continue };
            match word {
                Word::Sent => self.patience = Patience::Answer,
                Word::Taken => {
                    self.patience = if self.eager && self.voices.len() == 1 { Patience::Eager } else { Patience::Think };
                }
                Word::End => return Ok(None),
                Word::Failed(why @ OutError::Declined(_)) => return Err(Failed::Call(why)),
                Word::Failed(why) => {
                    if self.who.stop().is_cancelled() {
                        return Ok(None);
                    }
                    self.models.rest(&self.voices.remove(at).model, &why);
                    if self.speaking == Some(id) {
                        self.speaking = None;
                        self.retake = Some(Some(Failed::Call(why)));
                        return Ok(Some(Said::Anew));
                    }
                    if self.voices.is_empty() {
                        self.patience = Patience::Turn;
                        self.call_next(Some(Failed::Call(why)))?;
                    }
                }
                Word::Text(text) => {
                    if self.speaking.is_none() {
                        self.speaking = Some(id);
                        self.patience = Patience::Silence;
                        self.voices.retain(|voice| voice.id == id);
                        if let Some(voice) = self.voices.first() {
                            self.who.spoken_by(&voice.model);
                        }
                    }
                    return Ok(Some(Said::Text(text)));
                }
            }
        }
    }
}

/// Takes its turn, then tells what the model says (`_Voice._run`).
async fn voice(models: Models, who: Rc<dyn Who>, model: Rc<str>, prompt: String, turn: oneshot::Receiver<()>, id: usize, heard: Told) {
    let asked = models.clock.mono();
    if turn.await.is_err() {
        return;
    }
    who.queued(models.clock.mono() - asked);
    heard.borrow_mut().push_back((id, Word::Sent));
    let system = who.system();
    let request = Request {
        model: &model,
        system: &system,
        user: Value::String(prompt),
        max_tokens: who.limit(),
        effort: None,
        hurried: who.hurried(),
    };
    let said = Rc::clone(&heard);
    let call = models.stream(request, who.stop(), words_of(move |word| said.borrow_mut().push_back((id, word))));
    let last = ending(call.await);
    heard.borrow_mut().push_back((id, last));
}

/// What a stream hands on, as words for `put`.
fn words_of(mut put: impl FnMut(Word) + 'static) -> impl FnMut(StreamEvent) + 'static {
    move |event| {
        put(match event {
            StreamEvent::Taken => Word::Taken,
            StreamEvent::Delta(text) => Word::Text(text),
        });
    }
}

/// The last word of a call: how it ended.
fn ending(result: Result<(), OutError>) -> Word {
    match result {
        Ok(()) => Word::End,
        Err(why) => Word::Failed(why),
    }
}

/// The tasks of those who were asked; all are told to stop when this goes.
#[derive(Default)]
struct Asked(Vec<Task>);

impl Drop for Asked {
    fn drop(&mut self) {
        for task in &self.0 {
            task.cancel();
        }
    }
}

/// The way to the models: the tables, the clock and the line.
#[derive(Clone)]
pub(crate) struct Models {
    pub tables: Process,
    pub clock: Clock,
    /// Where chat completions are asked.
    pub url: Rc<str>,
    pub line: Line,
}

impl Models {
    pub(crate) fn new(tables: Process, clock: Clock, url: &str) -> Self {
        let line: Line = Rc::new(|request, stop, heard| Box::pin(model_stream(request, stop, heard)));
        Self { tables, clock, url: url.into(), line }
    }

    /// One model, one call (`stream_model`). `stop` is heard when the next line of the answer comes.
    pub(crate) fn stream(&self, request: Request<'_>, stop: Cancel, heard: impl FnMut(StreamEvent) + 'static) -> Call {
        let asked = ModelStreamReq {
            dialect: StreamDialect::Stage,
            url: self.url.as_ref().into(),
            model: request.model.to_owned(),
            messages: vec![json!({"role": "system", "content": request.system}), json!({"role": "user", "content": request.user})],
            max_tokens: request.max_tokens,
            effort: request.effort.map(str::to_owned),
            timeout_s: 90.0,
            hurried: request.hurried,
        };
        (self.line)(asked, stop, Box::new(heard))
    }

    /// `asyncio.to_thread` of a call: `work` goes on when whoever asked has left, and [`Process::settle`] waits for it.
    pub(crate) fn aside<T: 'static>(&self, work: impl Future<Output = T> + 'static) -> oneshot::Receiver<T> {
        let (tell, hear) = oneshot::channel();
        self.tables.0.behind.spawn("thread", |_never| async move {
            drop(tell.send(work.await));
            Ok(())
        });
        hear
    }

    /// The chosen model and those that stand in for it, the ones known to be in trouble last.
    pub(crate) fn line_up<'a>(&self, model: &'a str) -> Vec<&'a str> {
        let now = self.clock.mono();
        let tables = self.tables.0.tables.borrow();
        rules::line_up(model, |one| tables.resting.get(one).is_some_and(|until| *until > now))
    }

    fn rests(&self, model: &str) -> bool {
        let now = self.clock.mono();
        self.tables.0.tables.borrow().resting.get(model).is_some_and(|until| *until > now)
    }

    /// A model that just failed is asked last for a while.
    pub(crate) fn rest(&self, model: &str, why: &OutError) {
        let refused = if let OutError::ModelRefused { status, retry_after, .. } = why { Some((*status, *retry_after)) } else { None };
        self.asked_last(model, rules::rest_s(refused), why);
    }

    fn asked_last(&self, model: &str, seconds: f64, why: &dyn fmt::Display) {
        self.tables.0.tables.borrow_mut().resting.insert(model.to_owned(), self.clock.mono() + seconds);
        tracing::warn!(target: "models", "{model} rests for {seconds:.0}s: {why:.160}");
    }

    /// `asyncio.wait_for(asyncio.to_thread(stream_model, ..), seconds)` with its `stop` set afterwards: one model, one
    /// call, what it has said when it ends, fails or the time is up, and why it did not end well. The call is read until
    /// its next line whoever has left, as Python's thread is. Only on the loop thread.
    pub(crate) async fn within(&self, request: Request<'_>, seconds: f64, cancel: &Cancel) -> Result<(String, Option<Failed>), Cancelled> {
        let said = Rc::<RefCell<String>>::default();
        let heard = Rc::clone(&said);
        let (ended, end) = oneshot::channel();
        let mut asked = Asked(Vec::with_capacity(1));
        asked.0.push(self.tables.0.behind.spawn("words", |stop| {
            let call = self.stream(request, stop, move |event| {
                if let StreamEvent::Delta(text) = event {
                    heard.borrow_mut().push_str(&text);
                }
            });
            async move {
                // whoever asked may be gone
                drop(ended.send(call.await));
                Ok(())
            }
        }));
        let why = match until(cancel, self.clock.timeout(seconds, end)).await? {
            Ok(Ok(Ok(()))) => None,
            Ok(Ok(Err(why))) => Some(Failed::Call(why)),
            Ok(Err(_died)) => Some(Failed::Nobody),
            Err(_late) => Some(Failed::Silent),
        };
        Ok((said.take(), why))
    }

    /// What a model says to `who`, or the next one if it is refused, silent or gone. Nothing is asked before `next`.
    pub(crate) fn speak(&self, who: Rc<dyn Who>) -> Speech {
        let chain = self.line_up(&who.model()).into_iter().map(str::to_owned).collect();
        Speech {
            models: self.clone(),
            eager: who.eager(),
            who,
            heard: Told::default(),
            chain,
            voices: Vec::new(),
            speaking: None,
            patience: Patience::Turn,
            made: 0,
            retake: Some(None),
            over: false,
        }
    }

    /// The whole reply at once (`complete`); no place at the provider is waited for.
    pub(crate) async fn complete(
        &self,
        model: &str,
        system: &str,
        user: &str,
        max_tokens: u32,
        effort: Option<&str>,
        stop: &Cancel,
    ) -> Result<String, Failed> {
        let mut failed = Failed::Silent;
        for model in self.line_up(model) {
            let out = Rc::<RefCell<String>>::default();
            let heard = Rc::clone(&out);
            let request = Request { model, system, user: Value::from(user), max_tokens, effort, hurried: false };
            let call = self.stream(request, stop.clone(), move |event| {
                if let StreamEvent::Delta(text) = event {
                    heard.borrow_mut().push_str(&text);
                }
            });
            match call.await {
                Ok(()) => return Ok(out.take()),
                // An answer that says no, or that cannot be read, ends it.
                Err(why @ (OutError::Declined(_) | OutError::Decode(_))) => return Err(Failed::Call(why)),
                Err(why) => {
                    self.rest(model, &why);
                    failed = Failed::Call(why);
                }
            }
        }
        Err(failed)
    }

    /// The words of the first of these models that speaks; the next one is asked as well when the first is slow or fails
    /// (`lookup._said`). No place at a provider is waited for. `line` gets the fields of every line the moment it is finished;
    /// when it returns true, enough has been said. Only on the loop thread: each call is a task, told to stop on every way out.
    pub(crate) async fn said(
        &self,
        names: &[&str],
        system: &str,
        user: &str,
        max_tokens: u32,
        patience_s: f64,
        mut line: impl FnMut(&[&str]) -> bool,
    ) -> Result<String, Failed> {
        let mut line_up: Vec<&str> = Vec::with_capacity(names.len());
        for name in names {
            if !line_up.contains(name) {
                line_up.push(name);
            }
        }
        // `queue.SimpleQueue` has no bound. A call's number is its model's place in the line-up.
        let heard = Queue::<(usize, Word)>::unbounded();
        let mut asked = Asked(Vec::with_capacity(line_up.len()));
        let ask_next = |asked: &mut Asked| {
            let id = asked.0.len();
            let Some(&name) = line_up.get(id) else { return };
            let request = Request { model: name, system, user: Value::from(user), max_tokens, effort: None, hurried: false };
            let (put, last) = (heard.clone(), heard.clone());
            // The task's cancel is the call's stop: it is heard when the next line comes, so a model that hangs takes no place.
            asked.0.push(self.tables.0.behind.spawn("words", |stop| {
                let say = words_of(move |word| drop(put.put((id, word), WhenFull::Refuse)));
                let call = self.stream(request, stop, say);
                async move {
                    drop(last.put((id, ending(call.await)), WhenFull::Refuse));
                    Ok(())
                }
            }));
        };
        let mut words = Words::default();
        let mut failed = 0;
        let end = self.clock.mono() + patience_s;
        ask_next(&mut asked);
        while failed < asked.0.len() {
            let mut left = end - self.clock.mono();
            if asked.0.len() < line_up.len() && !words.speaking() {
                left = left.min(rules::QUICK_PATIENCE_S);
            }
            let Ok((id, word)) = self.clock.timeout(left, heard.get()).await else {
                if words.speaking() || asked.0.len() == line_up.len() || self.clock.mono() >= end {
                    break;
                }
                sys::report(format_args!("models: {} is silent", line_up.get(..asked.0.len()).unwrap_or_default().join(", ")));
                ask_next(&mut asked);
                continue;
            };
            let Some(&name) = line_up.get(id) else { continue };
            let said;
            let mut declined = None;
            let event = match word {
                Word::Sent | Word::Taken => continue,
                Word::Text(text) => {
                    said = text;
                    ModelEvent::Text(name, &said)
                }
                Word::End => ModelEvent::End(name),
                Word::Failed(why @ OutError::Declined(_)) => {
                    declined = Some(why);
                    ModelEvent::Declined(name, Unheard::NoModel)
                }
                Word::Failed(why) => {
                    sys::report(format_args!("models: {name} failed: {why}"));
                    ModelEvent::Failed(name)
                }
            };
            match words.hear(event, &mut line) {
                Ok(Heard::Enough(text)) => return Ok(text),
                Ok(Heard::Failed) => {
                    failed = failed.saturating_add(1);
                    if failed == asked.0.len() {
                        ask_next(&mut asked);
                    }
                }
                Ok(Heard::Going | Heard::Ignored) => {}
                // `hear` fails only on what was declined, and that is an answer: no other model is asked instead.
                Err(_) => return Err(declined.map_or(Failed::Nobody, Failed::Call)),
            }
        }
        Err(Failed::Nobody)
    }
}
