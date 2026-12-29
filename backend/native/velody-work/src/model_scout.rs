//! Looks on Hugging Face for a model that can do what he wishes for, and brings one here.
//!
//! ```text
//! velody-work model-scout find "korean text to speech with emotion" [--task text-to-speech] [--most 8]
//! velody-work model-scout bring OWNER/NAME [--at REVISION]
//! ```
//!
//! `find` names what fits this machine, the best first, and says what speaks against each. `bring` downloads one revision
//! and prints its folder and hash. Files that run code when they are opened are never brought. What speaks for and against a
//! model is `velody_logic::model_scout`.

use serde_json::{Map, Value, json};
use std::ffi::OsString;
use std::process::ExitCode;
use std::time::Instant;
use velody_logic::model_scout::{self as rules, Judged};
use velody_logic::py::date::{DateTime, Offset};
use velody_logic::py::raised::Raised;
use velody_logic::py::re::{Flags, Re};
use velody_logic::py::{num, text, value};
use velody_logic::sys;
use velody_out::net::{Decode, HttpReq, HttpValue, OutError, SecretString, http};
use velody_out::run::{NotRun, TextRun, text as run_text};

use crate::say;

const HUB: &str = "https://huggingface.co";
/// Files that hold no code of a stranger.
const SAFE: &str = r"\.(?:safetensors|onnx|onnx_data|gguf|json|txt|model|tiktoken|jinja|md|yaml|yml|wav|npz)$";
/// Bytes beyond which nothing is brought without asking him.
const HEAVIEST: f64 = 60e9;

/// Why nothing was found or brought, after the class Python raises: `Os` and `Value` are told in one line, a `Key` is left
/// out of a search, and the rest is a fault of the program.
#[derive(Debug)]
enum Wrong {
    Os(String),
    Value(String),
    Key(String),
    Other(String),
}

impl From<Raised> for Wrong {
    fn from(wrong: Raised) -> Self {
        match wrong {
            Raised::Python("ValueError") => Self::Value("ValueError".to_owned()),
            Raised::Python("KeyError") => Self::Key("KeyError".to_owned()),
            Raised::Python(name) => Self::Other(name.to_owned()),
            Raised::Ours("ValueError", words) => Self::Value(words),
            Raised::Ours(name, words) => Self::Other(format!("{name}: {words}")),
            Raised::Pattern(wrong) => Self::Other(wrong.to_string()),
        }
    }
}

// ----------------------------------------------------------------- the command line

const PROG: &str = "velody-work model-scout";
const TOP_USAGE: &str = "usage: velody-work model-scout [-h] {find,bring} ...";
const FIND_USAGE: &str = "usage: velody-work model-scout find [-h] [--task TASK] [--most MOST] wish";
const BRING_USAGE: &str = "usage: velody-work model-scout bring [-h] [--at AT] id";
const TOP_HELP: &str = r#"usage: velody-work model-scout [-h] {find,bring} ...

Looks on Hugging Face for a model that can do what he wishes for, and brings one here. It is the first thing to be done with a wish that needs an ability Velody does not have
(``dev_loop.build_brief``): what a good open model does in a second needs no code of our own.

    tools/native/run.sh velody-work model-scout find "korean text to speech with emotion" [--task text-to-speech] [--most 8]
    tools/native/run.sh velody-work model-scout bring OWNER/NAME [--at REVISION]

``find`` names what fits this machine, the best first, and says what speaks against each. ``bring`` downloads one revision and prints its folder and hash to be written into the
code. Files that run code when they are opened (pickles, python of a stranger) are never brought.

positional arguments:
  {find,bring}

options:
  -h, --help    show this help message and exit"#;
const FIND_HELP: &str = r"usage: velody-work model-scout find [-h] [--task TASK] [--most MOST] wish

positional arguments:
  wish

options:
  -h, --help   show this help message and exit
  --task TASK
  --most MOST";
const BRING_HELP: &str = r"usage: velody-work model-scout bring [-h] [--at AT] id

positional arguments:
  id

options:
  -h, --help  show this help message and exit
  --at AT";

#[derive(Debug)]
enum Asked {
    Find { wish: String, task: String, most: i128 },
    Bring { id: String, at: String },
}

