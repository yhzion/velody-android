//! S16, places, weather, prices and sums (`lookup.py`). The requests; what only reckons is in `velody_logic::lookup`.

use super::house::{Fail, Homes, House, Later, each, fail, get, nth, object, real, rounded, soft, some, words};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use tokio::sync::oneshot;
use velody_logic::lookup::{self, Coordinates, Dimensions, Object, Quantity, Rates};
use velody_logic::py::date::Date;
use velody_logic::py::re::{Flags, Re, ReError};
use velody_logic::py::{num, text, value};
use velody_logic::sys;
use velody_serve::{Cancel, Stop};

macro_rules! re {
    ($pattern:expr) => {{
        static PATTERN: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new($pattern, Flags::default()));
        PATTERN.as_ref().map_err(|why| Fail::from(why.clone()))?
    }};
}

const KAKAO: &[(&str, &str)] = &[("Referer", "https://map.kakao.com/")];
/// Wikimedia and Photon want to know who calls.
const WHO: &[(&str, &str)] = &[("User-Agent", "velody/1.1 (https://github.com/yhzion/velody-android; personal voice assistant)")];
const KMA: &str = "https://www.weather.go.kr/w/";
/// What people say, and what it is listed as.
const CALLED: [(&str, &str); 9] = [
    ("네이버", "NAVER"),
    ("리플", "엑스알피"),
    ("나스닥", "나스닥 종합"),
    ("금", "국제 금"),
    ("구글", "알파벳"),
    ("현대자동차", "현대차"),
    ("달러", "USD"),
    ("엔", "JPY"),
    ("유로", "EUR"),
];

/// Where a sum that cannot be reckoned is looked up instead (`elsewhere`); its failure ends what Python's exception ends.
pub(crate) type Elsewhere = Box<dyn FnMut(String) -> Later<Result<(), Stop>>>;

/// `_json`
pub(crate) async fn json_of(url: String, headers: &[(&str, &str)], body: Option<&Value>) -> Result<Value, Fail> {
    sendable(&url)?;
    Ok(velody_out::web::json(url, headers, body).await?)
}

/// `_fetch`
pub(crate) async fn fetched(url: String, headers: &[(&str, &str)]) -> Result<Vec<u8>, Fail> {
    sendable(&url)?;
    Ok(velody_out::web::fetch(url, headers, None, 5.0, false).await?)
}

/// `http.client` fails on an address with other letters than plain ones before anything is asked.
fn sendable(url: &str) -> Result<(), Fail> {
    if lookup::sendable(url) { Ok(()) } else { Err(fail("UnicodeEncodeError")) }
}

/// A place as a key: Python's `1 == 1.0 == -(-1.0)`.
fn key(n: f64) -> u64 {
    (n + 0.0).to_bits()
}

/// The phone's last state, where it last said where it is.
async fn saved_location(house: &House) -> Result<Option<Object>, Fail> {
    let path = house.at.state.clone();
    let read = sys::blocking(move || std::fs::read_to_string(path)).await.map_err(|_why| fail("RuntimeError"))??;
    let state: Value = serde_json::from_str(&read)?;
    match some(&state, "location")? {
        None => Ok(None),
        Some(Value::Object(location)) => Ok(Some(location.clone())),
        Some(_) => Err(fail("TypeError")),
    }
}

/// Where the phone is, or was when it last said so.
pub(crate) async fn whereabouts(house: &House, location: Option<&Value>, digits: i64) -> Result<(f64, f64), Fail> {
    let given = match location.filter(|location| value::truthy(location)) {
        None => None,
        Some(Value::Object(map)) => Some(map),
        Some(_) => return Err(fail("TypeError")),
    };
    let saved = if given.is_none() { saved_location(house).await? } else { None };
    Ok(lookup::whereabouts(given, digits, || Ok(saved))?)
}

/// The quarter in Korea, the city elsewhere, in Korean.
pub(crate) async fn place_name(house: &House, lat: &Value, lon: &Value) -> Result<Value, Fail> {
    let at = Coordinates { lat: real(lat)?, lon: real(lon)? };
    house
        .place_names
        .through((key(at.lat), key(at.lon)), async {
            let (x, y) = lookup::kakao_grid(at)?;
            if 0 < x && x < 1_500_000 && -300_000 < y && y < 1_700_000 {
                let (x, y) = (x.to_string(), y.to_string());
                let fields =
                    [("output", "JSON"), ("inputCoordSystem", "WCONGNAMUL"), ("outputCoordSystem", "WCONGNAMUL"), ("x", &x), ("y", &y)];
                let url = format!("https://map.kakao.com/etc/areaAddressInfo.json?{}", lookup::query(&fields));
                let found = json_of(url, KAKAO, None).await?;
                if let Some(region) = some(&found, "region")? {
                    return Ok(region.clone());
                }
            }
            let (lat, lon) = (value::str(lat), value::str(lon));
            let fields = [("latitude", lat.as_str()), ("longitude", &lon), ("localityLanguage", "ko")];
            let url = format!("https://api.bigdatacloud.net/data/reverse-geocode-client?{}", lookup::query(&fields));
            let found = json_of(url, &[], None).await?;
            let mut names: Vec<&str> = Vec::with_capacity(3);
            for part in [get(&found, "countryName")?, get(&found, "city")?, get(&found, "locality")?] {
                if value::truthy(part) {
                    let part = words(part)?;
                    if !names.contains(&part) {
                        names.push(part);
                    }
                }
            }
            Ok::<_, Fail>(Value::from(names.join(" ")))
        })
        .await
}

/// Towns of this name with people in them: smaller ones are often only namesakes.
async fn towns(called: &str, language: &str) -> Result<Vec<Value>, Fail> {
    let fields = [("name", called), ("count", "5"), ("language", language)];
    let url = format!("https://geocoding-api.open-meteo.com/v1/search?{}", lookup::query(&fields));
    let found = json_of(url, &[], None).await?;
    let mut towns = Vec::new();
    if let Some(results) = some(&found, "results")? {
        for town in each(results)? {
            let people = soft(&town, "population")?.map_or(Ok(0.0), real)?;
            if people > 20_000.0 {
                towns.push(town.into_owned());
            }
        }
    }
    Ok(towns)
}

async fn kakao(query: &str) -> Result<Value, Fail> {
    let url = format!("https://search.map.kakao.com/mapsearch/map.daum?{}", lookup::query(&[("q", query), ("msFlag", "A"), ("sort", "0")]));
    json_of(url, KAKAO, None).await
}

fn spot_at(name: &str, lat: Value, lon: Value) -> Arc<Object> {
    Arc::new(object([("name", Value::from(name)), ("lat", lat), ("lon", lon)]))
}

