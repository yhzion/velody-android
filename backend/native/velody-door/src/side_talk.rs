use crate::args::{Answer, Args, Asked as Answered, NotAsked, got};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::LazyLock;
use velody_logic::side_talk::{Asked, Line, Mode, Now, Order, Phone, Playing, Rules, SideTalk, Sing, Why, Words};
use velody_logic::voice_gateway::turns::TurnClock;

static RULES: LazyLock<Result<Rules, String>> = LazyLock::new(Rules::load);

type Fields = Map<String, Value>;

fn no(why: &str) -> NotAsked {
    NotAsked(why.to_owned())
}

fn object<'v>(value: &'v Value, what: &str) -> Result<&'v Fields, NotAsked> {
    value.as_object().ok_or_else(|| NotAsked(format!("{what} is no object")))
}

fn field<'v>(fields: &'v Fields, name: &str) -> Result<&'v Value, NotAsked> {
    fields.get(name).ok_or_else(|| NotAsked(format!("no {name}")))
}

pub(crate) fn number(value: &Value) -> Result<f64, NotAsked> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::Object(map) if map.len() == 1 => map.get("$float").and_then(Value::as_str).and_then(|text| text.parse().ok()),
        _ => None,
    }
    .ok_or_else(|| NotAsked(format!("no number: {value}")))
}

/// A float as a case file has it: what JSON cannot hold stays tagged.
pub(crate) fn float(of: f64) -> Value {
    match serde_json::Number::from_f64(of) {
        Some(n) => Value::Number(n),
        None if of.is_nan() => json!({"$float": "nan"}),
        None if of > 0.0 => json!({"$float": "inf"}),
        None => json!({"$float": "-inf"}),
    }
}

fn text<'v>(value: &'v Value, what: &str) -> Result<&'v str, NotAsked> {
    value.as_str().ok_or_else(|| NotAsked(format!("{what} is no text")))
}

fn flag(value: &Value, what: &str) -> Result<bool, NotAsked> {
    value.as_bool().ok_or_else(|| NotAsked(format!("{what} is no bool")))
}

fn list<'v>(value: &'v Value, what: &str) -> Result<&'v Vec<Value>, NotAsked> {
    value.as_array().ok_or_else(|| NotAsked(format!("{what} is no list")))
}

/// What a dataclass of the module has when a hand-made one leaves it out.
fn words_fields(given: &Fields) -> Fields {
    let Value::Object(mut fields) = json!({
        "began": null, "heard_at": null, "why": "", "sure": false, "ear": "", "text": "", "line": null, "show": null,
        "unshow": null, "keep": null, "asked": null, "asked_about": "", "denied": false, "heard": false, "unanswered": false,
        "followed": false, "into_hers": false, "heard_her": {"$float": "-inf"}, "known": false
    }) else {
        return Fields::new();
    };
    for (name, value) in &mut fields {
        if let Some(said) = given.get(name) {
            value.clone_from(said);
        }
    }
    fields
}

/// What the cases give `Words` and lines, which Rust names by numbers.
#[derive(Default)]
struct Book {
    /// The functions and the task that the words of a case hold: `show`, `unshow`, `keep`, `asked`.
    held: HashMap<u64, [Value; 4]>,
    lines: HashMap<u64, Value>,
    /// Whether `haru_speaks` of the case is a function that says nothing, not even no: new words keep that as it is.
    speaks_nothing: bool,
    next: u64,
}

/// A function of a case as Python's answer has it, without its tag.
fn function(value: &Value) -> Value {
    value.get("$fn").unwrap_or(value).clone()
}

impl Book {
    fn name(&mut self) -> u64 {
        self.next = self.next.wrapping_add(1);
        self.next.wrapping_add(1000)
    }

    /// Two lines of a case are two objects, but every empty tuple is the same one: `is` holds for those alone.
    fn line(&mut self, value: &Value) -> Result<u64, NotAsked> {
        let id = if list(value, "line")?.is_empty() { 0 } else { self.name() };
        self.lines.insert(id, value.clone());
        Ok(id)
    }

