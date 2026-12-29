//! The state of the stage that more than one slice reads or writes. All of it lives on the loop thread: nothing is locked,
//! and no borrow lasts across an await. Who writes and who reads which field: `stage-state.md` of the plan.
//! What one slice alone uses stands in that slice's file, as its `Process` or `PerScreen`.
#![allow(
    dead_code,
    reason = "the frame of the stage: the slices read and write these; whoever collects the last of them takes this line away"
)]

use crate::answer::Answer;
use crate::config::Config;
use crate::http::Call;
use crate::{
    ask, board, cast, concept, dance, direction, finder, foresight, lesson, links, lookup, models, painter, performance, solids, songs,
    streams, table,
};
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use velody_logic::{director, sys};
use velody_serve::socket::{Sender, Utf8Bytes};
use velody_serve::{Cancel, Clock, Queue, Task, TaskSet};
use velody_store::glyphs::{Glyphs, SPARE};

pub(crate) use crate::concept::Sleeve;
pub(crate) use crate::painter::{Jobs, Painting};

/// A socket that takes nothing for so long belongs to nobody any more.
pub(crate) const LINE_S: f64 = 3.0;

/// The gateway's line, as `CONTROLS` holds it.
pub(crate) type Control = Sender;

/// A socket of a page that shows a device's screen.
pub(crate) struct Page {
    pub link: Sender,
    /// Its opening request: whether it brought the token is asked when it matters.
    pub call: Arc<Call>,
}

/// One device: its screen, and the pages that show it, of which the last counts: the newest, but the phone's own before any
/// other (`director.py` `Session`). The fields of the board, the screen, `moment`, `at`, `hello`, the air, the sky around the
/// phone and the waiting question are those of `rules`, which holds their truth.
pub(crate) struct Session {
    pub device: Rc<str>,
    /// Its `pages`, `watchers`, `sky_task`, `play`, `making` and `answers` are copies: ask for it with [`Session::rules`].
    pub rules: director::Session,
    /// The last one is the page that counts.
    pub pages: Vec<Rc<Page>>,
    /// So many of them, at the end, are the page inside the phone's app.
    pub apps: usize,
    /// The big screens that show what this device shows, each with what is still to be sent; without a bound, as today.
    pub watchers: Vec<Queue<Utf8Bytes>>,
    /// The size of the screen is known.
    pub there: Cancel,
    /// How often `hello` was replaced: Python compares the dict itself with `is`.
    pub hellos: u64,
    /// The task that looks at the sky (`sky_task`).
    pub sky: Option<Task>,
    /// The answers on their way, or on the screen.
    pub answers: Vec<Rc<RefCell<Answer>>>,
    /// The song that is performed, or was last.
    pub play: Option<Task>,
    /// A song of her own, from the wish on; questions do not end it before it is on the stage.
    pub making: Option<Task>,
    /// What runs for this device (`spawn`).
    pub tasks: TaskSet,
    /// The number of the last stream or answer id.
    pub n: i64,
    pub resting: bool,
    /// The page still shows what the stage before this one had sent.
    pub inherited: bool,
    /// What the last screen was like.
    pub past: String,
    /// The facts of the last answer, which a follow-up is about, and what was asked.
    pub data: Map<String, Value>,
    pub said: String,
    /// A song -> what he wants off its screen: "velody", "letters".
    pub away: BTreeMap<String, BTreeSet<String>>,
    /// The speech whose words are on the screen.
    pub speaks_in: Option<Value>,
    /// The lesson on the screen, prepared or given.
    pub lecture: Option<Rc<RefCell<lesson::Lecture>>>,
    /// Those the voice may begin, the oldest first.
    pub lectures: Vec<(String, Rc<RefCell<lesson::Lecture>>)>,
    /// Conversation support, above whatever the screen shows.
    pub table: table::Table,
    pub board: board::PerScreen,
    pub asking: ask::PerScreen,
    pub links: links::PerScreen,
}

impl Session {
    fn new(device: Rc<str>, start: i64) -> Self {
        Self {
            device,
            rules: director::Session { moment: start, ..director::Session::default() },
            pages: Vec::new(),
            apps: 0,
            watchers: Vec::new(),
            there: Cancel::new(),
            hellos: 0,
            sky: None,
            answers: Vec::new(),
            play: None,
            making: None,
            tasks: TaskSet::new(&Cancel::new(), sys::report),
            n: start,
            resting: true,
            inherited: false,
            past: String::new(),
            data: Map::new(),
            said: String::new(),
            away: BTreeMap::new(),
            speaks_in: None,
            lecture: None,
            lectures: Vec::new(),
            table: table::Table::default(),
            board: board::PerScreen::default(),
            asking: ask::PerScreen::default(),
            links: links::PerScreen::default(),
        }
    }

