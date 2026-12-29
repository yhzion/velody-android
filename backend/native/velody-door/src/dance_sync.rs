use crate::args::{Answer, Args, Asked, NotAsked, got};
use crate::arrays::{Array, array, field, floats};
use crate::lookup::numeric;
use crate::skeleton::{fault, lengths, turns};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use velody_logic::dance_sync::{self, Beats, Danced, Judged, Song, Table, Unlaid, Unlearned};
use velody_logic::motion::Unread;
use velody_logic::series::{Fault, V3};
use velody_logic::skeleton::{Lengths, Turns};

/// Sound in bands, or its print: rows of float32.
fn sound(a: &Array) -> Result<Table<f32>, NotAsked> {
    match a.shape.as_slice() {
        &[_, width] if a.dtype == "float32" && width > 0 => Ok(Table { width, data: a.data.iter().map(|&v| v as f32).collect() }),
        _ => Err(NotAsked("sound is rows of float32".to_owned())),
    }
}

fn wave(a: &Array) -> Result<Vec<f32>, NotAsked> {
    if a.dtype != "float32" || a.shape.len() != 1 {
        return Err(NotAsked("a wave is float32".to_owned()));
    }
    Ok(a.data.iter().map(|&v| v as f32).collect())
}

fn table(t: &Table<f64>) -> Value {
    Array::floats(&[t.rows(), t.width], t.data.iter().copied())
}

fn read_table(a: &Array) -> Result<Table<f64>, NotAsked> {
    match a.shape.as_slice() {
        &[_, width] if a.dtype == "float64" && width > 0 => Ok(Table { width, data: a.data.clone() }),
        _ => Err(NotAsked("not a table of float64".to_owned())),
    }
}

fn answered<T: serde::Serialize>(of: Result<T, Fault>) -> Asked {
    match of {
        Ok(of) => got(of),
        Err(wrong) => Ok(fault(wrong)),
    }
}

struct Held {
    t: Vec<f64>,
    way: Vec<V3>,
    turns: Vec<Turns>,
    lengths: Lengths,
}

impl Held {
    fn read(body: &Value) -> Result<Held, NotAsked> {
        let t = field(body, "t")?.float()?;
        let t = t.line()?.to_vec();
        if t.windows(2).any(|w| w[0] > w[1]) || t.iter().any(|t| t.is_nan()) {
            return Err(NotAsked("times that do not rise".to_owned()));
        }
        let way = field(body, "way")?.float()?.shaped::<3>(&[3])?;
        let turned = turns(&field(body, "turns")?.float()?)?;
        if way.len() != turned.len() {
            return Err(NotAsked("a way that is not as long as the turns".to_owned()));
        }
        Ok(Held { t, way, turns: turned, lengths: lengths(body.get("lengths"))? })
    }

    fn danced(&self) -> Danced<'_> {
        Danced { t: &self.t, way: &self.way, turns: &self.turns, lengths: self.lengths }
    }
}

fn dance(args: &Args, place: usize, name: &str) -> Result<Held, NotAsked> {
    Held::read(args.arg(place, name, None).ok_or_else(|| NotAsked(format!("no {name}")))?)
}

#[derive(Deserialize)]
struct Heard {
    duration: f64,
    beats: Vec<f64>,
    #[serde(default)]
    downbeats: Option<Vec<i64>>,
}

impl Heard {
    fn read(value: &Value) -> Result<Heard, NotAsked> {
        let heard: Heard = serde_json::from_value(value.clone()).map_err(|wrong| NotAsked(format!("beats: {wrong}")))?;
        if heard.duration > 1e4 {
            return Err(NotAsked("a song of hours".to_owned()));
        }
        Ok(heard)
    }

    fn beats(&self) -> Beats<'_> {
        Beats { duration: self.duration, beats: &self.beats, downbeats: self.downbeats.as_deref().unwrap_or(&[]) }
    }
}

fn judged(j: Judged) -> Value {
    json!({"late_ms": j.late_ms, "clear": numeric(j.clear), "says": j.says.words()})
}

