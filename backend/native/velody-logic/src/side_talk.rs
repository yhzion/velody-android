//! Who the boss is talking to while the conversation is open (`side_talk.py`): all that is decided before and after a model
//! is asked. The asking, the waiting and the captions are the caller's: it is told what to do by `Phone::orders`.

use crate::phrases::Patterns;
use crate::py::{
    diff, num,
    re::{Flags, Re},
    text, value,
};
use crate::voice_gateway::turns::TurnClock;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::VecDeque;

pub const FOLLOW_S: f64 = 8.0; // words that begin this soon after her voice, or after his own words to her, go on with that talk
pub const ANSWER_S: f64 = 30.0; // the first words this soon after a question of hers answer it
pub const PRESS_S: f64 = 10.0; // the first words after the orb are for her
pub const OPENED_S: f64 = 60.0; // ... and most likely still when he takes his time, unless the router says otherwise
pub const EAR_S: f64 = 0.6; // the ear answers in 0.27 s; later than this the router does not wait for it
pub const EAR_ASIDE_S: f64 = 2.0; // ... but while they talk among themselves it does; and no answer that takes longer is of any use
pub const WAIT_FRAMES: usize = 38; // five seconds of Haru's voice wait for the router
pub const OPENS_S: f64 = 0.3; // the voice detector tells so long after its first sound that somebody speaks
pub const UNKNOWN_S: f64 = 4.0; // a sound without words is no request
pub const MERGING_S: f64 = 2.0; // words not handed over so long after they were recognised never will be: a phantom, her own echo
const SUNG_BEFORE_S: f64 = 1.0; // around the moment in which he is to sing: he may be early,
const SUNG_AFTER_S: f64 = 5.0; // and goes on shouting for a while
const FOLLOWS: &str = "follows after";
const THE_ROUTER: &str = "the router";
const NO_TALK: &str = "no side talk lately";
const A_YES: &str = "a yes or a no";
const THE_EAR: &str = "the ear";
const RECENT: usize = 8;
/// Words that tell nothing of what is talked about.
const ANY_TALK: &[&str] = &[
    "지금", "오늘", "내일", "모레", "어제", "이번", "저번", "다음", "아까", "이제", "요즘", "여기", "거기", "저기", "이거", "그거", "저거",
    "이것", "그것", "진짜", "정말", "그냥", "조금", "너무", "우리", "나는", "내가", "네가", "니가", "그건", "이건", "저건", "그게", "이게",
    "저게", "그런", "이런", "그래", "아니", "근데", "그리", "그럼", "하고", "해서", "에서", "으로",
];
const WISH: &str = concat!(
    r"(?:번역|글자|글씨|자막|가사|배경|그림|화면|색).*(?:좋겠|싶|빼|없애|바꿔|바꾸|줄여|키워|크게|작게|밝|어둡|어두|안보|안나|보여(?:줘|달|줄)|너무(?:커|크|작|많|진|흐)|커졌|커서|작아|(?:해|으로|만)써?(?:줘|달)|치워|지워|초기화|가리|가려)",
    r"|(?:니가|네가|너|벨로디)(?:가|좀|앞에?서?|자꾸|다)*(?:가리|가려|비켜)|앞[에을]서?(?:좀|다|자꾸)*(?:가리|가려|치워)|^(?:다시|그냥|화면)*(?:원래대로|처음(?:처럼|대로))(?:다시|좀)*(?:해|돌려|바꿔|보여)?(?:놔|줘|줄래)?$",
);

/// The patterns of this module and of `phrases`.
pub struct Rules {
    phrases: Patterns,
    wish: Re,
    play: Re,
    order: Re,
    short: Re,
    yes: Re,
    asks: Re,
    tells: Re,
    shout: Re,
}

fn found(re: &Re, words: &str) -> bool {
    matches!(re.search(words), Ok(Some(_)))
}

fn whole(re: &Re, words: &str) -> bool {
    matches!(re.fullmatch(words), Ok(Some(_)))
}

impl Rules {
    pub fn load() -> Result<Rules, String> {
        let re = |pattern: &str| Re::new(pattern, Flags::EMPTY).map_err(|wrong| wrong.to_string());
        Ok(Rules {
            phrases: Patterns::load()?,
            wish: re(WISH)?,
            // with the router, a clear wish for music: "들어가죠" is none
            play: re(
                r"틀어|틀자|틀래|틀까|들려|골라|불러|들을|듣자|듣고싶|들어줘|들어볼|들어보자|재생|플레이|신청곡|다음곡|노래|음악|안무|챌린지|앨범|차트",
            )?,
            // beside `requests`; of tabs nobody speaks but to her
            order: re(r"줄수있|꺼(?:져|버려)?$|그만(?:해|하자|틀어)?$|(?:탭|세션).*(?:해|시켜|둬|돌려)$")?,
            // after a tap nobody needs to ask whom that is for
            short: re(
                r"다음|이전|정지|멈춰|잠깐만?|계속|다시|취소|종료|(?:소리|볼륨)(?:좀|더)*(?:줄여|키워|낮춰|높여|올려|내려|크게|작게)(?:봐|줘)?",
            )?,
            // ... nor that, but anybody says it to anybody
            yes: re(r"응|네|넵|예|그래|좋아|아니|아니요|아니오|아뇨")?,
            // questions by their form, beside `asks`
            asks: re(
                r"얼마|어떠|(?:있|없|했|됐|갔|왔|이|하|되|가|오|크|맞|좋|았|었|겠|거)(?:니|냐)$|(?:있|없|했|됐|갔|왔|었|았)나$|(?:는|은|인)가$|[을할갈될올]까$",
            )?,
            // what he does right now, told after her answer: "CGV로 가고 있어"
            tells: re(r"고있(?:어|어요|는중이야)$")?,
            shout: re(
                r"(?:예+|에+|네+|와+|우와+|워+|오+|우+|아+|야+|호+|헤이+|꺄+|앗싸|최고|좋아|yeah|yes|ye|oh|ooh|woo+|whoa|wow|hey|ho|ah)+",
            )?,
        })
    }

