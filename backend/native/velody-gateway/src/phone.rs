//! `voice_gateway.py` `PhoneSession`: one connection of a phone. Here is what more than one slice reads or writes; what
//! one slice alone uses is in its file and held here as a whole (`line`, `modes`, `speaking`, `hearing`). Haru's fields
//! come with Haru.
//!
//! A `Phone` is borrowed for one stretch without an await, never across one.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value};
use velody_logic::phrases::Patterns;
use velody_logic::side_talk::SideTalk;
use velody_logic::voice_gateway::segments::VadSegmenter;
use velody_logic::voice_gateway::sound::FRAME_SECONDS;
use velody_logic::voice_gateway::turns::TurnClock;
use velody_serve::{Cancel, Queue, Stop, Task, Turnstile};

use crate::device::DeviceContext;
use crate::gateway::Core;
use crate::handover::{Frame, Handed, SaidRef, SentenceRef};
use crate::promise::Promise;
use crate::spawn::Tasks;
use crate::{haru, hearing, line, side_talk, speak, speech, support};

/// What ``self.on_clip`` is told: a piece of what she says, its sound, and in how many seconds it begins to sound.
pub type OnClip = Rc<dyn Fn(&str, &[f32], f64)>;

pub type PhoneRef = Rc<RefCell<Phone>>;

/// How many utterances may wait for recognition.
const SEGMENTS: usize = 16;
/// Without a playback reference: words that end this close to her own voice are it coming back.
pub const ECHO_TAIL_S: f64 = 1.0;
/// Her voice is remembered this long: the longest utterance.
const VOICE_KEPT_S: f64 = 32.0;
/// After his last words he may go on.
const TALKED_S: f64 = 180.0;
/// Two minutes of frames: when her voice was last heard, frame by frame, for as long as an utterance can be.
const VOICE_MARKS: usize = 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Idle,
    Tap,
    Continuous,
}

impl Mode {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Tap => "tap",
            Self::Continuous => "continuous",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Idle,
    Listening,
    Thinking,
    Speaking,
}

impl State {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Listening => "listening",
            Self::Thinking => "thinking",
            Self::Speaking => "speaking",
        }
    }
}

/// Who said a line of the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

#[derive(Debug)]
pub enum Words {
    Plain(String),
    /// A clip of hers: it stands there from its first sound on, and grows as he hears it.
    Spoken(SaidRef),
}

/// A line of the conversation. The Python finds it again by `is`: here by `Rc::ptr_eq`, or by its number.
#[derive(Debug)]
pub struct Line {
    pub id: u64,
    pub role: Role,
    pub words: Words,
}

impl Line {
    #[must_use]
    pub fn new(role: Role, words: Words) -> Rc<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Rc::new(Self { id: NEXT.fetch_add(1, Ordering::Relaxed), role, words })
    }

    /// The line as the rules of `answer` read it: who said it, all of it, and how far he has heard it.
    #[must_use]
    pub fn for_mind(&self, phrases: &Patterns) -> (String, velody_logic::answer::Line) {
        let line = match &self.words {
            Words::Plain(text) => velody_logic::answer::Line { text: text.clone(), heard: None, told: None, given: true },
            Words::Spoken(said) => {
                let said = said.borrow();
                velody_logic::answer::Line { text: said.text.clone(), heard: Some(said.heard(phrases)), told: None, given: said.given() }
            }
        };
        (self.role.as_str().to_owned(), line)
    }

    /// `line[1]` as a `str`: all of it, heard or not.
    #[must_use]
    pub fn text(&self) -> String {
        match &self.words {
            Words::Plain(text) => text.clone(),
            Words::Spoken(said) => said.borrow().text.clone(),
        }
    }
}

/// What plays on the phone: the Python's set of "music" and "video".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sounds {
    pub music: bool,
    pub video: bool,
}

impl Sounds {
    #[must_use]
    pub fn any(self) -> bool {
        self.music || self.video
    }
}