/// `_smooth`: every column of an array along its first axis.
fn smooth(args: &Args) -> Asked {
    let v = floats(args, 0, "v")?;
    let n = args.integer(1, "n", None)?;
    let n = usize::try_from(n).ok().filter(|n| *n <= 10_000).ok_or_else(|| NotAsked("a window that is none".to_owned()))?;
    let rows = *v.shape.first().ok_or_else(|| NotAsked("a single number".to_owned()))?;
    let columns = v.shape.iter().skip(1).product::<usize>();
    if columns == 0 {
        return Err(NotAsked("rows without numbers".to_owned()));
    }
    let mut table: Vec<Vec<f64>> = (0..columns).map(|c| v.data.iter().skip(c).step_by(columns).copied().collect()).collect();
    if let Err(wrong) = dance_sync::smooth(&mut table, n) {
        return Ok(fault(wrong));
    }
    let new = table.first().map_or(rows, Vec::len);
    let mut shape = v.shape.clone();
    shape[0] = new;
    got(Array::floats(&shape, (0..new).flat_map(|i| table.iter().map(move |c| c[i]))))
}

fn over(args: &Args) -> Asked {
    let (a, b) = (sound(&array(args, 0, "a")?)?, sound(&array(args, 1, "b")?)?);
    answered(dance_sync::over(&a, &b).map(|(steps, clear)| (steps, numeric(clear))))
}

fn refined(args: &Args) -> Asked {
    let (video, song) = (wave(&array(args, 0, "video")?)?, wave(&array(args, 1, "song")?)?);
    let offset = args.number(2, "offset")?;
    let spans: Vec<[f64; 2]> = args.read(3, "spans", None)?;
    let or = |place, name, default: f64| if args.arg(place, name, None).is_some() { args.number(place, name) } else { Ok(default) };
    let (long, reach) = (or(4, "long", 8.0)?, or(5, "reach", 0.06)?);
    if !(0.0..=60.0).contains(&long) || !(0.0..=5.0).contains(&reach) || spans.iter().flatten().any(|v| !v.is_finite() || v.abs() > 1e5) {
        return Err(NotAsked("seconds beyond a song".to_owned()));
    }
    answered(
        dance_sync::refined(&video, &song, offset, &spans, long, reach).map(|(offset, drift, share)| [offset, drift, share].map(numeric)),
    )
}

fn later(args: &Args) -> Asked {
    let s = sound(&array(args, 0, "sound")?)?;
    match dance_sync::later(&s, &args.text(1, "printed")?) {
        Ok(late) => got(late.map(numeric)),
        Err(Unlaid::Python(wrong)) => Ok(fault(wrong)),
        Err(Unlaid::Text(Unread::Value)) => Ok(Answer::Raises("ValueError")),
        Err(Unlaid::Text(Unread::Base64(why))) => Ok(Answer::Says("Error", why.to_owned())),
        Err(Unlaid::Text(Unread::Letters(n))) => Ok(Answer::Says(
            "Error",
            format!("Invalid base64-encoded string: number of data characters ({n}) cannot be 1 more than a multiple of 4"),
        )),
    }
}

fn between(args: &Args) -> Asked {
    let (one, other) = (dance(args, 0, "one")?, dance(args, 1, "other")?);
    let reach = if args.arg(2, "reach", None).is_some() { args.number(2, "reach")? } else { 0.4 };
    if reach.is_nan() || reach.abs() > 60.0 || one.t.iter().chain(&other.t).any(|t| t.abs() > 1e5) {
        return Err(NotAsked("seconds beyond a song".to_owned()));
    }
    match dance_sync::between(&one.danced(), &other.danced(), reach) {
        Ok(Some(b)) => {
            got(json!({"late_ms": b.late_ms, "like": numeric(b.like), "unlike": numeric(b.unlike), "seconds": numeric(b.seconds)}))
        }
        Ok(None) => got(Value::Null),
        Err(wrong) => Ok(fault(wrong)),
    }
}

fn motion(args: &Args) -> Asked {
    let body = dance(args, 0, "body")?;
    let t = floats(args, 1, "t")?;
    match dance_sync::motion(&body.danced(), t.line()?) {
        Ok((y, there)) => got((table(&y), Array::new("bool", &[there.len()], there.iter().map(|&v| f64::from(u8::from(v)))).value())),
        Err(wrong) => Ok(fault(wrong)),
    }
}