/// A named place with its coordinates; one abroad comes as "파리 (Paris, France)".
pub(crate) async fn find_place(house: &House, name: &str) -> Result<Arc<Object>, Fail> {
    house
        .places
        .through(name.to_owned(), async {
            if let Some(abroad) = re!(r"(.+?) \((.+)\)").fullmatch(name)? {
                let (called, rest) = (abroad.group(1).unwrap_or(""), abroad.group(2).unwrap_or(""));
                let (town, country) = rest.split_once(", ").unwrap_or((rest, ""));
                let known = towns(town, "en").await?;
                if let Some(first) = known.first() {
                    let mut best = None;
                    for town in &known {
                        if soft(town, "country")?.and_then(Value::as_str) == Some(country) {
                            best = Some(town);
                            break;
                        }
                    }
                    let best = best.unwrap_or(first);
                    return Ok(spot_at(called, get(best, "latitude")?.clone(), get(best, "longitude")?.clone()));
                }
                let url = format!("https://photon.komoot.io/api/?{}", lookup::query(&[("q", rest), ("limit", "1")]));
                let found = json_of(url, WHO, None).await?;
                let features = get(&found, "features")?;
                if value::truthy(features) {
                    let feature = nth(features, 0)?;
                    let at = each(get(get(&feature, "geometry")?, "coordinates")?)?;
                    let [lon, lat] = at.as_slice() else { return Err(fail("ValueError")) };
                    return Ok(spot_at(called, lat.as_ref().clone(), lon.as_ref().clone()));
                }
                return Err(Fail::Lookup);
            }
            // many a shop in Korea is called 도쿄
            let world = {
                let name = name.to_owned();
                house.aside(async move { towns(&name, "ko").await })
            };
            let found = kakao(name).await?;
            let address = get(&found, "address")?;
            let spots: Vec<Value> = if value::truthy(address) {
                address.as_array().ok_or_else(|| fail("TypeError"))?.clone()
            } else {
                let mut spots = Vec::new();
                for town in house.within(5.0, world).await? {
                    if get(&town, "country_code")?.as_str() != Some("KR") {
                        spots.push(json!({"lat": get(&town, "latitude")?, "lon": get(&town, "longitude")?}));
                    }
                }
                spots
            };
            let places = get(&found, "place")?.as_array().ok_or_else(|| fail("TypeError"))?;
            let Some(spot) = spots.first().or_else(|| places.first()) else { return Err(Fail::Lookup) };
            let coordinate = |key| {
                let written = get(spot, key)?;
                match written.as_str() {
                    Some(said) => Ok::<_, Fail>(num::float_of(said)?),
                    None => real(written),
                }
            };
            Ok::<_, Fail>(spot_at(name, Value::from(coordinate("lat")?), Value::from(coordinate("lon")?)))
        })
        .await
}

async fn spot(house: &House, name: &str, location: Option<&Value>) -> Result<Object, Fail> {
    if !name.is_empty() {
        return Ok(Object::clone(&*find_place(house, name).await?));
    }
    let (lat, lon) = whereabouts(house, location, 3).await?;
    let (lat, lon) = (Value::from(lat), Value::from(lon));
    Ok(object([("name", place_name(house, &lat, &lon).await?), ("lat", lat), ("lon", lon)]))
}

/// The point of a spot, to measure from.
fn point<'v>(of: impl Fn(&'v str) -> Result<&'v Value, Fail>) -> Result<Coordinates, Fail> {
    Ok(Coordinates { lat: real(of("lat")?)?, lon: real(of("lon")?)? })
}