/// What `argparse` does instead of an answer: it prints help and leaves with 0, or says why not and leaves with 2.
#[derive(Debug)]
enum Stop {
    Help(&'static str),
    Wrong { usage: &'static str, prog: String, why: String },
}

/// Whether `argparse` takes `arg` for an option rather than a value.
fn is_option(arg: &str, known: &[&'static str]) -> bool {
    let Some(rest) = arg.strip_prefix('-').filter(|rest| !rest.is_empty()) else { return false };
    if resolve(arg, known).is_some() {
        return true;
    }
    // a negative number is a value, and so is what holds a space
    let number = rest.strip_prefix('.').unwrap_or(rest).starts_with(|c: char| c.is_ascii_digit());
    !number && !arg.contains(' ')
}

/// The option that `arg` names, whole or by the beginning of its long name, and the value written after it.
fn resolve<'a>(arg: &'a str, known: &[&'static str]) -> Option<(&'static str, Option<&'a str>)> {
    if arg.starts_with("-h") {
        return Some(("--help", None));
    }
    let (name, value) = arg.split_once('=').map_or((arg, None), |(name, value)| (name, Some(value)));
    if name.len() < 3 || !name.starts_with("--") {
        return None;
    }
    known.iter().copied().chain(["--help"]).find(|option| option.starts_with(name)).map(|option| (option, value))
}

/// The options and the one value of a subcommand; what it does not know goes to `extras`.
struct Given {
    options: Vec<(&'static str, String)>,
    value: Option<String>,
}

fn subcommand(
    name: &str,
    args: &[String],
    known: &[&'static str],
    wanted: &str,
    usage: &'static str,
    help: &'static str,
    extras: &mut Vec<String>,
) -> Result<(Given, String), Stop> {
    let wrong = |why: String| Stop::Wrong { usage, prog: format!("{PROG} {name}"), why };
    let mut given = Given { options: Vec::new(), value: None };
    let mut literal = false;
    let mut rest = args.iter().peekable();
    while let Some(arg) = rest.next() {
        if !literal && arg == "--" {
            literal = true;
        } else if !literal && is_option(arg, known) {
            match resolve(arg, known) {
                Some(("--help", Some(value))) => {
                    return Err(wrong(format!("argument -h/--help: ignored explicit argument {}", text::repr_str(value))));
                }
                Some(("--help", None)) => return Err(Stop::Help(help)),
                Some((option, value)) => {
                    let value = match value {
                        Some(value) => value.to_owned(),
                        None => rest
                            .next_if(|next| *next != "--" && !is_option(next, known))
                            .ok_or_else(|| wrong(format!("argument {option}: expected one argument")))?
                            .clone(),
                    };
                    if option == "--most" && num::int_of(&value).is_err() {
                        return Err(wrong(format!("argument --most: invalid int value: {}", text::repr_str(&value))));
                    }
                    given.options.push((option, value));
                }
                None => extras.push(arg.clone()),
            }
        } else if given.value.is_none() {
            given.value = Some(arg.clone());
        } else {
            extras.push(arg.clone());
        }
    }
    let value = given.value.take().ok_or_else(|| wrong(format!("the following arguments are required: {wanted}")))?;
    Ok((given, value))
}

fn parsed(args: &[String]) -> Result<Asked, Stop> {
    let top = |why: String| Stop::Wrong { usage: TOP_USAGE, prog: PROG.to_owned(), why };
    let mut extras = Vec::new();
    let mut literal = false;
    let mut rest = args.iter();
    let does = loop {
        let Some(arg) = rest.next() else {
            return Err(top("the following arguments are required: does".to_owned()));
        };
        if !literal && arg == "--" {
            literal = true;
        } else if !literal && is_option(arg, &[]) {
            match resolve(arg, &[]) {
                Some((_, Some(value))) => {
                    return Err(top(format!("argument -h/--help: ignored explicit argument {}", text::repr_str(value))));
                }
                Some((_, None)) => return Err(Stop::Help(TOP_HELP)),
                None => extras.push(arg.clone()),
            }
        } else {
            break arg.as_str();
        }
    };
    let rest = rest.as_slice();
    let last = |given: &Given, option: &str| given.options.iter().rev().find(|(name, _)| *name == option).map(|(_, value)| value.clone());
    let asked = match does {
        "find" => {
            let (given, wish) = subcommand(does, rest, &["--task", "--most"], "wish", FIND_USAGE, FIND_HELP, &mut extras)?;
            let most = last(&given, "--most").and_then(|most| num::int_of(&most).ok()).unwrap_or(8);
            Asked::Find { wish, task: last(&given, "--task").unwrap_or_default(), most }
        }
        "bring" => {
            let (given, id) = subcommand(does, rest, &["--at"], "id", BRING_USAGE, BRING_HELP, &mut extras)?;
            Asked::Bring { id, at: last(&given, "--at").unwrap_or_default() }
        }
        other => return Err(top(format!("argument does: invalid choice: {} (choose from find, bring)", text::repr_str(other)))),
    };
    if extras.is_empty() { Ok(asked) } else { Err(top(format!("unrecognized arguments: {}", extras.join(" ")))) }
}

// ----------------------------------------------------------------- the hub and this machine

fn network(wrong: &OutError) -> Wrong {
    // `IncompleteRead` of a body that was cut is neither an `OSError` nor a `ValueError`
    if wrong.body_cut() {
        return Wrong::Other("IncompleteRead".to_owned());
    }
    Wrong::Os(if let OutError::HttpStatus { status, .. } = wrong {
        let reason = hyper::StatusCode::from_u16(*status).ok().and_then(|status| status.canonical_reason()).unwrap_or_default();
        format!("HTTP Error {status}: {reason}")
    } else if let OutError::Timeout(_) = wrong {
        // what the TLS socket says
        "The read operation timed out".to_owned()
    } else {
        format!("<urlopen error {wrong}>")
    })
}

async fn get(path: &str, asked: &[(&str, &str)]) -> Result<Value, Wrong> {
    let query: Vec<String> = asked.iter().map(|(name, value)| format!("{}={}", text::quote_plus(name), text::quote_plus(value))).collect();
    let url = if query.is_empty() { format!("{HUB}{path}") } else { format!("{HUB}{path}?{}", query.join("&")) };
    let mut request =
        HttpReq { url: SecretString::new(url), timeout_s: 20.0, decode: Decode::Raw, error_body: false, ..HttpReq::default() };
    request.headers.set("User-Agent", "velody-model-scout");
    let answer = http(request).await.map_err(|wrong| network(&wrong))?;
    let HttpValue::Raw(bytes) = answer.value else { return Err(Wrong::Other("no bytes".to_owned())) };
    let said = String::from_utf8(bytes).map_err(|wrong| Wrong::Value(velody_logic::py::os::not_utf8(wrong.as_bytes())))?;
    serde_json::from_str(&said)
        .map_err(|wrong| Wrong::Value(velody_logic::py::json::loads_error(&said).unwrap_or_else(|| wrong.to_string())))
}

/// What this machine has left, in bytes: on the disk and on its best card.
async fn room() -> Result<(f64, f64), Wrong> {
    let home = sys::home_dir();
    let stat = rustix::fs::statvfs(&home).map_err(|wrong| Wrong::Os(velody_logic::py::os::error(&wrong.into(), &home)))?;
    let disk = stat.f_bavail as f64 * stat.f_frsize as f64;
    let argv = ["nvidia-smi", "--query-gpu=memory.free", "--format=csv,noheader,nounits"];
    let run = TextRun { argv: &argv, cwd: None, env: &[], input: None, timeout_s: 10, label: "nvidia-smi" };
    let listed = match run_text(run).await {
        Ok(done) => done.out,
        Err(NotRun::Timeout(_) | NotRun::Os(_)) => String::new(),
        Err(NotRun::NotText(words)) => return Err(Wrong::Value(words)),
    };
    let mut card = 0.0_f64;
    for free in text::split(&listed) {
        let free = num::int_of(free)
            .map_err(|_unfit| Wrong::Value(format!("invalid literal for int() with base 10: {}", text::repr_str(free))))?;
        card = card.max(free as f64 * 1_048_576.0);
    }
    Ok((disk, card))
}

fn now() -> Result<DateTime, Wrong> {
    let utc = Offset::from_seconds(0).map_err(Raised::from)?;
    Ok(DateTime::from_timestamp_offset(sys::wall_secs(), utc).map_err(Raised::from)?)
}

fn judged(model: &Value, left: (f64, f64)) -> Result<Judged, Wrong> {
    let model: &Map<String, Value> = model.as_object().ok_or_else(|| Wrong::Other("AttributeError".to_owned()))?;
    Ok(rules::judged(model, left.0, left.1, now()?)?)
}

/// What may help with `wish` (a few English words), the best first. The hub searches in names only, so every word is also
/// tried alone, and what is popular for the task goes along.
async fn find(
    wish: &str,
    task: &str,
    most: i128,
    left: (f64, f64),
    mut lookup: impl AsyncFnMut(&str, &[(&str, &str)]) -> Result<Value, Wrong>,
) -> Result<Value, Wrong> {
    let words = Re::new(r"[\w.-]+", Flags::EMPTY).map_err(Raised::from)?;
    let lower = text::lower(wish);
    let words: Vec<&str> = words
        .finditer(&lower)
        .map_err(Raised::from)?
        .iter()
        .filter_map(|found| found.group(0))
        .filter(|word| word.chars().count() > 2)
        .collect();
    let all = words.join(" ");
    let mut asks: Vec<Option<&str>> = vec![Some(&all)];
    asks.extend(words.iter().take(4).map(|word| Some(*word)));
    if !task.is_empty() {
        asks.push(None);
    }
    let mut seen: Vec<Value> = Vec::new();
    for search in asks {
        for order in ["trendingScore", "downloads"] {
            let mut asked: Vec<(&str, &str)> = search.map(|search| ("search", search)).into_iter().collect();
            if !task.is_empty() {
                asked.push(("pipeline_tag", task));
            }
            asked.extend([("sort", order), ("direction", "-1"), ("limit", "12")]);
            let listed = lookup("/api/models", &asked).await?;
            let Value::Array(listed) = listed else { return Err(Wrong::Other("TypeError".to_owned())) };
            for model in listed {
                let id = model.as_object().ok_or_else(|| Wrong::Other("TypeError".to_owned()))?.get("id");
                let id = id.ok_or_else(|| Wrong::Key("'id'".to_owned()))?;
                if id.is_array() || id.is_object() {
                    return Err(Wrong::Other("TypeError: unhashable".to_owned()));
                }
                if !seen.contains(id) {
                    seen.push(id.clone());
                }
            }
        }
    }
    let mut found = Vec::new();
    for id in seen.iter().take(40) {
        let one = match lookup(&format!("/api/models/{}", value::str(id)), &[("blobs", "true")]).await {
            Ok(model) => judged(&model, left),
            Err(wrong) => Err(wrong),
        };
        match one {
            Ok(one) => found.push(one),
            Err(Wrong::Os(_) | Wrong::Value(_) | Wrong::Key(_)) => {}
            Err(wrong) => return Err(wrong),
        }
    }
    found.sort_by(|a, b| b.worth.total_cmp(&a.worth));
    // `found[:most]`, where a negative number counts from the end
    let many = usize::try_from(most.unsigned_abs()).unwrap_or(usize::MAX);
    found.truncate(if most < 0 { found.len().saturating_sub(many) } else { many });
    serde_json::to_value(found).map_err(|wrong| Wrong::Other(wrong.to_string()))
}

struct Download<'a> {
    about: Judged,
    wanted: Vec<&'a str>,
    size: f64,
}

fn download<'a>(id: &str, model: &'a Value, left: (f64, f64)) -> Result<Download<'a>, Wrong> {
    let about = judged(model, left)?;
    let refused: Vec<&str> = about
        .against
        .iter()
        .map(String::as_str)
        .filter(|reason| ["no weights", "gated", "the disk"].iter().any(|start| reason.starts_with(start)))
        .collect();
    if !refused.is_empty() {
        return Err(Wrong::Value(format!("{id}: {}", refused.join("; "))));
    }
    let safe = Re::new(SAFE, Flags::EMPTY).map_err(Raised::from)?;
    let siblings = model.get("siblings").ok_or_else(|| Wrong::Key("'siblings'".to_owned()))?;
    let siblings = siblings.as_array().ok_or_else(|| Wrong::Other("TypeError".to_owned()))?;
    let mut wanted = Vec::new();
    let mut size = 0.0;
    for file in siblings {
        let name = file.get("rfilename").and_then(Value::as_str).ok_or_else(|| Wrong::Other("TypeError".to_owned()))?;
        if safe.search(name).map_err(Raised::from)?.is_some() {
            wanted.push(name);
        }
    }
    for file in siblings {
        if file.get("rfilename").and_then(Value::as_str).is_some_and(|name| wanted.contains(&name)) {
            let said = file.get("size").filter(|said| value::truthy(said));
            let bytes = said.map_or(Ok(0.0), |said| {
                let unfit = || Wrong::Value("invalid size".to_owned());
                if let Value::String(said) = said {
                    num::int_of(said).map(|size| size as f64).map_err(|_unfit| unfit())
                } else {
                    value::number(said).map(f64::trunc).ok_or_else(unfit)
                }
            })?;
            size += bytes;
        }
    }
    if size > HEAVIEST {
        return Err(Wrong::Value(format!("{id}: {} GB are too much to be brought without asking him", num::fixed(size / 1e9, 0))));
    }
    Ok(Download { about, wanted, size })
}

async fn bring(id: &str, at: &str) -> Result<Value, Wrong> {
    let path = if at.is_empty() { format!("/api/models/{id}") } else { format!("/api/models/{id}/revision/{at}") };
    let model = get(&path, &[("blobs", "true")]).await?;
    let Download { about, wanted, size } = download(id, &model, room().await?)?;
    let began = Instant::now();
    let revision = match model.get("sha") {
        None => return Err(Wrong::Key("'sha'".to_owned())),
        Some(sha) => sha.as_str().ok_or_else(|| Wrong::Other("TypeError: a revision that is no text".to_owned()))?,
    };
    let mut argv = vec!["uvx", "--from", "huggingface_hub", "hf", "download", id, "--revision", revision];
    argv.extend(wanted);
    let run = TextRun { argv: &argv, cwd: None, env: &[], input: None, timeout_s: 7200, label: "uvx" };
    let done = run_text(run).await.map_err(|wrong| match wrong {
        NotRun::Timeout(words) => Wrong::Other(words),
        NotRun::Os(words) => Wrong::Os(words),
        NotRun::NotText(words) => Wrong::Value(words),
    })?;
    if done.code != 0 {
        let why = text::slice_chars(text::strip(&done.err), Some(-300), None);
        return Err(Wrong::Value(format!("{id} did not come: {why}")));
    }
    let lines = text::splitlines(text::strip(&done.out));
    let folder = lines.last().ok_or_else(|| Wrong::Other("IndexError: list index out of range".to_owned()))?;
    let folder = folder.strip_prefix("path=").unwrap_or(folder);
    let gigabytes = num::round_to(size / 1e9, 1).map_err(|_unfit| Wrong::Other("OverflowError".to_owned()))?;
    let seconds = num::round(began.elapsed().as_secs_f64()).map_err(|_unfit| Wrong::Other("OverflowError".to_owned()))?;
    Ok(json!({"id": id, "at": revision, "folder": folder, "gigabytes": gigabytes, "seconds": num::int_value(seconds),
        "licence": about.licence, "against": about.against}))
}

pub(crate) async fn main(args: &[OsString]) -> ExitCode {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let asked = match parsed(&args) {
        Ok(asked) => asked,
        Err(Stop::Help(help)) => return said(help),
        Err(Stop::Wrong { usage, prog, why }) => {
            sys::report(format_args!("{usage}\n{prog}: error: {why}"));
            return ExitCode::from(2);
        }
    };
    let told = match asked {
        Asked::Find { wish, task, most } => match room().await {
            Ok(left) => find(&wish, &task, most, left, get).await,
            Err(wrong) => Err(wrong),
        },
        Asked::Bring { id, at } => bring(&id, &at).await,
    };
    match told {
        Ok(told) => said(&num::json_dumps_indented(&told, 1)),
        Err(Wrong::Os(words) | Wrong::Value(words)) => {
            sys::report(format_args!("{words}"));
            ExitCode::FAILURE
        }
        Err(Wrong::Key(words) | Wrong::Other(words)) => {
            sys::report(format_args!("model-scout: {words}"));
            ExitCode::FAILURE
        }
    }
}

fn said(what: &str) -> ExitCode {
    match say(format_args!("{what}")) {
        Ok(()) => ExitCode::SUCCESS,
        Err(wrong) => {
            sys::report(format_args!("model-scout: {wrong}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
