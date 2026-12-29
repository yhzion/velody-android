//! What one slice hands to another and that belongs to neither: the arguments, answers and faults of the functions that
//! slices call in each other.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use serde_json::{Map, Value};
use velody_logic::answer::Line;
use velody_serve::Stop;

use crate::agent_jobs::Job;
use crate::deps::Later;
use crate::device::{Song, Track};
use crate::phone::{Answer, Button};

pub type JobRef = Rc<RefCell<Job>>;
/// The conversation as the rules of `answer` read it ([`crate::phone::Line::for_mind`]): who, and what.
pub type Said = Vec<(String, Line)>;
/// Whether what is under way is to say nothing more (`quiet`).
pub type Quiet = Rc<dyn Fn() -> bool>;

/// What `SideTalk.handed_over` may have done with his words (G4 to G5).
pub struct Shows {
    /// Puts his caption up,
    pub show: Box<dyn FnOnce()>,
    /// writes the words to the memory,
    pub keep: Box<dyn FnOnce()>,
    /// and takes the caption down again.
    pub unshow: Option<Box<dyn FnOnce()>>,
}

/// Why a conversation of Haru's is opened (`open_haru`).
#[derive(Debug, Default)]
pub struct Opening {
    pub report: Option<String>,
    pub greeting: bool,
    pub farewell: bool,
}

/// What `told_about` is to say, and how.
pub struct About {
    pub about: String,
    pub facts: Value,
    pub note: String,
    /// Said when no model answers.
    pub plain: String,
    /// The rest is told when the phone is back.
    pub keep: bool,
    /// It may end in a question.
    pub asks: bool,
    pub quiet: Option<Quiet>,
    pub private_log: bool,
}

impl About {
    /// With Python's defaults: kept, and it may ask.
    #[must_use]
    pub fn new(about: String, facts: Value) -> Self {
        Self { about, facts, note: String::new(), plain: String::new(), keep: true, asks: true, quiet: None, private_log: false }
    }
}

/// How one answer is to be spoken (`Voice`).
#[derive(Default)]
pub struct VoiceHow {
    pub passing: bool,
    pub keep: bool,
    pub waits: bool,
    pub quiet: Option<Quiet>,
}

/// What `Actions.show` puts beside the request (`**what`).
#[derive(Debug, Default)]
pub struct ShowWhat {
    pub data: Option<Map<String, Value>>,
    /// The stage finds the facts itself.
    pub look_up: bool,
    pub choices: Vec<Button>,
    pub optional: bool,
    /// It may hold what stands in his files.
    pub private: bool,
    pub guests: bool,
}

/// What a wish for songs has found (`curate`, `album`).
#[derive(Debug)]
pub struct Picked {
    /// The list that has to be looked up first, or "".
    pub look_up: String,
    pub named: Named,
    pub tracks: Vec<Song>,
}

/// Whether he has named what he wants to hear: `EITHER` when one song of two.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    No,
    Yes,
    Either,
}

/// Why a song could not be had (`MusicError`).
#[derive(Debug)]
pub enum SongError {
    /// `SignInRequired`: YouTube refuses this computer; `signed`: also with every cookie there is.
    SignIn {
        why: String,
        signed: bool,
    },
    Music(String),
    Stop(Stop),
}

/// Why something of a release could not be done (`dev_delivery.py`).
#[derive(Debug)]
pub enum Undelivered {
    /// `Held`: no action can safely be taken with the evidence there is.
    Held(String),
    /// `PublicationPending`: remote evidence is still missing, not contradictory.
    Pending(String),
    Stop(Stop),
}

/// `Publications.turn()`: held while this lives.
#[derive(Debug)]
pub struct PublishTurn {
    pub lock: std::fs::File,
}

/// `navigation.NoWay`: what he is told instead of being guided.
#[derive(Debug)]
pub enum NavError {
    NoWay(String),
    Stop(Stop),
}

/// What the queue knows of a job now (`inspect`).
#[derive(Debug)]
pub enum Looked {
    /// It cannot say: the line is down or the look failed (`job_queue.Unavailable`).
    Away,
    /// It has no such job.
    None,
    Job(Map<String, Value>),
}

/// What the queue answered (`job_queue.Answer`).
#[derive(Clone, Debug, Default)]
pub struct QueueAnswer {
    pub code: String,
    pub id: String,
    pub merged: bool,
    pub state: String,
}

/// A job of the queue that is over (`job_queue.Ended`).
#[derive(Clone, Debug)]
pub struct Ended {
    pub id: String,
    pub device: String,
    pub title: String,
    pub state: String,
    pub kind: String,
    pub strict: bool,
    pub ended_at: f64,
    pub order_no: i64,
    pub result: Option<Map<String, Value>>,
    pub text: String,
    pub applied: Vec<i64>,
    pub result_state: String,
}

/// An order that never reached the queue (`job_queue.Dropped`).
#[derive(Clone, Debug)]
pub struct Dropped {
    pub key: String,
    pub device: String,
    pub title: String,
    pub code: String,
    pub at: f64,
}

/// What `JobQueue.run` calls.
#[derive(Clone)]
pub struct QueueHands {
    /// The devices of which something changed.
    pub changed: Rc<dyn Fn(HashSet<String>)>,
    pub ended: Rc<dyn Fn(Ended)>,
    pub dropped: Rc<dyn Fn(Dropped)>,
    /// The episode that is to be saved, and its order.
    pub episode: Rc<dyn Fn() -> (String, i64)>,
}

pub type OnSong = Rc<dyn Fn(String, Option<Track>) -> Later<Result<(), Stop>>>;

/// What the stage server says, to whom (`StageLink.__init__`).
#[derive(Clone)]
pub struct StageHands {
    /// Her song of a device, or `None` when it has failed.
    pub on_song: OnSong,
    pub on_next: Rc<dyn Fn(String, Vec<String>)>,
    pub on_lesson: Rc<dyn Fn(Map<String, Value>)>,
    pub on_back: Rc<dyn Fn()>,
    pub on_sing: Rc<dyn Fn(String, Map<String, Value>)>,
    pub on_support: Rc<dyn Fn(String, Map<String, Value>)>,
}

/// News of the queue for a device (`_queue_news`).
pub struct News {
    pub device: String,
    pub title: String,
    pub facts: Map<String, Value>,
    pub at: f64,
    pub strict: bool,
    pub track: Option<Track>,
    pub mark: (String, i64),
    pub plain: String,
    pub fixed: String,
    pub jid: String,
    /// Whether it still holds when he can hear it.
    pub still: Option<Quiet>,
}

/// How a job of the agent is started (`agent_jobs.start`).
#[derive(Debug, Default)]
pub struct JobHow {
    pub device: String,
    pub tabs: bool,
    pub agreed: bool,
    pub private: bool,
    pub read: bool,
    pub chore: bool,
    /// The job whose files and conversation it goes on with.
    pub after: Option<JobRef>,
}

/// What is wanted of the agent (`Actions.entrust`).
pub struct Errand {
    pub order: String,
    /// "order", "task" and so on.
    pub kind: String,
    pub turns: Said,
    pub moment: String,
    /// The button he pressed.
    pub proof: Option<Answer>,
    pub after: Option<JobRef>,
    pub private: bool,
}