    fn words(&mut self, plain: &Value) -> Result<Words, NotAsked> {
        let given = words_fields(object(plain, "words")?);
        let at = |name: &str| field(&given, name);
        let id = self.name();
        let mut words = Words::new(id, number(at("began")?)?, number(at("heard_at")?)?);
        words.why = Why::from(text(at("why")?, "why")?);
        words.sure = flag(at("sure")?, "sure")?;
        text(at("ear")?, "ear")?.clone_into(&mut words.ear);
        text(at("text")?, "text")?.clone_into(&mut words.text);
        words.line = match at("line")? {
            Value::Null => None,
            line => Some(self.line(line)?),
        };
        words.show = !at("show")?.is_null();
        words.unshow = !at("unshow")?.is_null();
        let asked = at("asked")?;
        words.asked = match asked {
            Value::Null => None,
            task => {
                let done = task.get("$task").and_then(|task| task.get("done")).ok_or_else(|| no("asked is no task"))?;
                Some(if flag(done, "done")? { Asked::Answered } else { Asked::Waiting })
            }
        };
        text(at("asked_about")?, "asked_about")?.clone_into(&mut words.asked_about);
        words.denied = flag(at("denied")?, "denied")?;
        words.heard = flag(at("heard")?, "heard")?;
        words.unanswered = flag(at("unanswered")?, "unanswered")?;
        words.followed = flag(at("followed")?, "followed")?;
        words.into_hers = flag(at("into_hers")?, "into_hers")?;
        words.heard_her = number(at("heard_her")?)?;
        words.known = flag(at("known")?, "known")?;
        let held = [function(at("show")?), function(at("unshow")?), function(at("keep")?), asked.clone()];
        self.held.insert(id, held);
        Ok(words)
    }

    /// As Python would encode them after the call.
    fn fields(&self, words: &Words, orders: &[Order]) -> Fields {
        let held = self.held.get(&words.id);
        let into_hers = (held.is_some() || !self.speaks_nothing).then_some(words.into_hers);
        let [show, unshow, keep, mut asked] = held.cloned().unwrap_or_default();
        // The stand-in for `_spawn` returns nothing, so words asked about anew have no task afterwards.
        if words.asked.is_none() || orders.contains(&Order::Ask(words.id)) {
            asked = Value::Null;
        } else if orders.contains(&Order::StopAsking(words.id))
            && let Some(cancelling) = asked.pointer_mut("/$task/cancelling")
        {
            *cancelling = Value::Bool(true);
        }
        let line = words.line.and_then(|id| self.lines.get(&id)).cloned().unwrap_or(Value::Null);
        let Value::Object(fields) = json!({
            "began": float(words.began), "heard_at": float(words.heard_at), "why": words.why.as_str(), "sure": words.sure,
            "ear": words.ear, "text": words.text, "line": line, "show": words.show.then_some(show),
            "unshow": words.unshow.then_some(unshow), "keep": keep, "asked": asked, "asked_about": words.asked_about,
            "denied": words.denied, "heard": words.heard, "unanswered": words.unanswered, "followed": words.followed,
            "into_hers": into_hers, "heard_her": float(words.heard_her), "known": words.known
        }) else {
            return Fields::new();
        };
        fields
    }

    fn value(&self, words: &Words, orders: &[Order]) -> Value {
        Value::Object(self.fields(words, orders))
    }
}

/// A function of the session: `handover.is_over` and `math.isfinite` say yes, every other one no.
fn says(session: &Fields, name: &str) -> Result<bool, NotAsked> {
    let value = field(session, name)?;
    let named = value.get("$enum").and_then(|path| path.get(1)).and_then(Value::as_str);
    match named {
        Some("is_over" | "isfinite") => Ok(true),
        Some("withdrawn" | "isnan") => Ok(false),
        None if value.get("$fn").is_some() => Ok(false),
        _ => Err(NotAsked(format!("{name}: a function that the door does not know"))),
    }
}

/// What a stub of the case answers to `name`.
fn stub<'v>(session: &'v Fields, part: &str, name: &str) -> Result<&'v Value, NotAsked> {
    session.get(part).and_then(|part| part.get("$stub")?.get(name)).ok_or_else(|| NotAsked(format!("no {part}.{name}")))
}

