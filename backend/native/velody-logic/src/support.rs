//! What conversation support decides without a model, from `backend/support.py`: the words that turn the mode on or off, when what was
//! said is worth a look, what the model is told, which card may come and what it holds. Microphone, model, store and screen are the
//! caller's.

use crate::phrases;
use crate::py::{
    date::{self, DateError},
    num,
    re::{Flags, Re, ReError},
    text, value,
};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub type Object = Map<String, Value>;

const LOOK_S: f64 = 7.0; // she looks for something helpful no more often than this
const LOOK_CHARS: usize = 24; // ... and at once only when so much has been said since
const LULL_S: f64 = 6.0; // ... or when no other words have come
const QUIET_S: f64 = 2.0; // ... or when nobody has made a sound: a line comes only when it has been spoken to its end
const BETWEEN_S: f64 = 25.0; // between two cards nobody has asked for
const POINT_S: f64 = 5.0; // ... and before one that notes a decision: those come one after the other
const SELDOM_S: f64 = 240.0; // ... of a kind that he mostly puts away
const AGAIN_S: f64 = 45.0 * 60.0; // the same thing is not explained again for so long
const CONTEXT_LINES: usize = 14;
const MODE: &str = r"(?:대화|회의|예배|조용히)\s*(?:지원|도우미|기록)\s*(?:모드)?";
/// How he may call the situations himself. The first that occurs in his words counts.
const CALLED: [(&str, &str); 6] = [
    ("worship", r"예배|교회|미사|성당|기도회|설교|수련회"),
    ("meeting", r"회의|미팅|면접|상담|협의"),
    ("lecture", r"강의|수업|강연|세미나|발표|컨퍼런스|학회"),
    ("singing", r"노래방|합창|콘서트|공연"),
    ("driving", r"운전|차\s?안|차에서|드라이브"),
    ("talk", r"대화|수다|식사|모임|카페|친구|가족"),
];

/// What he says to her by name that needs no model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Told {
    SumUp,
    /// The cards on the screen go away.
    CardsAway,
    /// He says where he is.
    Place,
}

/// The kinds of card that the model is told of.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Answer,
    Term,
    Person,
    Thing,
    Number,
    Point,
    Song,
    Order,
    Unclear,
}

impl Kind {
    const fn name(self) -> &'static str {
        match self {
            Self::Answer => "answer",
            Self::Term => "term",
            Self::Person => "person",
            Self::Thing => "thing",
            Self::Number => "number",
            Self::Point => "point",
            Self::Song => "song",
            Self::Order => "order",
            Self::Unclear => "unclear",
        }
    }

    fn named(name: &str) -> Option<Self> {
        [Self::Answer, Self::Term, Self::Person, Self::Thing, Self::Number, Self::Point, Self::Song, Self::Order, Self::Unclear]
            .into_iter()
            .find(|kind| kind.name() == name)
    }

    /// A model that chooses quickly is sure of false things: these never stand on its word alone.
    const fn looked_up(self) -> bool {
        matches!(self, Self::Answer | Self::Term | Self::Person | Self::Thing | Self::Number | Self::Song)
    }
}

/// What `due` reads of the mode.
pub struct Pause<'a> {
    pub now: f64,
    /// What nobody has looked at yet.
    pub fresh: &'a [String],
    pub looked_at: f64,
    /// When the last of it came.
    pub spoken_at: f64,
    /// When somebody was last heard to speak.
    pub voice_at: f64,
}

/// In how many seconds what was said is worth a look.
#[must_use]
pub fn due(pause: &Pause<'_>) -> f64 {
    let enough = pause.fresh.iter().map(|line| line.chars().count()).sum::<usize>() >= LOOK_CHARS;
    let ready = if enough { pause.spoken_at } else { (pause.spoken_at + LULL_S).min(pause.spoken_at.max(pause.voice_at) + QUIET_S) };
    (pause.looked_at + LOOK_S).max(ready) - pause.now
}

/// What `held_back` reads of the mode and of the phone.
pub struct Gate<'a> {
    pub now: f64,
    /// What has been explained, and when.
    pub shown: &'a [(String, f64)],
    pub music_playing: bool,
    /// Whether the words of the song that plays are known.
    pub lyrics_now: bool,
    /// What the place sounds like: name and share.
    pub sounds: &'a [(String, f64)],
    pub situation: &'a str,
    pub card_at: f64,
    pub kinds_at: &'a [(String, f64)],
    /// What he does with a kind of card: "less" when he mostly puts it away.
    pub habits: &'a BTreeMap<String, String>,
}

/// One line as it was heard.
pub struct Line {
    pub text: String,
    pub sung: bool,
}

