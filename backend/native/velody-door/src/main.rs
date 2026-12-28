#![allow(
    clippy::arithmetic_side_effects,
    clippy::integer_division,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::wildcard_enum_match_arm,
    clippy::match_wildcard_for_single_variants,
    reason = "translates JSON test cases into pure reckoning calls; no service state, IO or waits"
)]
mod access;
mod actions;
mod agent_acts;
mod agent_box;
mod answer;
mod args;
mod atmosphere;
mod booked;
mod calendars;
mod cards;
mod cast;
mod charts;
mod company_calendar;
mod consent;
mod cues;
mod dev_loop;
mod director;
mod editions;
mod eyes;
mod figures;
mod foresight;
mod handover;
mod kept;
mod lesson;
mod lookup;
mod memory;
mod model_choice;
mod music;
mod navigation;
mod paper;
mod performance;
mod phrases;
mod pil;
mod point_dance;
mod premium_scout;
mod prompts;
mod py;
mod recall;
mod rex_observer;
mod roles;
mod side_talk;
mod sing_along;
mod song_concept;
mod song_library;
mod song_space;
mod song_styles;
mod speech;
mod stage_link;
mod streams;
mod support;
mod type_direction;
mod voice_gateway;
mod weather;

use args::{Answer, Args, Asked};
use serde_json::Value;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

fn asked(answer: Asked) -> Answer {
    answer.unwrap_or_else(|no| Answer::NotAsked(no.0))
}

fn answer(case: &Value) -> Answer {
    let call = case.get("call").and_then(Value::as_str).unwrap_or("");
    match call.split_once('.') {
        Some(("atmosphere", name)) => asked(atmosphere::call(name, &Args::from_line(case))),
        Some(("actions", name)) => asked(actions::call_line(name, case)),
        Some(("booked", name)) => asked(booked::call(name, &Args::from_line(case))),
        Some(("charts", name)) => asked(charts::call_line(name, case)),
        Some(("access", name)) => asked(access::call(name, &Args::from_line(case))),
        Some(("calendars", name)) => asked(calendars::call(name, &Args::from_line(case))),
        Some(("company_calendar", name)) => asked(company_calendar::call(name, &Args::from_line(case))),
        Some(("answer", name)) => asked(answer::call_line(name, case)),
        Some(("cards", name)) => asked(cards::call(name, &Args::from_line(case))),
        Some(("cast", name)) => asked(cast::call(name, case)),
        Some(("agent_acts", name)) => asked(agent_acts::call(name, &Args::from_line(case))),
        Some(("agent_box", name)) => asked(agent_box::call(name, &Args::from_line(case))),
        Some(("eyes", name)) => asked(eyes::call(name, &Args::from_line(case))),
        Some(("consent", name)) => consent::call(name, &Args::from_line(case)),
        Some(("dev_loop", name)) => asked(dev_loop::call(name, &Args::from_line(case))),
        Some(("cues", name)) => asked(cues::call(name, &Args::from_line(case))),
        Some(("director", name)) => asked(director::call(name, &Args::from_line(case))),
        Some(("editions", name)) => asked(editions::call_line(name, case)),
        Some(("figures", name)) => figures::call(name, &Args::tagged(case)),
        Some(("foresight", name)) => asked(foresight::call(name, &Args::from_line(case))),
        Some(("handover", name)) => asked(handover::call(name, &Args::from_line(case))),
        Some(("lookup", name)) => asked(lookup::call_line(name, case)),
        Some(("lesson", name)) => asked(lesson::call(name, case)),
        Some(("memory", name)) => asked(memory::call(name, &Args::from_line(case))),
        Some(("model_choice", name)) => asked(model_choice::call(name, &Args::from_line(case))),
        Some(("recall", name)) => asked(recall::call(name, &Args::from_line(case))),
        Some(("rex_observer", name)) => asked(rex_observer::call(name, &Args::from_line(case))),
        Some(("speech", name)) => asked(speech::call(name, &Args::from_line(case))),
        Some(("stage_link", name)) => asked(stage_link::call(name, &Args::from_line(case))),
        Some(("streams", name)) => asked(streams::call(name, &Args::from_line(case))),
        Some(("music", name)) => asked(music::call(name, &Args::from_line(case))),
        Some(("navigation", name)) => asked(navigation::call(name, &Args::from_line(case))),
        Some(("performance", name)) => asked(performance::call(name, case)),
        Some(("paper", name)) => asked(paper::call(name, &Args::from_line(case))),
        Some(("phrases", name)) => phrases::call(name, &Args::from_line(case)),
        Some(("point_dance", name)) => asked(point_dance::call(name, &Args::from_line(case))),
        Some(("prompts", name)) => asked(prompts::call_line(name, case)),
        Some(("pil", name)) => pil::call(name, &Args::from_line(case)),
        Some(("premium_scout", name)) => asked(premium_scout::call(name, &Args::from_line(case))),
        Some(("py", name)) => py::call(name, &Args::from_line(case)),
        Some(("roles", name)) => asked(roles::call(name, &Args::from_line(case))),
        Some(("song_library", name)) => asked(song_library::call(name, &Args::from_song_line(case))),
        Some(("sing_along", name)) => asked(sing_along::call(name, &Args::from_line(case))),
        Some(("side_talk", name)) => asked(side_talk::call(name, &Args::from_line(case), &Args::tagged(case))),
        Some(("voice_gateway", name)) => asked(voice_gateway::call(name, &Args::from_line(case))),
        Some(("song_concept", name)) => asked(song_concept::call(name, &Args::from_line(case))),
        Some(("song_styles", name)) => asked(song_styles::call(name, &Args::from_line(case))),
        Some(("support", name)) => asked(support::call(name, &Args::from_line(case))),
        Some(("song_space", name)) => asked(song_space::call(name, &Args::from_line(case))),
        Some(("type_direction", name)) => asked(type_direction::call(name, &Args::from_line(case))),
        Some(("weather", name)) => asked(weather::call(name, &Args::from_line(case))),
        Some((part, _)) => Answer::NotAsked(format!("unknown part: {part}")),
        None => Answer::NotAsked("no part in call".to_owned()),
    }
}

/// A case on every line of the standard input, its answer on a line of the standard output.
fn ask() -> io::Result<()> {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let said = match serde_json::from_str(&line) {
            Ok(case) => answer(&case),
            Err(error) => Answer::NotAsked(format!("bad case line: {error}")),
        };
        writeln!(out, "{}", said.into_json())?;
        out.flush()?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let done = match args.next() {
        None => ask().map(|()| true),
        Some(how) if how == "--check" => kept::check(args.map(PathBuf::from)),
        Some(how) if how == "--renew" => kept::renew(args.map(PathBuf::from)).map(|()| true),
        Some(_) => Err(io::Error::other("velody-door [--check FILE... | --renew FILE...]")),
    };
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            drop(writeln!(io::stderr(), "velody-door: {error}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::answer;
    use serde_json::json;

    #[test]
    fn prompt_replay_uses_noon_only_when_clock_is_omitted() {
        let mut case = json!({"call": "prompts._said", "args": ["test", {}]});
        assert_eq!(answer(&case).into_json(), json!({"got": "He said: \"test\"\nIt is Saturday 03 October 2026, 14:05.\nTrue: {}"}));
        case["now"] = json!("2026-01-01T00:00:00");
        assert_eq!(answer(&case).into_json(), json!({"got": "He said: \"test\"\nIt is Thursday 01 January 2026, 00:00.\nTrue: {}"}));
        case["now"] = json!(null);
        assert!(answer(&case).into_json().get("not_asked").is_some());
    }
}