    fn normalize(&self, words: &str) -> String {
        self.phrases.normalize(words)
    }

    fn same(&self, one: &str, other: &str) -> bool {
        self.normalize(one) == self.normalize(other)
    }

    /// Words as their single sounds, so that a syllable that was heard a little otherwise is still nearly the same.
    pub fn sounds(&self, words: &str) -> String {
        let folded = self.normalize(words);
        text::normalize("NFD", &folded).unwrap_or(folded)
    }

    /// Whether words that were heard while he was to sing are that song: `Some(true)`, `Some(false)` for an order,
    /// `None` when only somebody who understands them can tell.
    pub fn sung(&self, words: &str, line: &str, lines: &[String], calls: &[String]) -> Option<bool> {
        let said = self.normalize(words);
        let all = || std::iter::once(line).chain(lines.iter().map(String::as_str));
        if said.chars().count() >= 4 && all().any(|line| self.normalize(line) == said) {
            return Some(true); // "멈춰 줘" is no order when that is the line
        }
        if self.phrases.called(words) || self.phrases.requests(words) || self.phrases.withdraws(words) || found(&self.order, &said) {
            return Some(false);
        }
        let known: Vec<Vec<char>> = all()
            .chain(calls.iter().map(String::as_str))
            .flat_map(text::split)
            .filter(|word| !self.normalize(word).is_empty())
            .map(|word| self.sounds(word).chars().collect())
            .collect();
        let song: String = known.iter().flatten().collect();
        let his = |word: &str| {
            let w = self.sounds(word);
            if w.is_empty() || whole(&self.shout, &self.normalize(word)) {
                return true;
            }
            let chars: Vec<char> = w.chars().collect();
            chars.len() >= 4 && song.contains(&w) || known.iter().any(|k| diff::Matcher::new(&chars, k, true).ratio() >= 0.75)
        };
        text::split(words).into_iter().all(his).then_some(true)
    }
}

/// What tells that words are for her; `Nothing` while nothing does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Why {
    #[default]
    Nothing,
    /// "follows after 1.2 s": nothing but the moment.
    Follows(String),
    NoTalk,
    Router,
    Ear,
    /// A lone yes or no in a tap.
    Yes,
    Other(Cow<'static, str>),
}

impl Why {
    pub fn as_str(&self) -> &str {
        match self {
            Why::Nothing => "",
            Why::Follows(words) => words,
            Why::NoTalk => NO_TALK,
            Why::Router => THE_ROUTER,
            Why::Ear => THE_EAR,
            Why::Yes => A_YES,
            Why::Other(words) => words,
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Why::Nothing
    }

    fn follows(&self) -> bool {
        matches!(self, Why::Follows(_))
    }
}

impl From<&str> for Why {
    fn from(words: &str) -> Why {
        match words {
            "" => Why::Nothing,
            NO_TALK => Why::NoTalk,
            THE_ROUTER => Why::Router,
            THE_EAR => Why::Ear,
            A_YES => Why::Yes,
            _ if words.starts_with(FOLLOWS) => Why::Follows(words.to_owned()),
            _ => Why::Other(Cow::Owned(words.to_owned())),
        }
    }
}

fn told(words: &'static str) -> Why {
    Why::Other(Cow::Borrowed(words))
}

/// The question to the ear about some words, while there is one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    Waiting,
    Answered,
}

/// What was said in one go, until it is known whom it was for.
#[derive(Clone, Debug)]
pub struct Words {
    /// The caller's name for them, in orders.
    pub id: u64,
    pub began: f64,
    /// When the last of them were recognised.
    pub heard_at: f64,
    pub why: Why,
    /// ... and no model has a say in it.
    pub sure: bool,
    /// What the ear made of them, for the log.
    pub ear: String,
    /// As it was handed over.
    pub text: String,
    /// Its line in the conversation.
    pub line: Option<u64>,
    /// The caption still has to be put up,
    pub show: bool,
    /// and can be taken down again.
    pub unshow: bool,
    pub asked: Option<Asked>,
    /// The words the question was about.
    pub asked_about: String,
    /// The ear took them for somebody else's,
    pub denied: bool,
    /// for hers,
    pub heard: bool,
    /// or was asked and has given no answer.
    pub unanswered: bool,
    /// They came right after her answer.
    pub followed: bool,
    /// Said while she was speaking: what she says is no answer to them.
    pub into_hers: bool,
    /// Her last voice when they began: what she says to them afterwards does not make them follow her.
    pub heard_her: f64,
    /// Whether they are for her has been decided.
    pub known: bool,
}

impl Words {
    pub fn new(id: u64, began: f64, heard_at: f64) -> Words {
        Words {
            id,
            began,
            heard_at,
            why: Why::Nothing,
            sure: false,
            ear: String::new(),
            text: String::new(),
            line: None,
            show: false,
            unshow: false,
            asked: None,
            asked_about: String::new(),
            denied: false,
            heard: false,
            unanswered: false,
            followed: false,
            into_hers: false,
            heard_her: f64::NEG_INFINITY,
            known: false,
        }
    }

    /// Whether nothing but the moment tells that they are for her.
    pub fn weak(&self) -> bool {
        matches!(self.why, Why::Nothing | Why::NoTalk | Why::Follows(_))
    }

    fn asking(&self) -> bool {
        self.asked == Some(Asked::Waiting)
    }
}

/// A line of the conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub id: u64,
    pub role: String,
    pub text: String,
}

/// The moment in which he is asked to sing.
#[derive(Clone, Debug, Deserialize)]
pub struct Sing {
    pub track_id: String,
    pub from: f64,
    pub till: f64,
    pub words: String,
    pub lines: Vec<String>,
    pub calls: Vec<String>,
}

/// The song on the phone, where it is in seconds, and when that was.
#[derive(Clone, Debug, PartialEq)]
pub struct Playing {
    pub track_id: String,
    pub place: f64,
    pub at: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    Tap,
    Continuous,
    #[default]
    Other,
}