/// The session of a case: an object of a class without fields of its own, so that the judge sees all of it.
fn phone(raw: &Value, plain: &Value, book: &mut Book) -> Result<(Phone, f64), NotAsked> {
    let tagged = object(raw.get("fields").ok_or_else(|| no("session is no object"))?, "session")?;
    let given = object(plain, "session")?;
    let at = |name: &str| field(given, name);
    let mode = match text(at("mode")?, "mode")? {
        "tap" => Mode::Tap,
        "continuous" => Mode::Continuous,
        _ => Mode::Other,
    };
    let time = |name: &str| number(at(name)?);
    let word = |name: &str| text(at(name)?, name).map(str::to_owned);
    let is = |name: &str| flag(at(name)?, name);
    if stub(tagged, "deps", "match_stop")?.pointer("/$enum/1").and_then(Value::as_str) != Some("match_stop") {
        return Err(no("another match_stop"));
    }
    let clock = number(stub(tagged, "deps", "clock()")?)?;
    let vad = |name: &str| flag(stub(tagged, "vad", name)?.get("$bool").unwrap_or(&Value::Null), name);
    let mut transcript = Vec::new();
    for line in list(at("transcript")?, "transcript")? {
        let id = book.line(line)?;
        if id != 0 && !line.as_array().is_some_and(|line| line.len() == 2 && line.iter().all(Value::is_string)) {
            return Err(no("a line of the conversation is not (role, text)"));
        }
        let part = |n: usize| line.get(n).and_then(Value::as_str).unwrap_or_default().to_owned();
        transcript.push(Line { id, role: part(0), text: part(1) });
    }
    let sing = match at("context")?.get("sing") {
        None | Some(Value::Null) => None,
        Some(Value::Object(moment)) if moment.is_empty() => None,
        Some(moment) => Some(serde_json::from_value::<Sing>(moment.clone()).map_err(|wrong| NotAsked(format!("sing: {wrong}")))?),
    };
    book.speaks_nothing = tagged.get("haru_speaks").is_some_and(|value| value.get("$fn").is_some());
    let phone = Phone {
        mode,
        question: !at("question")?.is_null(),
        question_waits: says(tagged, "question_waits")?,
        has_guests: says(tagged, "has_guests")?,
        haru_speaks: says(tagged, "haru_speaks")?,
        music_playing: is("music_playing")?,
        boss_goes_on: says(tagged, "boss_goes_on")?,
        voice_begins: vad("begins")?,
        voice_active: vad("active")?,
        has_ear: stub(tagged, "deps", "for_her")?.get("$none").is_none(),
        said: word("said")?,
        said_at: time("said_at")?,
        assistant_last_voice: time("assistant_last_voice")?,
        words_at: time("words_at")?,
        utterance_began: time("utterance_began")?,
        invited_at: time("invited_at")?,
        transcript,
        assistant_text: word("assistant_text")?,
        said_aside: is("said_aside")?,
        // The clock of turns is a stub in a case: it cannot show what is done to it.
        turn: TurnClock::new(0.0),
        sing,
        orders: Vec::new(),
    };
    Ok((phone, clock))
}

/// The fields of `after` that are not as in `before`.
pub(crate) fn changed(before: &Fields, after: Fields) -> Fields {
    after
        .into_iter()
        .filter(|(name, value)| before.get(name).is_none_or(|old| serde_json::to_vec(old).ok() != serde_json::to_vec(value).ok()))
        .collect()
}

fn state(talk: &SideTalk, book: &Book, orders: &[Order]) -> Fields {
    let words = |of: &[Words]| of.iter().map(|words| book.value(words, orders)).collect::<Vec<_>>();
    let playing = talk.playing.as_ref().map(|song| json!([song.track_id, float(song.place), float(song.at)]));
    let Value::Object(fields) = json!({
        "speaking": talk.speaking.as_ref().map(|one| book.value(one, orders)), "waiting": words(&talk.waiting),
        "unsettled": words(&talk.unsettled), "aside_at": talk.aside_at.map(float), "for_her_at": float(talk.for_her_at),
        "spoke_at": float(talk.spoke_at), "pressed_at": float(talk.pressed_at), "unmuted_at": float(talk.unmuted_at),
        "held_from": float(talk.held_from), "held_till": float(talk.held_till), "tapped": talk.tapped,
        "request_began": talk.request_began.map(float), "told_at": float(talk.told_at), "refused": talk.refused,
        "doubtful": talk.doubtful, "playing": playing
    }) else {
        return Fields::new();
    };
    fields
}

/// What of the session a rule can change.
fn session_state(phone: &Phone, book: &Book) -> Fields {
    let lines: Vec<Value> = phone.transcript.iter().map(|line| book.lines.get(&line.id).cloned().unwrap_or_else(|| json!([]))).collect();
    let Value::Object(fields) = json!({
        "invited_at": float(phone.invited_at), "transcript": lines, "assistant_text": phone.assistant_text,
        "said_aside": phone.said_aside
    }) else {
        return Fields::new();
    };
    fields
}