fn field<'v>(map: &'v Object) -> impl Fn(&'v str) -> Result<&'v Value, Fail> {
    move |key| map.get(key).ok_or_else(|| fail("KeyError"))
}

/// The distance and the way between two places.
pub(crate) async fn route(house: &Rc<House>, start: String, end: String, location: Option<Value>) -> Result<Object, Fail> {
    let [a, b] = [start, end].map(|name| {
        let (shared, location) = (Rc::clone(house), location.clone());
        house.aside(async move { spot(&shared, &name, location.as_ref()).await })
    });
    let a = house.within(6.0, a).await?;
    let b = house.within(6.0, b).await?;
    let straight = lookup::km(point(field(&a))?, point(field(&b))?);
    let straight = num::round_to(straight, 1)?;
    let mut out = object([("from", Value::Object(a.clone())), ("to", Value::Object(b.clone())), ("straight_km", Value::from(straight))]);
    if straight < 700.0 {
        // no road leads there, or the router is away: the straight line stays true
        match road(&a, &b).await {
            Ok(way) => out.extend(way),
            Err(why) => sys::report(format_args!("lookup: no road: {why}")),
        }
    }
    Ok(out)
}

async fn road(a: &Object, b: &Object) -> Result<Object, Fail> {
    let written = |map, key| field(map)(key).map(value::str);
    let url = format!(
        "https://router.project-osrm.org/route/v1/driving/{},{};{},{}?overview=simplified&geometries=geojson",
        written(a, "lon")?,
        written(a, "lat")?,
        written(b, "lon")?,
        written(b, "lat")?
    );
    let found = json_of(url, &[], None).await?;
    let way = nth(get(&found, "routes")?, 0)?;
    let line = get(get(&way, "geometry")?, "coordinates")?;
    let distance = num::round_to(real(get(&way, "distance")?)? / 1000.0, 1)?;
    let minutes = num::int_value(num::round(real(get(&way, "duration")?)? / 60.0)?);
    let line = match line {
        Value::Array(line) => line.as_slice(),
        Value::String(said) if said.is_empty() => &[],
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => return Err(fail("TypeError")),
    };
    let step = line.len().checked_div(30).unwrap_or(0).saturating_add(1);
    let mut kept = Vec::new();
    for pair in line.iter().step_by(step).chain(line.last()) {
        let pair = each(pair)?;
        let [x, y] = pair.as_slice() else { return Err(fail("ValueError")) };
        kept.push(Value::Array(vec![rounded(x, 3)?, rounded(y, 3)?]));
    }
    Ok(object([
        ("road_km", Value::from(distance)),
        ("drive_minutes_without_traffic", minutes),
        ("road_line_lon_lat", Value::Array(kept)),
        ("source", Value::from("OpenStreetMap")),
    ]))
}

/// What to find around the phone, the nearest first.
pub(crate) async fn nearby(house: &House, what: &str, location: Option<&Value>) -> Result<Object, Fail> {
    let here = spot(house, "", location).await?;
    let name = value::str(field(&here)("name")?);
    let found = kakao(&format!("{name} {what}")).await?;
    let from = point(field(&here))?;
    let mut spots = Vec::new();
    for place in each(get(&found, "place")?)? {
        let name = get(&place, "name")?.clone();
        let optional = |key| Ok::<_, Fail>(soft(&place, key)?.cloned().unwrap_or(Value::Null));
        let kind = optional("last_cate_name")?;
        let address = match some(&place, "new_address")? {
            Some(address) => address.clone(),
            None => optional("address")?,
        };
        let metres = num::round(lookup::km(from, point(|key| get(&place, key))?) * 1000.0)?;
        let entry = object([
            ("name", name),
            ("kind", kind),
            ("address", address),
            ("metres", num::int_value(metres)),
            ("rating", optional("rating_average")?),
            ("ratings", optional("rating_count")?),
            ("lat", get(&place, "lat")?.clone()),
            ("lon", get(&place, "lon")?.clone()),
        ]);
        spots.push((metres, Value::Object(entry)));
    }
    if spots.is_empty() {
        return Err(Fail::Lookup);
    }
    spots.sort_by_key(|(metres, _)| *metres);
    let found: Vec<Value> = spots.into_iter().take(8).map(|(_, spot)| spot).collect();
    Ok(object([("around", Value::Object(here)), ("found", Value::Array(found)), ("source", Value::from("카카오맵"))]))
}

/// The true map around a place, by default around the phone, which is marked in its middle.
pub(crate) async fn chart(house: &Rc<House>, place: &str, location: Option<Value>) -> Result<Object, Fail> {
    let (name, lat, lon, zoom) = if place.is_empty() {
        let named = {
            let (shared, location) = (Rc::clone(house), location.clone());
            house.aside(async move {
                let (lat, lon) = whereabouts(&shared, location.as_ref(), 3).await?;
                place_name(&shared, &Value::from(lat), &Value::from(lon)).await
            })
        };
        let name = besides(house, Some(named), Value::from("")).await;
        let (lat, lon) = whereabouts(house, location.as_ref(), 4).await?; // to ten steps; the streets around
        (name, Value::from(lat), Value::from(lon), 16)
    } else {
        let spot = find_place(house, place).await?;
        let of = field(&spot);
        (of("name")?.clone(), rounded(of("lat")?, 4)?, rounded(of("lon")?, 4)?, 14)
    };
    let about = lookup::full(object([("of", name.clone()), ("source", Value::from(house.at.map_credit))]));
    match house.others.paint(lat, lon, zoom).await {
        Ok(key) => {
            let mut picture = object([("key", Value::from(key)), ("kind", Value::from("map"))]);
            picture.extend(about.clone());
            Ok(object([("map", Value::Object(about)), ("materials", Value::Array(vec![Value::Object(picture)]))]))
        }
        Err(why) => {
            // the voice has to know that there is no map on the screen
            sys::report(format_args!("lookup: no map: {why}"));
            let of = if value::truthy(&name) { name } else { Value::from(if place.is_empty() { "지금 있는 곳" } else { place }) };
            Ok(object([("map", json!({"of": of})), ("not_found", json!(["지도"]))]))
        }
    }
}

/// `_number`: a whole one stays whole.
fn number(written: &Value) -> Result<Value, Fail> {
    number_of(&value::str(written))
}

fn number_of(written: &str) -> Result<Value, Fail> {
    let n = num::float_of(&written.replace(',', ""))?;
    Ok(if n.is_finite() && n.fract() == 0.0 { num::int_value(num::round(n)?) } else { Value::from(n) })
}

/// A number among other letters, as the weather service writes them; nothing where there is none.
fn measured(written: &Value) -> Result<Value, Fail> {
    if !value::truthy(written) {
        return Ok(Value::Null);
    }
    let said = words(written)?;
    if re!(r"\d").search(said)?.is_none() {
        return Ok(Value::Null);
    }
    number_of(&re!(r"[^\d.-]").sub("", said)?)
}

/// What the first match of a pattern holds, group by group.
fn read<const N: usize>(pattern: &Re, text: &str) -> Result<[Value; N], Fail> {
    let found = pattern.search(text)?;
    Ok(std::array::from_fn(|at| found.as_ref().and_then(|found| found.group(at.saturating_add(1))).map_or(Value::Null, Value::from)))
}

fn full_value<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(lookup::full(object(entries)))
}

/// The sky there now: what the observation page names, and where it names nothing (nothing falls or veils) how the first forecast
/// hour has it. That hour lies an hour or two ahead.
fn sky_now(shown: &str, hours: &[Value]) -> Result<Value, Fail> {
    let [seen] = read(re!(r"날씨:([^:]*?)기온:"), shown)?;
    match seen.as_str().map(str::trim).filter(|seen| !seen.is_empty()) {
        Some(seen) => Ok(Value::from(seen)),
        None => Ok(get(hours.first().ok_or_else(|| fail("IndexError"))?, "sky")?.clone()),
    }
}

/// The nearest of the spots the weather service knows for a quarter, and its code.
fn nearest_code(here: Coordinates, spots: &Value) -> Result<Option<Value>, Fail> {
    let mut nearest: Option<(f64, Value)> = None;
    for spot in each(spots)? {
        let at = Coordinates { lat: real(get(&spot, "latitude")?)?, lon: real(get(&spot, "longitude")?)? };
        let (far, code) = (lookup::km(here, at), get(&spot, "dongCode")?);
        let nearer = match &nearest {
            None => true,
            Some((best, kept)) if far == *best => match (code, kept) {
                (Value::String(code), Value::String(kept)) => code < kept,
                _ => real(code)? < real(kept)?,
            },
            Some((best, _)) => far < *best,
        };
        if nearer {
            nearest = Some((far, code.clone()));
        }
    }
    Ok(nearest.filter(|(far, _)| *far <= 6.0).map(|(_, code)| code))
}

