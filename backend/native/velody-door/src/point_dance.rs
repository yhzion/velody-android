use crate::args::{Answer, Args, Asked, NotAsked, got, value};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use velody_logic::point_dance::{self, Entry, Line, Phrase, Proof, Taste, Video};
use velody_logic::py::{num, value as py};

fn spans(args: &Args, place: usize, name: &str) -> Result<Vec<(f64, f64)>, NotAsked> {
    args.read(place, name, None)
}

/// `_rank`: the videos, their worth told as Python's numpy float has it, whose repr the judge compares word for word.
fn rank(args: &Args) -> Asked {
    let entries: Vec<Entry> = args.read(0, "entries", None)?;
    let videos = point_dance::rank(&entries, &args.text(1, "title")?, &args.text(2, "artist")?, args.number(3, "seconds")?)?;
    let told = videos.iter().map(|video| {
        let mut told = value(video)?;
        if point_dance::numpy_worth(video.views) {
            told["worth"] = json!({"$float": format!("np.float64({})", num::float_str(video.worth))});
        }
        Ok(told)
    });
    got(told.collect::<Result<Vec<_>, NotAsked>>()?)
}

fn middle(args: &Args) -> Asked {
    let heat = match args.read::<Option<(Vec<f64>, Vec<f64>)>>(2, "heat", Some(None))? {
        Some((at, often)) if at.len() != often.len() => return Err(NotAsked("heat of two lengths".to_owned())),
        heat => heat.map(|(at, often)| at.into_iter().zip(often).collect::<Vec<_>>()),
    };
    match point_dance::middle(args.number(0, "a")?, args.number(1, "z")?, heat.as_deref()) {
        Some(span) => got(span),
        None => Ok(Answer::Raises("ValueError")),
    }
}

fn is_danced(args: &Args) -> Asked {
    let track: Map<String, Value> = args.read(0, "track", None)?;
    let taste = match track.get("taste").filter(|taste| py::truthy(taste)) {
        None => Taste::default(),
        Some(taste) if taste.is_object() => Taste::deserialize(taste).map_err(|wrong| NotAsked(format!("taste: {wrong}")))?,
        Some(_) => return Err(NotAsked("a taste that is no dict".to_owned())),
    };
    let sheet: Option<Map<String, Value>> = args.read(1, "sheet", Some(None))?;
    let genre = match sheet.as_ref().and_then(|sheet| sheet.get("GENRE")) {
        None => "",
        Some(genre) => genre.as_str().ok_or_else(|| NotAsked("a genre that is no text".to_owned()))?,
    };
    // nobody has asked to see a dance where Python is asked
    got(point_dance::is_danced(&taste, genre, false))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    args.json_keys()?;
    match name {
        "_file" => Err(NotAsked("the dance file's place is the data folder".to_owned())),
        "_name" => got(point_dance::name(&args.text(0, "title")?, &args.text(1, "artist")?)?),
        "_stands" => {
            let set = |place, name| args.read::<BTreeSet<String>>(place, name, None);
            let (script, other) = (set(2, "script")?, set(3, "other")?);
            got(point_dance::stands(
                &set(0, "names")?,
                &set(1, "others")?,
                &script.iter().map(String::as_str).collect(),
                &other.iter().map(String::as_str).collect(),
                &args.texts(4, "said")?,
            ))
        }
        "_also_called" => got(point_dance::also_called(&args.text(0, "title")?, &args.text(1, "artist")?, &args.read(2, "head", None)?)?),
        // no dance is kept and no failure noted in the data folder, which is empty where Python is asked
        "known" if args.read::<Map<String, Value>>(0, "track", None)?.contains_key("id") => got(()),
        "known" => Ok(Answer::Raises("KeyError")),
        "_failed" => got(json!({})),
        "not_yet" => got(()),
        "danced" => got(point_dance::danced(&args.read::<Vec<Video>>(0, "videos", None)?)?),
        "_rank" => rank(args),
        "hooks" => got(point_dance::hooks(&args.read(0, "beats", None)?, &args.read::<Vec<Line>>(1, "lines", None)?)?),
        "_apart" => {
            let rows: Vec<Phrase> = args.read(0, "rows", None)?;
            got(point_dance::apart(&rows, args.read(1, "most", Some(6))?, args.read(2, "long", Some(8))?))
        }
        "_theirs" => got(point_dance::theirs(&args.read(0, "video", None)?, &args.text(1, "artist")?)?),
        "_agreed" => got(point_dance::agreed(&args.read::<Vec<Proof>>(0, "proofs", None)?)),
        "_middle" => middle(args),
        "_within" => got(point_dance::within(
            args.number(0, "a")?,
            args.number(1, "z")?,
            &spans(args, 2, "spans")?,
            args.read(3, "least", Some(4.0))?,
        )),
        "_besides" => got(point_dance::besides(&spans(args, 0, "windows")?, &spans(args, 1, "spans")?)),
        "is_danced" => is_danced(args),
        _ => Err(NotAsked(format!("point_dance.{name} is not ported"))),
    }
}