/// One utterance of the voice detector, on its way to recognition: the first `size` frames of a stretch of `sentence`.
#[derive(Debug)]
pub struct Segment {
    pub sentence: SentenceRef,
    /// Its place in the sentence's kept stretches.
    pub stretch: usize,
    pub size: i64,
    /// When he started to speak.
    pub began: f64,
    /// His last voiced frame.
    pub ended: f64,
    /// Music or a video played on the phone meanwhile.
    pub over: bool,
    /// Too short to be an utterance by itself.
    pub short: bool,
    /// Nothing more will belong to the stretch.
    pub last: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub label: String,
    pub answer: String,
}

/// What a question was answered with. `pressed`: the question whose button he touched (`protocol.Pressed`), which is
/// the proof that he pressed, and words with the same text are not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub words: String,
    pub pressed: Option<String>,
}

/// A question with buttons that waits for the boss (#86).
#[derive(Debug)]
pub struct Question {
    pub id: String,
    pub text: String,
    pub buttons: Vec<Button>,
    /// `future`: the answer, `None` when it is over without one.
    pub answered: Promise<Option<Answer>>,
    /// Only speech that begins after this may answer.
    pub posted_at: f64,
    /// `consent.APPROVAL` presses its first button.
    pub by_word: bool,
}

pub struct Phone {
    pub core: Rc<Core>,
    pub id: String,
    /// `_tasks`: what ends with the line.
    pub tasks: Rc<Tasks>,
    pub mode: Mode,
    pub wake: bool,
    /// As the phone reports it: `lat`, `lon`, `accuracy`, and whatever else it says.
    pub location: Option<Map<String, Value>>,
    pub device: String,
    pub segments: Queue<Segment>,
    pub vad: VadSegmenter<Frame>,
    pub turn: TurnClock,
    pub last_uplink: f64,
    /// What Haru is saying. Nothing writes it here (there is no Haru session); the side-talk rules read it.
    pub assistant_text: String,
    pub assistant_last_voice: f64,
    pub transcript: Vec<Rc<Line>>,
    pub assistant_recent: String,
    pub close_after_speech: bool,
    pub clip_playing: bool,
    /// `_cut`: the boss cut the clip that is being spoken.
    pub cut: bool,
    /// Told when a piece of what she says begins to sound.
    pub on_clip: Option<OnClip>,
    pub user_turns: u64,
    pub busy_actions: u32,
    pub state: State,
    /// Handed to the next connection of the same phone (`actions.py` `phone_arrived`).
    pub context: Rc<RefCell<DeviceContext>>,
    /// Who speaks: one clip of hers at a time.
    pub speak_lock: Turnstile,
    pub held: bool,
    pub wake_request: String,
    pub early_held: bool,
    pub transcribing: bool,
    /// What he has said that has been handed over, until `take` has passed it on.
    pub taking: Vec<Rc<Handed>>,
    /// `_sentence`: what he is saying, as long as he may still go on with it.
    pub sentence: Option<SentenceRef>,
    pub sounds: Sounds,
    pub closed: bool,
    pub connected_at: f64,
    pub last_active: f64,
    pub said: String,
    pub said_at: f64,
    pub invited_at: f64,
    /// When words were last recognised, whomever they were for.
    pub words_at: f64,
    pub called_at: f64,
    /// A question with buttons that waits for him.
    pub question: Option<Rc<Question>>,
    /// The one watcher that mutes again after Haru's own report.
    pub remute_task: Option<Task>,
    voice_marks: VecDeque<f64>,
    /// When he started to say the utterance that is open.
    pub voiced_since: f64,
    /// The last frame that carried his voice.
    pub voiced_at: f64,
    /// The phone cancels her own voice with its playback reference.
    pub aecho: bool,
    /// ... and she comes out of a car's loudspeakers, of which its microphone hears something all the same.
    pub in_car: bool,
    pub side: SideTalk,
    /// What Haru is saying answers side talk.
    pub said_aside: bool,
    /// A conversation of Haru's is open (`haru is not None`).
    pub haru_open: bool,
    /// She speaks to people who are there: what is heard meanwhile is the room.
    pub speech: Option<Rc<speech::Speech>>,
    /// Made when the phone has said who it is.
    pub support: Option<Rc<support::Support>>,
    pub line: line::State,
    pub(crate) android_tasks: crate::android_tasks::Session,
    pub modes: haru::State,
    pub speaking: speak::State,
    pub hearing: hearing::State,
    pub asides: side_talk::State,
}

