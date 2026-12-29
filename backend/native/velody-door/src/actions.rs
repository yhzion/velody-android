use crate::answer::{after, field, fields, json_of, object, typed};
use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::sync::LazyLock;
use velody_logic::actions::offers::{self, Waiting};
use velody_logic::actions::pill::{self, Change, Pill};
use velody_logic::actions::songs::{self, Track, Wish};
use velody_logic::actions::turns::{self, Entry};
use velody_logic::actions::words::{self, Proof};
use velody_logic::actions::{Job, Patterns, Wrong};
use velody_logic::answer::{self, Line, Turn};
use velody_logic::booked::Spec;
use velody_logic::py::{date::DateTime, value as python};

static PATTERNS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);

impl From<Wrong> for Answered {
    fn from(wrong: Wrong) -> Self {
        Answered(match wrong {
            Wrong::Refused(why) => Ok(Answer::Says("Refused", why)),
            Wrong::Missing => Ok(Answer::Raises("KeyError")),
            Wrong::NotPressed => Ok(Answer::Raises("PermissionError")),
            Wrong::NoButton => Ok(Answer::Raises("IndexError")),
            Wrong::NoWish => Ok(Answer::Raises("StopIteration")),
            Wrong::Answer(answer::Wrong::Template) => Ok(Answer::Raises("KeyError")),
            other => Err(NotAsked(format!("{other:?}"))),
        })
    }
}

/// What the door answers to a rule that has no answer.
struct Answered(Asked);

fn without_answer(wrong: impl Into<Wrong>) -> Asked {
    Answered::from(wrong.into()).0
}

/// `said` when the rule has one.
macro_rules! rule {
    ($of:expr) => {
        match $of {
            Ok(said) => said,
            Err(wrong) => return without_answer(wrong),
        }
    };
}

mod orders;
mod session;

/// A tagged value of a case as plain JSON.
fn plain(of: &Value) -> Value {
    Args::from_line(&json!({"args": [of]})).positional.pop().unwrap_or_default()
}

/// The attributes of an object of the case, be it one of ours or a stub.
fn attributes(of: &Value) -> Result<Map<String, Value>, NotAsked> {
    let Some(stub) = of.get("$stub") else { return typed(of) };
    let stub: Map<String, Value> = typed(stub)?;
    Ok(stub.iter().map(|(name, value)| (name.trim_end_matches("()").to_owned(), plain(value))).collect())
}

fn attributes_at(args: &Args, place: usize, name: &str) -> Result<Map<String, Value>, NotAsked> {
    attributes(args.json_keys()?.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))?)
}

/// An attribute as the Rust type it has; the type's nothing when it is not there.
fn held<T: DeserializeOwned + Default>(of: &Map<String, Value>, name: &str) -> Result<T, NotAsked> {
    of.get(name).filter(|value| !value.is_null()).map_or_else(|| Ok(T::default()), typed)
}

/// `session.context`, to read and to change.
fn context(session: &Map<String, Value>) -> Result<Map<String, Value>, NotAsked> {
    typed(field(session, "context")?)
}

/// `Actions.live_offers`: what has been offered for too long goes. `false` for an offer of no known kind.
fn live_offers(context: &mut Map<String, Value>, now: f64) -> Result<bool, NotAsked> {
    let offers = context.entry("offers").or_insert_with(|| json!({}));
    let Value::Object(offers) = offers else { return Err(NotAsked("offers are an object".to_owned())) };
    let mut gone = Vec::new();
    for (kind, offer) in offers.iter() {
        let Some(at) = offer.get("at").and_then(Value::as_f64) else { return Ok(false) };
        match offers::expired(kind, at, now) {
            Ok(true) => gone.push(kind.clone()),
            Ok(false) => {}
            Err(_) => return Ok(false),
        }
    }
    offers.retain(|kind, _| !gone.contains(kind));
    Ok(true)
}

fn jobs(of: Option<&Value>) -> Result<(Vec<Value>, Vec<Job>), NotAsked> {
    let Some(of) = of else { return Ok((Vec::new(), Vec::new())) };
    let written: Vec<Value> = typed(&plain(of))?;
    let jobs = written.iter().map(typed).collect::<Result<_, _>>()?;
    Ok((written, jobs))
}