/// What the Korean weather service measures and forecasts for the quarter around a point; none outside its reach.
async fn korean_sky(house: &House, lat: f64, lon: f64) -> Result<Option<Object>, Fail> {
    let name = place_name(house, &Value::from(lat), &Value::from(lon)).await?;
    let name = value::str(&name);
    let fields = [("query", name.as_str()), ("start", "1"), ("src", "A2")];
    let spots = json_of(format!("{KMA}renew2021/rest/main/place-search.do?{}", lookup::query(&fields)), &[], None).await?;
    let Some(code) = nearest_code(Coordinates { lat, lon }, &spots)? else { return Ok(None) };
    let code = value::str(&code);
    let query = lookup::query(&[("code", &code), ("unit", "m/s"), ("hr1", "Y")]);
    let ahead = {
        let url = format!("{KMA}wnuri-fct2021/main/digital-forecast.do?{query}");
        house.aside(async move { fetched(url, &[]).await })
    };
    let current = fetched(format!("{KMA}wnuri-fct2021/main/current-weather.do?{query}"), &[]).await?;
    let current = String::from_utf8(current).map_err(|_why| fail("UnicodeDecodeError"))?;
    let shown = re!(r"<[^>]+>").sub(" ", &current)?.replace("&nbsp;", " ");
    let shown = re!(r"\s+").sub(" ", &shown)?;
    let source = String::from_utf8(house.within(5.0, ahead).await?).map_err(|_why| fail("UnicodeDecodeError"))?;
    let (_, rest) = source.split_once("rawDailyItems = ").ok_or_else(|| fail("ValueError"))?;
    if rest.starts_with(|c: char| c.is_whitespace()) {
        return Err(fail("JSONDecodeError")); // `raw_decode` passes over nothing
    }
    let week = serde_json::Deserializer::from_str(rest).into_iter::<Value>().next().ok_or_else(|| fail("JSONDecodeError"))??;
    let mut hours = Vec::new();
    for day in each(&week)? {
        for hour in each(get(&day, "items")?)? {
            if get(&hour, "temp")?.is_null() {
                continue; // the days after the third are given by halves, not by hours
            }
            let time = words(get(&hour, "time")?)?;
            let at = num::int_of(time.strip_suffix('시').unwrap_or(time))?;
            // their day ends with the midnight after it
            let date = Date::fromisoformat(words(get(&day, "date")?)?)?.add_days(i64::from(at == 0))?;
            let temp = measured(get(&hour, "temp")?)?;
            let feels = measured(get(&hour, "chillTemp")?)?;
            let sky = get(&hour, "weatherText")?.clone();
            let rain_prob = measured(get(&hour, "pop")?)?;
            hours.push(full_value([
                ("time", Value::from(format!("{}T{at:02}:00", date.isoformat()))),
                ("temp", temp),
                ("feels", feels),
                ("sky", sky),
                ("rain_prob", rain_prob),
                ("rain_mm", get(&hour, "pcp")?.clone()),
                ("snow_cm", get(&hour, "sno")?.clone()),
                ("wind", get(&hour, "wsValue")?.clone()),
            ]));
        }
    }
    let [fine, fine_grade] = read(re!(r"\(PM2\.5\) ([\d.]+) \S+ (\S+)"), &shown)?;
    let [coarse, coarse_grade] = read(re!(r"\(PM10\) ([\d.]+) \S+ (\S+)"), &shown)?;
    let [wind_from, wind] = read(re!(r"바람 (\S+) ([\d.]+) m/s"), &shown)?;
    let [warning] = read(re!(r"대기질정보|(\S*(?:주의보|경보)[^.]{0,80})"), &shown)?;
    let one = |pattern: &Re| Ok::<_, Fail>(read::<1>(pattern, &shown)?.into_iter().next().unwrap_or_default());
    let at = one(re!(r"(\d+:\d+) 현재"))?;
    let temp = measured(&one(re!(r"기온: (-?[\d.]+)"))?)?;
    let feels = measured(&one(re!(r"체감\((-?[\d.]+)"))?)?;
    let sky = sky_now(&shown, &hours)?;
    let now = full_value([
        ("at", at),
        ("temp", temp),
        ("feels", feels),
        ("sky", sky),
        ("humidity", measured(&one(re!(r"습도 ([\d.]+)"))?)?),
        ("wind", measured(&wind)?),
        ("wind_from", wind_from),
        ("rain_mm_last_hour", measured(&one(re!(r"1시간강수량 ([\d.]+)"))?)?),
        ("than_yesterday", one(re!(r"어제보다 (\S+ \S+)"))?),
        ("warning", warning),
    ]);
    let sun = full_value([("rise", one(re!(r"일출 (\d+:\d+)"))?), ("set", one(re!(r"일몰 (\d+:\d+)"))?)]);
    let air = full_value([
        ("pm2_5", full_value([("value", measured(&fine)?), ("grade", fine_grade)])),
        ("pm10", full_value([("value", measured(&coarse)?), ("grade", coarse_grade)])),
    ]);
    let mut days = Vec::new();
    for day in each(&week)? {
        let half = |sky, rain| {
            let sky = get(&day, sky)?.clone();
            Ok::<_, Fail>(full_value([("sky", sky), ("rain_prob", measured(get(&day, rain)?)?)]))
        };
        days.push(full_value([
            ("date", get(&day, "date")?.clone()),
            ("min", measured(get(&day, "tmnText")?)?),
            ("max", measured(get(&day, "tmxText")?)?),
            ("morning", half("weatherAmKo", "popAmText")?),
            ("afternoon", half("weatherPmKo", "popPmText")?),
        ]));
    }
    Ok(Some(object([
        ("now", now),
        ("sun", sun),
        ("air", air),
        ("hours", Value::Array(hours)),
        ("days", Value::Array(days)),
        ("source", Value::from("기상청, 에어코리아")),
    ])))
}

/// The word for a WMO code of the sky.
fn sky_of(code: &Value) -> Result<Value, Fail> {
    if code.is_array() || code.is_object() {
        return Err(fail("TypeError"));
    }
    let Some(code) = value::number(code).filter(|n| n.fract() == 0.0).and_then(|n| num::round(n).ok()) else { return Ok(Value::Null) };
    Ok(match code {
        0 => "맑음",
        1 => "대체로 맑음",
        2 => "구름 조금",
        3 => "흐림",
        45 | 48 => "안개",
        51 | 53 | 55 => "이슬비",
        56 | 57 => "어는 이슬비",
        61 => "약한 비",
        63 => "비",
        65 => "강한 비",
        66 | 67 => "어는 비",
        71 => "약한 눈",
        73 => "눈",
        75 => "강한 눈",
        77 => "싸락눈",
        80 | 81 => "소나기",
        82 => "강한 소나기",
        85 => "소낙눈",
        86 => "강한 소낙눈",
        95 => "뇌우",
        96 | 99 => "우박과 뇌우",
        _ => return Ok(Value::Null),
    }
    .into())
}

/// `value[from:]` of a text.
fn tail(value: &Value, from: i64) -> Result<Value, Fail> {
    Ok(Value::from(text::slice_chars(words(value)?, Some(from), None)))
}

/// `value or None`
fn or_none(value: &Value) -> Value {
    if value::truthy(value) { value.clone() } else { Value::Null }
}