impl Phone {
    #[must_use]
    pub fn new(core: Rc<Core>, id: String, line: line::State, closing: &Cancel) -> Self {
        let now = core.clock.mono();
        Self {
            id,
            tasks: Rc::new(Tasks::new(closing)),
            mode: Mode::Idle,
            wake: true,
            location: None,
            device: String::new(),
            segments: Queue::bounded(SEGMENTS),
            vad: VadSegmenter::default(),
            turn: TurnClock::new(now),
            last_uplink: 0.0,
            assistant_text: String::new(),
            assistant_last_voice: 0.0,
            transcript: Vec::new(),
            assistant_recent: String::new(),
            close_after_speech: false,
            clip_playing: false,
            cut: false,
            on_clip: None,
            user_turns: 0,
            busy_actions: 0,
            state: State::Idle,
            context: Rc::default(),
            speak_lock: Turnstile::default(),
            held: false,
            wake_request: String::new(),
            early_held: false,
            transcribing: false,
            taking: Vec::new(),
            sentence: None,
            sounds: Sounds::default(),
            closed: false,
            connected_at: now,
            last_active: now,
            said: String::new(),
            said_at: f64::NEG_INFINITY,
            invited_at: f64::NEG_INFINITY,
            words_at: f64::NEG_INFINITY,
            called_at: f64::NEG_INFINITY,
            question: None,
            remute_task: None,
            voice_marks: VecDeque::new(),
            voiced_since: 0.0,
            voiced_at: 0.0,
            aecho: false,
            in_car: false,
            side: SideTalk::default(),
            said_aside: false,
            haru_open: false,
            speech: None,
            support: None,
            line,
            android_tasks: crate::android_tasks::Session::default(),
            modes: haru::State::default(),
            speaking: speak::State::default(),
            hearing: hearing::State::default(),
            asides: side_talk::State::default(),
            core,
        }
    }

    /// Whether she only listens, writes down and shows: nothing may sound, he may sit in a meeting.
    #[must_use]
    pub fn silent(&self) -> bool {
        self.support.as_ref().is_some_and(|support| support.on.get())
    }

    /// Whether he talks, has just talked, hears something or waits for something: work that can wait gives way
    /// (`tools/dance/learn.py` asks `/health`).
    #[must_use]
    pub fn busy(&self) -> bool {
        self.sounds.any()
            || self.busy_actions > 0
            || matches!(self.state, State::Thinking | State::Speaking)
            || self.core.clock.mono() - self.said_at < TALKED_S
            || self.support.as_ref().is_some_and(|support| support.busy(self.core.clock.wall()))
    }

    /// Her voice was heard at `at` (`_voice_marks.append`).
    pub fn voice_heard(&mut self, at: f64) {
        if self.voice_marks.len() >= VOICE_MARKS {
            self.voice_marks.pop_front();
        }
        self.voice_marks.push_back(at);
    }

    #[must_use]
    pub fn voice_marks(&self) -> &VecDeque<f64> {
        &self.voice_marks
    }

