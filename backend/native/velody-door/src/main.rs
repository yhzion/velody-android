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
mod figures;
mod phrases;
mod pil;
mod py;

use args::{Answer, Args};
use std::io::{BufRead, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<serde_json::Value>(&line) {
            Ok(case) => {
                let call = case.get("call").and_then(serde_json::Value::as_str).unwrap_or("");
                match call.split_once('.') {
                    Some(("figures", name)) => figures::call(name, &Args::tagged(&case)),
                    Some(("phrases", name)) => phrases::call(name, &Args::from_line(&case)),
                    Some(("pil", name)) => pil::call(name, &Args::from_line(&case)),
                    Some(("py", name)) => py::call(name, &Args::from_line(&case)),
                    Some((part, _)) => Answer::NotAsked(format!("unknown part: {part}")),
                    None => Answer::NotAsked("no part in call".to_owned()),
                }
            }
            Err(error) => Answer::NotAsked(format!("bad case line: {error}")),
        };
        if writeln!(out, "{}", answer.into_json()).is_err() {
            return ExitCode::FAILURE;
        }
        if out.flush().is_err() {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
