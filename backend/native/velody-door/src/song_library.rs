use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use velody_logic::py::{date::DateTime, num, text};
use velody_logic::song_library::{
    self as song, About, DanceRow, LineIndex, LyricRow, RecordingRow, ReleaseRow, Said, SpanRow, Track, WholeLine,
};

#[derive(Default)]
struct Library {
    recordings: BTreeMap<String, (RecordingRow, Vec<LyricRow>)>,
    releases: BTreeMap<String, ReleaseRow>,
}

// The recorded stream contains writes followed by reads; it has no arg mutations or seeded store.
thread_local! {
    static LIBRARY: RefCell<Library> = RefCell::new(Library::default());
}

fn truth(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

fn repr(v: &Value) -> String {
    match v {
        Value::String(s) => text::repr_str(s),
        Value::Number(n) if n.is_f64() => n.as_f64().map_or_else(String::new, num::float_str),
        Value::Number(n) => n.to_string(),
        Value::Null => "None".to_owned(),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
        Value::Array(a) => format!("[{}]", a.iter().map(repr).collect::<Vec<_>>().join(", ")),
        Value::Object(m) => match m.get("$float").and_then(Value::as_str) {
            Some(f) if m.len() == 1 => f.to_owned(),
            _ => format!("{{{}}}", m.iter().map(|(k, v)| format!("{}: {}", text::repr_str(k), repr(v))).collect::<Vec<_>>().join(", ")),
        },
    }
}

fn str_field(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(v) if truth(v) => repr(v),
        _ => String::new(),
    }
}

fn argument<'a>(args: &'a Args, index: usize, name: &str) -> Result<&'a Value, NotAsked> {
    args.arg(index, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))
}

fn track(v: &Value) -> Option<Track> {
    v.as_object()?;
    let video = v.get("video").unwrap_or(&Value::Null);
    if truth(video) && !video.is_object() {
        return None;
    }
    Some(Track {
        id: str_field(v, "id"),
        title: str_field(v, "title"),
        artist: str_field(v, "artist"),
        upload: str_field(video, "title"),
        channel: str_field(video, "channel"),
        duration_ms: v.get("duration_ms").and_then(Value::as_f64),
        sung: v.get("_sung").is_some(),
    })
}

fn whole_line(v: &Value) -> Option<WholeLine> {
    let n = match v.get("n")? {
        Value::Bool(b) => LineIndex::Flag(*b),
        Value::Number(n) => LineIndex::Integer(n.as_i64().map(i128::from).or_else(|| n.as_u64().map(i128::from))?),
        _ => return None,
    };
    Some(WholeLine {
        n,
        t: v.get("t")?.as_f64()?,
        end: v.get("end")?.as_f64()?,
        text: v.get("text")?.as_str()?.to_owned(),
        chars: v.get("chars")?.as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()?,
    })
}

fn timed(v: &Value) -> Vec<WholeLine> {
    v.as_array().filter(|rows| rows.len() <= 1000).and_then(|rows| rows.iter().map(whole_line).collect()).unwrap_or_default()
}

fn about(v: &Value) -> Option<About> {
    Some(About {
        title: v.get("title")?.as_str()?.to_owned(),
        artist: v.get("artist")?.as_str()?.to_owned(),
        album: v.get("album")?.as_str()?.to_owned(),
        seconds: numeric(v.get("seconds")?)?,
        released: v.get("released").and_then(Value::as_str).unwrap_or_default().to_owned(),
        link: v.get("link").and_then(Value::as_str).unwrap_or_default().to_owned(),
    })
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

fn cover(image: &[u8]) -> bool {
    // Reject non-WebP and obviously oversized images before allocating decoded pixels.
    if image.get(..4) != Some(b"RIFF") || image.get(8..12) != Some(b"WEBP") {
        return false;
    }
    if image.get(12..16) == Some(b"VP8X") {
        let size = |at: usize| -> Option<u32> {
            let [a, b, c] = image.get(at..at + 3)? else { return None };
            Some(1 + u32::from_le_bytes([*a, *b, *c, 0]))
        };
        if !size(24).zip(size(27)).is_some_and(|(w, h)| song::is_cover(w, h)) {
            return false;
        }
    }
    velody_pil::decode::decode_webp(image).is_ok_and(|pic| song::is_cover(pic.width, pic.height))
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk.first().copied().unwrap_or(0);
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        result.push(char::from(DIGITS[usize::from(a >> 2)]));
        result.push(char::from(DIGITS[usize::from(((a & 3) << 4) | (b >> 4))]));
        result.push(if chunk.len() > 1 { char::from(DIGITS[usize::from(((b & 15) << 2) | (c >> 6))]) } else { '=' });
        result.push(if chunk.len() > 2 { char::from(DIGITS[usize::from(c & 63)]) } else { '=' });
    }
    result
}

