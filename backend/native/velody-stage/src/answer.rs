//! A model stream and an answer drawn by several of them (`streams.py` `Stream` and `Answer`), with what `director.py`
//! adds to an answer. The rules stand in `rules`; here is what the stage keeps around them. How they run: `streams.rs`.
#![allow(
    dead_code,
    reason = "the frame of the stage: the slices read and write these; whoever collects the last of them takes this line away"
)]

use crate::{ask, hands, table};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use tokio::sync::{oneshot, watch};
use velody_logic::streams as logic;
use velody_logic::streams::Wrong;
use velody_serve::{Cancel, Queue, Task};

/// What whoever follows a stream or an answer sees of it.
#[derive(Debug, Default)]
pub(crate) struct Output {
    /// Each takes every cue, and `None` at the end; without a bound, as today.
    pub subs: Vec<Queue<Option<Rc<str>>>>,
    /// `done`: it is cleared when an answer is drawn again.
    pub done: watch::Sender<bool>,
    /// `stop`.
    pub stop: Cancel,
    pub error: Option<String>,
}

/// One call of a model and what it has written so far.
pub(crate) struct Stream {
    pub id: String,
    pub model: String,
    pub system: String,
    pub situation: String,
    pub limit: i64,
    /// He waits for its first word.
    pub eager: bool,
    /// And it is short: worth a place before others at the provider.
    pub hurried: bool,
    /// Asked cue by cue: whether it may have pictures painted, and photos changed.
    pub may: Rc<dyn Fn() -> Result<(bool, bool), Wrong>>,
    /// Its question, cues, rank, and when it began.
    pub rules: logic::Stream,
    pub nexts: Vec<logic::Next>,
    pub spoken_by: String,
    /// How long it stood in line at the provider: not the model's time.
    pub queued: f64,
    pub first_word: Option<f64>,
    pub chars: usize,
    pub out: Output,
}

/// One answer on a screen, or one that is prepared.
#[derive(Default)]
pub(crate) struct Answer {
    /// Its id, question, facts, room and all that is drawn; `stream` in it holds the cues and the rank.
    pub rules: logic::Answer,
    pub model: String,
    pub situation: String,
    pub out: Output,
    /// The task that looks after it, to end it with (`task`).
    pub task: Option<Task>,
    /// The id of the request (`req`).
    pub req: Value,
    /// It has begun to stand on the screen.
    pub begun: bool,
    /// Cues that wait until there is something to be read or seen.
    pub held: VecDeque<String>,
    /// It shows what stands in his files: nothing is looked up from it later, and no recording keeps it.
    pub private: bool,
    /// What stood on the screen when he asked.
    pub before: Option<Vec<String>>,
    /// What the last screen was like.
    pub past: String,
    /// It lies above a song as a card: its words only.
    pub pop: Option<table::Popup>,
    /// Whose light it stands in.
    pub host: Option<Rc<RefCell<Answer>>>,
    /// Awaited for the facts; `None` when they are all here. It is given none when the request became something else.
    pub facts: Option<oneshot::Receiver<Option<Value>>>,
    /// The wait for them was broken off, which cancels Python's future for good.
    pub facts_lost: bool,
    /// How many of its cues have gone to its subscribers.
    pub published: usize,
    /// The light is up (`lit`).
    pub lit: Cancel,
    /// The words of the answer are written (`worded`).
    pub worded: Cancel,
    /// The words of the answer are up (`told`).
    pub told: Cancel,
    /// Settles light, places and names.
    pub plan: Option<Task>,
    /// What runs for it while it is drawn (`work`).
    pub work: Option<Rc<hands::Work>>,
    pub children: Vec<Rc<RefCell<Stream>>>,
    pub refining: Vec<Task>,
    /// The models that really wrote it.
    pub served: BTreeSet<String>,
    pub asked: ask::Asked,
}
