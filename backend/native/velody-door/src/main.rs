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
mod agent_jobs;
mod agent_reach;
mod agent_secrets;
mod align;
mod analyze;
mod answer;
mod args;
#[allow(dead_code, reason = "the arrays of a case, shared with the parts of the other modules of numbers")]
mod arrays;
mod atmosphere;
mod audio;
mod booked;
mod calendars;
mod cards;
mod cast;
mod catalog;
mod charts;
mod choreo;
mod company_calendar;
mod company_read;
mod connectors;
mod consent;
mod context_monitor;
mod coordinator;
mod cues;
mod cv;
mod dance_judge;
mod dance_review;
mod dance_sync;
mod dance_watch;
mod darkroom;
mod dev_delivery;
mod dev_loop;
mod dev_review;
mod director;
mod editions;
mod eyes;
mod figures;
mod foresight;
mod formation;
mod google_read;
mod group_watch;
mod growth;
mod handover;
mod helpers;
mod job_queue;
mod kept;
mod lesson;
mod lookup;
mod mails;
mod means;
mod memory;
mod microsoft;
mod model_choice;
mod model_scout;
mod models;
mod motion;
mod music;
mod navigation;
mod paper;
mod performance;
mod phrases;
mod pil;
mod podcast;
mod podcast_media;
mod point_dance;
mod pr_refresh;
mod premium_build;
mod premium_scout;
mod private_read;
mod prompts;
mod protocol;
mod py;
mod reading;
mod recall;
mod remote_phone;
mod rex_observer;
mod roles;
mod scorebook;
mod scripture;
mod side_talk;
mod sing_along;
mod skeleton;
mod solids;
mod song_acting;
mod song_concept;
mod song_library;
mod song_space;
mod song_styles;
mod songs;
mod speech;
mod stage_link;
mod stage_shots;
mod store;
mod store_b9;
mod store_glyphs;
mod store_stage;
mod store_tiles;
mod streams;
mod support;
mod taste;
mod teaching;
mod type_direction;
mod vectors;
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
    if case.get("store").is_some() {
        return store::script(case);
    }
    let call = case.get("call").and_then(Value::as_str).unwrap_or("");
    match call.split_once('.') {
        Some(("agent_jobs", name)) => asked(agent_jobs::call(name, &Args::from_line(case))),
        Some(("agent_reach", name)) => asked(agent_reach::call(name, &Args::from_line(case))),
        Some(("company_read", name)) => asked(company_read::call(name, &Args::from_line(case))),
        Some(("connectors", name)) => asked(connectors::call(name, &Args::from_line(case))),
        Some(("context_monitor", name)) => asked(context_monitor::call(name, &Args::from_line(case))),
        Some(("coordinator", name)) => asked(coordinator::call(name, &Args::from_line(case))),
        Some(("darkroom", name)) => darkroom::call(name, &Args::from_line(case)),
        Some(("dev_delivery", name)) => asked(dev_delivery::call(name, &Args::from_line(case))),
        Some(("dev_review", name)) => asked(dev_review::call(name, &Args::from_line(case))),
        Some(("google_read", name)) => asked(google_read::call(name, &Args::from_line(case))),
        Some(("growth", name)) => asked(growth::call(name, &Args::from_line(case))),
        Some(("audio", name)) => asked(audio::call(name, &Args::from_line(case))),
        Some(("mails", name)) => asked(mails::call(name, &Args::from_line(case))),
        Some(("agent_secrets", name)) => asked(agent_secrets::call(name, &Args::from_line(case))),
        Some(("align", name)) => asked(align::call(name, &Args::from_line(case))),
        Some(("analyze", name)) => asked(analyze::call(name, &Args::from_line(case))),
        Some(("means", name)) => asked(means::call(name, &Args::from_line(case))),
        Some(("microsoft", name)) => asked(microsoft::call(name, &Args::from_line(case))),
        Some(("model_scout", name)) => asked(model_scout::call(name, &Args::from_line(case))),
        Some(("podcast", name)) => asked(podcast::call(name, &Args::from_line(case))),
        Some(("podcast_media", name)) => asked(podcast_media::call(name, &Args::from_line(case))),
        Some(("pr_refresh", name)) => asked(pr_refresh::call(name, &Args::from_line(case))),
        Some(("private_read", name)) => asked(private_read::call(name, &Args::from_line(case))),
        Some(("remote_phone", name)) => asked(remote_phone::call(name, &Args::from_line(case))),
        Some(("scripture", name)) => asked(scripture::call(name, &Args::from_line(case))),
        Some(("teaching", name)) => asked(teaching::call(name, &Args::from_line(case))),
        Some(("choreo", name)) => asked(choreo::call(name, &Args::from_line(case))),
        Some(("song_acting", name)) => asked(song_acting::call(name, &Args::from_line(case))),
        Some(("taste", name)) => asked(taste::call(name, &Args::from_line(case))),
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
        Some(("catalog", name)) => asked(catalog::call(name, &Args::from_line(case))),
        Some(("agent_acts", name)) => asked(agent_acts::call(name, &Args::from_line(case))),
        Some(("agent_box", name)) => asked(agent_box::call(name, &Args::from_line(case))),
        Some(("dance_sync", name)) => asked(dance_sync::call(name, &Args::from_line(case))),
        Some(("dance_judge", name)) => asked(dance_judge::call(name, &Args::from_line(&editions::normalize(case)))),
        Some(("group_watch", name)) => asked(group_watch::call(name, &Args::from_line(case))),
        Some(("scorebook", name)) => asked(scorebook::call(name, &Args::from_line(case))),
        Some(("eyes", name)) => asked(eyes::call(name, &Args::from_line(case))),
        Some(("motion", name)) => asked(motion::call(name, &Args::from_line(case))),
        Some(("skeleton", name)) => asked(skeleton::call(name, &Args::from_line(case))),
        Some(("consent", name)) => consent::call(name, &Args::from_line(case)),
        Some(("dev_loop", name)) => asked(dev_loop::call(name, &Args::from_line(case))),
        Some(("cues", name)) => asked(cues::call(name, &Args::from_line(case))),
        Some(("dance_review", name)) => asked(dance_review::call(name, &Args::tagged(case))),
        Some(("director", name)) => asked(director::call(name, &Args::from_line(case))),
        Some(("editions", name)) => asked(editions::call_line(name, case)),
        Some(("figures", name)) => figures::call(name, &Args::tagged(case)),
        Some(("formation", name)) => asked(formation::call(name, &Args::from_line(case))),
        Some(("foresight", name)) => asked(foresight::call(name, &Args::from_line(case))),
        Some(("handover", name)) => asked(handover::call(name, &Args::from_line(case))),
        Some(("job_queue", name)) => asked(job_queue::call(name, &Args::from_line(case), &Args::tagged(case))),
        Some(("protocol", name)) => asked(protocol::call(name, &Args::from_line(case), &Args::tagged(case))),
        Some(("lookup", name)) => asked(lookup::call_line(name, case)),
        Some(("lesson", name)) => asked(lesson::call(name, case)),
        Some(("memory", name)) => asked(memory::call(name, &Args::from_line(case))),
        Some(("model_choice", name)) => asked(model_choice::call(name, &Args::from_line(case))),
        Some(("models", name)) => asked(models::call(name, &Args::from_line(case))),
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
        Some(("premium_build", name)) => asked(premium_build::call(name, &Args::from_line(case))),
        Some(("premium_scout", name)) => asked(premium_scout::call(name, &Args::from_line(case))),
        Some(("py", name)) => py::call(name, &Args::from_line(case)),
        Some(("cv", name)) => asked(cv::call(name, &Args::from_line(case))),
        Some(("dance_watch", name)) => asked(dance_watch::call(name, &Args::from_line(case))),
        Some(("reading", name)) => asked(reading::call(name, &Args::from_line(case))),
        Some(("roles", name)) => asked(roles::call(name, &Args::from_line(case))),
        Some(("song_library", name)) => asked(song_library::call(name, &Args::from_song_line(case))),
        Some(("songs", name)) => asked(songs::call(name, &Args::from_line(case))),
        Some(("sing_along", name)) => asked(sing_along::call(name, &Args::from_line(case))),
        Some(("stage_shots", name)) => asked(stage_shots::call(name, &Args::from_line(case))),
        Some(("solids", name)) => asked(solids::call(name, &Args::from_line(case))),
        Some(("vectors", name)) => asked(vectors::call(name, &Args::from_line(case))),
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