fn stored(name: &str, args: &Args, db: &mut Library) -> Asked {
    if name == "recording" {
        let id = args.text(0, "track_id")?;
        return got(song::recording(&id, db.recordings.get(&id).map(|(r, _)| r)));
    }
    let Some(track) = track(argument(args, 0, "track")?) else { return Ok(Answer::Raises("AttributeError")) };
    let said = song::said(&track);
    let (row, lyrics) = db.recordings.get(&said.id).map_or((None, &[][..]), |(r, lines)| (Some(r), lines.as_slice()));
    match name {
        "remember" => {
            let kept = if args.now.is_empty() {
                0.0
            } else {
                DateTime::fromisoformat(&args.now).and_then(DateTime::timestamp).map_err(|e| NotAsked(e.to_string()))?
            };
            let Some(change) = song::remember(
                &track,
                timed(argument(args, 1, "lines")?),
                args.read(2, "verified", None)?,
                &args.text(3, "source")?,
                kept,
                row,
                lyrics,
            )?
            else {
                return got(false);
            };
            let key = change.recording.id.clone();
            let entry = db.recordings.entry(key).or_insert_with(|| (change.recording.clone(), Vec::new()));
            entry.0 = change.recording;
            if let Some(lyric) = change.lyrics {
                entry.1.retain(|old| !lyric.replaces(old));
                entry.1.push(lyric.row);
                got(true)
            } else {
                got(false)
            }
        }
        "offered" => got(song::offered(&track, row, lyrics)?),
        "lines" => got(song::lines(song::offered(&track, row, lyrics)?)),
        "keep_release" => {
            let Some(about) = about(argument(args, 1, "about")?) else { return Err(NotAsked("invalid release fields".to_owned())) };
            let Some(row) =
                song::keep_release(&said, about, args.bytes(2, "image")?, cover, |key| db.releases.get(key).map(|r| r.about.seconds))?
            else {
                return got(false);
            };
            db.releases.insert(row.song.clone(), row);
            got(true)
        }
        "release" => {
            let key = song::song(&said.title, &said.artist)?;
            let Some(row) = song::release(&said, db.releases.get(&key))? else { return got(Value::Null) };
            let a = &row.about;
            got(json!({"title": a.title, "artist": a.artist, "album": a.album, "seconds": a.seconds,
                "released": a.released, "link": a.link, "image": base64(&row.image)}))
        }
        "dance" => {
            let Some(dance_row) = args.read::<Option<DanceRow>>(1, "dance_row", Some(None))? else { return got(Value::Null) };
            if !song::found(&said, track.sung, row)? {
                return got(Value::Null);
            }
            let spans = args.read::<Vec<SpanRow>>(2, "spans", Some(Vec::new()))?;
            got(song::dance(&dance_row, &args.text(3, "stamp")?, &spans))
        }
        _ => Err(NotAsked(format!("unknown library operation: {name}"))),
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
        "_is_cover" => got(cover(&args.bytes(0, "image")?)),
        "_whole" => {
            let s = argument(args, 1, "seconds")?;
            let seconds = if s.is_null() { None } else { numeric(s) };
            if !s.is_null() && seconds.is_none() && truth(s) {
                return Err(NotAsked("seconds is not a number".to_owned()));
            }
            got(song::whole(timed(argument(args, 0, "timed")?), seconds))
        }
        "_said" | "recognised" => {
            let Some(track) = track(argument(args, 0, "track")?) else { return Ok(Answer::Raises("AttributeError")) };
            let said = song::said(&track);
            if name == "recognised" { got(song::recognised(&said, track.sung)?) } else { got(said) }
        }
        "remember" | "offered" | "lines" | "keep_release" | "release" | "dance" | "recording" => {
            LIBRARY.with_borrow_mut(|db| stored(name, args, db))
        }
        _ => Err(NotAsked(format!("unknown song_library function: {name}"))),
    }
}
