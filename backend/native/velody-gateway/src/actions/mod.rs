//! `actions.py`: facts and actions for one gateway; one instance shared by all phones, in a `Rc<RefCell<_>>`. Here is
//! what more than one slice reads or writes; what one slice alone uses is in its file and held here as a whole.
//!
//! `roles`, `music`, `weather` and `models` of the Python are modules without state of their own: their Rust is called
//! as functions (`velody-out`). `memory` (B1), `diary` (O5) and `repairs` (B4) are added when those are there.
//! `agent` is the job table in `Core::jobs`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use indexmap::IndexMap;
use serde_json::{Map, Value};

use crate::agent_jobs::Job;
use crate::dev::{DevLoop, DevTask};
use crate::gateway::Core;
use crate::job_queue::JobQueue;
use crate::navigation::Navigator;
use crate::observer::RexObserver;
use crate::phone::PhoneRef;
use crate::promise::Promise;
use crate::spawn::Tasks;
use crate::stage_link::StageLink;
use crate::teaching::Teaching;

pub mod asking;
pub mod check;
pub mod dev;
pub mod find;
pub mod jobs;
pub mod phones;
pub mod play;
pub mod queue;
pub mod songs;
pub mod turn;

/// A song with its recording and lyrics, or why it has none.
pub type SongReady = Rc<Promise<Result<Map<String, Value>, String>>>;
/// The weather of a place, or why nobody knows it.
pub type Sky = Rc<Promise<Result<Map<String, Value>, String>>>;

pub struct Actions {
    pub core: Rc<Core>,
    pub stage: Rc<StageLink>,
    pub observer: Option<Rc<RexObserver>>,
    pub devloop: Option<Rc<DevLoop>>,
    pub navigator: Rc<Navigator>,
    pub queue: Option<Rc<JobQueue>>,
    /// `state.json`.
    pub state: Map<String, Value>,
    /// The newest session of each phone, by device.
    pub phones: IndexMap<String, PhoneRef>,
    /// Questions the stage can answer at once, by device.
    pub prepared: HashMap<String, Vec<String>>,
    /// Raised when what was asked of a device is out of date: every late step compares it.
    pub generation: HashMap<String, u64>,
    /// The changes of the app that are not over (`coordinator.py`), as last looked.
    pub changes: Vec<DevTask>,
    /// The undecided work of the queue that is open.
    pub work_open: HashSet<String>,
    /// The pull requests that are open, as last asked.
    pub prs: HashMap<i64, Map<String, Value>>,
    /// Set when the song of a device will not come.
    pub songs_due: HashMap<String, Rc<Promise<()>>>,
    /// Songs with their recording and lyrics, by track, each for the one play that is coming (`_perform`).
    pub ready: HashMap<String, SongReady>,
    /// The lessons, the newest last.
    pub lessons: Vec<Rc<RefCell<Teaching>>>,
    /// Which playlist the work ahead belongs to.
    pub playlist: u64,
    /// `_background`: work that outlives the request which started it (`Actions.spawn`).
    pub background: Rc<Tasks>,
    /// The jobs that have wanted something done outside their box.
    pub acted: HashSet<String>,
    /// The jobs of a request that he has corrected: nobody speaks of them any more.
    pub replaced: HashSet<String>,
    /// The jobs handed over while a button he pressed is carried out (`_settled`), by phone id: he may have to hear
    /// that one waits.
    pub handed: HashMap<String, Vec<Rc<RefCell<Job>>>>,
    /// The last answer he asked for on each device's screen.
    pub shown: HashMap<String, String>,
    /// The devices for which a podcast is being made.
    pub making: HashSet<String>,
    pub phones_own: phones::State,
    pub turn: turn::State,
    pub find: find::State,
    pub asking: asking::State,
    pub queue_own: queue::State,
    pub songs: songs::State,
    pub dev: dev::State,
}