/// What the caller has to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Order {
    /// What she is saying may be no answer to him after all: the rest of it waits.
    WithholdHaru,
    /// Ask the ear about `asked_about` of these words, with `ear_turns`, and tell `ear_says`.
    Ask(u64),
    StopAsking(u64),
    Show(u64),
    Unshow(u64),
    /// Write them to the memory.
    Keep(u64),
    /// Call `settled` once his sentence is over; not at all when he goes on with it.
    HersWhenOver(u64),
    /// Call `judged` once his sentence is over.
    JudgeWhenOver {
        text: String,
        kind: String,
    },
}

/// What `SideTalk` reads of its phone, and what it changes there.
#[derive(Clone, Debug)]
pub struct Phone {
    pub mode: Mode,
    /// A question with buttons is up,
    pub question: bool,
    /// and still waits for his answer.
    pub question_waits: bool,
    pub has_guests: bool,
    /// Whether Haru speaks now.
    pub haru_speaks: bool,
    pub music_playing: bool,
    pub boss_goes_on: bool,
    /// The voice detector: one more voiced frame opens an utterance, or one is open.
    pub voice_begins: bool,
    pub voice_active: bool,
    /// Whether there is an ear to ask.
    pub has_ear: bool,
    pub said: String,
    pub said_at: f64,
    pub assistant_last_voice: f64,
    pub words_at: f64,
    pub utterance_began: f64,
    pub invited_at: f64,
    pub transcript: Vec<Line>,
    pub assistant_text: String,
    /// What Haru is saying answers side talk.
    pub said_aside: bool,
    pub turn: TurnClock,
    pub sing: Option<Sing>,
    pub orders: Vec<Order>,
}

/// One moment: when it is, and what a rule of it may look at and change.
pub struct Now<'a> {
    pub at: f64,
    pub rules: &'a Rules,
    pub phone: &'a mut Phone,
}

/// What `sings` says before anybody is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sings {
    /// It is the song, or his joy about it.
    Song,
    Request,
    /// Ask a model; no answer is taken for a request.
    Ask,
}

/// What `lets_in` says before the ear is waited for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Before {
    /// The router may read them.
    Read,
    /// Wait for the ear, for so long at most (`None`: until it answers), then ask `lets_in`.
    Wait(Option<f64>),
    /// There is nothing to wait for: ask `lets_in`.
    Decide,
}

/// The kinds of words that the router tells.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Aside,
    Wish,
    Music,
    Play,
    Chat,
    /// Only when they ask for something by their form.
    LookedUp,
    /// What the router may not take for his by itself.
    Works,
    Other,
}

impl From<&str> for Kind {
    fn from(word: &str) -> Kind {
        match word {
            "none" => Kind::Aside,
            "wish" => Kind::Wish,
            "music" => Kind::Music,
            "play" => Kind::Play,
            "chat" => Kind::Chat,
            "research" | "recall" | "explain" | "unable" => Kind::LookedUp,
            "agent" | "job" | "allow" | "dev" | "song" | "archive" | "later" => Kind::Works,
            _ => Kind::Other,
        }
    }
}

/// Where words were taken from.
enum Place {
    Speaking,
    Waiting(usize),
    Unsettled(usize),
    Stray,
}

/// The last few texts.
fn remember(texts: &mut VecDeque<String>, words: String) {
    if texts.len() >= RECENT {
        texts.pop_front();
    }
    texts.push_back(words);
}

/// Tells for one phone what is said to Velody.
#[derive(Clone, Debug)]
pub struct SideTalk {
    /// What he is saying now.
    pub speaking: Option<Words>,
    /// Handed over; the router has not told yet.
    pub waiting: Vec<Words>,
    /// For her without doubt, but he may still go on with them.
    pub unsettled: Vec<Words>,
    /// Given up while the ear was still asked about them.
    stray: Vec<Words>,
    /// Since when they talk among themselves.
    pub aside_at: Option<f64>,
    /// His last words to her.
    pub for_her_at: f64,
    /// When the last words that turned out to be for her were recognised.
    pub spoke_at: f64,
    pub pressed_at: f64,
    /// What he has said before is not said to her because of that.
    pub unmuted_at: f64,
    /// What he begins to say between these is said while he holds the screen.
    pub held_from: f64,
    pub held_till: f64,
    /// He has tapped, and no word of his request has been recognised yet.
    pub tapped: bool,
    /// When the first sentence after the tap began.
    pub request_began: Option<f64>,
    /// When it was last clear, by more than the moment, that he speaks to her.
    pub told_at: f64,
    /// Words in a tap that were not for her.
    pub refused: VecDeque<String>,
    /// Words that nothing but the router took for hers.
    pub doubtful: VecDeque<String>,
    pub playing: Option<Playing>,
    last_id: u64,
}

impl Default for SideTalk {
    fn default() -> SideTalk {
        SideTalk {
            speaking: None,
            waiting: Vec::new(),
            unsettled: Vec::new(),
            stray: Vec::new(),
            aside_at: None,
            for_her_at: f64::NEG_INFINITY,
            spoke_at: f64::NEG_INFINITY,
            pressed_at: f64::NEG_INFINITY,
            unmuted_at: f64::NEG_INFINITY,
            held_from: f64::NEG_INFINITY,
            held_till: f64::NEG_INFINITY,
            tapped: false,
            request_began: None,
            told_at: f64::NEG_INFINITY,
            refused: VecDeque::new(),
            doubtful: VecDeque::new(),
            playing: None,
            last_id: 0,
        }
    }
}

impl SideTalk {
    fn name(&mut self) -> u64 {
        self.last_id = self.last_id.wrapping_add(1);
        self.last_id
    }

    /// The conversation is opened, or changed with the orb: he turns to her.
    pub fn begins(&mut self, now: &Now<'_>, reason: &str) {
        let at = now.at;
        if reason == "orb_hold" {
            if self.held_till < f64::INFINITY {
                (self.held_from, self.held_till) = (at, f64::INFINITY);
            }
            return;
        }
        self.held_till = self.held_till.min(at);
        self.aside_at = None;
        (self.tapped, self.request_began) = (now.phone.mode == Mode::Tap, None);
        if reason == "orb_unmute" {
            (self.pressed_at, self.unmuted_at) = (at, at);
            return;
        }
        self.for_her_at = at;
        if reason.starts_with("orb") {
            self.pressed_at = at;
        }
    }

