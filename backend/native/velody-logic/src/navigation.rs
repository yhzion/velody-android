//! Route geometry, spoken directions and navigation state transitions.

use crate::consent::_syllable;
use crate::py::num::{self, NumError, Scalar};
use crate::py::text;
use crate::py::value::{self, truthy};
use crate::weather::{Coordinate, float_of};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const METRES: f64 = 111_195.0;
const DRIVES_MS: f64 = 4.0;
pub type Point = (f64, f64);

#[derive(Debug)]
pub enum Error {
    Index,
    Key,
    /// An answer of another shape than the service has: Python's `TypeError` or `AttributeError`.
    Type,
    /// Overpass says in its answer that it gave up; the list beside that is empty and means nothing.
    GaveUp,
    Number(NumError),
}
impl From<NumError> for Error {
    fn from(error: NumError) -> Self {
        Self::Number(error)
    }
}
impl Error {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Index => "IndexError",
            Self::Key => "KeyError",
            Self::Type => "TypeError",
            Self::GaveUp => "OSError",
            Self::Number(NumError::Value) => "ValueError",
            Self::Number(NumError::Overflow) => "OverflowError",
        }
    }
}

struct Pace {
    early: f64,
    now: f64,
    stray: f64,
    there: f64,
    long: f64,
}
const DRIVE: Pace = Pace { early: 300., now: 60., stray: 50., there: 30., long: 1500. };
const FAST: Pace = Pace { early: 700., now: 150., stray: 60., there: 40., long: 1500. };
const WALK: Pace = Pace { early: 80., now: 20., stray: 35., there: 20., long: 500. };

#[derive(Deserialize, Serialize)]
pub struct Step {
    pub at: f64,
    pub icon: String,
    pub label: String,
    /// The screen's wording.
    pub sign: String,
    pub road: String,
    pub lat: f64,
    pub lon: f64,
}

#[derive(Serialize)]
pub struct Route {
    line: Vec<Point>,
    seconds: f64,
    steps: Vec<Step>,
    #[serde(skip)]
    along: Vec<f64>,
    #[serde(skip)]
    length: f64,
}
impl Route {
    pub fn new(line: Vec<Point>, seconds: f64, steps: Vec<Step>) -> Self {
        let mut along = Vec::with_capacity(line.len().max(1));
        let mut length = 0.;
        along.push(length);
        for (a, b) in line.iter().zip(line.iter().skip(1)) {
            length += between(*a, *b);
            along.push(length);
        }
        Self { line, seconds, steps, along, length }
    }
    /// (latitude, longitude) of the places the way goes through.
    pub fn line(&self) -> &[Point] {
        &self.line
    }
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }
    /// How long the router takes it to be.
    pub fn seconds(&self) -> f64 {
        self.seconds
    }
    /// In metres.
    pub fn length(&self) -> f64 {
        self.length
    }
    fn end(&self) -> Result<Point, Error> {
        self.line.last().copied().ok_or(Error::Index)
    }
    fn remaining_seconds(&self, left: f64) -> f64 {
        self.seconds * left / nonzero(self.length)
    }
}
impl<'de> Deserialize<'de> for Route {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Fields {
            line: Vec<Point>,
            seconds: f64,
            #[serde(default)]
            steps: Vec<Step>,
        }
        let Fields { line, seconds, steps } = Fields::deserialize(deserializer)?;
        Ok(Self::new(line, seconds, steps))
    }
}
fn nonzero(n: f64) -> f64 {
    if n == 0. { 1. } else { n }
}

pub fn between(a: Point, b: Point) -> f64 {
    norm((b.0 - a.0) * METRES, (b.1 - a.1) * METRES * a.0.to_radians().cos())
}

// Refine the rounded root with the residual of both squared components.
fn norm(x: f64, y: f64) -> f64 {
    let r = x.hypot(y);
    if !(1e-140..=1e140).contains(&r) {
        return r;
    }
    let (xx, yy) = (x * x, y * y);
    let sum = xx + yy;
    let high = xx.max(yy);
    let low = xx.min(yy);
    let squared = r * r;
    let residual = sum - squared + ((high - sum) + low + x.mul_add(x, -xx) + y.mul_add(y, -yy) - r.mul_add(r, -squared));
    r + residual / (2. * r)
}