/// What `self.agent.recent()` answers, as the case writes it; `None` for no agent.
fn agent(mine: &Map<String, Value>) -> Result<Option<Map<String, Value>>, NotAsked> {
    mine.get("agent").filter(|agent| !agent.is_null()).map(|agent| typed(field(&typed(agent)?, "$stub")?)).transpose()
}

fn chosen<'v>(of: &'v [Value], at: &[usize]) -> Vec<&'v Value> {
    at.iter().filter_map(|&at| of.get(at)).collect()
}

fn now_of(args: &Args) -> Result<(DateTime, f64), NotAsked> {
    let wrong = |wrong| NotAsked(format!("{wrong:?}"));
    let now = DateTime::fromisoformat(&args.now).map_err(wrong)?;
    let at = now.timestamp().map_err(wrong)?;
    Ok((now, at))
}

/// The objects of `self._changes`, as the case writes them and as the rules read them.
fn changes(mine: &Map<String, Value>) -> Result<(Vec<Value>, Vec<Change>), NotAsked> {
    let written: Vec<Value> = typed(field(mine, "_changes")?)?;
    let read = written.iter().map(typed).collect::<Result<_, _>>()?;
    Ok((written, read))
}

fn decisions(mine: &Map<String, Value>, changes: &[Change]) -> Result<Vec<usize>, NotAsked> {
    let applying: Map<String, Value> = typed(field(mine, "_dev_applying")?)?;
    let closed: Vec<Vec<String>> = applying.values().map(typed).collect::<Result<_, _>>()?;
    let agreed = applying.keys().map(String::as_str).collect();
    let closing = closed.iter().flatten().map(String::as_str).collect();
    Ok(pill::decisions(changes, &agreed, &closing))
}

fn inbox(name: &str, mine: &Map<String, Value>) -> Asked {
    let (written, changes) = changes(mine)?;
    match name {
        "decisions" => got(chosen(&written, &decisions(mine, &changes)?)),
        "_work" => got(chosen(&written, &pill::work(&changes))),
        "change_pills" => got(pill::change_pills(decisions(mine, &changes)?.len(), pill::work(&changes).len())),
        _ => Err(NotAsked(format!("not ported: Actions.{name}"))),
    }
}

