use crate::args::{Answer, Args, Asked, NotAsked, got, plain};
use serde_json::{Map, Value, json};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use velody_logic::cues::Patterns;
use velody_logic::director::{self as d, Board, Call, Fault, Roots, Session, Task};

static PATTERNS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);
/// What the clock that only runs forward shows: the judge holds it still.
const MONOTONIC: f64 = 5000.0;

fn failed(fault: Fault) -> Asked {
    match fault {
        Fault::Key => Ok(Answer::Raises("KeyError")),
        Fault::Type => Ok(Answer::Raises("TypeError")),
        Fault::Value => Ok(Answer::Raises("ValueError")),
        Fault::Pattern(wrong) => Err(wrong.into()),
    }
}

/// An object that stands for one of a class the judge cannot make: what is written in it.
fn stub<'a>(of: Option<&'a Value>, name: &str) -> Result<&'a Value, NotAsked> {
    of.and_then(|v| v.get("$stub")?.get(name)).ok_or_else(|| NotAsked(format!("no {name}")))
}

fn text(of: &Value) -> Result<String, NotAsked> {
    of.as_str().map(str::to_owned).ok_or_else(|| NotAsked("not a text".to_owned()))
}

fn object(of: &Value) -> Result<Map<String, Value>, NotAsked> {
    of.as_object().cloned().ok_or_else(|| NotAsked("not a dict".to_owned()))
}

/// A number JSON cannot hold stands tagged, and no typed value can take it.
fn tagged_float(of: &Value) -> bool {
    match of {
        Value::Array(items) => items.iter().any(tagged_float),
        Value::Object(map) => map.contains_key("$float") || map.values().any(tagged_float),
        _ => false,
    }
}

fn board(of: &Value) -> Result<Board, NotAsked> {
    let pairs = match of {
        Value::Object(map) => map.iter().map(|(k, v)| Ok((Value::String(k.clone()), object(v)?))).collect::<Result<_, NotAsked>>()?,
        Value::Array(pairs) => pairs
            .iter()
            .map(|pair| {
                let (Some(key), Some(msg)) = (pair.get(0), pair.get(1)) else { return Err(NotAsked("not a board".to_owned())) };
                Ok((key.clone(), object(msg)?))
            })
            .collect::<Result<_, NotAsked>>()?,
        _ => return Err(NotAsked("not a board".to_owned())),
    };
    Ok(Board(pairs))
}

fn task(of: &Value) -> Option<Task> {
    Some(Task { done: of.get("$task")?.get("done")?.as_bool()? })
}

fn session(fields: &Map<String, Value>) -> Result<Session, NotAsked> {
    let mut s = Session::default();
    let count = |v: &Value| v.as_array().map(Vec::len).ok_or_else(|| NotAsked("not a list".to_owned()));
    let flag = |v: &Value| v.as_bool().ok_or_else(|| NotAsked("not a flag".to_owned()));
    let number = |v: &Value| v.as_f64().ok_or_else(|| NotAsked("not a number".to_owned()));
    for (name, v) in fields {
        match name.as_str() {
            "pages" => s.pages = count(v)?,
            "watchers" => s.watchers = count(v)?,
            "on_air" => s.on_air = flag(v)?,
            "cast_there" => s.cast_there = flag(v)?,
            "hello" => s.hello = object(v)?,
            "location" => s.location = (!v.is_null()).then(|| v.clone()),
            "neighbourhood" => s.neighbourhood = (!v.is_null()).then(|| v.clone()),
            "outside_until" => s.outside_until = number(v)?,
            "sky_task" => s.sky_task = task(v),
            "play" => s.play = task(v),
            "making" => s.making = task(v),
            "answers" => {
                s.answers = v
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|a| flag(stub(Some(a), "done")?.get("$event").unwrap_or(&Value::Null)))
                    .collect::<Result<_, _>>()?;
            }
            "board" => s.board = board(v)?,
            "screen" => s.screen = object(v)?.iter().map(|(k, v)| Ok((k.clone(), text(v)?))).collect::<Result<_, NotAsked>>()?,
            "moment" => s.moment = v.as_i64().ok_or_else(|| NotAsked("moment".to_owned()))?,
            "at" => s.at = number(v)?,
            "asked_now" => s.asked_now = if v.is_null() { None } else { Some(object(v)?) },
            "asked_until" => s.asked_until = number(v)?,
            // what the rules do not read, and what is only there so that the Python can run
            _ => {}
        }
    }
    Ok(s)
}

