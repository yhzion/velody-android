//! The new side of the judge in the sealed world (`kit/world`): reads a case per line, makes its calls, says what each gave and how
//! long it took. One file per slice; the binary is never installed.
//!
//! `velody-world-door SLICE`

mod calendar;
mod catalog;
mod concept;
mod connectors;
mod direction;
mod eyes;
mod growth;
mod lookup;
mod made_up;
mod mail;
mod microsoft;
mod models;
mod moves;
mod music;
#[path = "../../velody-stage/src/painter.rs"]
mod painter;
mod places;
mod queue;
mod roles;
mod senses;
mod vectors;
mod voice;
mod web;

use serde::Serialize;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use std::time::Instant;

#[derive(Serialize)]
struct Done {
    results: Vec<Value>,
    took: Vec<f64>,
}

/// The calls of one case, on a state of its own.
async fn case(slice: &str, case: &Value) -> io::Result<Done> {
    let calls = case.get("calls").and_then(Value::as_array).ok_or_else(|| io::Error::other("a case without calls"))?;
    let places = velody_out::places::Places::default();
    let state = web::State::default();
    let voice = velody_out::voice::Voice::default();
    let mut queue = queue::Case::default();
    let models = roles::State::new()?;
    let stage_models = models::State::new();
    let moves = (slice == "moves").then(moves::State::new);
    let mut songs = music::State::default();
    let heard = made_up::Heard::default();
    let _listening = tracing::subscriber::set_default(heard.clone());
    let account = microsoft::account();
    let calendars = calendar::Case::new(account.clone());
    let connectors = (slice == "connectors").then(|| connectors::Case::new(account.clone()));
    let looks = lookup::State::default();
    let mail = mail::Case::new();
    let mut concepts = (slice == "concept").then(concept::State::new).transpose()?;
    let mut drawings = (slice == "vectors").then(vectors::Drawings::new).transpose()?;
    let mut done = Done { results: Vec::new(), took: Vec::new() };
    for call in calls {
        let name = call.get("call").and_then(Value::as_str).unwrap_or("");
        let args = call.get("args").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        let began = Instant::now();
        let result = match slice {
            "catalog" => Box::pin(catalog::call(name, args)).await,
            "mail" => Box::pin(mail::call(&mail, name, args)).await,
            "connectors" => {
                let state = connectors.as_ref().ok_or_else(|| io::Error::other("missing connector state"))?;
                Box::pin(connectors::call(state, &heard, name, args)).await
            }
            "vectors" => match &mut drawings {
                Some(state) => Box::pin(state.call(name, args)).await,
                None => return Err(io::Error::other("missing drawing state")),
            },
            "eyes" => eyes::call(name, args).await,
            "growth" => Box::pin(growth::call(name, args)).await,
            "lookup" => Box::pin(lookup::call(&looks, name, args)).await,
            "space" => Box::pin(direction::call(&stage_models, name, args)).await,
            "concept" => match &mut concepts {
                Some(state) => concept::call(state, name, args).await,
                None => Value::Null,
            },
            "models" => models::call(&stage_models, name, args).await,
            "moves" => {
                let state = moves.as_ref().ok_or_else(|| io::Error::other("missing movement state"))?;
                Box::pin(moves::call(state, name, args)).await
            }
            "places" => places::call(&places, name, args).await,
            "web" => web::call(&state, name, args).await,
            "voice" => voice::call(&voice, name, args).await,
            "senses" => senses::call(name, args).await,
            "queue" => queue.call(name, args).await,
            "roles" => roles::call(&models, name, args).await,
            "music" => music::call(&mut songs, name, args).await,
            "microsoft" => microsoft::call(&account, &heard, name, args).await,
            "calendar" => calendar::call(&calendars, &heard, name, args).await,
            _ => json!({"not_asked": format!("no slice {slice}")}),
        };
        heard.note(result.to_string());
        done.results.push(result);
        done.took.push((began.elapsed().as_secs_f64() * 100.0).round() / 100.0);
        stage_models.settle().await;
        if let Some(moves) = &moves {
            moves.settle().await;
        }
        looks.settle().await;
        places.settle().await; // what goes on after the answer is part of what was done
        state.settle().await; // what goes on after the answer is part of what was done
        songs.settle().await;
        models.settle().await;
        calendars.settle().await;
        account.settle().await;
    }
    queue.end().await?;
    Ok(done)
}

fn serve(slice: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = serde_json::from_str(&line?)?;
        // A runtime per case: a case may move the clock on, and the next one's clock is back, which a timer wheel cannot follow.
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let done = runtime.block_on(case(slice, &line))?;
        writeln!(out, "{}", serde_json::to_string(&done)?)?;
        out.flush()?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let Some(slice) = std::env::args().nth(1) else {
        drop(writeln!(io::stderr(), "velody-world-door SLICE"));
        return ExitCode::FAILURE;
    };
    match serve(&slice) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            drop(writeln!(io::stderr(), "velody-world-door: {error}"));
            ExitCode::FAILURE
        }
    }
}