/// What `view` reads of the mode, of the phone and of what is kept about him.
pub struct View<'a> {
    pub now: f64,
    pub lines: &'a [Line],
    /// Name and share, in the order in which they were heard.
    pub sounds: &'a [(String, f64)],
    /// What has been explained, and when, the oldest first.
    pub shown: &'a [(String, f64)],
    pub about: &'a str,
    pub hint: &'a str,
    pub situation: &'a str,
    pub music_playing: bool,
    /// What his habits with the cards tell the model (`growth.told`).
    pub habits_told: &'a str,
}

/// What the model gets to see.
#[must_use]
pub fn view(seen: &View<'_>, new: &[String]) -> String {
    let mut sounds: Vec<&(String, f64)> = seen.sounds.iter().filter(|(_, share)| *share >= 0.2).collect();
    sounds.sort_by(|a, b| b.1.total_cmp(&a.1));
    let sound = sounds.iter().map(|(name, share)| format!("{name} {}", num::fixed(*share, 1))).collect::<Vec<_>>().join(", ");
    let shown: Vec<&str> = seen.shown.iter().filter(|(_, at)| seen.now - at < AGAIN_S).map(|(term, _)| term.as_str()).collect();
    let shown = shown.get(shown.len().saturating_sub(30)..).filter(|shown| !shown.is_empty()).map(|shown| shown.join(", "));
    let labelled = |label: &str, said: &str| (!said.is_empty()).then(|| format!("{label}: {said}"));
    let told = [
        labelled("About him", seen.about),
        labelled("His own hint about this occasion", seen.hint),
        labelled("So far taken for", seen.situation),
        labelled("The place sounds like", &sound),
        seen.music_playing.then(|| "A song plays on his phone.".to_owned()),
        (!seen.habits_told.is_empty()).then(|| seen.habits_told.to_owned()),
        // also of a card without a name
        shown.map(|shown| format!("shown: {shown}")),
    ];
    let lines = seen.lines.iter().skip(seen.lines.len().saturating_sub(CONTEXT_LINES.saturating_add(new.len())));
    let before = lines.map(|line| if line.sung { format!("({})", line.text) } else { line.text.clone() });
    told.into_iter()
        .flatten()
        .chain([String::new(), "BEFORE:".to_owned()])
        .chain(before.filter(|line| !new.contains(line)))
        .chain([String::new(), "NEW:".to_owned()])
        .chain(new.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The clock of a moment, as `HH:MM` in the time of this computer.
pub fn clock(at: f64) -> Result<String, DateError> {
    date::strftime_system("%H:%M", at)
}

/// The kind of the model's card, for the log: one that it has made up may be a word that was said.
#[must_use]
pub fn kind_named(card: &Object) -> &'static str {
    card.get("kind").and_then(Value::as_str).and_then(Kind::named).map_or("unknown", Kind::name)
}

/// `" ".join(str(value or "").split())`
fn collapsed(value: Option<&Value>) -> String {
    text::split(&value::str_or(value, "")).join(" ")
}

/// The first `most` letters.
fn head(words: &str, most: i64) -> String {
    text::slice_chars(words, None, Some(most))
}

#[derive(Serialize)]
pub struct Notes {
    pub title: String,
    pub overview: String,
    pub points: Vec<String>,
    pub details: Vec<Detail>,
    pub next: Vec<String>,
}

#[derive(Serialize)]
pub struct Detail {
    pub topic: String,
    pub text: String,
}

/// The minutes of a model's answer in their one shape; without an overview they are none (Python's `ValueError`).
#[must_use]
pub fn notes_of(raw: &Object, points: usize) -> Option<Notes> {
    let list = |key| raw.get(key).and_then(Value::as_array).into_iter().flatten();
    let several = |key, most| list(key).map(|item| collapsed(Some(item))).filter(|said| !said.is_empty()).take(most).collect();
    let overview = Some(collapsed(raw.get("overview"))).filter(|overview| !overview.is_empty())?;
    let details = list("details")
        .filter_map(Value::as_object)
        .filter_map(|item| {
            let text = collapsed(item.get("text"));
            (!text.is_empty()).then(|| Detail { topic: collapsed(item.get("topic")), text })
        })
        .take(8)
        .collect();
    let title = head(&collapsed(raw.get("title")), 40);
    let title = if title.is_empty() { head(&overview, 24) } else { title };
    Some(Notes { title, points: several("points", points), details, next: several("next", 10), overview })
}

/// `first or then`
fn or<'a>(first: &'a str, then: &'a str) -> &'a str {
    if first.is_empty() { then } else { first }
}

/// The patterns of this module and of `phrases`.
pub struct Rules {
    phrases: phrases::Patterns,
    off: Re,
    on: Re,
    own_name: Re,
    not: Re,
    asks: Re,
    called: Vec<(&'static str, Re)>,
    close: Re,
    summary: Re,
    hint: Re,
}

impl Rules {
    pub fn load() -> Result<Self, String> {
        let re = |pattern: &str, flags| Re::new(pattern, flags).map_err(|wrong| wrong.to_string());
        let plain = |pattern: &str| re(pattern, Flags::EMPTY);
        Ok(Self {
            phrases: phrases::Patterns::load()?,
            off: plain(&format!(r"{MODE}\s*(?:를|을|는|은|좀)?\s*(?:이제\s*)?(?:꺼|끄|끝|종료|중지|그만|멈춰|나가|해제)"))?,
            on: re(
                &format!(r"{MODE}\s*(?:를|을|는|은|로|좀)?\s*(?:켜|켤|시작|틀어|들어가|해\s?줘|부탁|on\b|온$|전환|바꿔)"),
                Flags::IGNORECASE,
            )?,
            // its own name says nothing about the occasion
            own_name: plain(r"(?:대화|조용히)\s*(?:지원|도우미|기록)\s*(?:모드)?")?,
            not: plain(r"(?:켜|끄|꺼|하|시작하|종료하)지\s*(?:마|말|않)|말아|말고")?,
            asks: plain(
                r"(?:이|저|그|요|이런|그런)?\s?(?:게|거|건|것은|것이|사람(?:은|이)?|분(?:은|이)?|말(?:은|이)?|단어(?:는|가)?|[가-힣A-Za-z0-9]+(?:이|가|은|는|란|이란))\s*(?:도대체|대체)?\s*(?:뭐|뭔|무엇|누구|무슨\s?(?:뜻|말|의미)|어떤\s?(?:거|뜻|의미|사람))[가-힣]{0,6}\s*[?.!]?\s*$",
            )?,
            called: CALLED.into_iter().map(|(key, words)| Ok((key, plain(words)?))).collect::<Result<_, String>>()?,
            close: plain(r"(?:카드|이거|그거|화면)?\s*(?:닫아|치워|내려|없애)")?,
            summary: plain(r"요약|정리해")?,
            hint: plain(r"(?:지금|여기|이제|오늘)[^?]*(?:중이|이야|야$|이에요|예요|입니다|왔어|시작|자리)")?,
        })
    }

    /// Whether `words` ask for the mode (true), want to be rid of it (false), or say nothing about it.
    pub fn wish(&self, words: &str) -> Result<Option<bool>, ReError> {
        Ok(if self.not.search(words)?.is_some() {
            None
        } else if self.off.search(words)?.is_some() {
            Some(false)
        } else {
            self.on.search(words)?.map(|_| true)
        })
    }

    /// The situation that he names in his own words.
    pub fn situation_in(&self, words: &str) -> Result<Option<&'static str>, ReError> {
        for (key, pattern) in &self.called {
            if pattern.search(words)?.is_some() {
                return Ok(Some(key));
            }
        }
        Ok(None)
    }

    /// What the words that turn the mode on tell about where he is: "지금 회의 중이니까 대화 지원 켜 줘", "예배 도우미 켜"; "" when nothing.
    pub fn occasion(&self, words: &str) -> Result<String, ReError> {
        let rest = self.own_name.sub("", words)?;
        let rest = text::strip(&rest);
        Ok(if self.situation_in(rest)?.is_some() { rest.to_owned() } else { String::new() })
    }

    /// What `order`, said to her by name, asks for without a model; `None`: it is for the model.
    pub fn told_to(&self, order: &str) -> Result<Option<Told>, ReError> {
        Ok(if self.summary.search(order)?.is_some() {
            Some(Told::SumUp)
        } else if self.close.search(order)?.is_some() && text::len_chars(order) < 14 {
            Some(Told::CardsAway)
        } else if self.hint.search(order)?.is_some() && self.situation_in(order)?.is_some() {
            Some(Told::Place)
        } else {
            None
        })
    }

    /// Whether `words` ask what or who something is.
    pub fn asks(&self, words: &str) -> Result<bool, ReError> {
        Ok(self.asks.search(words)?.is_some())
    }

    /// Whether what was heard are words of the song that plays. The recogniser spells them a little differently, so pairs of
    /// letters are compared.
    #[must_use]
    pub fn from_song(&self, heard: &str, lyrics: &str) -> bool {
        let said: Vec<char> = self.phrases.normalize(heard).chars().collect();
        let sung = self.phrases.normalize(lyrics);
        let pairs: BTreeSet<String> = said.windows(2).map(|pair| pair.iter().collect()).collect();
        let found = pairs.iter().filter(|pair| sung.contains(pair.as_str())).count();
        !pairs.is_empty() && found as f64 >= 0.7 * pairs.len() as f64
    }

    /// Whether the recogniser has only said the words it was given: that is what it makes of noise.
    #[must_use]
    pub fn recited(&self, heard: &str, words: &str) -> bool {
        let rest = self.phrases.normalize(heard);
        let found: Vec<String> =
            words.split(',').map(|word| self.phrases.normalize(word)).filter(|word| !word.is_empty() && rest.contains(word)).collect();
        let rest = found.iter().fold(rest, |rest, word| rest.replace(word, ""));
        found.len() > 1 && rest.chars().count() < 4
    }

    /// Why a card that nobody has asked for may not come now; `None` when it may.
    #[must_use]
    pub fn held_back(&self, gate: &Gate<'_>, card: &Object) -> Option<&'static str> {
        let of = |known: &[(String, f64)], name: &str| known.iter().find(|(had, _)| had == name).map(|(_, number)| *number);
        let kind = Kind::named(&value::str_or(card.get("kind"), "")).filter(|kind| !matches!(kind, Kind::Order | Kind::Unclear));
        let named = card.get("term").filter(|term| value::truthy(term)).or_else(|| card.get("title"));
        let term = self.phrases.normalize(&value::str_or(named, ""));
        let Some(kind) = kind.filter(|_| !term.is_empty()) else {
            return Some("it has no kind or no name that a card can have");
        };
        let heard = |name| of(gate.sounds, name).unwrap_or(0.0);
        let habit = gate.habits.get(kind.name()).map(String::as_str);
        if gate.now - of(gate.shown, &term).unwrap_or(-AGAIN_S) < AGAIN_S {
            Some("it was explained a short while ago")
        } else if gate.music_playing && !gate.lyrics_now && heard("speech") <= heard("singing") {
            Some("nobody can tell whether these are words of somebody or of the song")
        } else if kind == Kind::Point && gate.situation != "meeting" {
            Some("a decision is noted in a meeting alone")
        } else if gate.now - gate.card_at < (if kind == Kind::Point { POINT_S.min(BETWEEN_S) } else { BETWEEN_S }) {
            Some("the last card came a moment ago")
        } else if habit == Some("less") && gate.now - of(gate.kinds_at, kind.name()).unwrap_or(-SELDOM_S) < SELDOM_S {
            Some("he mostly puts this kind away, so it comes seldom")
        } else {
            None
        }
    }

    /// The card of a model's answer as it may be shown. `asked` is what was said to her, empty for a card nobody asked for.
    #[must_use]
    pub fn shaped(&self, card: &Object, asked: &str) -> Value {
        let kind = Kind::named(&value::str_or(card.get("kind"), "answer")).unwrap_or(Kind::Answer);
        if kind == Kind::Order {
            let order = self.phrases.without_call(asked);
            return json!({"kind": "order", "title": "대화 지원 중이에요", "text": "지금은 소리 없이 카드로만 답해요. 끄고 바로 해 드릴까요?",
                "buttons": [{"label": "끄고 하기", "do": "off", "value": text::strip(&order)}]});
        }
        if kind == Kind::Unclear {
            return json!({"kind": "answer", "title": "무엇을 말하는지 못 들었어요", "text": "이름을 넣어서 한 번 더 물어봐 주세요."});
        }
        let [term, title, said, ask, query] = ["term", "title", "text", "ask", "query"].map(|key| collapsed(card.get(key)));
        let point = kind == Kind::Point;
        let sum =
            card.get("sum").and_then(Value::as_object).filter(|sum| !point && sum.get("expr").is_some_and(value::truthy)).map(|sum| {
                let part = |key| head(text::strip(&value::str_or(sum.get(key), "")), 120);
                json!({"expr": part("expr"), "unit": part("unit")})
            });
        let titles = card.get("wiki").and_then(Value::as_object);
        let wiki: Object = ["ko", "en"]
            .into_iter()
            .filter_map(|lang| {
                let title = head(&collapsed(titles?.get(lang)), 80);
                (!title.is_empty()).then(|| (lang.to_owned(), Value::String(title)))
            })
            .collect();
        let search = !point
            && sum.is_none()
            && (card.get("search") != Some(&Value::Bool(false)) || if asked.is_empty() { kind.looked_up() } else { said.is_empty() });
        let short = head(&term, 60);
        let see = (card.get("see") == Some(&Value::Bool(true))).then(|| {
            let of = |lang| wiki.get(lang).and_then(Value::as_str).unwrap_or_default();
            json!({"en": of("en"), "ko": or(of("ko"), &short)})
        });
        json!({"kind": kind.name(), "term": short, "title": head(or(&title, &term), 40), "text": head(&said, 160),
            "ask": head(or(&ask, or(asked, &term)), 300), "sum": sum, "search": search, "query": head(&query, 120), "wiki": wiki, "see": see})
    }
}

#[cfg(test)]
mod tests {
    use super::{Gate, Line, Pause, Rules, View, due, view};
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn a_look_is_due_when_enough_was_said_or_nobody_goes_on_but_not_right_after_the_last() {
        let wait =
            |line: &str, looked_at, voice_at| due(&Pause { now: 100.0, fresh: &[line.to_owned()], looked_at, spoken_at: 100.0, voice_at });
        assert!(wait(&"가".repeat(24), 0.0, 100.0) <= 0.0);
        assert!((wait("네", 0.0, 99.0) - 2.0).abs() < 1e-9); // quiet after the last words
        assert!((wait("네", 0.0, 110.0) - 6.0).abs() < 1e-9); // somebody goes on talking
        assert!((wait(&"가".repeat(24), 99.0, 100.0) - 6.0).abs() < 1e-9); // looked a moment ago
    }

    #[test]
    fn a_card_nobody_asked_for_waits_for_a_reason() -> Result<(), String> {
        let rules = Rules::load()?;
        let shown = [("임베딩".to_owned(), 9_000.0)];
        let song = [("singing".to_owned(), 0.9)];
        let habits = BTreeMap::from([("term".to_owned(), "less".to_owned())]);
        let kinds = [("term".to_owned(), 9_900.0)];
        let gate = || Gate {
            now: 10_000.0,
            shown: &[],
            music_playing: false,
            lyrics_now: false,
            sounds: &[],
            situation: "talk",
            card_at: 0.0,
            kinds_at: &[],
            habits: &habits,
        };
        let why = |gate: Gate<'_>, kind: &str| {
            let card = json!({"kind": kind, "term": "임베딩"});
            card.as_object().and_then(|card| rules.held_back(&gate, card))
        };
        assert_eq!(why(gate(), "term"), None);
        assert_eq!(why(gate(), "order"), Some("it has no kind or no name that a card can have"));
        assert_eq!(why(Gate { shown: &shown, ..gate() }, "term"), Some("it was explained a short while ago"));
        let unclear = Some("nobody can tell whether these are words of somebody or of the song");
        assert_eq!(why(Gate { music_playing: true, sounds: &song, ..gate() }, "term"), unclear);
        assert_eq!(why(gate(), "point"), Some("a decision is noted in a meeting alone"));
        assert_eq!(why(Gate { card_at: 9_990.0, ..gate() }, "term"), Some("the last card came a moment ago"));
        assert_eq!(why(Gate { card_at: 9_990.0, situation: "meeting", ..gate() }, "point"), None);
        assert_eq!(why(Gate { kinds_at: &kinds, ..gate() }, "term"), Some("he mostly puts this kind away, so it comes seldom"));
        Ok(())
    }

    #[test]
    fn the_model_sees_what_is_known_the_lines_before_and_the_new_ones() {
        let lines = [Line { text: "라라".to_owned(), sung: true }, Line { text: "새 말".to_owned(), sung: false }];
        let sounds = [("chat".to_owned(), 0.25), ("singing".to_owned(), 0.6), ("crowd".to_owned(), 0.1)];
        let shown = [("옛것".to_owned(), 0.0), ("임베딩".to_owned(), 9_990.0)];
        let seen = View {
            now: 10_000.0,
            lines: &lines,
            sounds: &sounds,
            shown: &shown,
            about: "개발자",
            hint: "회의 중",
            situation: "meeting",
            music_playing: true,
            habits_told: "he likes terms",
        };
        let new = ["새 말".to_owned()];
        assert_eq!(
            view(&seen, &new),
            "About him: 개발자\nHis own hint about this occasion: 회의 중\nSo far taken for: meeting\nThe place sounds like: singing 0.6, chat 0.2\n\
             A song plays on his phone.\nhe likes terms\nshown: 임베딩\n\nBEFORE:\n(라라)\n\nNEW:\n새 말"
        );
        let nothing =
            View { lines: &[], sounds: &[], shown: &[], about: "", hint: "", situation: "", music_playing: false, habits_told: "", ..seen };
        assert_eq!(view(&nothing, &new), "\nBEFORE:\n\nNEW:\n새 말");
    }
}