/// A field of the session as Python's answer has it: a stub as it is, a function without its tag.
fn echo(raw: &Value, plain: &Value) -> Value {
    if raw.get("$stub").is_some() {
        raw.clone()
    } else if let Some(name) = raw.pointer("/$enum/1") {
        // `log.debug` is a method: Python names it with its class.
        json!({ "name": if name == "debug" { json!("Logger.debug") } else { name.clone() } })
    } else {
        function(plain)
    }
}

/// The session as Python encodes it after the call, if a rule changed it.
fn session_after(raw: &Value, plain: &Value, before: &Fields, phone: &Phone, book: &Book) -> Option<Value> {
    let new = changed(before, session_state(phone, book));
    if new.is_empty() {
        return None;
    }
    let tagged = raw.get("fields")?;
    let mut session: Fields = plain.as_object()?.iter().map(|(name, value)| (name.clone(), echo(&tagged[name.as_str()], value))).collect();
    session.extend(new);
    Some(Value::Object(session))
}

fn talk(given: &Fields, book: &mut Book) -> Result<SideTalk, NotAsked> {
    let at = |name: &str| field(given, name);
    let mut talk = SideTalk::default();
    talk.speaking = match at("speaking")? {
        Value::Null => None,
        words => Some(book.words(words)?),
    };
    let mut many = |name: &str| -> Result<Vec<Words>, NotAsked> {
        let each = list(field(given, name)?, name)?;
        each.iter().map(|words| book.words(words)).collect()
    };
    talk.waiting = many("waiting")?;
    talk.unsettled = many("unsettled")?;
    let maybe = |name: &str| match field(given, name)? {
        Value::Null => Ok(None),
        value => number(value).map(Some),
    };
    let time = |name: &str| number(field(given, name)?);
    talk.aside_at = maybe("aside_at")?;
    talk.request_began = maybe("request_began")?;
    talk.for_her_at = time("for_her_at")?;
    talk.spoke_at = time("spoke_at")?;
    talk.pressed_at = time("pressed_at")?;
    talk.unmuted_at = time("unmuted_at")?;
    talk.held_from = time("held_from")?;
    talk.held_till = time("held_till")?;
    talk.told_at = time("told_at")?;
    talk.tapped = flag(at("tapped")?, "tapped")?;
    let texts = |name: &str| -> Result<VecDeque<String>, NotAsked> {
        let each = list(field(given, name)?, name)?;
        // A list of the case grows where the deque of the product drops its oldest.
        if each.len() >= 8 {
            return Err(NotAsked(format!("{name} is longer than it can be")));
        }
        each.iter().map(|one| text(one, name).map(str::to_owned)).collect()
    };
    talk.refused = texts("refused")?;
    talk.doubtful = texts("doubtful")?;
    talk.playing = match at("playing")? {
        Value::Null => None,
        song => {
            let part = |n: usize| song.get(n).ok_or_else(|| no("playing is (track, place, at)"));
            Some(Playing { track_id: text(part(0)?, "track")?.to_owned(), place: number(part(1)?)?, at: number(part(2)?)? })
        }
    };
    Ok(talk)
}

/// An empty tuple in the conversation is a case's trick for `is`; reading what it says fails, and no typed line is empty.
fn readable(talk: &SideTalk, phone: &Phone, words: &Words) -> Result<(), NotAsked> {
    let excluded = words.line == Some(0) || talk.waiting.iter().any(|other| other.line == Some(0));
    let empty = phone.transcript.iter().any(|line| line.id == 0);
    if empty && !excluded { Err(no("an empty line of the conversation")) } else { Ok(()) }
}

/// One method: the object, its arguments, and what is different afterwards.
struct Call<'a> {
    args: &'a Args,
    book: Book,
}

impl Call<'_> {
    fn arg(&self, place: usize, name: &str) -> Result<&Value, NotAsked> {
        self.args.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))
    }

    fn text(&self, place: usize, name: &str) -> Result<&str, NotAsked> {
        text(self.arg(place, name)?, name)
    }

    fn number(&self, place: usize, name: &str) -> Result<f64, NotAsked> {
        number(self.arg(place, name)?)
    }

    fn words(&mut self, place: usize) -> Result<Words, NotAsked> {
        let plain = self.args.arg(place, "words", None).ok_or_else(|| no("missing argument words"))?;
        self.book.words(plain)
    }
}