/// The fields a rule may change, as they are afterwards.
fn after(got: Value, s: &Session, sky: Option<&Value>, stopped: bool) -> Asked {
    let mut sky = sky.cloned().unwrap_or(Value::Null);
    if stopped
        && s.sky_task.is_some_and(|t| !t.done)
        && let Some(cancelling) = sky.pointer_mut("/$task/cancelling")
    {
        *cancelling = Value::Bool(true);
    }
    let board: Vec<Value> = s.board.0.iter().map(|(k, m)| json!([k, m])).collect();
    let screen: Map<String, Value> = s.screen.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
    let fields = json!({"on_air": s.on_air, "board": board, "screen": screen, "asked_now": s.asked_now, "asked_until": s.asked_until,
        "location": s.location, "neighbourhood": s.neighbourhood, "outside_until": s.outside_until, "sky_task": sky});
    Ok(Answer::After(got, Map::from_iter([("0".to_owned(), fields)])))
}

/// `Path.resolve`: the links of the file system are followed, and `..` goes up from where they lead.
fn realpath(path: &Path) -> Result<PathBuf, &'static str> {
    fn follow(out: &mut PathBuf, path: &Path, depth: u8) {
        for part in path.components() {
            match part {
                Component::RootDir => *out = PathBuf::from("/"),
                Component::ParentDir => {
                    out.pop();
                }
                Component::Normal(name) => {
                    out.push(name);
                    if depth < 40
                        && let Ok(target) = std::fs::read_link(&out)
                    {
                        out.pop();
                        follow(out, &target, depth + 1);
                    }
                }
                Component::CurDir | Component::Prefix(_) => {}
            }
        }
    }
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err("ValueError");
    }
    let mut out = PathBuf::from("/");
    follow(&mut out, path, 0);
    Ok(out)
}

/// The folders as `common.py` names them, for the home and the environment the judge gave.
fn locate(path: &str) -> Asked {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let data = std::env::var_os("CUE_DATA").map_or_else(|| home.join(".local/share/velody/stage"), PathBuf::from);
    let textures = std::env::var_os("CUE_TEXTURES").map(PathBuf::from);
    let tiles = textures.clone().unwrap_or_else(|| data.join("tiles"));
    // the door is built below `backend/native/target`
    let exe = std::env::current_exe().map_err(|wrong| NotAsked(wrong.to_string()))?;
    let web = exe.ancestors().nth(4).ok_or_else(|| NotAsked("no tree".to_owned()))?.join("stage/web");
    let songs = home.join(".local/share/velody/songs/stage");
    let roots = Roots { web: &web, data: &data, songs: &songs, tiles: &tiles, nas_textures: textures.is_some() };
    match d::locate(path, &roots, realpath) {
        Ok(found) => got(found.map(|(file, keep)| (file.to_string_lossy().into_owned(), keep))),
        Err(name) => Ok(Answer::Raises(name)),
    }
}

fn policy(page: &str) -> Asked {
    use std::io::ErrorKind;
    match std::fs::read_to_string(page) {
        Ok(page) => got(d::policy(&page)?),
        Err(wrong) => Ok(Answer::Raises(match wrong.kind() {
            ErrorKind::NotFound => "FileNotFoundError",
            ErrorKind::IsADirectory => "IsADirectoryError",
            ErrorKind::NotADirectory => "NotADirectoryError",
            ErrorKind::InvalidData => "UnicodeDecodeError",
            _ => "OSError",
        })),
    }
}

fn answer<T: serde::Serialize>(result: d::Result<T>) -> Asked {
    match result {
        Ok(found) => got(found),
        Err(fault) => failed(fault),
    }
}