    /// Whether he held the screen at that moment.
    pub fn held(&self, at: f64) -> bool {
        self.held_from <= at && at < self.held_till
    }

    /// Whether the exchange is a tap, which is for one request, and not a hold.
    pub fn one_request(&self, mode: Mode) -> bool {
        mode == Mode::Tap && self.held_till < f64::INFINITY
    }

    /// The phone reports where its song is, four times a second. `Err`: the name of what Python raises.
    pub fn plays(&mut self, at: f64, report: &Map<String, Value>) -> Result<(), &'static str> {
        if !report.get("playing").is_some_and(value::truthy) {
            self.playing = None;
            return Ok(());
        }
        let place = match report.get("position_ms").filter(|place| value::truthy(place)) {
            None => 0.0,
            Some(Value::String(place)) => num::float_of(place).map_err(|_wrong| "ValueError")?,
            Some(place) => value::number(place).ok_or("TypeError")?,
        };
        let track_id = value::str(report.get("track_id").unwrap_or(&Value::Null));
        self.playing = Some(Playing { track_id, place: place / 1000.0, at });
        Ok(())
    }

    /// The moment in which he is asked to sing, if that was at `at`.
    pub fn to_sing<'s>(&self, sing: Option<&'s Sing>, at: f64) -> Option<&'s Sing> {
        let (sing, playing) = (sing?, self.playing.as_ref()?);
        let place = playing.place + at - playing.at;
        (playing.track_id == sing.track_id && sing.from - SUNG_BEFORE_S <= place && place <= sing.till + SUNG_AFTER_S).then_some(sing)
    }

    /// Whether `text` is what she has asked him to sing, or his joy about it, as far as can be told without a model.
    pub fn sings(&self, rules: &Rules, phone: &Phone, text: &str, began: f64, can_ask: bool) -> Sings {
        let Some(sing) = self.to_sing(phone.sing.as_ref(), began) else { return Sings::Request };
        if phone.mode != Mode::Continuous || phone.question || rules.phrases.match_stop(text) {
            return Sings::Request;
        }
        match rules.sung(text, &sing.words, &sing.lines, &sing.calls) {
            Some(true) => Sings::Song,
            None if can_ask => Sings::Ask,
            Some(false) | None => Sings::Request,
        }
    }

    /// `text` is what has been recognised so far of what he is saying. Lets Haru answer as soon as it is for her.
    pub fn hears(&mut self, now: &mut Now<'_>, text: &str, began: f64) {
        let at = now.at;
        let goes_on = |words: &Words| {
            !(at - words.heard_at > MERGING_S && began > words.heard_at
                // what comes after his request is no part of it
                || Some(words.began) == self.request_began && self.request_began != Some(began))
        };
        let mut words = match self.speaking.take() {
            Some(words) if goes_on(&words) => words,
            old => {
                self.stray.extend(old.filter(Words::asking));
                let mut words = Words::new(self.name(), began, at);
                (words.into_hers, words.heard_her) = (now.phone.haru_speaks, now.phone.assistant_last_voice);
                words
            }
        };
        words.heard_at = at;
        if words.why == Why::Ear && !now.rules.same(text, &words.asked_about) {
            // Its yes was about fewer words: "고마워." alone is said to her, "고마워. 나는 설거지하고 누워 있을게" is not (1.2.0).
            words.why = Why::Nothing;
            if !words.into_hers {
                now.phone.orders.push(Order::WithholdHaru); // what she has begun to say to the first words waits for the new verdict
            }
        }
        let weighed_from = if self.held(began) { began } else { words.began };
        self.weigh(now, &mut words, text, weighed_from);
        if !words.weak() {
            Self::invite(now);
            self.tell_of(now, &words);
        } else if !now.phone.has_ear {
            self.no_ear(now, &mut words);
        } else {
            self.ask(now, &mut words, text);
        }
        self.speaking = Some(words);
    }

    fn ask(&mut self, now: &mut Now<'_>, words: &mut Words, text: &str) {
        if words.asked.is_some() {
            if now.rules.same(text, &words.asked_about) {
                return; // the look ahead has read the whole sentence already: asking again would only start the wait anew
            }
            now.phone.orders.push(Order::StopAsking(words.id));
        }
        text.clone_into(&mut words.asked_about); // what it has said was about other words
        (words.heard, words.denied, words.unanswered) = (false, false, false);
        words.asked = Some(Asked::Waiting);
        now.phone.orders.push(Order::Ask(words.id));
    }

    /// What tells without a model that `text` is for her, and whether that is certain.
    pub fn evidence(&mut self, now: &Now<'_>, text: &str, began: f64, heard_her: Option<f64>) -> (Why, bool) {
        let (rules, phone) = (now.rules, &*now.phone);
        let tap = phone.mode == Mode::Tap;
        if self.held(began) {
            return (told("he holds the screen"), true);
        }
        if tap && phone.has_guests {
            return (told("she has just spoken to them"), true);
        }
        if tap && self.tapped {
            (self.tapped, self.request_began) = (false, Some(began));
        }
        if tap && self.request_began == Some(began) {
            return (told("he pressed or called"), true);
        }
        if rules.phrases.called(text) {
            return (told("her name"), true);
        }
        if phone.question {
            return (told("her question waits"), true);
        }
        let pressed = self.pressed_at >= self.for_her_at && began >= self.unmuted_at;
        if pressed && began - self.pressed_at < PRESS_S {
            return (told("the orb was pressed"), true);
        }
        if rules.phrases.match_stop(text) {
            return (told("a goodbye"), true);
        }
        if pressed && self.aside_at.is_none() && began - self.pressed_at < OPENED_S {
            return (told("the first words after the orb"), false);
        }
        let plain = rules.normalize(text);
        if rules.phrases.requests(text) || found(&rules.order, &plain) {
            return (told("an order"), false);
        }
        let one_request = self.one_request(phone.mode);
        if one_request && whole(&rules.short, &plain) {
            return (told("a word for her"), false);
        }
        let voice = heard_her.unwrap_or(phone.assistant_last_voice); // her voice before these words began
        if (phone.question_waits || text::rstrip(&phone.said).ends_with('?')) && self.for_her_at < phone.said_at && began - voice < ANSWER_S
        {
            return (told("the first words after her question"), false);
        }
        if one_request && whole(&rules.yes, &plain) {
            return (Why::Yes, false);
        }
        let talked = voice.max(self.for_her_at);
        if self.aside_at.is_some_and(|aside| phone.said_at < aside) || phone.music_playing {
            return (Why::Nothing, false);
        }
        if began - talked < FOLLOW_S {
            return (Why::Follows(format!("{FOLLOWS} {} s", num::fixed((began - talked).max(0.0), 1))), false);
        }
        (Why::Nothing, false)
    }

    /// Takes what tells without a model that `words` are for her. That she has just spoken does not count again for words the
    /// ear has refused.
    pub fn weigh(&mut self, now: &Now<'_>, words: &mut Words, text: &str, began: f64) {
        if words.sure {
            return;
        }
        let (why, sure) = self.evidence(now, text, began, Some(words.heard_her));
        words.sure = sure;
        if words.denied && why.follows() && now.rules.same(text, &words.asked_about) {
            words.followed = true;
        } else if !why.is_empty() {
            words.why = why;
        }
    }

    /// The lines that the ear is asked with: the last four, while the talk is recent.
    pub fn ear_turns<'p>(&self, now_at: f64, phone: &'p Phone) -> &'p [Line] {
        let recent = now_at - phone.assistant_last_voice.max(self.for_her_at) < 60.0;
        let from = if recent { phone.transcript.len().saturating_sub(4) } else { phone.transcript.len() };
        phone.transcript.get(from..).unwrap_or_default()
    }

    /// The ear has answered, or has not: `Err` with the name of what went wrong. It was asked at `started`.
    pub fn ear_says(&mut self, now: &mut Now<'_>, id: u64, answer: Result<bool, &str>, started: f64) {
        let Some((mut words, place)) = self.take(id) else { return };
        words.asked = Some(Asked::Answered);
        match answer {
            Err(wrong) => {
                words.ear = format!("no answer from the ear ({wrong})");
                self.no_ear(now, &mut words);
            }
            Ok(for_her) => {
                let said = if for_her { "yes" } else { "no" };
                words.ear = format!("the ear says {said} in {} s", num::fixed(now.at - started, 2));
                (words.heard, words.denied) = (for_her, !for_her);
                if for_her {
                    self.tell_of(now, &words);
                    Self::invite(now);
                    Self::believe(now, &mut words, Why::Ear);
                } else if !words.why.is_empty() && words.weak() && !words.known {
                    words.followed = words.why != Why::NoTalk;
                    words.why = Why::Nothing;
                    if !words.into_hers {
                        now.phone.orders.push(Order::WithholdHaru);
                    }
                }
            }
        }
        self.put(words, place);
    }

    fn take(&mut self, id: u64) -> Option<(Words, Place)> {
        if let Some(words) = self.speaking.take_if(|words| words.id == id) {
            return Some((words, Place::Speaking));
        }
        if let Some(n) = self.waiting.iter().position(|words| words.id == id) {
            return Some((self.waiting.remove(n), Place::Waiting(n)));
        }
        if let Some(n) = self.unsettled.iter().position(|words| words.id == id) {
            return Some((self.unsettled.remove(n), Place::Unsettled(n)));
        }
        let n = self.stray.iter().position(|words| words.id == id)?;
        Some((self.stray.remove(n), Place::Stray))
    }

    fn put(&mut self, words: Words, place: Place) {
        match place {
            Place::Speaking => self.speaking = Some(words),
            Place::Waiting(n) => self.waiting.insert(n, words),
            Place::Unsettled(n) => self.unsettled.insert(n, words),
            Place::Stray => {}
        }
    }

    /// Nobody can be asked about them.
    pub fn no_ear(&mut self, now: &mut Now<'_>, words: &mut Words) {
        words.unanswered = true;
        if !words.why.is_empty() {
            Self::invite(now);
        }
        if self.aside_at.is_none() {
            self.tell_of(now, words);
            Self::believe(now, words, Why::NoTalk);
        }
    }

    /// Before the router reads words that were handed over. In a tap that has had its request, what only follows her answer
    /// waits for the ear.
    pub fn lets_in_before(&self, mode: Mode, id: u64) -> Before {
        let words = self.waiting.iter().chain(&self.unsettled).find(|words| words.id == id);
        match words {
            _ if !self.one_request(mode) => Before::Read,
            Some(words) if !words.weak() => Before::Read,
            Some(words) if words.asking() => Before::Wait(self.aside_at.is_none().then_some(EAR_S)),
            _ => Before::Decide,
        }
    }

    /// Whether the router is to read the words, after `lets_in_before` and the wait.
    pub fn lets_in(&mut self, now: &mut Now<'_>, id: u64, text: &str) -> bool {
        let Some(words) = self.waiting.iter().chain(&self.unsettled).find(|words| words.id == id && !words.known) else {
            return !self.refused.iter().any(|one| one == text);
        };
        if words.denied || words.why.is_empty() && self.aside_at.is_some() {
            let text = words.text.clone();
            self.refuse(now, text);
            return false;
        }
        true
    }

    /// What was said in a tap after its request is not for her.
    pub fn refuse(&mut self, now: &mut Now<'_>, text: String) {
        remember(&mut self.refused, text.clone());
        self.judged(now, &text, "none");
    }

    /// He speaks to her: that keeps a tap open, and she falls silent for it. The answer to `words` may have begun before all
    /// is known about them: they do not cut that short, only what he says after its beginning does.
    pub fn tell_of(&mut self, now: &mut Now<'_>, words: &Words) {
        if words.why != Why::Yes {
            self.told_at = self.told_at.max(words.heard_at); // a lone yes cuts nothing when she has asked nothing
        }
        now.phone.turn.user_voice(now.at);
    }

    /// Whether a sound of the utterance that `began` then is a sign of him: in a tap only until his request is over.
    pub fn counts(&self, at: f64, phone: &Phone, began: f64) -> bool {
        if !self.one_request(phone.mode) || phone.has_guests {
            return true;
        }
        if self.tapped { at - self.for_her_at < PRESS_S } else { self.request_began == Some(began) }
    }

    /// Whether what is being said, or has just been, may still be for her, in a tap that would be over `until` then: a
    /// sentence of his that has begun in time is heard.
    pub fn holds(&self, at: f64, phone: &Phone, until: f64) -> bool {
        let words = self
            .speaking
            .as_ref()
            .filter(|words| at - words.heard_at <= MERGING_S || phone.boss_goes_on && words.heard_at >= phone.utterance_began);
        if self.waiting.iter().any(|words| !words.known && !words.denied) {
            return true;
        }
        if phone.voice_begins && !phone.voice_active && at <= until + OPENS_S {
            return true;
        }
        if phone.boss_goes_on && phone.utterance_began <= until + OPENS_S {
            // or what he has said is being recognised; the ear may have refused a piece of it: the whole is his to finish
            return words.is_some() || at - phone.utterance_began < UNKNOWN_S;
        }
        words.is_some_and(|words| words.began <= until + OPENS_S && !words.denied)
    }

    /// Whether the ear has yet to tell whom the last words were for.
    pub fn weighing(&self, at: f64) -> bool {
        self.open_words(at).any(|words| words.weak() && words.asking())
    }

    /// Whether they talk among themselves in a tap that has had its request: she waits for no pause of theirs.
    pub fn others_talk(&self, at: f64, mode: Mode) -> bool {
        let words = self.speaking.as_ref().filter(|words| at - words.heard_at < MERGING_S);
        self.one_request(mode) && (self.aside_at.is_some() || words.is_some_and(|words| words.denied)) && words.is_none_or(Words::weak)
    }

    /// When he last said something that is for her, or may be: to that she owes an answer.
    pub fn last_words(&self, words_at: f64) -> f64 {
        if self.aside_at.is_some_and(|aside| aside >= words_at) { self.spoke_at } else { words_at }
    }

    pub fn turned_to_her(&self) -> bool {
        self.speaking.as_ref().is_some_and(|words| !words.why.is_empty())
    }

    /// Whether `text` is for her with enough certainty to work for him, or to ask him for his leave.
    pub fn vouches(&self, mode: Mode, text: &str) -> bool {
        match self.waiting.iter().find(|words| words.text == text) {
            Some(words) => self.vouched(mode, words),
            None => !self.doubtful.iter().any(|one| one == text),
        }
    }

    /// An ear that gives no answer takes nothing from him, but in a tap in which they talk among themselves.
    pub fn vouched(&self, mode: Mode, words: &Words) -> bool {
        words.sure
            || words.heard
            || !words.weak() && words.why != Why::Router
            || words.unanswered && !(self.one_request(mode) && self.aside_at.is_some())
    }

    pub fn believe(now: &mut Now<'_>, words: &mut Words, why: Why) {
        if words.known || !words.why.is_empty() {
            return;
        }
        words.why = why;
        Self::invite(now);
        if words.show {
            words.show = false;
            now.phone.orders.push(Order::Show(words.id));
        }
    }

    pub fn invite(now: &mut Now<'_>) {
        now.phone.invited_at = now.at;
    }

    /// Whether what Haru says now may be the answer to something that turns out to be for her.
    pub fn undecided(&self, at: f64) -> bool {
        self.weighing(at) || self.open_words(at).any(|words| words.why.is_empty())
    }

    /// What the router has not read yet. What Haru says to it is written down after it.
    pub fn open_words(&self, at: f64) -> impl Iterator<Item = &Words> {
        self.waiting.iter().chain(self.speaking.as_ref().filter(move |words| at - words.heard_at < MERGING_S))
    }

    /// `text` goes to the router, as line `line` of the conversation; its caption goes up and it is written down when it is
    /// known that it is for her. `typed`: it did not come through the microphone. Returns the name of the words, and the
    /// words themselves when they are done with already.
    pub fn handed_over(
        &mut self,
        now: &mut Now<'_>,
        text: &str,
        line: u64,
        typed: bool,
        unshow: bool,
        sentence_over: bool,
    ) -> (u64, Option<Words>) {
        let at = now.at;
        let mut words = if typed {
            let mut words = Words::new(self.name(), at, at);
            (words.why, words.sure) = (told("typed"), true);
            words
        } else {
            let mut words = self.speaking.take().unwrap_or_else(|| {
                let mut words = Words::new(self.name(), at, at);
                words.heard_her = now.phone.assistant_last_voice;
                words
            });
            let began = words.began;
            self.weigh(now, &mut words, text, began);
            words
        };
        self.refused.retain(|one| one != text); // he says it now, whoever has said it before
        self.doubtful.retain(|one| one != text);
        text.clone_into(&mut words.text);
        (words.line, words.show, words.unshow) = (Some(line), true, unshow);
        if !words.why.is_empty() {
            words.show = false;
            now.phone.orders.push(Order::Show(words.id));
        }
        let id = words.id;
        if !words.sure {
            self.waiting.push(words);
        } else if sentence_over {
            return (id, Some(self.for_her(now, words)));
        } else {
            // He may go on with his sentence: until it is over nothing is written down, and he has not turned to her.
            self.unsettled.push(words);
            now.phone.orders.push(Order::HersWhenOver(id));
        }
        (id, None)
    }

    /// His sentence is over: words that were for her without doubt are written down.
    pub fn settled(&mut self, now: &mut Now<'_>, id: u64) {
        if let Some(n) = self.unsettled.iter().position(|words| words.id == id) {
            let words = self.unsettled.remove(n);
            self.for_her(now, words);
        }
    }

    /// He goes on, and `line` was only the beginning. What she has `answered` of it was for her; else it is forgotten.
    pub fn taken_back(&mut self, now: &mut Now<'_>, line: u64, answered: bool) {
        let gone: Vec<u64> =
            self.waiting.iter().chain(&self.unsettled).filter(|words| words.line == Some(line)).map(|words| words.id).collect();
        for id in gone {
            let Some((mut words, _)) = self.take(id) else { continue };
            if answered {
                self.for_her(now, words);
            } else {
                self.forget(now, &mut words);
            }
        }
    }

    pub fn forget(&mut self, now: &mut Now<'_>, words: &mut Words) {
        self.waiting.retain(|one| one.id != words.id);
        self.unsettled.retain(|one| one.id != words.id);
        if words.asking() {
            now.phone.orders.push(Order::StopAsking(words.id));
        }
        words.known = true;
    }

    /// Once the router has read `text`, after the wait that `awaits_ear` asks for: the answer, when something tells already
    /// that the words are for her and it need not wait for the end of his sentence. `None`: await that, then `judged`.
    pub fn reads(&mut self, now: &mut Now<'_>, text: &str, kind: &str, sentence_over: bool) -> Option<bool> {
        let Some(n) = self.waiting.iter().position(|words| words.text == text) else {
            return Some(!self.refused.iter().any(|one| one == text));
        };
        if sentence_over || !self.waiting.get(n).is_some_and(|words| self.hers(now.rules, now.phone, words, kind)) {
            return None;
        }
        if let Some(words) = self.waiting.get_mut(n) {
            Self::believe(now, words, Why::Router);
        }
        now.phone.orders.push(Order::JudgeWhenOver { text: text.to_owned(), kind: kind.to_owned() });
        Some(true)
    }

    /// The name of the words of `text` while the ear has yet to answer for them; it is seldom slower than the router.
    pub fn awaits_ear(&self, text: &str) -> Option<u64> {
        self.waiting.iter().find(|words| words.text == text).filter(|words| words.weak() && words.asking()).map(|words| words.id)
    }

    /// The request made of `text` has ended.
    pub fn done_with(&mut self, now: &mut Now<'_>, text: &str, sentence_over: bool) {
        if sentence_over {
            self.judged(now, text, "done");
        } else {
            now.phone.orders.push(Order::JudgeWhenOver { text: text.to_owned(), kind: "done".to_owned() });
        }
    }

    pub fn hers(&self, rules: &Rules, phone: &Phone, words: &Words, kind: &str) -> bool {
        let kind = Kind::from(kind);
        if !words.why.is_empty() || kind == Kind::Aside {
            return words.why == Why::Ear || kind != Kind::Aside;
        }
        if words.denied && self.one_request(phone.mode) {
            return false; // the ear has taken its time
        }
        if kind == Kind::Works {
            return self.vouched(phone.mode, words);
        }
        let plain = rules.normalize(&words.text);
        let song = matches!(kind, Kind::Music | Kind::Play) && !found(&rules.play, &plain);
        if words.denied
            && (kind == Kind::Wish
                || kind == Kind::Chat && !(words.followed && found(&rules.tells, &plain))
                || kind == Kind::LookedUp
                    && !(rules.phrases.needs_checking(&words.text)
                        || found(&rules.asks, &plain)
                        || self.goes_on_about(rules, phone, words)))
        {
            return false;
        }
        // While they talk among themselves an ear that has not answered speaks for no song either.
        !song || !(words.denied && !words.followed || self.aside_at.is_some())
    }

    /// Whether `words` name something the talk with her has just been about: "쿠키 영상" after an answer about that.
    pub fn goes_on_about(&self, rules: &Rules, phone: &Phone, words: &Words) -> bool {
        let unread = |line: &&Line| words.line != Some(line.id) && !self.waiting.iter().any(|other| other.line == Some(line.id));
        let joined = phone.transcript.iter().filter(unread).map(|line| line.text.as_str()).collect::<Vec<_>>().join(" ");
        let from = joined.char_indices().rev().nth(599).map_or(0, |(at, _)| at);
        let talk = rules.normalize(joined.get(from..).unwrap_or_default());
        text::split(&words.text).into_iter().any(|word| {
            let word = rules.normalize(word);
            // the word, and it with one or two characters less at its end; never a single character
            let skip = word.chars().count().saturating_sub(3).max(1);
            word.char_indices().skip(skip).any(|(at, c)| {
                let stem = word.get(..at.saturating_add(c.len_utf8())).unwrap_or_default();
                talk.contains(stem) && !ANY_TALK.contains(&stem)
            })
        })
    }

    /// The router has read `text`: `none` is side talk, `wish` changes how the song's screen looks, `play` starts another
    /// one. Words whose request ends without that were for her. Returns whether they are.
    pub fn judged(&mut self, now: &mut Now<'_>, text: &str, kind: &str) -> bool {
        let Some(n) = self.waiting.iter().position(|words| words.text == text) else {
            return !self.refused.iter().any(|one| one == text);
        };
        let read = Kind::from(kind);
        if read == Kind::Music && now.phone.music_playing && self.waiting.get(n).is_some_and(|words| words.why.is_empty()) {
            return true; // an order or a wish: what it does will tell
        }
        let mut words = self.waiting.remove(n);
        if words.asking() {
            now.phone.orders.push(Order::StopAsking(words.id));
        }
        if read == Kind::Wish && words.why.is_empty() {
            if found(&now.rules.wish, &now.rules.normalize(text)) {
                words.why = told("it names what to change");
            }
            // "퓨어 차일드가 잘하는 편이네" asks for nothing, whether the ear was there or not
            (words.denied, words.followed) = (words.why.is_empty(), false);
        }
        if self.hers(now.rules, now.phone, &words, kind) {
            self.for_her(now, words);
            return true;
        }
        self.aside_at = Some(now.at);
        now.phone.transcript.retain(|line| words.line != Some(line.id));
        if now.phone.assistant_last_voice > words.began {
            now.phone.assistant_text.clear(); // what she says to it is no part of the conversation either
            now.phone.said_aside = true;
        }
        if words.unshow {
            now.phone.orders.push(Order::Unshow(words.id));
        }
        false
    }

    /// Words that are for her: they are written down, and they end the talk among themselves.
    pub fn for_her(&mut self, now: &mut Now<'_>, mut words: Words) -> Words {
        self.forget(now, &mut words);
        let vouched = self.vouched(now.phone.mode, &words);
        self.aside_at = None;
        self.for_her_at = self.for_her_at.max(words.heard_at);
        self.spoke_at = self.spoke_at.max(words.heard_at);
        if words.why.is_empty() {
            words.known = false;
            Self::believe(now, &mut words, Why::Router);
        }
        words.known = true;
        if now.phone.mode == Mode::Tap {
            self.tell_of(now, &words);
        }
        if !vouched {
            remember(&mut self.doubtful, words.text.clone());
        }
        now.phone.orders.push(Order::Keep(words.id));
        words
    }
}

