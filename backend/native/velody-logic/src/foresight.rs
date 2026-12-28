//! What Velody has ready before the boss asks, from `backend/stage/foresight.py`: the sky and the moment as true data, which world
//! fits a screen, and what was learned of the answers he wants next. The web, the files and the models are the service's.

use crate::lookup;
use crate::py::{
    date::{Date, DateError, DateTime, Offset},
    num, value,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub type Object = Map<String, Value>;

/// The sky of the resting world, for a phone that has never said where it is.
const SEOUL: (f64, f64) = (37.566, 126.978);
const DAY: f64 = 86400.0;
/// Habits change: what was learned fades.
const HALF_LIFE: f64 = 14.0 * DAY;
/// Seoul is this far ahead of UTC.
const KST: i32 = 9 * 3600;
/// So many wishes are remembered, the latest first.
const WISHES: usize = 60;
/// So many requests are remembered.
const ASKED: usize = 400;
/// The 24 seasonal points, one for every 15 degrees the sun travels from the spring equinox.
const TERMS: [&str; 24] = [
    "춘분", "청명", "곡우", "입하", "소만", "망종", "하지", "소서", "대서", "입추", "처서", "백로", "추분", "한로", "상강", "입동", "소설",
    "대설", "동지", "소한", "대한", "입춘", "우수", "경칩",
];
const WEEKDAYS: [char; 7] = ['월', '화', '수', '목', '금', '토', '일'];

/// What Python would fall over with: the name of its exception.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault(pub &'static str);
const TYPE: Fault = Fault("TypeError");
const VALUE: Fault = Fault("ValueError");
const KEY: Fault = Fault("KeyError");
const ZERO: Fault = Fault("ZeroDivisionError");
const OVERFLOW: Fault = Fault("OverflowError");
impl From<DateError> for Fault {
    fn from(error: DateError) -> Self {
        Self(error.py_exception())
    }
}
impl From<num::NumError> for Fault {
    fn from(error: num::NumError) -> Self {
        match error {
            num::NumError::Value => VALUE,
            num::NumError::Overflow => OVERFLOW,
        }
    }
}
pub type Result<T, E = Fault> = std::result::Result<T, E>;

fn number(of: &Value) -> Result<f64> {
    value::number(of).ok_or(TYPE)
}

/// `a % b` for a `b` above zero: the sign is that of `b`.
fn modulo(a: f64, b: f64) -> f64 {
    let rest = a % b;
    if rest < 0.0 {
        rest + b
    } else if rest == 0.0 {
        0.0
    } else {
        rest
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Sun {
    pub altitude: f64,
    pub azimuth: i64,
    pub rising: bool,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Moon {
    pub altitude: f64,
    pub azimuth: i64,
    pub lit: f64,
    pub waxing: bool,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Sky {
    pub sun: Sun,
    pub moon: Moon,
    /// How far the sun has travelled from the spring equinox, in seasonal points.
    pub term: f64,
}

/// Where the sun and the moon stand, to about a degree. `at` in seconds since 1970.
pub fn sky(at: f64, lat: f64, lon: f64) -> Result<Sky> {
    // Python's `math` refuses what has no sine, and what no angle has as its sine
    let finite = |x: f64| if x.is_infinite() { Err(VALUE) } else { Ok(x) };
    let sin = |x: f64| finite(x).map(f64::sin);
    let cos = |x: f64| finite(x).map(f64::cos);
    let asin = |x: f64| if x.abs() > 1.0 { Err(VALUE) } else { Ok(x.asin()) };
    let rad = f64::to_radians;
    let d = at / DAY - 10957.5; // days since J2000
    let g = rad(357.529 + 0.985_600_28 * d);
    let sun = modulo(280.459 + 0.985_647_36 * d + 1.915 * sin(g)? + 0.02 * sin(2.0 * g)?, 360.0);
    let moon = modulo(218.316 + 13.176_396 * d + 6.289 * sin(rad(134.963 + 13.064_993 * d))?, 360.0);
    let tilt = rad(23.439);
    let place = |along: f64, above: f64| -> Result<(f64, i64, bool)> {
        let (l, b) = (rad(along), rad(above));
        let dec = asin(sin(b)? * cos(tilt)? + cos(b)? * sin(tilt)? * sin(l)?)?;
        let ra = (sin(l)? * cos(tilt)? - finite(b)?.tan() * sin(tilt)?).atan2(cos(l)?);
        let hour = rad(modulo(280.460_62 + 360.985_647_37 * d + lon, 360.0)) - ra;
        let alt = asin(sin(rad(lat))? * sin(dec)? + cos(rad(lat))? * cos(dec)? * cos(hour)?)?;
        let az = (-sin(hour)?).atan2(finite(dec)?.tan() * cos(rad(lat))? - sin(rad(lat))? * cos(hour)?);
        let around = num::round(modulo(az.to_degrees(), 360.0))?;
        Ok((num::round_to(alt.to_degrees(), 1)?, i64::try_from(around).map_err(|_| OVERFLOW)?, sin(hour)? < 0.0))
    };
    let (altitude, azimuth, rising) = place(sun, 0.0)?;
    let (moon_altitude, moon_azimuth, _) = place(moon, 5.128 * sin(rad(93.272 + 13.229_35 * d))?)?;
    let ahead = modulo(moon - sun, 360.0);
    Ok(Sky {
        sun: Sun { altitude, azimuth, rising },
        moon: Moon {
            altitude: moon_altitude,
            azimuth: moon_azimuth,
            lit: num::round_to((1.0 - cos(rad(ahead))?) / 2.0, 2)?,
            waxing: ahead < 180.0,
        },
        term: sun / 15.0,
    })
}

/// The kind of sky that the weather paints.
pub fn effect(weather: &Object) -> Result<&'static str> {
    let code = weather.get("weather_code");
    // no code at all is a clear sky
    let number_of = code.map_or(Some(0.0), value::number);
    let is = |codes: &[u8]| number_of.is_some_and(|n| codes.iter().any(|c| n == f64::from(*c)));
    let at_least = |key: &str, least: f64| weather.get(key).map_or(Ok(0.0 >= least), |v| number(v).map(|n| n >= least));
    if is(&[71, 73, 75, 77, 85, 86]) {
        return Ok(if at_least("wind_speed_10m", 10.0)? || is(&[86]) { "blizzard" } else { "snow" });
    }
    if matches!(code, Some(Value::Array(_) | Value::Object(_))) {
        return Err(TYPE);
    }
    if is(&[0, 1, 2]) {
        return Ok("clear");
    }
    if is(&[3]) {
        return Ok("overcast");
    }
    if is(&[45, 48]) {
        return Ok("fog");
    }
    if (at_least("wind_speed_10m", 17.0)? || at_least("wind_gusts_10m", 25.0)?) && (is(&[65, 82]) || at_least("precipitation", 2.0)?) {
        return Ok("squall"); // a visual effect, not a cyclone warning
    }
    if number_of.ok_or(TYPE)? >= 95.0 {
        return Ok("thunder");
    }
    Ok(if is(&[65, 80, 81, 82]) { "shower" } else { "rain" })
}

/// The moment as true data for the model, and `kind`: a new kind of moment deserves a new world.
pub fn describe(at: DateTime, lat: f64, lon: f64, place: &str, weather: &Object, days: &[(String, String)]) -> Result<Object> {
    let seconds = at.timestamp()?;
    let s = sky(seconds, lat, lon)?;
    let (alt, rising) = (s.sun.altitude, s.sun.rising);
    let mut light = match (alt, rising) {
        (a, _) if a < -12.0 => "night",
        (a, true) if a < -0.8 => "first light",
        (a, false) if a < -0.8 => "last light",
        (a, true) if a < 10.0 => "low morning sun",
        (a, false) if a < 10.0 => "low evening sun",
        (_, true) => "forenoon",
        (_, false) => "afternoon",
    };
    let set = |key: &str| weather.get(key).filter(|v| value::truthy(v));
    if let (Some(rise), Some(setting)) = (set("sunrise"), set("sunset")) {
        let near = |of: &Value| number(of).map(|of| (seconds - of).abs() <= 1800.0);
        light = if near(rise)? {
            "first light"
        } else if near(setting)? {
            "last light"
        } else if number(rise)? < seconds && seconds < number(setting)? {
            "day"
        } else {
            "night"
        };
    }
    let air = effect(weather)?;
    let thermal = match weather.get("temperature_2m").filter(|v| !v.is_null()) {
        None => "",
        Some(of) => match number(of)? {
            t if t <= 0.0 => "freezing",
            t if t < 10.0 => "cold",
            t if t < 28.0 => "warm",
            _ => "hot",
        },
    };
    let mut daylight = Object::new();
    for key in ["sunrise", "sunset"] {
        if let Some(of) = set(key) {
            let of = number(of)?;
            let there = match at.offset() {
                Some(offset) => DateTime::from_timestamp_offset(of, offset)?,
                None => DateTime::from_timestamp(of)?,
            };
            daylight.insert(key.to_owned(), Value::String(there.strftime("%H:%M")?));
        }
    }
    let mut near = Vec::new();
    for (day, name) in days {
        let in_days = Date::fromisoformat(day)?.days_since(at.date());
        if (0..=10).contains(&in_days) {
            near.push(json!({"name": name, "in_days": in_days}));
        }
    }
    let weekday = usize::try_from(at.weekday()).ok().and_then(|w| WEEKDAYS.get(w)).ok_or(VALUE)?;
    // the sun stands below 360 degrees, so this is one of the 24
    let term = num::round(s.term.trunc())?;
    let name = usize::try_from(term.rem_euclid(24)).ok().and_then(|t| TERMS.get(t)).ok_or(VALUE)?;
    let day_of_term = num::round((modulo(s.term, 1.0) * 15.2).trunc())?;
    let conditions = if weather.is_empty() { "unknown" } else { air };
    let fields = [
        ("now", json!(format!("{} {weekday}요일", at.strftime("%Y-%m-%d %H:%M")?))),
        ("light", json!(light)),
        ("sun", json!(s.sun)),
        ("moon", json!(s.moon)),
        ("season", json!(format!("{name} (day {day_of_term} of 15)"))),
        ("conditions", json!(conditions)),
        ("local_sun", Value::Object(daylight)),
        ("temperature", json!(thermal)),
        ("days", Value::Array(near)),
        ("place", json!(place)),
        ("weather", Value::Object(weather.clone())),
        ("kind", json!(format!("{} {light} {air} {thermal} {place}", at.strftime("%m-%d")?))),
    ];
    Ok(fields.into_iter().map(|(key, v)| (key.to_owned(), v)).collect())
}

/// Where the phone is; Seoul when it has not said, or what it said cannot be read.
pub fn here(location: Option<&Object>) -> Result<(f64, f64)> {
    let Some(location) = location.filter(|l| !l.is_empty()) else { return Ok(SEOUL) };
    match lookup::whereabouts(Some(location), 3, || Ok(None)) {
        Ok(spot) => Ok(spot),
        Err(wrong) => match wrong.name() {
            "OSError" | "KeyError" | "TypeError" | "ValueError" => Ok(SEOUL),
            other => Err(Fault(other)),
        },
    }
}

/// The name under which what belongs to a neighbourhood is kept; nothing for no neighbourhood.
pub fn region(location: Option<&Object>) -> Result<String> {
    if location.is_none_or(Map::is_empty) {
        return Ok(String::new());
    }
    let (lat, lon) = here(location)?;
    let digest = Sha256::digest(format!("{},{}", num::fixed(lat, 2), num::fixed(lon, 2)).as_bytes());
    Ok(digest.iter().take(8).map(|byte| format!("{byte:02x}")).collect())
}

/// How wide a screen is for its height, on a scale where the other way round is the same below zero.
pub fn shape(hello: &Object) -> Result<f64> {
    let side = |key: &str, usual: f64| hello.get(key).map_or(Ok(usual), number);
    let (w, h) = (side("w", 932.0)?, side("h", 704.0)?);
    if h == 0.0 {
        return Err(ZERO);
    }
    let ratio = w / h;
    if ratio <= 0.0 { Err(VALUE) } else { Ok(ratio.ln()) }
}

/// A resting screen, finished: playing its cues costs nothing.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct World {
    pub kind: String,
    /// The model's own sentence about it, so that the next one is different.
    pub about: String,
    /// Square postcards share one painting across all orientations: none.
    pub shape: Option<f64>,
    pub made: f64,
    pub cues: Vec<String>,
    #[serde(default)]
    pub region: String,
}

/// An answer to something nobody has asked yet. The service keeps the drawing of it as `S`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Prepared<S> {
    pub wish: String,
    pub ask: String,
    pub chance: f64,
    pub until: f64,
    pub shape: f64,
    pub r#where: (f64, f64),
    pub stream: S,
}

impl<S> Prepared<S> {
    /// Drawn for this screen. If not, its facts are still good and only the drawing has to be done again.
    pub fn fits(&self, hello: &Object) -> Result<bool> {
        Ok((self.shape - shape(hello)?).abs() < 0.12)
    }
}

/// Something the boss may want, in his words, and how often having it ready was worth it.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Wish {
    pub ask: String,
    #[serde(default)]
    pub made: f64,
    #[serde(default)]
    pub used: f64,
    /// The sum of the chances the model gave it.
    #[serde(default)]
    pub hoped: f64,
    #[serde(default)]
    pub at: f64,
}

/// What is ready and what was learned, for all of the boss's screens. `now` is in seconds since 1970.
#[derive(Clone, Debug)]
pub struct Store<S> {
    pub worlds: Vec<World>,
    pub wishes: Vec<(String, Wish)>,
    pub ready: Vec<Prepared<S>>,
    pub asked: Vec<Value>,
    /// The last answer, until the next requests have been foreseen from it.
    pub just: Option<Value>,
}

impl<S> Default for Store<S> {
    fn default() -> Self {
        Self { worlds: Vec::new(), wishes: Vec::new(), ready: Vec::new(), asked: Vec::new(), just: None }
    }
}

impl<S> Store<S> {
    /// Do not show the weather or local scenery of another screen.
    pub fn world(&self, hello: &Object, area: &str) -> Result<Option<&World>> {
        for world in self.worlds.iter().rev() {
            if world.cues.is_empty() || world.region != area {
                continue;
            }
            let fits = match world.shape {
                None => true,
                Some(of) => (of - shape(hello)?).abs() < 0.12,
            };
            if fits {
                return Ok(Some(world));
            }
        }
        Ok(None)
    }

    /// Tell what the boss asked and got, and which follow-ups that screen offers him; the next requests grow from it.
    pub fn answered(&mut self, ask: &str, data: Option<&Object>, nexts: &[Object], now: f64) -> Result<()> {
        let at = i64::try_from(num::round(now)?).map_err(|_| OVERFLOW)?;
        self.asked.push(json!({"at": at, "ask": ask}));
        self.asked.drain(..self.asked.len().saturating_sub(ASKED));
        let mut offered = Vec::new();
        for next in nexts {
            if next.get("ask").is_some_and(value::truthy) {
                offered.push(next.get("ask").ok_or(KEY)?.clone());
            }
        }
        self.just = Some(json!({"ask": ask, "data": data, "offered": offered}));
        Ok(())
    }

    /// A prepared answer has had its chance; what became of it is what there is to learn.
    pub fn end(&mut self, at: usize, used: bool, now: f64) -> Result<()> {
        if at >= self.ready.len() {
            return Err(VALUE);
        }
        let p = self.ready.remove(at);
        let k = match self.wishes.iter().position(|(wish, _)| *wish == p.wish) {
            Some(k) => k,
            None => {
                self.wishes.push((p.wish.clone(), Wish { ask: p.ask.clone(), at: now, ..Wish::default() }));
                self.wishes.len().saturating_sub(1)
            }
        };
        let (_, w) = self.wishes.get_mut(k).ok_or(KEY)?;
        // hidden from the compiler, which would else reckon `exp2`, another last digit than Python's `**`
        let fade = std::hint::black_box(0.5_f64).powf((now - w.at) / HALF_LIFE);
        if fade.is_infinite() && (now - w.at).is_finite() {
            return Err(OVERFLOW);
        }
        w.made = w.made * fade + 1.0;
        w.used = w.used * fade + f64::from(u8::from(used));
        w.hoped = w.hoped * fade + p.chance;
        w.at = now;
        w.ask = p.ask;
        self.wishes.sort_by(|(_, a), (_, b)| b.at.partial_cmp(&a.at).unwrap_or(std::cmp::Ordering::Equal));
        self.wishes.truncate(WISHES);
        Ok(())
    }

    /// Answers whose facts are old, or were true somewhere else, go.
    pub fn tidy(&mut self, location: Option<&Object>, now: f64) -> Result<()> {
        let (lat, lon) = here(location)?;
        let mut at = 0;
        while let Some(p) = self.ready.get(at) {
            if now > p.until || (lat - p.r#where.0).hypot(lon - p.r#where.1) > 0.05 {
                self.end(at, false, now)?;
            } else {
                at = at.saturating_add(1);
            }
        }
        Ok(())
    }

    /// The model's chance, corrected by how its chances have turned out, and then by this very wish's own history.
    pub fn worth(&self, wish: &str, chance: f64) -> Result<f64> {
        let used = crate::figures::shapes::py_sum(self.wishes.iter().map(|(_, w)| w.used));
        let hoped = crate::figures::shapes::py_sum(self.wishes.iter().map(|(_, w)| w.hoped));
        if hoped + 3.0 == 0.0 {
            return Err(ZERO);
        }
        let corrected = chance * (used + 3.0) / (hoped + 3.0);
        let believed = if corrected < 1.0 { corrected } else { 1.0 };
        let (made, its_used) = self.wishes.iter().find(|(had, _)| had == wish).map_or((0.0, 0.0), |(_, w)| (w.made, w.used));
        if made + 4.0 == 0.0 {
            return Err(ZERO);
        }
        Ok((its_used + 4.0 * believed) / (made + 4.0))
    }
}

/// One thing he said, as the model reads it.
pub fn said(ts: f64, text: &str) -> Result<String> {
    let at = DateTime::from_timestamp_offset(ts, Offset::from_seconds(KST)?)?;
    let weekday = usize::try_from(at.weekday()).ok().and_then(|w| WEEKDAYS.get(w)).ok_or(VALUE)?;
    let head: String = text.chars().take(70).collect();
    Ok(format!("{} {weekday} {} {head}", at.strftime("%m-%d")?, at.strftime("%H:%M")?))
}
