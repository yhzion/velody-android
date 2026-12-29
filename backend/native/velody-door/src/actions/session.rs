//! The methods that read a session, and what they change of it.

use super::orders::{Deed, ready};
use super::{agent, attributes_at, context, held, jobs, live_offers, now_of, plain, without_answer};
use crate::answer::{Heard, after, deeds, field, fields, object, typed};
use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::{Map, Value, json};
use velody_logic::actions::Patterns;
use velody_logic::actions::songs::{self, Meant};
use velody_logic::actions::turns::{self, Talk};
use velody_logic::answer::Turn;
use velody_logic::py::value as python;

fn talk(session: &Map<String, Value>) -> Result<(String, bool, bool), NotAsked> {
    let mode = typed(field(session, "mode")?)?;
    Ok((mode, session.get("haru").is_some_and(|haru| !haru.is_null()), session.get("quiet").is_some_and(python::truthy)))
}

fn is_live((mode, haru, quiet): &(String, bool, bool)) -> bool {
    turns::live(Talk { mode, haru: *haru, quiet: *quiet })
}

/// An answer that is not wanted any more, done to the object of the case.
pub(super) fn drop_turn(given: &mut Map<String, Value>) -> Result<bool, NotAsked> {
    let mut turn: Turn = typed(&Value::Object(given.clone()))?;
    let was = turn.corrected;
    let dropped = turns::drop_turn(&mut turn);
    let mut changed = false;
    if turn.corrected != was {
        given.insert("corrected".to_owned(), json!(turn.corrected));
        changed = true;
    }
    if !dropped.silence.is_empty() {
        let Some(Value::Array(steps)) = given.get_mut("steps") else { return Err(NotAsked("steps are a list".to_owned())) };
        for at in dropped.silence {
            let Some(Value::Object(step)) = steps.get_mut(at) else { return Err(NotAsked("a step is an object".to_owned())) };
            let mut voice = Heard::read(typed(field(step, "voice")?)?)?;
            voice.discard()?;
            step.insert("voice".to_owned(), Value::Object(voice.told()));
            changed = true;
        }
    }
    if dropped.cancel {
        let Some(task) = given.get_mut("task").and_then(|task| task.get_mut("$task")) else {
            return Err(NotAsked("a turn without its task".to_owned()));
        };
        if task.get("done") != Some(&Value::Bool(true)) && task.get("cancelling") != Some(&Value::Bool(true)) {
            task["cancelling"] = Value::Bool(true);
            changed = true;
        }
    }
    Ok(changed)
}