fn method(p: &Patterns, name: &str, args: &Args) -> Asked {
    let text = |place, name| args.read::<String>(place, name, None);
    let turn = |place, name| args.read::<Turn>(place, name, None);
    match name {
        "confides_mail" | "confides" | "forget_private" | "live" | "asks_her" | "wanted" | "supersede" | "drop_unfinished" | "keep"
        | "meant" | "wish" | "live_offers" | "last_songs" | "once_more" => session::session(p, name, args),
        "own" => orders::own(p, args),
        "decide" => orders::decide(p, args),
        "decisions" | "_work" | "change_pills" => inbox(name, &attributes_at(args, 0, "self")?),
        "holds_his" => got(turns::holds_his(&held::<Vec<String>>(&attributes_at(args, 1, "job")?, "read")?)),
        "about_his" => {
            let mine = attributes_at(args, 0, "self")?;
            let private = attributes_at(args, 1, "job")?.get("private").is_some_and(python::truthy);
            let wanted = match agent(&mine)? {
                Some(agent) => typed(&plain(field(&agent, "wanted()")?))?,
                None if private => Vec::new(),
                None => return Ok(Answer::Raises("AttributeError")),
            };
            got(turns::about_his(private, &wanted))
        }
        "without" => {
            let talk: Vec<Value> = args.read(1, "talk", None)?;
            let lines: Vec<(String, Line)> = talk.iter().map(typed).collect::<Result<_, _>>()?;
            let gone = turns::without(p, &lines, &turn(2, "older")?)?.unwrap_or_default();
            got(talk.iter().enumerate().filter(|(at, _)| !gone.contains(at)).map(|(_, line)| line).collect::<Vec<_>>())
        }
        "adds" => got(turns::adds(p, &turn(1, "turn")?.words)),
        "replaces" => got(turns::replaces(p, &turn(1, "turn")?)),
        "drop" => {
            let mut given = object(args, 1, "turn")?;
            let changed = session::drop_turn(&mut given)?;
            let told = fields_of(&given, &["corrected", "steps", "task"]);
            after(Value::Null, changed.then_some((1, told)))
        }
        "jobs_in_view" => jobs_in_view(p, args),
        "booked_in_view" => {
            let mine = attributes_at(args, 0, "self")?;
            let state: Map<String, Value> = typed(field(&mine, "state")?)?;
            let entries: Vec<Entry> = held(&state, "booked")?;
            let (now, _) = now_of(args)?;
            let said = turns::booked_in_view(&entries, now).map_err(|wrong| NotAsked(format!("{wrong:?}")))?;
            let booked: Vec<&str> = entries.iter().map(|entry| entry.id.as_str()).collect();
            after(said, [(1, fields([("booked", json!(booked))]))])
        }
        "_numbered" => {
            let booked: Vec<Value> = held(&object(args, 1, "turn")?, "booked")?;
            let number = args.arg(2, "number", None).filter(|number| number.is_i64()).and_then(Value::as_i64);
            got(number
                .and_then(|number| turns::numbered(booked.len(), number))
                .and_then(|at| booked.get(at))
                .into_iter()
                .collect::<Vec<_>>())
        }
        "_booked_words" => {
            let spec: Spec = args.read(1, "spec", None)?;
            let now = DateTime::fromisoformat(&text(3, "now")?).map_err(|wrong| NotAsked(format!("{wrong:?}")))?;
            let said = turns::booked_words(&spec, args.read(2, "remind", None)?, now);
            got(said.map_err(|wrong| NotAsked(format!("{wrong:?}")))?)
        }
        "names" => {
            let track: Track = args.read(2, "track", None)?;
            got(songs::names(p, &text(1, "words")?, &track.title)?)
        }
        "tab_names" => {
            let mine = attributes_at(args, 0, "self")?;
            let Some(observer) = mine.get("observer").filter(|observer| !observer.is_null()) else { return got([(); 0]) };
            let observer: Map<String, Value> = typed(field(&typed(observer)?, "$stub")?)?;
            let lines: Vec<String> = typed(&plain(field(&observer, "tab_brief()")?))?;
            got(lines.iter().map(|line| songs::tab_name(p, line)).collect::<Result<Vec<_>, _>>()?)
        }
        "repeats" => got(rule!(offers::repeats(p, &text(1, "words")?, &text(2, "told")?))),
        "echoes" => {
            let question: Waiting = args.read(2, "question", None)?;
            got(rule!(offers::echoes(p, &text(1, "words")?, &question.text, &question.hint)))
        }
        "names_change" => {
            let offer = attributes_at(args, 1, "offer")?;
            let request = offer.get("request").filter(|request| python::truthy(request)).map(python::str).unwrap_or_default();
            got(offers::names_change(p, &request, &text(2, "text")?)?)
        }
        "to_read" => {
            let question: Waiting = args.read(1, "question", None)?;
            got(offers::to_read(question.read, question.readings))
        }
        "picked" => {
            let question: Waiting = args.read(1, "question", None)?;
            got(offers::choice(p, &question, &text(2, "words")?))
        }
        _ => Err(NotAsked(format!("not ported: Actions.{name}"))),
    }
}

fn fields_of(of: &Map<String, Value>, names: &[&str]) -> Map<String, Value> {
    names.iter().filter_map(|&name| Some((name.to_owned(), of.get(name)?.clone()))).collect()
}

fn jobs_in_view(p: &Patterns, args: &Args) -> Asked {
    let mine = attributes_at(args, 0, "self")?;
    let turn = object(args, 1, "turn")?;
    if mine.get("queue").is_some_and(|queue| !queue.is_null()) {
        return Err(NotAsked("the queue's jobs are left alone (#335)".to_owned()));
    }
    let agent = agent(&mine)?;
    let (written, jobs) = jobs(agent.as_ref().and_then(|agent| agent.get("recent()")))?;
    let doing = agent.as_ref().and_then(|agent| agent.get("doing()")).map(plain);
    let doing = doing.as_ref().and_then(Value::as_str).unwrap_or_default();
    let mut gone: Vec<String> = held(&mine, "_replaced")?;
    if let Some(redoes) = turn.get("redoes").filter(|redoes| !redoes.is_null()) {
        let given: Vec<Value> = held(&typed(redoes)?, "given")?;
        for starting in &given {
            let job =
                starting.get("$task").and_then(|task| task.get("result")).ok_or_else(|| NotAsked("a job that is given".to_owned()))?;
            gone.push(typed(field(&typed(&plain(job))?, "id")?)?);
        }
    }
    let gone: BTreeSet<&str> = gone.iter().map(String::as_str).collect();
    let (_, now) = now_of(args)?;
    let (said, shown) = rule!(turns::jobs_in_view(p, &jobs, &gone, now, |_| doing.to_owned()));
    after(said, [(1, fields([("jobs", json!(chosen(&written, &shown))), ("queued", json!([]))]))])
}