/// What he has to do there: the icon, how she says it and what the sign on the screen says. `None` when there is nothing to do.
pub fn turn(kind: &str, modifier: &str, exit: Option<&str>) -> Option<(&'static str, String, String)> {
    let left = modifier.contains("left");
    let (side, direction, slight) = if left { ("왼쪽", "left", "slight-left") } else { ("오른쪽", "right", "slight-right") };
    let (icon, label, sign): (_, &str, &str) = match kind {
        "arrive" => ("arrive", "도착", "Arrive"),
        "roundabout" | "rotary" => match exit {
            Some(n) => return Some(("roundabout", format!("{n}번째 출구"), format!("Exit {n}"))),
            None => ("roundabout", "회전교차로", "Roundabout"),
        },
        "off ramp" => return Some((slight, format!("{side} 출구"), format!("Exit {direction}"))),
        "on ramp" => return Some((slight, format!("{side} 진입로"), format!("Ramp {direction}"))),
        "fork" => return Some((slight, format!("{side} 길"), format!("Keep {direction}"))),
        "merge" => ("merge", "합류", "Merge"),
        "turn" | "end of road" | "continue" | "roundabout turn" => match modifier {
            "" | "straight" => return None,
            "uturn" => ("uturn", "유턴", "U-turn"),
            m if m.starts_with("slight") => return Some((slight, format!("{side} 방향"), format!("Bear {direction}"))),
            m => match (m.starts_with("sharp"), left) {
                (true, true) => ("sharp-left", "좌회전", "Turn left"),
                (true, false) => ("sharp-right", "우회전", "Turn right"),
                (false, true) => ("left", "좌회전", "Turn left"),
                (false, false) => ("right", "우회전", "Turn right"),
            },
        },
        _ => return None,
    };
    Some((icon, label.into(), sign.into()))
}

/// What he asks the closest one of, as OpenStreetMap tags it.
const KINDS: [(&str, &str); 12] = [
    ("주유소", "amenity=fuel"),
    ("충전소", "amenity=charging_station"),
    ("편의점", "shop=convenience"),
    ("카페", "amenity=cafe"),
    ("약국", "amenity=pharmacy"),
    ("화장실", "amenity=toilets"),
    ("주차장", "amenity=parking"),
    ("병원", "amenity~'hospital|clinic'"),
    ("식당", "amenity=restaurant"),
    ("은행", "amenity=bank"),
    ("마트", "shop=supermarket"),
    ("지하철역", "station=subway"),
];

/// The tag of the kind of place his words name, if they name one.
pub fn tag_of(to: &str) -> Option<&'static str> {
    KINDS.iter().find(|(kind, _)| to.contains(kind)).map(|(_, tag)| *tag)
}

/// The router's address for a way by car or on foot; a place is (latitude, longitude).
pub fn router_url(start: (Coordinate, Coordinate), end: (Coordinate, Coordinate), walk: bool) -> String {
    let router = if walk { "routed-foot/route/v1/foot/" } else { "routed-car/route/v1/driving/" };
    format!(
        "https://routing.openstreetmap.de/{router}{},{};{},{}?overview=full&geometries=geojson&steps=true",
        start.1, start.0, end.1, end.0
    )
}

/// The form of an Overpass query for what carries `tag` within `radius` metres.
pub fn overpass_form(tag: &str, radius: u32, here: (Coordinate, Coordinate)) -> String {
    let query = format!("[out:json][timeout:6];nwr[{tag}](around:{radius},{},{});out center;", here.0, here.1);
    format!("data={}", text::quote_plus(&query))
}

/// Nominatim's search, with what lies `half` degrees around him first. `asked` are its own parameters, in their order.
pub fn nominatim_url(here: Point, half: f64, asked: &[(&str, &str)]) -> String {
    let mut url = "https://nominatim.openstreetmap.org/search?".to_owned();
    for (name, value) in asked {
        url.push_str(&format!("{name}={}&", text::quote_plus(value)));
    }
    let corners = [here.1 - half, here.0 + half, here.1 + half, here.0 - half].map(num::float_str).join(",");
    url.push_str(&format!("format=jsonv2&accept-language=ko&viewbox={}", text::quote_plus(&corners)));
    url
}

/// The tag Nominatim knows a kind by.
pub fn nominatim_query(tag: &str) -> String {
    let tag = match tag {
        "amenity~'hospital|clinic'" => "amenity=hospital",
        "station=subway" => "railway=station",
        other => other,
    };
    format!("[{tag}]")
}