async fn world_sky(lat: f64, lon: f64) -> Result<Object, Fail> {
    let (lat, lon) = (num::float_str(lat), num::float_str(lon));
    let fields = [
        ("latitude", lat.as_str()),
        ("longitude", &lon),
        ("timezone", "auto"),
        ("forecast_days", "8"),
        ("wind_speed_unit", "ms"),
        ("current", "temperature_2m,apparent_temperature,relative_humidity_2m,precipitation,weather_code,wind_speed_10m"),
        ("hourly", "temperature_2m,apparent_temperature,precipitation_probability,precipitation,snowfall,weather_code,wind_speed_10m"),
        ("daily", "sunrise,sunset,temperature_2m_max,temperature_2m_min,precipitation_probability_max,precipitation_sum,weather_code"),
    ];
    let w = json_of(format!("https://api.open-meteo.com/v1/forecast?{}", lookup::query(&fields)), &[], None).await?;
    let (current, hourly, daily) = (get(&w, "current")?, get(&w, "hourly")?, get(&w, "daily")?);
    let now = |key| get(current, key).cloned();
    let at = tail(get(current, "time")?, 11)?;
    let temp = now("temperature_2m")?;
    let feels = now("apparent_temperature")?;
    let sky = sky_of(get(current, "weather_code")?)?;
    let now = full_value([
        ("at", at),
        ("temp", temp),
        ("feels", feels),
        ("sky", sky),
        ("humidity", now("relative_humidity_2m")?),
        ("wind", now("wind_speed_10m")?),
        ("rain_mm_last_hour", or_none(get(current, "precipitation")?)),
    ]);
    let day_part = |key| tail(&*nth(get(daily, key)?, 0)?, 11);
    let sun = Value::Object(object([("rise", day_part("sunrise")?), ("set", day_part("sunset")?)]));
    let since = text::slice_chars(words(get(current, "time")?)?, None, Some(13));
    let mut hours = Vec::new();
    for (i, time) in each(get(hourly, "time")?)?.into_iter().enumerate() {
        if words(&time)? < since.as_str() {
            continue;
        }
        let entry = |key| Ok::<_, Fail>(nth(get(hourly, key)?, i)?.into_owned());
        let temp = entry("temperature_2m")?;
        let feels = entry("apparent_temperature")?;
        let sky = sky_of(&entry("weather_code")?)?;
        hours.push(full_value([
            ("time", time.into_owned()),
            ("temp", temp),
            ("feels", feels),
            ("sky", sky),
            ("rain_prob", entry("precipitation_probability")?),
            ("rain_mm", or_none(&entry("precipitation")?)),
            ("snow_cm", or_none(&entry("snowfall")?)),
            ("wind", entry("wind_speed_10m")?),
        ]));
    }
    let mut days = Vec::new();
    for (i, date) in each(get(daily, "time")?)?.into_iter().enumerate() {
        let entry = |key| Ok::<_, Fail>(nth(get(daily, key)?, i)?.into_owned());
        let min = entry("temperature_2m_min")?;
        let max = entry("temperature_2m_max")?;
        let sky = sky_of(&entry("weather_code")?)?;
        days.push(full_value([
            ("date", date.into_owned()),
            ("min", min),
            ("max", max),
            ("sky", sky),
            ("rain_prob", entry("precipitation_probability_max")?),
            ("rain_mm", or_none(&entry("precipitation_sum")?)),
        ]));
    }
    let clock = format!("현지 시각 ({})", value::str(get(&w, "timezone")?));
    Ok(object([
        ("now", now),
        ("sun", sun),
        ("hours", Value::Array(hours)),
        ("days", Value::Array(days)),
        ("clock", Value::from(clock)),
        ("source", Value::from("Open-Meteo")),
    ]))
}

pub(crate) async fn sky(house: &House, lat: &Value, lon: &Value) -> Result<Arc<Object>, Fail> {
    let (lat, lon) = (real(lat)?, real(lon)?);
    house
        .skies
        .through((key(lat), key(lon)), async {
            if 33.0 < lat && lat < 38.7 && 124.5 < lon && lon < 132.0 {
                match Box::pin(korean_sky(house, lat, lon)).await {
                    Ok(Some(found)) => return Ok(Arc::new(found)),
                    Ok(None) => {}
                    // the world's model knows Korea as well, only less closely
                    Err(why) => sys::report(format_args!("lookup: weather service: {why}")),
                }
            }
            Box::pin(world_sky(lat, lon)).await.map(Arc::new)
        })
        .await
}

/// `value[0:16]`-like slices of an hour's time.
fn part_of(hour: &Value, from: i64, to: Option<i64>) -> Result<String, Fail> {
    Ok(text::slice_chars(words(get(hour, "time")?)?, Some(from), to))
}

/// The sky over a place, by default over the phone: now, the next hours, the days ahead, and the hours of `day` if one is meant.
pub(crate) async fn weather(house: &House, location: Option<&Value>, place: &str, day: &str) -> Result<Object, Fail> {
    let (name, w) = if place.is_empty() {
        let (lat, lon) = whereabouts(house, location, 3).await?;
        let (lat, lon) = (Value::from(lat), Value::from(lon));
        let name = place_name(house, &lat, &lon).await?;
        (name, sky(house, &lat, &lon).await?)
    } else {
        let spot = find_place(house, place).await?;
        let of = field(&spot);
        (of("name")?.clone(), sky(house, &rounded(of("lat")?, 3)?, &rounded(of("lon")?, 3)?).await?)
    };
    let days = field(&w)("days")?;
    let today = get(&*nth(days, 0)?, "date")?.clone();
    let mut out = object([("place", name)]);
    for (key, part) in w.iter().filter(|(key, _)| *key != "hours") {
        out.insert(key.clone(), part.clone());
    }
    let mut named = Vec::new();
    for day in each(days)? {
        let weekday = Date::fromisoformat(words(get(&day, "date")?)?)?.weekday();
        let weekday = usize::try_from(weekday).ok().and_then(|at| "월화수목금토일".chars().nth(at)).ok_or_else(|| fail("IndexError"))?;
        let mut day = day.into_owned();
        day.as_object_mut().ok_or_else(|| fail("TypeError"))?.insert("weekday".to_owned(), Value::from(weekday.to_string()));
        named.push(day);
    }
    let hours = field(&w)("hours")?.as_array().ok_or_else(|| fail("TypeError"))?;
    let mut next = Vec::new();
    for hour in hours.iter().take(18) {
        let time = words(get(hour, "time")?)?;
        let short = if today.as_str() == Some(text::slice_chars(time, None, Some(10)).as_str()) {
            part_of(hour, 11, None)?
        } else {
            part_of(hour, 5, None)?.replace('T', " ")
        };
        let mut hour = hour.clone();
        hour.as_object_mut().ok_or_else(|| fail("TypeError"))?.insert("time".to_owned(), Value::from(short));
        next.push(hour);
    }
    out.insert("days".to_owned(), Value::Array(named));
    out.insert("next_hours".to_owned(), Value::Array(next));
    out.insert("units".to_owned(), Value::from("℃, m/s, mm, cm, %, μg/m³"));
    if !day.is_empty() && today.as_str() != Some(day) {
        let mut asked = Value::Null;
        for named in field(&out)("days")?.as_array().into_iter().flatten() {
            if get(named, "date")?.as_str() != Some(day) {
                continue;
            }
            let mut of_day = Vec::new();
            for hour in hours {
                if part_of(hour, 0, Some(10))? == day && part_of(hour, 11, Some(13))?.as_str() >= "06" {
                    let short = part_of(hour, 11, None)?;
                    let mut hour = hour.clone();
                    hour.as_object_mut().ok_or_else(|| fail("TypeError"))?.insert("time".to_owned(), Value::from(short));
                    of_day.push(hour);
                }
            }
            let mut whole = named.as_object().ok_or_else(|| fail("TypeError"))?.clone();
            whole.insert("hours".to_owned(), Value::Array(of_day));
            asked = Value::Object(lookup::full(whole));
            break;
        }
        let none = !value::truthy(&asked);
        out.insert("asked_day".to_owned(), asked);
        if none {
            return Err(Fail::Lookup);
        }
    }
    Ok(out)
}