fn learn(args: &Args) -> Asked {
    let songs = args.arg(0, "songs", None).and_then(Value::as_array).ok_or_else(|| NotAsked("no songs".to_owned()))?;
    let mut held = Vec::with_capacity(songs.len());
    for song in songs {
        let [name, body, heard_in, beats] = song.as_array().map(Vec::as_slice).unwrap_or(&[]) else {
            return Err(NotAsked("a song is (name, body, sound, beats)".to_owned()));
        };
        let name = name.as_str().ok_or_else(|| NotAsked("a name that is no text".to_owned()))?;
        held.push((name, Held::read(body)?, sound(&Array::read(heard_in)?)?, Heard::read(beats)?));
    }
    let songs: Vec<Song> =
        held.iter().map(|(name, body, sound, heard)| Song { name, body: body.danced(), sound, beats: heard.beats() }).collect();
    match dance_sync::learn(&songs) {
        Ok((way, fits)) => {
            let fits: Map<String, Value> = fits.into_iter().map(|(name, v)| (name, Array::floats(&[v.len()], v))).collect();
            got((table(&way), Value::Object(fits)))
        }
        Err(Unlearned::Python(wrong)) => Ok(fault(wrong)),
        Err(Unlearned::Singular) => Ok(Answer::Says("LinAlgError", "Singular matrix".to_owned())),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "bands" => match dance_sync::bands(&wave(&array(args, 0, "x")?)?) {
            Ok(t) => got(Array::new("float32", &[t.rows(), t.width], t.data.iter().map(|&v| f64::from(v))).value()),
            Err(wrong) => Ok(fault(wrong)),
        },
        "over" => over(args),
        "lay" => {
            let (video, song) = (sound(&array(args, 0, "video")?)?, sound(&array(args, 1, "song")?)?);
            answered(dance_sync::lay(&video, &song).map(|(offset, share, spans)| (numeric(offset), numeric(share), spans)))
        }
        "refined" => refined(args),
        "print_of" => answered(dance_sync::print_of(&sound(&array(args, 0, "sound")?)?)),
        "_halved" => match dance_sync::halved(&sound(&array(args, 0, "sound")?)?) {
            Ok(t) => got(Array::new("float32", &[t.rows(), t.width], t.data.iter().map(|&v| f64::from(v))).value()),
            Err(wrong) => Ok(fault(wrong)),
        },
        "later" => later(args),
        "_smooth" => smooth(args),
        "_seen" => {
            let body = args.arg(0, "body", None).ok_or_else(|| NotAsked("no body".to_owned()))?;
            let at = field(body, "t")?.float()?;
            let t = floats(args, 1, "t")?;
            let (at, t) = (at.line()?, t.line()?);
            if at.windows(2).any(|w| w[0] > w[1]) || at.iter().any(|t| t.is_nan()) {
                return Err(NotAsked("times that do not rise".to_owned()));
            }
            match dance_sync::seen(at, t) {
                Ok(there) => got(Array::new("bool", &[there.len()], there.iter().map(|&v| f64::from(u8::from(v)))).value()),
                Err(wrong) => Ok(fault(wrong)),
            }
        }
        "between" => between(args),
        "_music" => {
            let s = sound(&array(args, 0, "sound")?)?;
            let heard = Heard::read(args.arg(1, "beats", None).ok_or_else(|| NotAsked("no beats".to_owned()))?)?;
            match dance_sync::music(&s, &heard.beats()) {
                Ok(t) => got(table(&t)),
                Err(wrong) => Ok(fault(wrong)),
            }
        }
        "_motion" => motion(args),
        "_places" => {
            let (m, e) = (read_table(&array(args, 0, "motion")?)?, read_table(&array(args, 1, "expected")?)?);
            match dance_sync::fit(&m, &e) {
                Ok(v) => got(Array::floats(&[v.len()], v)),
                Err(wrong) => Ok(fault(wrong)),
            }
        }
        "_judged" => {
            let places = floats(args, 0, "places")?;
            let shifted = args.integer(1, "shifted", Some(0))?;
            match dance_sync::judged(places.line()?, shifted) {
                Ok(j) => got(judged(j)),
                Err(wrong) => Ok(fault(wrong)),
            }
        }
        "learn" => learn(args),
        "heard" => {
            let body = dance(args, 0, "body")?;
            let s = sound(&array(args, 1, "sound")?)?;
            let beats = Heard::read(args.arg(2, "beats", None).ok_or_else(|| NotAsked("no beats".to_owned()))?)?;
            let way = velody_store::npz::load(include_bytes!("../../../stage/dance_sync.npz"), "way")
                .ok_or_else(|| NotAsked("no learned weights".into()))?;
            let &[_, width] = way.shape.as_slice() else { return Err(NotAsked("weights are not a table".into())) };
            let table = Table { width, data: way.floats() };
            answered(dance_sync::heard(&body.danced(), &s, &beats.beats(), &table).map(judged))
        }
        "wave" | "begins" | "_kept" => Err(NotAsked("reaches a program or files".to_owned())),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
