use crate::args::{Args, Asked, NotAsked, got};
use serde::Deserialize;
use std::collections::BTreeSet;
use velody_logic::music::{
    lyrics::{self, Line, Names, Version},
    names,
    search::{self, Entry},
};

#[derive(Deserialize)]
struct Named {
    title: String,
    artist: String,
}
#[derive(Deserialize)]
struct Upload {
    title: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    duration_ms: f64,
}
fn failed(e: impl std::fmt::Debug) -> NotAsked {
    NotAsked(format!("no number of a song: {e:?}"))
}
/// The names of a song: `None` is what a caller leaves out.
fn known(args: &Args, place: usize, name: &str) -> Result<Names, NotAsked> {
    args.read(place, name, Some(Names::new()))
}
fn versions(args: &Args, place: usize, name: &str) -> Result<Vec<Version>, NotAsked> {
    let versions: Vec<Version> = args.read(place, name, None)?;
    if versions.iter().any(|v| v.lines.is_empty()) {
        return Err(NotAsked(format!("{name}: a version without a line")));
    }
    Ok(versions)
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let one = |key| args.text(0, key);
    let song = |i| Ok::<_, NotAsked>((args.text(i, "title")?, args.text(i + 1, "artist")?));
    match name {
        "_tokens" => got(names::tokens(&one("text")?)?),
        "_called" => got(names::called(&one("name")?)?),
        "_apart" => got(names::apart(&one("name")?)?),
        "_clean_title" => got(names::clean_title(&one("title")?)?),
        "_scripts" => got(names::scripts(&one("text")?)),
        "_run_of" => got(names::run_of(&args.texts(0, "tokens")?, &known(args, 1, "names")?).map(|run| (run.start, run.end))),
        "_fits" => {
            let (title, artist) = song(2)?;
            got(names::fits(&one("name")?, &args.text(1, "channel_name")?, &title, &artist)?)
        }
        "fitting" => {
            let videos: Vec<Named> = args.read(0, "videos", None)?;
            let (title, artist) = song(1)?;
            let named = videos.iter().map(|v| (v.title.as_str(), v.artist.as_str()));
            let at = search::fitting(named, &title, &artist, args.flag(3, "by_anyone", false)?, args.flag(4, "certain", false)?)?;
            got(at.and_then(|at| args.arg(0, "videos", None)?.get(at)))
        }
        "_clean_artist" => got(search::clean_artist(&one("name")?)?),
        "_rank_entry" => got(args.read::<Entry>(0, "entry", None)?.rank()?),
        "is_single_song" => got(args.read::<Entry>(0, "entry", None)?.is_single_song()?),
        "_thumbnail" => got(args.read::<Entry>(0, "entry", None)?.picture(&args.text(1, "video_id")?)),
        "_to_track" => got(args.read::<Entry>(0, "entry", None)?.track().map_err(failed)?),
        "sung" => {
            let track: Upload = args.read(0, "track", None)?;
            got(search::sung(&track.title, &track.artist, track.duration_ms)?)
        }
        "_english_mood" => got(search::english_mood(&one("mood")?)),
        "_build_queries" => got(search::queries(&one("mood")?)),
        "_normalize_title" => got(search::normalize_title(&one("title")?)?),
        "_sound" => got(search::sound(&one("name")?)?.into_iter().collect::<String>()),
        "_named_alike" => got(search::named_alike(&one("title")?, &args.text(1, "name")?)?),
        "_netscape" => got(search::netscape(&args.read::<Vec<_>>(0, "cookies", None)?)),
        "_lyric" => got(lyrics::lyric(&one("line")?)?),
        "parse_lrc" => got(lyrics::parse_lrc(&one("text")?).map_err(failed)?),
        "_plain_lyric_lines" => got(lyrics::plain_lines(&one("text")?)?),
        "_lyric_candidates" => {
            let (title, artist) = song(0)?;
            got(lyrics::candidates(&title, &artist)?)
        }
        "_web_lyric_identity" => {
            let (title, artist) = song(0)?;
            got(lyrics::web_identity(&title, &artist)?)
        }
        "_lyrics_search_query" => {
            let (title, artist) = song(0)?;
            got(lyrics::web_query(&title, &artist))
        }
        "_lyrics_search_queries" => {
            let (title, artist) = song(0)?;
            got(lyrics::web_queries(&title, &artist))
        }
        "_lrclib_get_url" => {
            let (title, artist) = song(0)?;
            got(lyrics::store_url(&title, &artist, args.number(2, "duration_ms")?).map_err(failed)?)
        }
        "_is_lyrics_boilerplate" => got(lyrics::is_boilerplate(&one("line")?)?),
        "_lyrics_from_reference" => got(lyrics::from_reference(&one("reference")?, &known(args, 1, "names")?)?),
        "_otherwise" => got(lyrics::otherwise(&one("page")?, &known(args, 1, "names")?, &args.text(2, "artist")?)?),
        "_bare" => got(lyrics::bare(&args.read::<Line>(0, "line", None)?.text)),
        "_overlap" => {
            let set = |i, key| Ok::<Vec<String>, NotAsked>(args.read::<BTreeSet<String>>(i, key, None)?.into_iter().collect());
            got(lyrics::overlap(&set(0, "one")?, &set(1, "other")?, usize::max))
        }
        "_agreement" => got(lyrics::agreement(&args.read(0, "one", None)?, &args.read(1, "other", None)?)),
        "_romanised" => got(lyrics::romanised(&args.read::<Vec<_>>(0, "lines", None)?)?),
        "_native" => got(lyrics::native(&versions(args, 0, "versions")?)?),
        "_majority" => {
            let others = versions(args, 1, "others")?;
            got(lyrics::majority(&args.read(0, "version", None)?, &others.iter().collect::<Vec<_>>()))
        }
        "_agreed" => got(lyrics::agreed(versions(args, 0, "found")?)?),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