pub fn photon_url(to: &str, here: (Coordinate, Coordinate)) -> String {
    format!(
        "https://photon.komoot.io/api/?q={}&lat={}&lon={}&limit=10",
        text::quote_plus(to),
        text::quote_plus(&here.0.to_string()),
        text::quote_plus(&here.1.to_string())
    )
}

/// A place a search has named: its (latitude, longitude) as the service wrote them, and its name, which may be anything or nothing.
pub struct Spot {
    at: Vec<Value>,
    name: Value,
}

/// Where the route is to lead.
#[derive(Debug, PartialEq, Serialize)]
pub struct Destination {
    pub name: Value,
    pub lat: Value,
    pub lon: Value,
}

fn float_value(n: f64) -> Value {
    serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number)
}

fn number_at(value: &Value, key: &str) -> Result<Value, Error> {
    let found = value.get(key).ok_or(Error::Key)?;
    Ok(float_value(float_of(found).map_err(|_why| Error::Type)?))
}

/// `value[key]` as Python does it: a dict may lack the key, nothing else can be asked for one.
fn entry<'a>(value: &'a Value, key: &str) -> Result<&'a Value, Error> {
    value.as_object().ok_or(Error::Type)?.get(key).ok_or(Error::Key)
}

fn items(value: &Value) -> Result<&[Value], Error> {
    value.as_array().map(Vec::as_slice).ok_or(Error::Type)
}

/// What Overpass found around him; empty when there is nothing within that radius.
pub fn around(answer: &Value) -> Result<Vec<Spot>, Error> {
    let elements = entry(answer, "elements")?;
    if !truthy(elements) {
        let gave_up = match answer.get("remark") {
            None => false,
            Some(Value::String(remark)) => remark.contains("runtime error"),
            Some(Value::Array(remarks)) => remarks.iter().any(|r| r.as_str() == Some("runtime error")),
            Some(Value::Object(remarks)) => remarks.contains_key("runtime error"),
            Some(Value::Null | Value::Bool(_) | Value::Number(_)) => return Err(Error::Type),
        };
        return if gave_up { Err(Error::GaveUp) } else { Ok(Vec::new()) };
    }
    items(elements)?
        .iter()
        .filter(|one| one.as_object().is_none_or(|o| !o.is_empty()))
        .map(|one| {
            let one = one.as_object().ok_or(Error::Type)?;
            let center = one.get("center").map(|c| c.as_object().ok_or(Error::Type)).transpose()?;
            // A way or an area has its place under "center", which goes before what stands beside it.
            let field = |key| center.and_then(|c| c.get(key)).or_else(|| one.get(key)).ok_or(Error::Key);
            let number = |key| float_of(field(key)?).map(float_value).map_err(|_why| Error::Type);
            let at = vec![number("lat")?, number("lon")?];
            let name = field("tags")?.as_object().ok_or(Error::Type)?.get("name").cloned().unwrap_or(Value::Null);
            Ok(Spot { at, name })
        })
        .collect()
}

/// Every hit of a Nominatim search.
pub fn tagged(found: &Value) -> Result<Vec<Spot>, Error> {
    if !truthy(found) {
        return Ok(Vec::new());
    }
    items(found)?
        .iter()
        .map(|spot| {
            entry(spot, "lat")?;
            let at = vec![number_at(spot, "lat")?, number_at(spot, "lon")?];
            Ok(Spot { at, name: spot.get("name").cloned().unwrap_or(Value::Null) })
        })
        .collect()
}

/// The first hit of a Nominatim search for a name, as the destination called `to`.
pub fn first_hit(found: &Value, to: &str) -> Result<Option<Destination>, Error> {
    if !truthy(found) {
        return Ok(None);
    }
    let first = match found {
        Value::Array(hits) => hits.first().ok_or(Error::Index)?,
        Value::Object(_) => return Err(Error::Key),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => return Err(Error::Type),
    };
    entry(first, "lat")?;
    Ok(Some(Destination { name: to.into(), lat: number_at(first, "lat")?, lon: number_at(first, "lon")? }))
}