// What the recorded cases cannot say: these parts stand around a question to a model, which in Python is a coroutine.
#[cfg(test)]
mod tests {
    use super::{Before, Mode, Now, Order, Phone, Rules, SideTalk, Sing, Sings, TurnClock, Why};

    fn phone(mode: Mode) -> Phone {
        Phone {
            mode,
            question: false,
            question_waits: false,
            has_guests: false,
            haru_speaks: false,
            music_playing: false,
            boss_goes_on: false,
            voice_begins: false,
            voice_active: false,
            has_ear: true,
            said: String::new(),
            said_at: f64::NEG_INFINITY,
            assistant_last_voice: 95.0,
            words_at: 0.0,
            utterance_began: 0.0,
            invited_at: f64::NEG_INFINITY,
            transcript: Vec::new(),
            assistant_text: String::new(),
            said_aside: false,
            turn: TurnClock::new(0.0),
            sing: None,
            orders: Vec::new(),
        }
    }

    // A follow-up that the ear takes for somebody else's: she falls silent, and a tap refuses it after its request.
    #[test]
    fn the_ears_no_takes_back_what_only_followed_her_answer() {
        let rules = Rules::load().unwrap();
        let (mut talk, mut phone) = (SideTalk::default(), phone(Mode::Tap));
        let words = "양말은 어디 뒀어";
        talk.hears(&mut Now { at: 101.0, rules: &rules, phone: &mut phone }, words, 100.0);
        let id = talk.speaking.as_ref().unwrap().id;
        assert_eq!(phone.orders, [Order::Ask(id)]);
        talk.handed_over(&mut Now { at: 101.5, rules: &rules, phone: &mut phone }, words, 1, false, true, true);
        assert_eq!(talk.lets_in_before(phone.mode, id), Before::Wait(Some(0.6)));
        phone.orders.clear();
        talk.ear_says(&mut Now { at: 101.75, rules: &rules, phone: &mut phone }, id, Ok(false), 101.0);
        let heard = talk.waiting.first().unwrap();
        assert_eq!((&heard.why, heard.followed, heard.denied), (&Why::Nothing, true, true));
        assert_eq!(heard.ear, "the ear says no in 0.75 s");
        assert_eq!(phone.orders, [Order::WithholdHaru]);
        talk.aside_at = Some(101.0);
        assert!(!talk.lets_in(&mut Now { at: 102.0, rules: &rules, phone: &mut phone }, id, words));
        assert!(talk.waiting.is_empty() && talk.refused.iter().eq([words]));
    }