/// The methods that read a session, and what they change of it.
pub(super) fn session(p: &Patterns, name: &str, args: &Args) -> Asked {
    let mine = attributes_at(args, 0, "self")?;
    let session = attributes_at(args, 1, "session")?;
    let turn = |place, name| args.read::<Turn>(place, name, None);
    let (_, at) = now_of(args)?;
    match name {
        "confides_mail" => {
            let context = context(&session)?;
            got(turns::confides_mail(at, held(&context, "private_until")?))
        }
        "confides" => got(confides(&mine, &context(&session)?, at)?),
        "forget_private" => {
            let mut context = context(&session)?;
            let marked = context.contains_key("private_until") || context.contains_key("files_until");
            if !marked || confides(&mine, &context, at)? {
                return got(Value::Null);
            }
            let lines: Vec<Value> = typed(field(&session, "transcript")?)?;
            let mine: Vec<&Value> = lines.iter().filter(|line| line.get(0).and_then(Value::as_str) == Some("user")).collect();
            context.shift_remove("private_until");
            context.shift_remove("files_until");
            context.insert("research".to_owned(), json!(""));
            context.insert("private_last".to_owned(), json!(false));
            after(Value::Null, [(1, fields([("context", Value::Object(context)), ("transcript", json!(mine))]))])
        }
        "live" => got(is_live(&talk(&session)?)),
        "asks_her" => {
            let turn = turn(2, "turn")?;
            let live = is_live(&talk(&session)?);
            // `addressed` is asked only when nothing else has said no; a stub that has none is none of those cases
            let addressed = session.get("addressed").is_some_and(python::truthy);
            let music = session.get("music_playing").is_some_and(python::truthy);
            got(rule!(turns::asks_her(p, live, &turn, addressed, music)))
        }
        "wanted" => got(turns::wanted(turn(2, "turn")?.request, held(&context(&session)?, "music_request")?)),
        "supersede" => {
            let mut context = context(&session)?;
            let request = turns::supersede(held(&context, "music_request")?);
            context.insert("music_request".to_owned(), json!(request));
            after(Value::Null, [(1, fields([("context", Value::Object(context))])), (2, fields([("request", json!(request))]))])
        }
        "drop_unfinished" => {
            let mut context = context(&session)?;
            let Some(working) = context.get_mut("working") else { return got(Value::Null) };
            let Value::Array(working) = working else { return Err(NotAsked("working is a list".to_owned())) };
            let mut changed = false;
            for turn in working {
                let Value::Object(turn) = turn else { return Err(NotAsked("a turn is an object".to_owned())) };
                changed |= drop_turn(turn)?;
            }
            after(Value::Null, changed.then(|| (1, fields([("context", Value::Object(context))]))))
        }
        "keep" => {
            let mut context = context(&session)?;
            let turn = object(args, 2, "turn")?;
            let at: f64 = held(&turn, "at")?;
            let found: String = args.read(3, "found", None)?;
            let private: bool = args.read(4, "private", Some(false))?;
            if !turns::keeps(at, held(&context, "research_at")?) {
                return got(Value::Null);
            }
            context.insert("research".to_owned(), json!(found));
            context.insert("research_at".to_owned(), json!(at));
            context.insert("private_last".to_owned(), json!(private));
            after(Value::Null, [(1, fields([("context", Value::Object(context))]))])
        }
        "meant" => {
            let turn = turn(2, "turn")?;
            let raw: Value = args.json_keys()?.read(3, "raw", None)?;
            match songs::meant(p, &turn, &raw)? {
                Meant::Yes => got(true),
                Meant::NotHers => got(false),
                Meant::AsTheEarSays { words, does } => {
                    let ear = typed::<Map<String, Value>>(field(&session, "side")?)?;
                    let judged = field(&typed(field(&ear, "$stub")?)?, "judged()")?.clone();
                    if judged == json!({"$args": true}) { got([words, does]) } else { got(plain(&judged)) }
                }
            }
        }
        "wish" => {
            let raw: Map<String, Value> = args.json_keys()?.read(3, "raw", None)?;
            rule!(songs::wish(p, &raw, held(&session, "music_playing")?));
            got(ready([("run", Deed::Wish.told())]))
        }
        "live_offers" => {
            let mut context = context(&session)?;
            if !live_offers(&mut context, at)? {
                return Ok(Answer::Raises("KeyError"));
            }
            let said = deeds(context.get("offers").unwrap_or(&Value::Null));
            after(said, [(1, fields([("context", deeds(&Value::Object(context)))]))])
        }
        "last_songs" | "once_more" => {
            if name == "once_more" && songs::another_one(p, &turn(2, "turn")?.heard)? {
                return got([(); 0]);
            }
            let context = context(&session)?;
            let playlist: Map<String, Value> = held(&context, "playlist")?;
            let tracks: Vec<Value> = held(&playlist, "tracks")?;
            let ids: Vec<Option<&str>> = tracks.iter().map(|track| track.get("id").and_then(Value::as_str)).collect();
            let playing: Option<String> = held(&context, "now_playing")?;
            let Some(from) = rule!(songs::last_song(&ids, playing.as_deref(), held(&context, "played_at")?, at)) else {
                return got([(); 0]);
            };
            let coming: Vec<Value> = held(&playlist, "coming")?;
            got(tracks.iter().skip(from).chain(&coming).collect::<Vec<_>>())
        }
        _ => Err(NotAsked(format!("not ported: Actions.{name}"))),
    }
}

pub(super) fn confides(mine: &Map<String, Value>, context: &Map<String, Value>, now: f64) -> Result<bool, NotAsked> {
    let agent = agent(mine)?;
    let (_, jobs) = jobs(agent.as_ref().and_then(|agent| agent.get("recent()")))?;
    Ok(turns::confides(now, held(context, "private_until")?, held(context, "files_until")?, &jobs))
}
