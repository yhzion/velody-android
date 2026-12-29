use crate::args::{Answer, Args, NotAsked};
use serde_json::Value;
use std::sync::LazyLock;
use velody_logic::phrases::{self, Patterns};

static PATTERNS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);

fn patterns() -> Result<&'static Patterns, NotAsked> {
    PATTERNS.as_ref().map_err(|error| NotAsked(format!("patterns failed to load: {error}")))
}

fn num128(value: i128) -> Value {
    serde_json::Number::from_i128(value).map_or_else(|| Value::String(value.to_string()), Value::Number)
}

fn got<T: Into<Value>>(value: T) -> Answer {
    Answer::Got(value.into())
}

fn text_answer(args: &Args, place: usize, name: &str, f: impl Fn(&Patterns, &str) -> String) -> Answer {
    match (patterns(), args.text(place, name)) {
        (Ok(p), Ok(text)) => got(f(p, &text)),
        (Err(error), _) => Answer::NotAsked(error.0),
        (_, Err(error)) => Answer::NotAsked(error.0),
    }
}

fn bool_answer(args: &Args, place: usize, name: &str, f: impl Fn(&Patterns, &str) -> bool) -> Answer {
    match (patterns(), args.text(place, name)) {
        (Ok(p), Ok(text)) => got(f(p, &text)),
        (Err(error), _) => Answer::NotAsked(error.0),
        (_, Err(error)) => Answer::NotAsked(error.0),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Answer {
    let Ok(p) = patterns() else {
        return Answer::NotAsked("patterns failed to load".to_owned());
    };
    match name {
        "in_3d" => bool_answer(args, 0, "words", Patterns::in_3d),
        "takes_back" => match (args.text(0, "words"), args.integer(1, "since", Some(0))) {
            (Ok(words), Ok(since)) => got(p.takes_back(&words, since)),
            (Err(error), _) | (_, Err(error)) => Answer::NotAsked(error.0),
        },
        "normalize" => text_answer(args, 0, "text", Patterns::normalize),
        "match_wake" => bool_answer(args, 0, "text", Patterns::match_wake),
        "called" => bool_answer(args, 0, "text", Patterns::called),
        "without_call" => text_answer(args, 0, "text", Patterns::without_call),
        "asks" => bool_answer(args, 0, "text", Patterns::asks),
        "requests" => bool_answer(args, 0, "text", Patterns::requests),
        "needs_checking" => bool_answer(args, 0, "text", Patterns::needs_checking),
        "complete" => match args.text(0, "text") {
            Ok(text) => got(p.complete(&text).map(Value::from).unwrap_or(Value::Null)),
            Err(error) => Answer::NotAsked(error.0),
        },
        "withdraws" => bool_answer(args, 0, "text", Patterns::withdraws),
        "without_fillers" => text_answer(args, 0, "text", Patterns::without_fillers),
        "leans" => bool_answer(args, 0, "text", Patterns::leans),
        "nth_choice" => match (args.text(0, "text"), args.flag(1, "numbered", false)) {
            (Ok(text), Ok(numbered)) => got(p.nth_choice(&text, numbered).map(Value::from).unwrap_or(Value::Null)),
            (Err(error), _) | (_, Err(error)) => Answer::NotAsked(error.0),
        },
        "is_hallucination" => bool_answer(args, 0, "text", Patterns::is_hallucination),
        "_is_session_instruction" => bool_answer(args, 0, "n", Patterns::is_session_instruction),
        "_strip_address" => text_answer(args, 0, "n", Patterns::strip_address),
        "_stop_core" => bool_answer(args, 0, "core", Patterns::stop_core),
        "strip_wake" => match args.text(0, "text") {
            Ok(text) => got(p.strip_wake(&text).map(Value::from).unwrap_or(Value::Null)),
            Err(error) => Answer::NotAsked(error.0),
        },
        "match_stop" => bool_answer(args, 0, "text", Patterns::match_stop),
        "hour_ko" => match args.integer(0, "hour", None) {
            Ok(hour) => got(phrases::hour_ko(hour)),
            Err(error) => Answer::NotAsked(error.0),
        },
        "spoken" => text_answer(args, 0, "text", Patterns::spoken),
        "sentences" => match args.text(0, "text") {
            Ok(text) => got(Value::Array(p.sentences(&text).into_iter().map(Value::from).collect())),
            Err(error) => Answer::NotAsked(error.0),
        },
        "breaths" => match args.text(0, "text") {
            Ok(text) => got(Value::Array(p.breaths(&text).into_iter().map(Value::from).collect())),
            Err(error) => Answer::NotAsked(error.0),
        },
        "so_far" => match (args.text(0, "text"), args.number(1, "share")) {
            (Ok(text), Ok(share)) => got(p.so_far(&text, share)),
            (Err(error), _) | (_, Err(error)) => Answer::NotAsked(error.0),
        },
        "brief" => match (args.text(0, "text"), args.integer(1, "limit", Some(160))) {
            (Ok(text), Ok(limit)) => got(p.brief(&text, limit)),
            (Err(error), _) | (_, Err(error)) => Answer::NotAsked(error.0),
        },
        "not_yet_said" => match (args.text(0, "text"), args.text(1, "before")) {
            (Ok(text), Ok(before)) => got(p.not_yet_said(&text, &before)),
            (Err(error), _) | (_, Err(error)) => Answer::NotAsked(error.0),
        },
        "another" => match (args.texts(0, "ways"), args.text(1, "before")) {
            (Ok(ways), Ok(before)) => {
                let refs: Vec<&str> = ways.iter().map(String::as_str).collect();
                match Patterns::another(&refs, &before) {
                    Some(way) => got(way.to_owned()),
                    None => Answer::Raises("StopIteration"),
                }
            }
            (Err(error), _) | (_, Err(error)) => Answer::NotAsked(error.0),
        },
        "_value" => match args.text(0, "digits") {
            Ok(digits) => got(num128(phrases::value(&digits))),
            Err(error) => Answer::NotAsked(error.0),
        },
        "numbers_in" => match args.text(0, "text") {
            Ok(text) => {
                let numbers = p.numbers_in(&text);
                if numbers.contains(&i128::MAX) {
                    return Answer::NotAsked("a number of more than 38 digits".to_owned());
                }
                got(Value::Array(numbers.into_iter().map(num128).collect()))
            }
            Err(error) => Answer::NotAsked(error.0),
        },
        "misquotes" => match (args.text(0, "said"), args.text(1, "words"), args.flag(2, "pieces", true)) {
            (Ok(said), Ok(words), Ok(pieces)) => got(p.misquotes(&said, &words, pieces)),
            (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => Answer::NotAsked(error.0),
        },
        _ => Answer::NotAsked(format!("unknown phrases function: {name}")),
    }
}