/// What Photon found, which knows names written another way.
pub fn photon(answer: &Value) -> Result<Vec<Spot>, Error> {
    let features = entry(answer, "features")?;
    if !truthy(features) {
        return Ok(Vec::new());
    }
    items(features)?
        .iter()
        .map(|feature| {
            let at = match entry(entry(feature, "geometry")?, "coordinates")? {
                Value::Array(at) => at.iter().rev().cloned().collect(),
                // A word is reversed letter by letter; it falls over only if this place is the one taken.
                Value::String(word) => word.chars().rev().map(|c| c.to_string().into()).collect(),
                Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => return Err(Error::Type),
            };
            let name = entry(feature, "properties")?.as_object().ok_or(Error::Type)?.get("name").cloned().unwrap_or(Value::Null);
            Ok(Spot { at, name })
        })
        .collect()
}

/// The closest of `spots` to him, or the first; `None` when there are none. A kind of place without a name is called `to`.
pub fn choose(spots: Vec<Spot>, to: &str, here: Point, nearest: bool) -> Result<Option<Destination>, Error> {
    let mut best: Option<(f64, Spot)> = None;
    for spot in spots {
        if !nearest {
            best = Some((0., spot));
            break;
        }
        // Python measures from the first two of (coordinates..., name): with one coordinate the name is the second.
        let number = |at: usize| match spot.at.get(at).or_else(|| (at == spot.at.len()).then_some(&spot.name)) {
            Some(Value::Number(n)) => n.as_f64().ok_or(Error::Type),
            Some(Value::Bool(b)) => Ok(f64::from(*b)),
            Some(_) => Err(Error::Type),
            None => Err(Error::Index),
        };
        let away = between(here, (number(0)?, number(1)?));
        if best.as_ref().is_none_or(|(least, _)| away < *least) {
            best = Some((away, spot));
        }
    }
    let Some((_, spot)) = best else {
        return Ok(None);
    };
    let [lat, lon] = <[Value; 2]>::try_from(spot.at).map_err(|_why| Error::Number(NumError::Value))?;
    let name = if nearest && truthy(&spot.name) { spot.name } else { to.into() };
    Ok(Some(Destination { name, lat, lon }))
}

/// A number where the router puts one. Python keeps whatever stands there and falls over it later, at the words or the drawing.
fn figure(value: &Value) -> Result<f64, Error> {
    match value {
        Value::Number(n) => n.as_f64().ok_or(Error::Type),
        Value::Bool(b) => Ok(f64::from(*b)),
        Value::Null | Value::String(_) | Value::Array(_) | Value::Object(_) => Err(Error::Type),
    }
}

/// `a, b = value` of a pair of numbers.
fn two(value: &Value) -> Result<(f64, f64), Error> {
    match value {
        Value::Array(pair) => match pair.as_slice() {
            [a, b] => Ok((figure(a)?, figure(b)?)),
            _ => Err(Error::Number(NumError::Value)),
        },
        Value::Object(map) if map.len() != 2 => Err(Error::Number(NumError::Value)),
        Value::String(word) if word.chars().count() != 2 => Err(Error::Number(NumError::Value)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => Err(Error::Type),
    }
}

/// `for one in value`: what of JSON can be walked without falling over at once.
fn walked(value: &Value) -> Result<&[Value], Error> {
    match value {
        Value::Array(items) => Ok(items),
        Value::Object(map) if map.is_empty() => Ok(&[]),
        Value::String(word) if word.is_empty() => Ok(&[]),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => Err(Error::Type),
    }
}

/// `value[0]`.
fn first_of(value: &Value) -> Result<&Value, Error> {
    match value {
        Value::Array(items) => items.first().ok_or(Error::Index),
        Value::String(word) if word.is_empty() => Err(Error::Index),
        Value::Object(_) => Err(Error::Key),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Err(Error::Type),
    }
}

/// The router's answer (OSRM with `steps` and a GeoJSON line).
pub fn parse_route(data: &Value) -> Result<Route, Error> {
    let found = first_of(entry(data, "routes")?)?;
    let line = walked(entry(entry(found, "geometry")?, "coordinates")?)?
        .iter()
        .map(|place| two(place).map(|(lon, lat)| (lat, lon)))
        .collect::<Result<Vec<_>, _>>()?;
    let mut route = Route::new(line, figure(entry(found, "duration")?)?, Vec::new());
    let distance = entry(found, "distance")?;
    let whole = if truthy(distance) { figure(distance)? } else { 1. };
    let mut gone = 0.;
    for step in walked(entry(first_of(entry(found, "legs")?)?, "steps")?)? {
        let maneuver = entry(step, "maneuver")?.as_object().ok_or(Error::Type)?;
        let kind = maneuver.get("type").and_then(Value::as_str).unwrap_or_default();
        let modifier = match maneuver.get("modifier").filter(|m| truthy(m)) {
            Some(modifier) => modifier.as_str().ok_or(Error::Type)?,
            None => "",
        };
        let exit = maneuver.get("exit").filter(|e| truthy(e)).map(value::str);
        if let Some((icon, label, sign)) = turn(kind, modifier, exit.as_deref()) {
            let (lon, lat) = two(maneuver.get("location").ok_or(Error::Key)?)?;
            let at = if icon == "arrive" { route.length } else { gone / whole * route.length };
            let road = match step.get("name").filter(|n| truthy(n)) {
                Some(name) => name.as_str().ok_or(Error::Type)?.to_owned(),
                None => String::new(),
            };
            route.steps.push(Step { at, icon: icon.into(), label, sign, road, lat, lon });
        }
        gone += figure(entry(step, "distance")?)?;
    }
    Ok(route)
}

pub fn spoken_distance(metres: f64) -> Result<String, Error> {
    if metres >= 995. {
        let km = num::fixed(metres / 1000., 1);
        return Ok(format!("{}킬로미터", km.strip_suffix(".0").unwrap_or(&km)));
    }
    let step = if metres < 100. { 10 } else { 50 };
    Ok(format!("{}미터", num::round(metres / f64::from(step))?.saturating_mul(i128::from(step)).max(10)))
}

pub fn spoken_duration(seconds: f64) -> Result<String, Error> {
    let total = num::round(seconds / 60.)?.max(1);
    let (hours, minutes) = (total.div_euclid(60), total.rem_euclid(60));
    Ok(match (hours, minutes) {
        (0, _) => format!("{minutes}분"),
        (_, 0) => format!("{hours}시간"),
        _ => format!("{hours}시간 {minutes}분"),
    })
}

pub fn by(word: &str) -> &'static str {
    match word.chars().next_back() {
        Some(last @ '가'..='힣') if !matches!(_syllable(last).2, 0 | 8) => "으로",
        _ => "로",
    }
}

