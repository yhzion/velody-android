use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::Value;
use velody_logic::song_library::{self as song, About, Said, Track};
use velody_store::songs::is_cover;

fn truth(v: &Value) -> bool {
    velody_logic::py::value::truthy(v)
}

fn argument<'a>(args: &'a Args, index: usize, name: &str) -> Result<&'a Value, NotAsked> {
    args.arg(index, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))
}

fn numeric(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_bool().map(f64::from)).or_else(|| v.get("$float")?.as_str()?.parse().ok())
}

enum MatchFault {
    Key,
    Type,
    Pattern(velody_logic::py::re::ReError),
}

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a Value, MatchFault> {
    v.get(key).ok_or(MatchFault::Key)
}

fn about_matches(args: &Args) -> Asked {
    let a = argument(args, 0, "about")?;
    let s = argument(args, 1, "said")?;
    let as_title = |v: &Value| v.as_str().map(str::to_owned).ok_or(MatchFault::Type);
    let answer = (|| {
        if !truth(field(a, "album")?) {
            return Ok(false);
        }
        let seconds = numeric(field(a, "seconds")?).ok_or(MatchFault::Type)?;
        if seconds <= 0.0 || seconds.is_nan() {
            return Ok(false);
        }
        let title = field(s, "title")?;
        let artist = field(s, "artist")?;
        let by_title = field(a, "title")?;
        let by_artist = field(a, "artist")?;
        let mut said = Said {
            id: String::new(),
            title: as_title(title)?,
            artist: as_title(artist)?,
            upload: String::new(),
            channel: String::new(),
            seconds: None,
        };
        let about = About {
            title: as_title(by_title)?,
            artist: as_title(by_artist)?,
            album: String::from("album"),
            seconds,
            released: String::new(),
            link: String::new(),
        };
        if !song::is_of(&about, &said).map_err(MatchFault::Pattern)? {
            return Ok(false);
        }
        let length = field(s, "seconds")?;
        if !length.is_null() {
            said.seconds = Some(numeric(length).ok_or(MatchFault::Type)?);
        }
        song::is_of(&about, &said).map_err(MatchFault::Pattern)
    })();
    match answer {
        Ok(b) => got(b),
        Err(MatchFault::Key) => Ok(Answer::Raises("KeyError")),
        Err(MatchFault::Type) => Ok(Answer::Raises("TypeError")),
        Err(MatchFault::Pattern(e)) => Err(e.into()),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let title = || args.text(0, "title");
    let artist = || args.text(1, "artist");
    match name {
        "_bare" => got(velody_logic::music::names::bare(&args.text(0, "text")?)?),
        "version" => got(song::version(&title()?)?),
        "_names" => got(song::names(&title()?, &artist()?)?),
        "alike" => got(song::alike(&title()?, &artist()?, &args.text(2, "other")?, &args.text(3, "by")?)?),
        "_song" => got(song::song(&title()?, &artist()?)?),
        "_number" => got(song::number(argument(args, 0, "x")?.as_f64())),
        "_is_of" => about_matches(args),
        "_is_cover" => got(is_cover(&args.bytes(0, "image")?)),
        "_whole" => {
            let s = argument(args, 1, "seconds")?;
            let seconds = if s.is_null() { None } else { numeric(s) };
            if !s.is_null() && seconds.is_none() && truth(s) {
                return Err(NotAsked("seconds is not a number".to_owned()));
            }
            got(song::whole(argument(args, 0, "timed")?, seconds))
        }
        "_said" | "recognised" => {
            let Some(track) = Track::of(argument(args, 0, "track")?) else { return Ok(Answer::Raises("AttributeError")) };
            let said = song::said(&track);
            if name == "recognised" { got(song::recognised(&said, track.sung)?) } else { got(said) }
        }
        _ => Err(NotAsked(format!("unknown song_library function: {name}"))),
    }
}