/// The staticmethods: a recorded call of one gives no object before its arguments.
const STATIC: [&str; 19] = [
    "confides_mail",
    "holds_his",
    "without",
    "replaces",
    "adds",
    "live",
    "supersede",
    "drop",
    "keep",
    "names",
    "meant",
    "repeats",
    "echoes",
    "names_change",
    "to_read",
    "picked",
    "_numbered",
    "_booked_words",
    "last_songs",
];

pub(crate) fn call_line(name: &str, case: &Value) -> Asked {
    let alone = name.strip_prefix("Actions.").is_some_and(|name| STATIC.contains(&name))
        && case.get("args").and_then(|args| args.get(0)).and_then(|first| first.get("$object")) != Some(&json!("Actions"));
    let mut args = Args::from_line(case);
    if !alone {
        return call(name, &args);
    }
    args.positional.insert(0, json!({}));
    // ... and the judge sees of it only what comes back, not what is changed
    call(name, &args).map(|answer| match answer {
        Answer::After(said, _) => Answer::Got(said),
        other => other,
    })
}

fn call(name: &str, args: &Args) -> Asked {
    let p = PATTERNS.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?;
    if let Some(name) = name.strip_prefix("Actions.") {
        return method(p, name, args);
    }
    let text = |place, name| args.read::<String>(place, name, None);
    let track = |place| args.read::<Track>(place, "track", None);
    match name {
        "as_done" => {
            let wish: Wish = args.read(0, "wish", None)?;
            got(rule!(songs::as_done(p, &wish, &text(1, "say")?)))
        }
        "came_of" => {
            let outcomes: Vec<String> = args.read(1, "outcomes", None)?;
            got(words::came_of(&text(0, "state")?, &outcomes.iter().map(String::as_str).collect::<Vec<_>>()))
        }
        "night" => got(words::night(now_of(args)?.0.hour())),
        "first_asks" => got(words::first_asks(p, &text(0, "say")?)),
        "by_word" => {
            let question: Waiting = args.read(0, "question", None)?;
            let answers: Vec<&str> = question.buttons.iter().map(|button| button.answer.as_str()).collect();
            got(rule!(words::by_word(question.button || !question.kind.is_empty(), &answers)))
        }
        "pressed_for" => {
            let pressed = args.arg(0, "proof", None).is_some_and(|proof| proof.get("question_id").is_some());
            rule!(words::pressed_for(if pressed { &Proof::Pressed } else { &Proof::Words }));
            got(Value::Null)
        }
        "barred" => {
            let needs = object(args, 0, "needs")?;
            // no settings and no way to his company in the empty home the judge asks Python in
            let allowed = !needs.get("allows").is_some_and(python::truthy);
            got(words::barred(p, allowed, false, &text(1, "order")?)?)
        }
        "youtube_refusal" => got(words::youtube_refusal(attributes_at(args, 0, "refused")?.get("signed").is_some_and(python::truthy))),
        "_norm" => got(p.norm(&args.read::<Option<String>>(0, "text", None)?.unwrap_or_default())?),
        "title_in" => got(songs::title_in(p, &text(0, "words")?, &text(1, "title")?)?),
        "heard_as" => got(rule!(songs::heard_as(p, &text(0, "word")?, &track(1)?))),
        "clear_wish" => got(rule!(songs::clear_wish(p, &text(0, "words")?, &track(1)?))),
        "picked" => {
            let (head, found) = songs::picked(p, &text(0, "text")?)?;
            got((json_of(head), found.into_iter().map(json_of).collect::<Vec<_>>()))
        }
        "_bare" => got(songs::bare(p, &text(0, "name")?)?),
        "song_button" => got(songs::song_button(p, &track(0)?)?),
        "song_name" => {
            let track = track(0)?;
            got(songs::song_name(&track.title, track.artist.as_deref()))
        }
        "_pill" => got(pill::pill(p, &text(0, "order")?)?),
        "queue_of" => {
            let jobs: Vec<Job> = args.read(0, "jobs", None)?;
            let more: Vec<Pill> = args.read(1, "more", Some(Vec::new()))?;
            got(pill::queue_of(p, &jobs, &more)?)
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