    /// The rules of `director.py`, with what they read of the pages and tasks brought up to date. No answer of this screen
    /// may be borrowed to be changed meanwhile.
    pub(crate) fn rules(&mut self) -> &mut director::Session {
        let seen = |task: &Option<Task>| task.as_ref().map(|task| director::Task { done: task.is_done() });
        self.rules.pages = self.pages.len();
        self.rules.watchers = self.watchers.len();
        self.rules.sky_task = seen(&self.sky);
        self.rules.play = seen(&self.play);
        self.rules.making = seen(&self.making);
        self.rules.answers = self.answers.iter().map(|answer| *answer.borrow().out.done.borrow()).collect();
        &mut self.rules
    }
}

/// Everything of the stage (`director.py` and the process tables of its modules).
pub(crate) struct Stage {
    pub config: Arc<Config>,
    pub clock: Clock,
    /// Numbers begin here, so that a page never takes what a new server says for what it already has.
    pub start: i64,
    /// The tasks of the process itself: the sockets, the inner life, the cleaning of papers.
    pub tasks: TaskSet,
    /// `SESSIONS`, in the order the devices came.
    pub sessions: Vec<Rc<RefCell<Session>>>,
    pub controls: Vec<Control>,
    /// What each device casts (`cast.CASTS`).
    pub casts: HashMap<Rc<str>, Rc<RefCell<cast::Cast>>>,
    /// `painter.painting`, by file name.
    pub painting: Jobs,
    /// The covers the judge's build has (`VELODY_TEST_COVER`); a normal build asks `concept::coming_sleeve`.
    #[cfg(feature = "test-hooks")]
    pub sleeves: HashMap<(String, String), Sleeve>,
    pub models: models::Process,
    pub streams: streams::Process,
    pub songs: songs::Process,
    pub performances: performance::Process,
    pub concepts: concept::Process,
    pub direction: direction::Process,
    pub foresight: foresight::Process,
    pub table: table::Process,
    pub painter: painter::Process,
    pub solids: solids::Process,
    pub finder: finder::Process,
    pub lookup: lookup::Process,
    pub dance: dance::Process,
    /// `glyphs`: the letters of the stage's typefaces as shapes.
    pub glyphs: Arc<Glyphs>,
}

impl Stage {
    pub(crate) fn new(config: Arc<Config>, clock: Clock) -> Self {
        let glyphs = Arc::new(Glyphs::new(config.data.join("fonts"), SPARE.into(), config.data.join("glyphs.db")));
        Self {
            glyphs,
            config,
            // `int(time.time())`
            start: Duration::try_from_secs_f64(clock.wall()).ok().and_then(|at| i64::try_from(at.as_secs()).ok()).unwrap_or_default(),
            clock,
            tasks: TaskSet::new(&Cancel::new(), sys::report),
            sessions: Vec::new(),
            controls: Vec::new(),
            casts: HashMap::new(),
            painting: Jobs::default(),
            #[cfg(feature = "test-hooks")]
            sleeves: HashMap::new(),
            models: models::Process::default(),
            streams: streams::Process::default(),
            songs: songs::Process::default(),
            performances: performance::Process::default(),
            concepts: concept::Process::default(),
            direction: direction::Process::default(),
            foresight: foresight::Process::default(),
            table: table::Process::default(),
            painter: painter::Process::default(),
            solids: solids::Process::default(),
            finder: finder::Process::default(),
            lookup: lookup::Process::default(),
            dance: dance::Process::default(),
        }
    }

    /// The screen of a device, if it has one.
    pub(crate) fn find(&self, device: &str) -> Option<&Rc<RefCell<Session>>> {
        self.sessions.iter().find(|session| session.borrow().device.as_ref() == device)
    }

    /// The screen of a device, made when it is first named (`session`), and what it casts with it.
    pub(crate) fn session(&mut self, device: &str) -> Rc<RefCell<Session>> {
        if let Some(session) = self.find(device) {
            return Rc::clone(session);
        }
        let name = Rc::<str>::from(device);
        self.casts.insert(Rc::clone(&name), Rc::default());
        let session = Rc::new(RefCell::new(Session::new(name, self.start)));
        self.sessions.push(Rc::clone(&session));
        session
    }

    /// Whether a phone's screen is on the slides now.
    pub(crate) fn casting(&self) -> bool {
        self.casts.values().any(|cast| cast.borrow().under_way())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_see_the_answers_on_their_way() {
        let mut session = Session::new("fold".into(), 1);
        let answer = Rc::new(RefCell::new(Answer::default()));
        session.answers.push(Rc::clone(&answer));
        assert!(session.rules().busy());
        answer.borrow().out.done.send_replace(true);
        assert!(!session.rules().busy());
    }
}
