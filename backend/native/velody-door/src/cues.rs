use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use serde_json::{Map, json};
use std::sync::LazyLock;
use velody_logic::cues::{self, Box, CueParser, Patterns};

static PATTERNS: LazyLock<Result<Patterns, String>> = LazyLock::new(Patterns::load);

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let p = PATTERNS.as_ref().map_err(|wrong| NotAsked(wrong.clone()))?;
    let cue = || args.read::<String>(0, "cue", None);
    match name {
        "CueParser.__init__" => got(CueParser::new()),
        "CueParser.feed" => {
            let mut parser: CueParser = args.read(0, "self", None)?;
            let out = parser.feed(p, &args.read::<String>(1, "text", None)?)?;
            Ok(Answer::After(json!(out), Map::from_iter([("0".to_owned(), value(parser)?)])))
        }
        "attr" => got(cues::attr(p, &cue()?, &args.read::<String>(1, "name", None)?)?),
        "with_attr" => {
            match cues::with_attr(p, &cue()?, &args.read::<String>(1, "name", None)?, &args.read::<String>(2, "value", None)?)? {
                Some(cue) => got(cue),
                None => Ok(Answer::Raises("TypeError")),
            }
        }
        "words" => got(cues::words(p, &cue()?)?),
        "lines" => got(cues::lines(p, &cue()?)?),
        "outline" => got(cues::outline(p, &cue()?)?),
        "box" => got(cues::box_(p, args.read::<Option<String>>(0, "place", None)?.as_deref())),
        "spot" => got(cues::spot(args.read(0, "b", None)?)),
        "into" => got(cues::into(args.read(0, "b", None)?, args.read(1, "room", None)?)),
        "within" => got(cues::within(args.read(0, "b", None)?, args.read(1, "area", None)?)),
        "touch" => got(cues::touch(args.read(0, "a", None)?, args.read(1, "b", None)?)),
        "yield_room" => got(cues::yield_room(args.read(0, "b", None)?, &args.read::<Vec<Box>>(1, "others", None)?)),
        "free_room" => got(cues::free_room(&args.read::<Vec<Box>>(0, "taken", None)?)),
        "share" => match args.read(0, "n", None)? {
            0 => Ok(Answer::Raises("ZeroDivisionError")),
            n => got(cues::share(n, args.read(1, "wide", None)?)),
        },
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