pub fn order(step: &Step) -> String {
    let label = &step.label;
    let leading = if step.icon == "roundabout" {
        format!("회전교차로에서 {label}로 나가")
    } else if matches!(label.as_str(), "좌회전" | "우회전" | "유턴" | "합류") {
        if step.road.is_empty() {
            return format!("{label}하세요");
        }
        format!("{label}해서")
    } else if label.ends_with("출구") {
        format!("{label}로 나가")
    } else if label.ends_with("진입로") {
        format!("{label}로 들어가")
    } else {
        let particle = by(label);
        if step.road.is_empty() {
            return format!("{label}{particle} 가세요");
        }
        format!("{label}{particle} 틀어")
    };
    let road = &step.road;
    if road.is_empty() { format!("{leading}세요") } else { format!("{leading} {road}{} 가세요", by(road)) }
}

#[derive(Serialize)]
pub struct Fix {
    /// Where he is, for the map.
    pub at: At,
    pub say: Option<String>,
    pub arrived: bool,
    pub off: bool,
}
#[derive(Serialize)]
pub struct At {
    lat: Scalar,
    lon: Scalar,
    heading: Scalar,
    speed: Scalar,
    along: i128,
    left_m: i128,
    left_s: i128,
    step: isize,
    to_step: i128,
}

#[derive(Deserialize, Serialize)]
pub struct Guide {
    route: Route,
    walk: bool,
    along: f64,
    #[serde(default)]
    heading: Scalar,
    #[serde(rename = "_strays", default, deserialize_with = "stray_snapshot")]
    strays: i64,
    #[serde(rename = "_step", default)]
    step: isize,
    #[serde(rename = "_early", default)]
    early: BTreeSet<isize>,
    #[serde(rename = "_now", default)]
    now: BTreeSet<isize>,
}
fn stray_snapshot<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Snapshot {
        Count(i64),
        Legacy([i64; 0]),
    }
    Ok(match Snapshot::deserialize(d)? {
        Snapshot::Count(n) => n,
        Snapshot::Legacy([]) => 0,
    })
}
impl Guide {
    pub fn new(route: Route, walk: bool) -> Self {
        let mut guide =
            Self { route, walk, along: 0., heading: Scalar::default(), strays: 0, step: 0, early: BTreeSet::new(), now: BTreeSet::new() };
        // Segment zero is valid whenever the line has a segment; a shorter line has no bearing.
        guide.heading = Scalar::Float(guide.bearing(0).unwrap_or_default());
        guide
    }