fn lowered_without_spaces(said: &str) -> Result<String, Fail> {
    Ok(text::lower(&re!(r"\s").sub("", said)?))
}

/// The one thing on the market that has this name; never merely something that begins like it.
async fn listed(name: &str) -> Result<Value, Fail> {
    let name = CALLED.iter().find(|(said, _)| *said == name).map_or(name, |(_, listed)| listed);
    let url = format!("https://ac.stock.naver.com/ac?{}", lookup::query(&[("q", name), ("target", "stock,index,marketindicator,coin")]));
    let found = json_of(url, &[], None).await?;
    let plain = lowered_without_spaces(name)?;
    let mut names = Vec::new();
    for item in each(get(&found, "items")?)? {
        let called = lowered_without_spaces(words(get(&item, "name")?)?)?;
        names.push((called, item.into_owned()));
    }
    let word = Re::new(&format!(r"(?<!\w){}(?!\w)", regex::escape(name)), Flags::IGNORECASE)?;
    let code = |item: &Value| get(item, "code").cloned();
    for fit in 0..5 {
        for (called, item) in &names {
            let fits = match fit {
                0 => code(item)?.as_str() == Some(name) && get(item, "typeCode")?.as_str() == Some("exchange"),
                1 => *called == plain,
                2 => text::lower(words(&code(item)?)?) == plain,
                3 => word.search(words(get(item, "name")?)?)?.is_some(),
                _ => plain.chars().count() > 2 && called.ends_with(&plain),
            };
            if fits {
                return Ok(item.clone());
            }
        }
    }
    Err(Fail::Lookup)
}

/// What only adds to an answer: when its source is slow or away, the answer goes without it.
async fn besides<T>(house: &House, job: Option<oneshot::Receiver<Result<T, Fail>>>, nothing: T) -> T {
    let Some(job) = job else { return nothing };
    match house.within(0.7, job).await {
        Ok(found) => found,
        Err(why) => {
            sys::report(format_args!("lookup: left out: {why}"));
            nothing
        }
    }
}

fn job_of(house: &House, url: String) -> oneshot::Receiver<Result<Value, Fail>> {
    house.aside(async move { json_of(url, &[], None).await })
}

/// `[[time(entry)[:10], _number(entry[close])] for entry in reversed(entries)]`, newest last.
fn course(entries: &Value, time: &str, close: &str) -> Result<Vec<(String, Value)>, Fail> {
    each(entries)?
        .iter()
        .rev()
        .map(|entry| {
            let day = text::slice_chars(words(get(entry, time)?)?, None, Some(10));
            Ok((day, number(get(entry, close)?)?))
        })
        .collect()
}

/// A listed value of this moment, its change, and how it got there.
async fn quote(house: &House, name: &str, months: i64) -> Result<Arc<Object>, Fail> {
    house
        .quotes
        .through((name.to_owned(), months), async {
            let of = listed(name).await?;
            let until = house.clock.wall();
            let back = u32::try_from(months.saturating_mul(31)).map_err(|_why| fail("OverflowError"))?;
            let since = house.at_wall(until - f64::from(back) * 86_400.0)?;
            let until = house.at_wall(until)?;
            let (kind, code, type_code) = (get(&of, "category")?, get(&of, "reutersCode")?, get(&of, "typeCode")?);
            let home = matches!(type_code.as_str(), Some("KOSPI" | "KOSDAQ" | "KONEX" | "INDEX"));
            let mut out = object([("name", get(&of, "name")?.clone())]);
            if type_code.as_str() == Some("exchange") {
                out.insert("currency".to_owned(), get(&of, "code")?.clone());
            }
            let history = if kind.as_str() == Some("coin") {
                coin(house, &value::str(get(&of, "code")?), months, &mut out).await?
            } else if kind.as_str() == Some("marketindicator") {
                indicator(house, &value::str(type_code), &value::str(code), &mut out).await?
            } else {
                let is_index = kind.as_str() == Some("index");
                let span = lookup::query(&[
                    ("startDateTime", &format!("{}0000", since.strftime("%Y%m%d")?)),
                    ("endDateTime", &format!("{}2359", until.strftime("%Y%m%d")?)),
                ]);
                stock(house, &value::str(code), is_index, kind.as_str() == Some("stock"), home, &span, &mut out).await?
            };
            let since = since.strftime("%Y-%m-%d")?;
            let history: Vec<Value> =
                history.into_iter().filter(|(day, _)| *day >= since).map(|(day, at)| Value::Array(vec![Value::from(day), at])).collect();
            if let Some(last) = history.last() {
                let step = history.len().checked_div(45).unwrap_or(0).saturating_add(1);
                let mut kept: Vec<Value> = history.iter().step_by(step).cloned().collect();
                if kept.last() != Some(last) {
                    kept.push(last.clone());
                }
                out.insert("history".to_owned(), Value::Array(kept));
            }
            Ok::<_, Fail>(Arc::new(out))
        })
        .await
}

fn put(out: &mut Object, key: &str, value: Value) {
    out.insert(key.to_owned(), value);
}