fn method(name: &str, args: &Args, raw: &Args) -> Result<Answer, NotAsked> {
    let rules = RULES.as_ref().map_err(|wrong| NotAsked(format!("patterns: {wrong}")))?;
    let (Some(own), Some(own_raw)) = (args.positional.first(), raw.positional.first()) else { return Err(no("no object")) };
    let given = object(own, "self")?;
    let mut call = Call { args, book: Book::default() };
    let mut talk = talk(given, &mut call.book)?;
    let session = field(given, "session")?;
    let session_raw = own_raw.get("fields").and_then(|fields| fields.get("session")).ok_or_else(|| no("no session"))?;
    let (mut phone, at) = phone(session_raw, session, &mut call.book)?;
    let before = state(&talk, &call.book, &[]);
    let session_before = session_state(&phone, &call.book);
    let mut words_after: Option<(Fields, Words)> = None;
    let mut returned: Option<Words> = None;
    let mut list_returned = false;
    let answer = {
        let mut now = Now { at, rules, phone: &mut phone };
        match name {
            "begins" => {
                talk.begins(&now, call.text(1, "reason")?);
                Value::Null
            }
            "held" => json!(talk.held(call.number(1, "at")?)),
            "plays" => {
                let report = object(call.arg(1, "report")?, "report")?;
                if report.values().any(|value| value.get("$float").is_some()) {
                    return Err(no("a number that is none"));
                }
                if let Err(wrong) = talk.plays(at, report) {
                    return Ok(Answer::Raises(wrong));
                }
                Value::Null
            }
            "to_sing" => match talk.to_sing(now.phone.sing.as_ref(), call.number(1, "at")?) {
                Some(_) => session["context"]["sing"].clone(),
                None => Value::Null,
            },
            "evidence" => {
                let heard_her = match args.arg(3, "heard_her", None) {
                    None | Some(Value::Null) => None,
                    Some(value) => Some(number(value)?),
                };
                let (why, sure) = talk.evidence(&now, call.text(1, "text")?, call.number(2, "began")?, heard_her);
                json!([why.as_str(), sure])
            }
            "_weigh" => {
                let mut words = call.words(1)?;
                let old = call.book.fields(&words, &[]);
                talk.weigh(&now, &mut words, call.text(2, "text")?, call.number(3, "began")?);
                words_after = Some((old, words));
                Value::Null
            }
            "_no_ear" | "_believe" | "_forget" => {
                let mut words = call.words(1)?;
                let old = call.book.fields(&words, &[]);
                match name {
                    "_no_ear" => talk.no_ear(&mut now, &mut words),
                    "_believe" => SideTalk::believe(&mut now, &mut words, Why::from(call.text(2, "why")?)),
                    _ => talk.forget(&mut now, &mut words),
                }
                words_after = Some((old, words));
                Value::Null
            }
            "one_request" => json!(talk.one_request(now.phone.mode)),
            "weighing" => json!(talk.weighing(at)),
            "others_talk" => json!(talk.others_talk(at, now.phone.mode)),
            "undecided" => json!(talk.undecided(at)),
            "_refuse" => {
                let words = call.words(1)?;
                talk.refuse(&mut now, words.text);
                Value::Null
            }
            "_told" => {
                let words = call.words(1)?;
                talk.tell_of(&mut now, &words);
                Value::Null
            }
            "_invite" => {
                SideTalk::invite(&mut now);
                Value::Null
            }
            "counts" => json!(talk.counts(at, now.phone, call.number(1, "began")?)),
            "holds" => json!(talk.holds(at, now.phone, call.number(1, "until")?)),
            "last_words" => json!(float(talk.last_words(now.phone.words_at))),
            "turned_to_her" => json!(talk.turned_to_her()),
            "vouches" => json!(talk.vouches(now.phone.mode, call.text(1, "text")?)),
            "_vouched" => {
                let words = call.words(1)?;
                json!(talk.vouched(now.phone.mode, &words))
            }
            "open_words" => {
                list_returned = true;
                Value::Null
            }
            "hears" => {
                talk.hears(&mut now, call.text(1, "text")?, call.number(2, "began")?);
                Value::Null
            }
            "handed_over" => {
                let line = call.book.line(args.arg(2, "line", None).ok_or_else(|| no("missing argument line"))?)?;
                let [show, keep] = [function(call.arg(3, "show")?), function(call.arg(4, "keep")?)];
                let typed = flag(call.arg(5, "typed")?, "typed")?;
                let unshow = args.arg(6, "unshow", None).map(function).unwrap_or_default();
                let shown = !show.is_null();
                // No sentence is being waited for where the cases are recorded.
                let (id, done) = talk.handed_over(&mut now, call.text(1, "text")?, line, typed, !unshow.is_null(), true);
                let held = call.book.held.entry(id).or_default();
                *held = [show, unshow, keep, std::mem::take(&mut held[3])];
                let stored = talk.waiting.iter_mut().chain(&mut talk.unsettled).find(|words| words.id == id);
                let words = match (stored, done) {
                    (Some(stored), _) => {
                        stored.show &= shown; // no caption was given to put up
                        stored.clone()
                    }
                    (None, Some(mut words)) => {
                        words.show &= shown;
                        words
                    }
                    (None, None) => return Err(no("the words are gone")),
                };
                returned = Some(words);
                Value::Null
            }
            "taken_back" => {
                let line = call.book.line(args.arg(1, "line", None).ok_or_else(|| no("missing argument line"))?)?;
                talk.taken_back(&mut now, line, flag(call.arg(2, "answered")?, "answered")?);
                Value::Null
            }
            "done_with" => {
                talk.done_with(&mut now, call.text(1, "text")?, true);
                Value::Null
            }
            "_hers" => {
                let words = call.words(1)?;
                let kind = call.text(2, "kind")?;
                // Only these kinds read the conversation.
                if words.denied && matches!(kind, "research" | "recall" | "explain" | "unable") {
                    readable(&talk, now.phone, &words)?;
                }
                json!(talk.hers(rules, now.phone, &words, kind))
            }
            "_goes_on_about" => {
                let words = call.words(1)?;
                readable(&talk, now.phone, &words)?;
                json!(talk.goes_on_about(rules, now.phone, &words))
            }
            "judged" => json!(talk.judged(&mut now, call.text(1, "text")?, call.text(2, "kind")?)),
            "_for_her" => {
                let words = call.words(1)?;
                call.text(2, "kind")?;
                let old = call.book.fields(&words, &[]);
                let words = talk.for_her(&mut now, words);
                words_after = Some((old, words));
                Value::Null
            }
            _ => return Err(NotAsked(format!("side_talk.SideTalk.{name} is not ported"))),
        }
    };
    let orders = std::mem::take(&mut phone.orders);
    let answer = if list_returned {
        Value::Array(talk.open_words(at).map(|words| call.book.value(words, &orders)).collect())
    } else if let Some(words) = returned {
        call.book.value(&words, &orders)
    } else {
        answer
    };
    let mut after = Map::new();
    let mut own_after = changed(&before, state(&talk, &call.book, &orders));
    if let Some(session) = session_after(session_raw, session, &session_before, &phone, &call.book) {
        own_after.insert("session".to_owned(), session);
    }
    if !own_after.is_empty() {
        after.insert("0".to_owned(), Value::Object(own_after));
    }
    // Python sees what a call did to the words it was given by their place, not by their name.
    if let Some((old, words)) = words_after.filter(|_| args.positional.len() > 1) {
        let new = changed(&old, call.book.fields(&words, &orders));
        if !new.is_empty() {
            after.insert("1".to_owned(), Value::Object(new));
        }
    }
    Ok(Answer::After(answer, after))
}

pub(crate) fn call(name: &str, args: &Args, raw: &Args) -> Answered {
    let rules = RULES.as_ref().map_err(|wrong| NotAsked(format!("patterns: {wrong}")))?;
    match name {
        "Words.weak" => {
            let words = Book::default().words(args.positional.first().ok_or_else(|| no("no object"))?)?;
            got(words.weak())
        }
        "_sounds" => got(rules.sounds(&args.text(0, "text")?)),
        "sung" => {
            let text = args.text(0, "text")?;
            let moment = object(args.json_keys()?.arg(1, "moment", None).ok_or_else(|| no("missing argument moment"))?, "moment")?;
            let texts = |name: &str| -> Result<Vec<String>, NotAsked> {
                serde_json::from_value(field(moment, name)?.clone()).map_err(|wrong| NotAsked(format!("{name}: {wrong}")))
            };
            let line = self::text(field(moment, "words")?, "words")?;
            got(rules.sung(&text, line, &texts("lines")?, &texts("calls")?))
        }
        _ => match name.strip_prefix("SideTalk.") {
            Some(name) => method(name, args, raw),
            None => Err(NotAsked(format!("side_talk.{name} is not ported"))),
        },
    }
}