    pub fn update(
        &mut self,
        position: (Scalar, Scalar),
        accuracy: Option<f64>,
        speed: Option<Scalar>,
        heading: Option<Scalar>,
    ) -> Result<Fix, Error> {
        let here = (position.0.number(), position.1.number());
        let speed = speed.filter(|n| n.number() != 0.).unwrap_or_default();
        let pace = if self.walk {
            WALK
        } else if speed.number() > 20. {
            FAST
        } else {
            DRIVE
        };
        let good = accuracy.is_none_or(|acc| acc <= 100.);
        let (along, beside, segment) = self.snap(here, pace.stray)?;
        let stray = beside > pace.stray.max(accuracy.unwrap_or_default());
        if good && !stray {
            self.along = along;
            self.strays = 0;
        } else if good {
            self.strays = self.strays.saturating_add(1);
        }
        let off = self.strays >= 3;
        if off {
            self.strays = 0;
        }
        if let Some(heading) = heading.filter(|_| speed.number() > 1.5) {
            self.heading = heading;
        } else if good && !stray {
            self.heading = Scalar::Float(self.bearing(segment)?);
        }
        let route = &self.route;
        let next = route
            .steps
            .iter()
            .enumerate()
            .find(|(_, step)| step.at > self.along - 10.)
            .or_else(|| route.steps.iter().enumerate().next_back());
        let i = next.and_then(|(i, _)| isize::try_from(i).ok()).unwrap_or(-1);
        let to_step = next.map_or(0., |(_, step)| (step.at - self.along).max(0.));
        let left = (route.length - self.along).max(0.);
        let dot = if good && !stray {
            let (lat, lon) = self.point(segment, self.along)?;
            (Scalar::Float(lat), Scalar::Float(lon))
        } else {
            position
        };
        let mut fix = Fix {
            at: At {
                lat: dot.0.rounded(6)?,
                lon: dot.1.rounded(6)?,
                heading: self.heading.rounded(1)?,
                speed: speed.rounded(1)?,
                along: num::round(self.along)?,
                left_m: num::round(left)?,
                left_s: num::round(route.remaining_seconds(left))?,
                step: i,
                to_step: num::round(to_step)?,
            },
            say: None,
            arrived: false,
            off,
        };
        if !good || stray {
            return Ok(fix);
        }
        fix.arrived = left < 150. && (left < pace.there || between(here, route.end()?) < pace.there);
        let passed = i != self.step;
        self.step = i;
        let Some((index, step)) = next.filter(|_| !fix.arrived) else {
            return Ok(fix);
        };
        if passed && to_step > pace.long {
            fix.say = Some(format!("{} 동안 직진하세요.", spoken_distance(to_step)?));
        } else if to_step <= pace.now && self.now.insert(i) {
            self.early.insert(i);
            if step.icon != "arrive" {
                let mut words = format!("곧 {}.", order(step));
                if let Some(following) =
                    route.steps.get(index.saturating_add(1)).filter(|s| s.icon != "arrive" && s.at - step.at < 2. * pace.now)
                {
                    self.early.insert(i.saturating_add(1));
                    words.push_str(&format!(" 이어서 바로 {}이에요.", following.label));
                }
                fix.say = Some(words);
            }
        } else if to_step <= pace.early && self.early.insert(i) {
            let distance = spoken_distance(to_step)?;
            fix.say = Some(if step.icon == "arrive" {
                format!("목적지가 {distance} 앞이에요.")
            } else {
                format!("{distance} 앞에서 {}.", order(step))
            });
        }
        Ok(fix)
    }

    pub fn route(&self) -> &Route {
        &self.route
    }

    pub fn snap(&self, here: Point, stray: f64) -> Result<(f64, f64, isize), Error> {
        let (first, last) = self.window(self.along - 50., self.along + 600.);
        let best = self.closest(here, first..last)?;
        let end = line_len(&self.route).saturating_sub(1);
        if best.1 > stray {
            let anywhere = self.closest(here, 0..end)?;
            if anywhere.1 < stray {
                return Ok(anywhere);
            }
        }
        if best.2 >= 0 { Ok(best) } else { Ok((self.along, between(here, self.route.end()?), end.saturating_sub(1).max(0))) }
    }

