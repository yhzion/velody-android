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
mod args;
mod booked;
mod charts;
mod consent;
mod cues;
mod figures;
mod kept;
mod phrases;
mod pil;
mod py;
mod roles;
mod type_direction;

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
        Some(("booked", name)) => asked(booked::call(name, &Args::from_line(case))),
        Some(("charts", name)) => asked(charts::call_line(name, case)),
        Some(("consent", name)) => consent::call(name, &Args::from_line(case)),
        Some(("cues", name)) => asked(cues::call(name, &Args::from_line(case))),
        Some(("figures", name)) => figures::call(name, &Args::tagged(case)),
        Some(("phrases", name)) => phrases::call(name, &Args::from_line(case)),
        Some(("pil", name)) => pil::call(name, &Args::from_line(case)),
        Some(("py", name)) => py::call(name, &Args::from_line(case)),
        Some(("roles", name)) => asked(roles::call(name, &Args::from_line(case))),
        Some(("type_direction", name)) => asked(type_direction::call(name, &Args::from_line(case))),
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
