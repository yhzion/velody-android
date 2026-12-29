use crate::args::{Args, Asked, NotAsked, got};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use velody_logic::song_concept::{self as concept, Evidence, Sheet, Video};

#[derive(Deserialize)]
struct Track {
    id: String,
    title: String,
    #[serde(default)]
    artist: String,
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_sure" => got(concept::sure(&args.text(0, "name")?, &args.text(1, "by")?, &args.text(2, "title")?, &args.text(3, "artist")?)?),
        "_published" => got(concept::published(&args.read(0, "video", None)?, &args.text(1, "artist")?)?),
        "_official" => {
            let videos: Vec<Video> = args.read(0, "videos", None)?;
            let at = concept::official(&videos, &args.text(1, "title")?, &args.text(2, "artist")?)?;
            got(at.and_then(|at| args.arg(0, "videos", None)?.get(at)))
        }
        "_named" => {
            let track: Track = args.read(0, "track", None)?;
            got(concept::named(&track.id, &track.title, &track.artist)?)
        }
        "_evenly" => got(concept::evenly(&args.read::<Vec<Value>>(0, "things", None)?, args.read(1, "n", None)?)),
        "Evidence.report" => got(args.read::<Evidence>(0, "self", None)?.report()),
        "read_sheet" => got(concept::read_sheet(&args.text(0, "text")?)?),
        "_usable" => got(args.read::<BTreeMap<String, String>>(0, "sheet", None)?.into_iter().collect::<Sheet>().usable()),
        "english" => got(concept::english(&args.text(0, "words")?)?),
        "decent" => got(concept::decent(&args.text(0, "words")?)?),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