    pub fn window(&self, first: f64, last: f64) -> (isize, isize) {
        let along = &self.route.along;
        let start = along.partition_point(|n| first.partial_cmp(n) != Some(std::cmp::Ordering::Less)).saturating_sub(1);
        let stop = along.partition_point(|n| *n < last).saturating_add(1);
        (
            isize::try_from(start).unwrap_or(isize::MAX),
            line_len(&self.route).saturating_sub(1).min(isize::try_from(stop).unwrap_or(isize::MAX)),
        )
    }

    pub fn closest(&self, here: Point, segments: impl IntoIterator<Item = isize>) -> Result<(f64, f64, isize), Error> {
        let route = &self.route;
        let east = METRES * here.0.to_radians().cos();
        let mut best = (0., f64::INFINITY, -1);
        for n in segments {
            let next = n.saturating_add(1);
            let ((ay, ax), (by, bx)) = (item(&route.line, n)?, item(&route.line, next)?);
            let (x, y) = ((ax - here.1) * east, (ay - here.0) * METRES);
            let (dx, dy) = ((bx - ax) * east, (by - ay) * METRES);
            let t = unit_interval(-(x * dx + y * dy) / nonzero(dx * dx + dy * dy));
            let off = norm(x + t * dx, y + t * dy);
            if off < best.1 {
                let a = item(&route.along, n)?;
                best = (a + t * (item(&route.along, next)? - a), off, n);
            }
        }
        Ok(best)
    }

    pub fn point(&self, segment: isize, along: f64) -> Result<Point, Error> {
        let route = &self.route;
        let next = segment.saturating_add(1);
        if next >= line_len(route) {
            return route.end();
        }
        let (a, b) = (item(&route.line, segment)?, item(&route.line, next)?);
        let a_at = item(&route.along, segment)?;
        let t = unit_interval((along - a_at) / nonzero(item(&route.along, next)? - a_at));
        Ok((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t))
    }

    pub fn bearing(&self, segment: isize) -> Result<f64, Error> {
        let next = segment.saturating_add(1);
        if next >= line_len(&self.route) {
            return Ok(0.);
        }
        let (a, b) = (item(&self.route.line, segment)?, item(&self.route.line, next)?);
        Ok(((b.1 - a.1) * a.0.to_radians().cos()).atan2(b.0 - a.0).to_degrees().rem_euclid(360.))
    }
}

fn unit_interval(t: f64) -> f64 {
    if t.is_nan() { 1. } else { t.clamp(0., 1.) }
}

fn line_len(route: &Route) -> isize {
    isize::try_from(route.line.len()).unwrap_or(isize::MAX)
}
fn item<T: Copy>(items: &[T], i: isize) -> Result<T, Error> {
    if i < 0 { items.iter().rev().nth(i.unsigned_abs().saturating_sub(1)) } else { usize::try_from(i).ok().and_then(|i| items.get(i)) }
        .copied()
        .ok_or(Error::Index)
}

#[derive(Deserialize, Serialize)]
pub struct Place {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub lat: f64,
    pub lon: f64,
}

#[derive(Deserialize, Serialize)]
pub struct Trip {
    pub device: String,
    pub goal: Place,
    pub walk: bool,
    pub guide: Guide,
    #[serde(default)]
    pub said: i64,
    #[serde(default)]
    pub rerouting: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub had_car: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streak: Option<i64>,
    pub here: Option<Point>,
    pub choice: Option<bool>,
}
impl Trip {
    /// What the mind knows of the way, so that "얼마나 남았어?" is answered at once.
    pub fn about(&self) -> Result<String, Error> {
        let Guide { route, along, .. } = &self.guide;
        let left = (route.length - along).max(0.);
        let name = self.goal.name.as_deref().ok_or(Error::Key)?;
        let mode = if self.walk { "on foot" } else { "by car" };
        let mut words = format!(
            "to {name} {mode}, {} and about {} left (traffic not counted)",
            spoken_distance(left)?,
            spoken_duration(route.remaining_seconds(left))?
        );
        if let Some(step) = route.steps.iter().find(|s| s.at > *along).filter(|s| s.icon != "arrive") {
            words.push_str(&format!(". Next: {} in {}", step.label, spoken_distance(step.at - along)?));
        }
        Ok(words)
    }