async fn coin(house: &House, code: &str, months: i64, out: &mut Object) -> Result<Vec<(String, Value)>, Fail> {
    let market = format!("KRW-{code}");
    let count = months.saturating_mul(31).min(200);
    let candles = job_of(house, format!("https://api.upbit.com/v1/candles/days?market={market}&count={count}"));
    let found = json_of(format!("https://api.upbit.com/v1/ticker?markets={market}"), &[], None).await?;
    let t = nth(&found, 0)?;
    let candles = besides(house, Some(candles), json!([])).await;
    let history = course(&candles, "candle_date_time_kst", "trade_price")?;
    put(out, "value", number(get(&t, "trade_price")?)?);
    put(out, "unit", Value::from("KRW"));
    put(out, "change", number(get(&t, "signed_change_price")?)?);
    let rate = get(&t, "signed_change_rate")?;
    // a whole number times a hundred stays whole
    let percent = match value::int(rate) {
        Some(whole) => num::int_value(whole.checked_mul(100).ok_or_else(|| fail("OverflowError"))?),
        None => Value::from(num::round_to(real(rate)? * 100.0, 2)?),
    };
    put(out, "change_percent", percent);
    put(out, "high_52w", number(get(&t, "highest_52_week_price")?)?);
    put(out, "low_52w", number(get(&t, "lowest_52_week_price")?)?);
    put(out, "source", Value::from("업비트"));
    let at = house.at_wall(real(get(&t, "trade_timestamp")?)? / 1000.0)?.strftime("%Y-%m-%d %H:%M")?;
    put(out, "at", Value::from(at));
    Ok(history)
}

async fn indicator(house: &House, category: &str, code: &str, out: &mut Object) -> Result<Vec<(String, Value)>, Fail> {
    let base = "https://m.stock.naver.com/front-api/marketIndex/";
    let which = lookup::query(&[("category", category), ("reutersCode", code)]);
    let prices = (category == "exchange").then(|| job_of(house, format!("{base}prices?{which}&page=1&pageSize=60")));
    let found = json_of(format!("{base}productDetail?{which}"), &[], None).await?;
    let t = get(&found, "result")?;
    let prices = besides(house, prices, json!({})).await;
    let history = match some(&prices, "result")? {
        Some(entries) => course(entries, "localTradedAt", "closePrice")?,
        None => Vec::new(),
    };
    put(out, "value", number(get(t, "closePrice")?)?);
    put(out, "unit", get(t, "unit")?.clone());
    put(out, "at", Value::from(lookup::kst(words(get(t, "localTradedAt")?)?)?));
    let market = match some(t, "stockExchangeType")? {
        Some(exchange) => some(exchange, "nameKor")?,
        None => None,
    };
    put(out, "source", market.cloned().unwrap_or_else(|| Value::from("네이버페이 증권")));
    let fluctuations = get(t, "fluctuations")?;
    if fluctuations.as_str() != Some("-") {
        put(out, "change", number(fluctuations)?);
        put(out, "change_percent", number(get(t, "fluctuationsRatio")?)?);
    }
    // yen and dong are quoted by the hundred
    if let Some(full) = some(t, "fullName")?
        && let Some(per) = re!(r" (\d+)$").search(words(full)?)?
    {
        put(out, "for_units", num::int_value(num::int_of(per.group(1).unwrap_or(""))?));
    }
    Ok(history)
}