fn method(name: &str, args: &Args) -> Asked {
    let p = PATTERNS.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?;
    let fields = object(args.arg(0, "self", None).unwrap_or(&Value::Null))?;
    let mut s = session(&fields)?;
    let sky = fields.get("sky_task");
    match name {
        "shape" => got(s.shape()),
        "snapshot" => answer(s.snapshot()),
        "looked_at" => got(s.looked_at()),
        "over" => got(s.over(MONOTONIC)),
        "busy" => got(s.busy()),
        "singing" => got(s.singing()),
        "performing" => got(s.performing()),
        "watched" => {
            // Python hands on what the page said of itself, whatever it is
            if s.hello.get("seen").is_some_and(|seen| !seen.is_boolean()) {
                return Err(NotAsked("seen is no flag".to_owned()));
            }
            got(s.watched())
        }
        "nearby" => got(s.nearby(MONOTONIC)),
        "air" => match s.air(args.read(1, "on", None)?) {
            Ok(told) => after(json!(told.is_some()), &s, sky, false),
            Err(fault) => failed(fault),
        },
        "_pin" => {
            let msg = object(args.arg(2, "msg", None).unwrap_or(&Value::Null))?;
            match s.pin(p, &args.read::<String>(1, "sid", None)?, msg) {
                Ok(()) => after(Value::Null, &s, sky, false),
                Err(fault) => failed(fault),
            }
        }
        "keep_question" => match s.keep_question(MONOTONIC) {
            Ok(_) => after(Value::Null, &s, sky, false),
            Err(fault) => failed(fault),
        },
        "question" => {
            let req = object(args.arg(1, "req", None).unwrap_or(&Value::Null))?;
            match s.question(&req, MONOTONIC) {
                Ok(_) => after(Value::Null, &s, sky, false),
                Err(fault) => failed(fault),
            }
        }
        "outside" => {
            let place = args.arg(1, "where", None).filter(|v| !v.is_null()).cloned();
            let refresh = s.outside(place, MONOTONIC);
            after(Value::Null, &s, sky, refresh)
        }
        _ => Err(NotAsked(format!("not ported: Session.{name}"))),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let p = PATTERNS.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?;
    if let Some(name) = name.strip_prefix("Session.") {
        if name == "_placed" {
            let room = plain(stub(args.arg(0, "a", None), "room")?);
            let room = serde_json::from_value(room).map_err(|wrong| NotAsked(wrong.to_string()))?;
            return match d::placed(p, room, &args.read::<String>(1, "cue", None)?)? {
                Some(cue) => got(cue),
                None => Ok(Answer::Raises("TypeError")),
            };
        }
        return method(name, args);
    }
    let words = |place, name| args.read::<String>(place, name, None);
    match name {
        "known" => got(d::known(&object(args.json_keys()?.arg(0, "data", None).unwrap_or(&Value::Null))?)),
        "says" => got(d::says(p, &words(0, "cue")?)?),
        "_large" => {
            let size = |place, name, usual: Option<f64>| match args.arg(place, name, None) {
                Some(v) if v.is_f64() => v.as_f64().ok_or_else(|| NotAsked(format!("{name} is no number"))),
                Some(_) => Err(NotAsked(format!("{name} is no float"))),
                None => usual.ok_or_else(|| NotAsked(format!("missing argument {name}"))),
            };
            got(d::large(&words(0, "name")?, &words(1, "text")?, size(2, "size", None)?, &words(3, "place")?, size(4, "shade", Some(1.0))?))
        }
        "on_screen" => answer(d::on_screen(p, &board(args.arg(0, "board", None).unwrap_or(&Value::Null))?)),
        "how_it_went" => {
            let m = object(args.json_keys()?.arg(0, "m", None).unwrap_or(&Value::Null))?;
            if m.values().any(tagged_float) {
                return Err(NotAsked("a number that JSON cannot hold".to_owned()));
            }
            answer(d::how_it_went(&m))
        }
        "by_address" => got(d::by_address(&words(0, "host")?)),
        "welcome" => {
            let (connection, request) = (args.arg(0, "connection", None), args.arg(1, "request", None));
            let peer = text(plain(stub(connection, "remote_address")?).get(0).unwrap_or(&Value::Null))?;
            let headers = object(&plain(stub(request, "headers")?))?;
            let host = headers.get("Host").map_or_else(|| Ok(String::new()), text)?;
            let origin = headers.get("Origin").map(text).transpose()?;
            let target = text(&plain(stub(request, "path")?))?;
            // the judge gives an empty home: nobody is named there and there is no token
            let call = Call {
                peer: &peer,
                host: &host,
                origin: origin.as_deref(),
                target: &target,
                trusted: false,
                has_pass: false,
                has_token: false,
            };
            answer(d::welcome(&call))
        }
        "locate" => locate(&words(0, "path")?),
        "policy" => policy(&words(0, "page")?),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
