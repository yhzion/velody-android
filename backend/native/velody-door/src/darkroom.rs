//! `darkroom.*` door: the stage's pixel work on files that the judge names.

use crate::args::{Answer, Args, NotAsked};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Instant;
use velody_pil::darkroom::{self, Look, Thing};

enum Done {
    Bytes(Vec<u8>),
    Named(&'static str, Vec<u8>),
    Said(Value),
}

fn text(value: Option<&Value>) -> Result<&str, NotAsked> {
    value.and_then(Value::as_str).ok_or_else(|| NotAsked("a path or a name".to_owned()))
}

fn run(name: &str, args: &[Value]) -> Result<velody_pil::Result<Done>, NotAsked> {
    let path = || text(args.first()).map(PathBuf::from);
    Ok(match name {
        "size" => darkroom::size(&path()?).map(|(w, h)| Done::Said(json!([w, h]))),
        "finish" => {
            let look = match text(args.get(1))? {
                "picture" => Look::Picture,
                "cut" => Look::Cut,
                "endless" => Look::Endless,
                "tile" => Look::Tile { brushed: false },
                "brushed" => Look::Tile { brushed: true },
                other => return Err(NotAsked(format!("no look {other}"))),
            };
            darkroom::finish(&path()?, look).map(Done::Bytes)
        }
        "cut_already" => darkroom::cut_already(&path()?).map(|yes| Done::Said(json!(yes))),
        "trim" => darkroom::trim(&path()?).map(|webp| webp.map_or(Done::Said(Value::Null), Done::Bytes)),
        "glimpse" => darkroom::glimpse(&path()?).map(Done::Bytes),
        "thing" => darkroom::thing(&path()?).map(|thing| match thing {
            Thing::Ready(png) => Done::Named("ready", png),
            Thing::Whole(png) => Done::Named("whole", png),
        }),
        "lifted_thing" => darkroom::lifted_thing(&path()?).map(Done::Bytes),
        "check_tile" => {
            let tile = std::fs::read(path()?).map_err(|why| NotAsked(why.to_string()))?;
            darkroom::check_tile(&tile).map(|()| Done::Said(json!(true)))
        }
        "map" => {
            let mut tiles = Vec::new();
            for tile in args.first().and_then(Value::as_array).ok_or_else(|| NotAsked("tiles".to_owned()))? {
                let at = |place| tile.get(place).and_then(Value::as_i64).ok_or_else(|| NotAsked("a corner".to_owned()));
                let data = std::fs::read(text(tile.get(2))?).map_err(|why| NotAsked(why.to_string()))?;
                tiles.push(((at(0_usize)?, at(1)?), data));
            }
            darkroom::map(tiles.iter().map(|(at, data)| (*at, data.as_slice()))).map(Done::Bytes)
        }
        other => return Err(NotAsked(format!("unknown darkroom call {other}"))),
    })
}

fn hex(data: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    data.iter().flat_map(|byte| [byte >> 4, byte & 15]).filter_map(|half| DIGITS.get(usize::from(half)).map(|&d| char::from(d))).collect()
}

/// `darkroom.timed` takes the name of a call, how often to make it, and its arguments, and says the fewest milliseconds.
pub(crate) fn call(name: &str, args: &Args) -> Answer {
    let all: Vec<Value> = (0..).map_while(|place| args.arg(place, "", None).cloned()).collect();
    let answered = (|| {
        if name == "timed" {
            let [called, times, rest @ ..] = all.as_slice() else { return Err(NotAsked("timed".to_owned())) };
            let mut least = f64::INFINITY;
            for _ in 0..times.as_u64().unwrap_or(1) {
                let began = Instant::now();
                let done = run(text(Some(called))?, rest)?;
                least = least.min(began.elapsed().as_secs_f64() * 1000.0);
                drop(done);
            }
            return Ok(json!(least));
        }
        Ok(match run(name, &all)? {
            Ok(Done::Bytes(data)) => json!({"hex": hex(&data)}),
            Ok(Done::Named(kind, data)) => json!({"kind": kind, "hex": hex(&data)}),
            Ok(Done::Said(value)) => json!({"said": value}),
            Err(why) => json!({"error": why.to_string()}),
        })
    })();
    answered.map_or_else(|no| Answer::NotAsked(no.0), Answer::Got)
}