/// `f"{value[from:to]}"` of a text or a list.
fn sliced(value: &Value, from: i64, to: Option<i64>) -> Result<String, Fail> {
    match value {
        Value::String(said) => Ok(text::slice_chars(said, Some(from), to)),
        Value::Array(items) => {
            let end = i128::from(to.unwrap_or(i64::MAX));
            Ok(value::repr(&Value::Array(value::slice(items, i128::from(from), end).to_vec())))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => Err(fail("TypeError")),
    }
}

async fn stock(
    house: &House,
    code: &str,
    is_index: bool,
    is_stock: bool,
    home: bool,
    span: &str,
    out: &mut Object,
) -> Result<Vec<(String, Value)>, Fail> {
    let item = if is_index { "index" } else { "item" };
    let country = if home { "domestic" } else { "foreign" };
    let chart = job_of(house, format!("https://api.stock.naver.com/chart/{country}/{item}/{code}/day?{span}"));
    let path = if is_index { "index" } else { "stock" };
    let more = (home && is_stock).then(|| job_of(house, format!("https://m.stock.naver.com/api/stock/{code}/integration")));
    let url = if home {
        format!("https://m.stock.naver.com/api/{path}/{code}/basic")
    } else {
        format!("https://api.stock.naver.com/{path}/{code}/basic")
    };
    let t = json_of(url, &[], None).await?;
    let chart = besides(house, Some(chart), json!([])).await;
    let mut history = Vec::new();
    for entry in each(&chart)? {
        let day = get(&entry, "localDate")?;
        let part = |from, to| sliced(day, from, to);
        let day = format!("{}-{}-{}", part(0, Some(4))?, part(4, Some(6))?, part(6, None)?);
        history.push((day, number(get(&entry, "closePrice")?)?));
    }
    put(out, "value", number(get(&t, "closePrice")?)?);
    put(out, "change", number(get(&t, "compareToPreviousClosePrice")?)?);
    let unit = if is_index {
        Value::from("포인트")
    } else if home {
        Value::from("KRW")
    } else {
        get(get(&t, "currencyType")?, "code")?.clone()
    };
    put(out, "unit", unit);
    put(out, "change_percent", number(get(&t, "fluctuationsRatio")?)?);
    put(out, "at", Value::from(lookup::kst(words(get(&t, "localTradedAt")?)?)?));
    put(out, "market", Value::from(if get(&t, "marketStatus")?.as_str() == Some("OPEN") { "열림" } else { "마감" }));
    put(out, "source", Value::from("네이버페이 증권"));
    let infos = if let Some(more) = more {
        let more = besides(house, Some(more), json!({})).await;
        some(&more, "totalInfos")?.cloned()
    } else {
        some(&t, "stockItemTotalInfos")?.cloned()
    };
    let mut details = Object::new();
    if let Some(infos) = infos {
        for info in each(&infos)? {
            let key = get(&info, "key")?;
            let Some(key) = key
                .as_str()
                .filter(|key| matches!(*key, "시가" | "고가" | "저가" | "시총" | "52주 최고" | "52주 최저" | "PER" | "배당수익률"))
            else {
                continue;
            };
            let value = get(&info, "value")?;
            if value.as_str() != Some("N/A") {
                details.insert(key.to_owned(), value.clone());
            }
        }
    }
    put(out, "details", Value::Object(details));
    Ok(history)
}

/// What a listed value counts: dollars, won, or the won that one unit of a currency costs.
fn rate(quote: &Value) -> Result<Dimensions, Fail> {
    let unit = words(get(quote, "unit")?)?;
    let currency = soft(quote, "currency")?.map(words).transpose()?;
    Ok(lookup::rate(unit, currency)?)
}

/// Each listed value among what is known, and what it counts; one that is by the hundred must not be used as it stands.
fn rates(held: &[Value]) -> Result<Rates, Fail> {
    let mut rates = Rates::new();
    for quote in held {
        let at = get(quote, "value")?;
        let counts = if soft(quote, "for_units")?.is_some() { BTreeSet::from([("a hundred".to_owned(), 1)]) } else { rate(quote)? };
        if at.is_array() || at.is_object() {
            return Err(fail("TypeError"));
        }
        if let Some(at) = value::number(at) {
            match rates.iter_mut().find(|(known, _)| *known == at) {
                Some((_, kept)) => *kept = counts,
                None => rates.push((at, counts)),
            }
        }
    }
    Ok(rates)
}

type Quoted = Result<Arc<Object>, Fail>;

/// Live values and what is calculated with them. `told` is all that was said and known, where the amounts must come from;
/// `held` are the listed values among it.
pub(crate) async fn money(
    house: &Rc<House>,
    wanted: &[Value],
    sums: &[Value],
    elsewhere: &mut Elsewhere,
    told: &str,
    held: &[Value],
) -> Result<Object, Fail> {
    let mut jobs = Vec::with_capacity(wanted.len());
    for want in wanted {
        let name = get(want, "name")?.clone();
        let months = get(want, "months")?.clone();
        let shared = Rc::clone(house);
        jobs.push(house.aside(async move {
            let months = months.as_i64().ok_or_else(|| fail("TypeError"))?;
            quote(&shared, words(&name)?, months).await
        }));
    }
    // what is not here by then is searched for, which takes its time as well
    let end = house.clock.mono() + 2.5;
    let mut quotes: Vec<Result<Quoted, oneshot::Receiver<Quoted>>> = Vec::with_capacity(jobs.len());
    for mut job in jobs {
        let quoted = match house.clock.timeout(end - house.clock.mono(), &mut job).await {
            Ok(done) => Ok(done.unwrap_or_else(|_dropped| Err(fail("RuntimeError")))),
            Err(_late) => Err(job),
        };
        quotes.push(quoted);
    }
    let mut out = Object::new();
    let mut found = Vec::new();
    let mut lost = Vec::new();
    let mut names = BTreeMap::new();
    let mut coins = BTreeMap::new();
    for (i, (want, job)) in wanted.iter().zip(quotes).enumerate() {
        let name = format!("m{}", i.saturating_add(1));
        let quoted = job.unwrap_or_else(|mut late| late.try_recv().unwrap_or_else(|_still| Err(fail("TimeoutError"))));
        let taken = quoted.and_then(|q| {
            let q = Value::Object(Object::clone(&q));
            let per = soft(&q, "for_units")?.map_or(Ok(1.0), real)?;
            if per == 0.0 {
                return Err(fail("ZeroDivisionError"));
            }
            names.insert(name.clone(), Quantity::Float(real(get(&q, "value")?)? / per));
            coins.insert(name.clone(), rate(&q)?);
            found.push(q);
            Ok(())
        });
        if let Err(why) = taken {
            sys::report(format_args!("lookup: a quote: {why}"));
            let instead = format!("{} 가격", value::str(get(want, "name")?));
            elsewhere(instead).await.map_err(stopped)?;
        }
    }
    if !found.is_empty() {
        out.insert("money".to_owned(), Value::Array(found));
    }
    let said = lookup::amounts(told)?;
    let rates = rates(held)?;
    let mut calculated = Vec::new();
    for sum in sums {
        let what = some(sum, "what")?.map(value::str).unwrap_or_default();
        let unit = some(sum, "unit")?.map(value::str).unwrap_or_default();
        let unit = text::strip(&unit);
        let done: Result<Option<String>, Fail> = async {
            let expr = words(get(sum, "expr")?)?;
            let now = house.now()?;
            if !lookup::grounded(expr, &said, now.date())? {
                sys::report(format_args!("lookup: a sum: its numbers were told by nobody"));
                elsewhere(what.clone()).await.map_err(stopped)?;
                return Ok(None);
            }
            if !lookup::adds_up(expr, unit, &coins, &said, &rates)? {
                return Err(fail("ValueError")); // its currencies or amounts do not add up
            }
            let year = lookup::year_named(&what, now.date())?.map(i64::from);
            Ok(Some(lookup::calculate(expr, &names, unit, year, now)?))
        }
        .await;
        match done {
            Ok(Some(value)) => calculated.push(json!({"what": what, "value": value})),
            Ok(None) => {}
            Err(why) => {
                sys::report(format_args!("lookup: a sum: {why}"));
                lost.push(Value::from(what));
            }
        }
    }
    if !calculated.is_empty() {
        out.insert("calculated".to_owned(), Value::Array(calculated));
    }
    out.insert("not_found".to_owned(), Value::Array(lost));
    Ok(out)
}

fn stopped(why: Stop) -> Fail {
    match why {
        Stop::Cancelled => fail("CancelledError"),
        Stop::Failed(why) => Fail::Other(why.to_string()),
    }
}

/// Live values and what is calculated with them (`money_and_sums`). Python calls it in one piece: nothing cancels it.
pub(crate) async fn money_and_sums<S: Homes>(
    stage: &Rc<S>,
    wanted: Vec<Value>,
    sums: Vec<Value>,
    mut elsewhere: Elsewhere,
    told: String,
    held: Vec<Value>,
    _cancel: &Cancel,
) -> Result<Object, Stop> {
    let house = stage.house()?;
    Ok(money(&house, &wanted, &sums, &mut elsewhere, &told, &held).await?)
}

/// The amounts that a text names.
pub(crate) fn amounts_in(text: &str) -> Vec<f64> {
    lookup::amounts_in(text).unwrap_or_else(|why| {
        sys::report(format_args!("lookup: amounts: {}", why.name()));
        Vec::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sky_now_is_the_observed_one() {
        // the observation page as its text is left: the word stands only where something falls or veils
        let ahead = [json!({"time": "2026-12-31T21:00", "sky": "흐림"})];
        for (shown, now) in [(" 날씨: 눈 기온: -1.3 ℃", "눈"), (" 날씨: 비 기온: 2.6 ℃", "비"), (" 날씨: 기온: -1.3 ℃", "흐림")]
        {
            assert_eq!(sky_now(shown, &ahead).expect("a sky"), Value::from(now), "not the observed sky");
        }
    }
}