    pub fn other_way(&mut self, speed: Option<f64>, car: bool) -> bool {
        let had_car = self.had_car.unwrap_or_default() | car;
        let top = self.top.unwrap_or_default().max(speed.unwrap_or_default());
        self.had_car = Some(had_car);
        self.top = Some(top);
        if !self.auto.unwrap_or_default() {
            return false;
        }
        let (counts, enough) = if self.walk {
            (speed.is_some_and(|s| s >= DRIVES_MS + 1.), 4)
        } else if car {
            self.streak = Some(0);
            return false;
        } else if had_car {
            (speed.is_some_and(|s| s <= 2.2 + 0.3), 10)
        } else {
            (speed.is_some_and(|s| (0.6..=1.8).contains(&s)), 30)
        };
        let streak = if counts { self.streak.unwrap_or_default().saturating_add(1) } else { 0 };
        self.streak = Some(streak);
        if self.walk {
            car || streak >= enough
        } else if had_car {
            streak >= enough
        } else {
            top < DRIVES_MS && self.guide.route.length - self.guide.along <= 3000. && streak >= enough
        }
    }
}

#[derive(Deserialize)]
pub struct Phone {
    pub device: String,
    #[serde(default)]
    pub in_car: bool,
}

/// Whether he goes by car, as far as can be told before a way is found: the phone is in one, it was fast a moment ago
/// (`speed`: when, and how fast), or the place is not near.
pub fn drives(in_car: bool, speed: Option<(f64, f64)>, here: Point, goal: Point, now: f64) -> bool {
    let fast = speed.is_some_and(|(when, speed)| now - when < 30. && speed >= DRIVES_MS);
    in_car || fast || between(here, goal) > 1200.
}

#[derive(Deserialize)]
pub struct Navigator {
    pub trips: BTreeMap<String, Trip>,
    #[serde(rename = "_speeds")]
    speeds: BTreeMap<String, (f64, f64)>,
    #[serde(rename = "_cars")]
    cars: BTreeSet<String>,
}
impl Navigator {
    pub fn in_car(&self, phone: &Phone) -> bool {
        phone.in_car || self.cars.contains(&phone.device)
    }
    pub fn drives(&self, phone: &Phone, here: Point, goal: Point, now: f64) -> bool {
        drives(self.in_car(phone), self.speeds.get(&phone.device).copied(), here, goal, now)
    }
    pub fn about(&self, device: &str) -> Result<String, Error> {
        self.trips.get(device).map_or_else(|| Ok(String::new()), Trip::about)
    }
    pub fn stop<T>(&mut self, pending: &mut BTreeMap<String, T>, device: &str) -> Stop {
        let looked_for = pending.remove(device).is_some();
        if let Some(mut trip) = self.trips.remove(device) {
            trip.said = trip.said.saturating_add(1);
            Stop::Trip(Box::new(trip))
        } else if looked_for {
            Stop::Pending
        } else {
            Stop::None
        }
    }
    pub fn phone_arrived(&self, phone: &Phone, navigation: bool, navigating: bool) -> Arrival {
        Arrival {
            can_follow: navigation,
            follow: if self.trips.contains_key(&phone.device) {
                Some(true)
            } else if navigating {
                Some(false)
            } else {
                None
            },
        }
    }
}

pub enum Stop {
    None,
    Pending,
    Trip(Box<Trip>),
}
pub struct Arrival {
    pub can_follow: bool,
    pub follow: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::{Guide, Route, Scalar};
    use serde_json::json;

    #[test]
    fn rough_fixes_keep_the_phones_numbers_and_last_moving_heading() {
        let route = Route::new(vec![(37., 127.), (37.1, 127.)], 90., Vec::new());
        let mut guide = Guide::new(route, false);
        let point = (Scalar::Integer(37), Scalar::Float(127.0));
        for (speed, heading, pace, direction) in [
            (Some(Scalar::Integer(12)), Some(Scalar::Integer(90)), json!(12), json!(90)),
            (Some(Scalar::Integer(0)), Some(Scalar::Float(30.)), json!(0.0), json!(90)),
            (Some(Scalar::Float(12.0)), Some(Scalar::Float(90.17)), json!(12.0), json!(90.2)),
            (None, None, json!(0.0), json!(90.2)),
        ] {
            let fix = guide.update(point, Some(140.), speed, heading).expect("rough fix");
            let at = json!(fix.at);
            assert_eq!(json!([at.get("lat"), at.get("lon"), at.get("speed"), at.get("heading")]), json!([37, 127.0, pace, direction]));
        }
    }
}