    // An ear that does not answer changes nothing; its yes makes the words hers.
    #[test]
    fn the_ears_yes_or_silence() {
        let rules = Rules::load().unwrap();
        for (answer, why) in [(Ok(true), Why::Ear), (Err("TimeoutError"), Why::NoTalk)] {
            let (mut talk, mut phone) = (SideTalk::default(), phone(Mode::Continuous));
            phone.assistant_last_voice = 0.0; // nothing but the ear can tell
            talk.hears(&mut Now { at: 101.0, rules: &rules, phone: &mut phone }, "양말은 어디 뒀어", 100.0);
            let id = talk.speaking.as_ref().unwrap().id;
            talk.ear_says(&mut Now { at: 101.5, rules: &rules, phone: &mut phone }, id, answer, 101.0);
            assert_eq!(talk.speaking.as_ref().unwrap().why, why);
            assert!(phone.turn.user_spoke && phone.invited_at == 101.5);
        }
    }

    #[test]
    fn words_that_are_hers_already_are_read_before_his_sentence_is_over() {
        let rules = Rules::load().unwrap();
        let (mut talk, mut phone) = (SideTalk::default(), phone(Mode::Continuous));
        let mut now = Now { at: 101.0, rules: &rules, phone: &mut phone };
        let (words, order) = ("양말은 어디 뒀어", "신나는 노래 틀어줘");
        talk.handed_over(&mut now, order, 1, false, false, false);
        talk.aside_at = Some(100.0);
        talk.handed_over(&mut now, words, 2, false, false, false);
        assert_eq!(talk.reads(&mut now, order, "music", false), Some(true));
        assert_eq!(talk.reads(&mut now, words, "none", false), None);
        assert_eq!(talk.reads(&mut now, "never said", "chat", false), Some(true));
        assert!(now.phone.orders.iter().any(|one| matches!(one, Order::JudgeWhenOver { text, .. } if text == order)));
        assert!(talk.awaits_ear(words).is_none() && talk.waiting.len() == 2);
    }

    #[test]
    fn only_what_nobody_can_tell_from_the_words_is_asked_of_a_model() {
        let rules = Rules::load().unwrap();
        let (mut talk, mut phone) = (SideTalk::default(), phone(Mode::Continuous));
        talk.plays(10.0, serde_json::json!({"playing": true, "track_id": "t", "position_ms": 20000}).as_object().unwrap()).unwrap();
        phone.sing = Some(Sing {
            track_id: "t".to_owned(),
            from: 20.0,
            till: 25.0,
            words: "별이 빛나는 밤에".to_owned(),
            lines: Vec::new(),
            calls: Vec::new(),
        });
        for (words, can_ask, said) in [
            ("별이 빛나는", true, Sings::Song),
            ("노래 꺼 줘", true, Sings::Request),
            ("내일 일정", true, Sings::Ask),
            ("내일 일정", false, Sings::Request),
        ] {
            assert_eq!(talk.sings(&rules, &phone, words, 10.0, can_ask), said, "{words}");
        }
    }
}