    /// `velody_spoke_around`: whether her own voice was heard in the [`ECHO_TAIL_S`] before `ended`, the moment the
    /// boss stopped speaking.
    pub fn velody_spoke_around(&mut self, ended: f64) -> bool {
        while self.voice_marks.front().is_some_and(|&mark| mark < ended - VOICE_KEPT_S) {
            self.voice_marks.pop_front();
        }
        self.voice_marks.iter().any(|&at| ended - ECHO_TAIL_S <= at && at <= ended + FRAME_SECONDS)
    }

    /// `music_playing`: something plays on the phone, a song or a video.
    #[must_use]
    pub fn music_playing(&self) -> bool {
        self.sounds.any()
    }

    /// Whether she has just spoken to people who are there: what is said to her now may come from one of them, and all
    /// of them hear the answer.
    #[must_use]
    pub fn has_guests(&self) -> bool {
        let now = self.core.clock.mono();
        self.context.borrow().guests.as_ref().is_some_and(|guests| guests.borrow().here(now))
    }

    /// Whether a question still waits for the boss's answer.
    #[must_use]
    pub fn question_waits(&self) -> bool {
        self.question.is_some()
    }

    /// Whether the live conversation is muted.
    #[must_use]
    pub fn quiet(&self) -> bool {
        self.held || self.clip_playing
    }

    /// He holds the screen of a phone without the playback reference, or in his car. It cannot tell her voice from his,
    /// so what he says over hers would be dropped as her echo: she keeps silent until he has let go.
    #[must_use]
    pub fn only_listens(&self) -> bool {
        self.turn.held == Some(true) && (!self.aecho || self.in_car)
    }

    /// Whether he is speaking, is just beginning to, or has spoken and it is not known yet what.
    #[must_use]
    pub fn boss_goes_on(&self) -> bool {
        let begins = self.vad.begins() && self.core.clock.mono() - self.last_uplink < 3.0 * FRAME_SECONDS;
        self.vad.active || begins || self.transcribing || !self.segments.is_empty()
    }

    /// Whether he may still go on with words of his, other than the request `but`.
    #[must_use]
    pub fn unsettled(&self, but: Option<&Rc<Handed>>) -> bool {
        self.sentence.as_ref().is_some_and(|sentence| {
            let sentence = sentence.borrow();
            sentence.rule.fresh || sentence.rule.handed.as_ref().is_some_and(|handed| but.is_none_or(|but| !Rc::ptr_eq(handed, but)))
        })
    }

    /// The mode as the rules of side talk tell it apart.
    #[must_use]
    pub fn side_mode(&self) -> velody_logic::side_talk::Mode {
        match self.mode {
            Mode::Tap => velody_logic::side_talk::Mode::Tap,
            Mode::Continuous => velody_logic::side_talk::Mode::Continuous,
            Mode::Idle => velody_logic::side_talk::Mode::Other,
        }
    }

    /// Whether something he has said may still reach the question that waits: it is being recognised or put together,
    /// or it has been handed over, as another request than `but`, and not passed on. What she began to read meanwhile it
    /// would cut short, and an order counts as read when she has begun it twice.
    #[must_use]
    pub fn words_on_their_way(&self, but: Option<&Rc<Handed>>) -> bool {
        self.transcribing
            || !self.segments.is_empty()
            || self.sentence.as_ref().is_some_and(|sentence| sentence.borrow().rule.fresh)
            || self.taking.iter().any(|handed| but.is_none_or(|but| !Rc::ptr_eq(handed, but)) && !handed.withdrawn())
    }

    /// `stop_clip`: the clip that plays is cut.
    pub fn stop_clip(&mut self) {
        self.cut = true;
    }
}

/// `_spawn`: a task that ends with the line. `body` gets the phone.
pub(crate) fn spawn<F>(phone: &PhoneRef, name: &'static str, body: impl FnOnce(PhoneRef) -> F) -> Task
where
    F: Future<Output = Result<(), Stop>> + 'static,
{
    let tasks = Rc::clone(&phone.borrow().tasks);
    let phone = Rc::clone(phone);
    tasks.spawn(name, |_| body(phone))
}
