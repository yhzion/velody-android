//! What `weather.py` and `navigation.py` ask of the outside: Open-Meteo, and OpenStreetMap's names, searches and routes. What the
//! answers mean stands in `velody_logic::{weather, navigation}`.

use crate::net::{self, Headers, HttpReq, HttpValue, Method, OutError};
use serde_json::Value;
use std::{
    collections::HashMap,
    fmt,
    future::Future,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{sync::oneshot, task::JoinSet, time::timeout};
use velody_logic::navigation::{self, Destination, Route};
use velody_logic::py::num;
use velody_logic::weather::{self, Coordinate, Facts, Town, WeatherError};

const AGENT: &str = "velody/1.0";
/// The routers and searches of OpenStreetMap ask to know who calls and where to complain.
const CALLER: &str = "velody/1.0 (https://github.com/yhzion/velody-android; personal voice assistant)";
const OVERPASS: &str = "https://overpass-api.de/api/interpreter";
const WEATHER_S: f64 = 5.0;
const WAY_S: f64 = 8.0;
/// How long the dust is waited for, beyond the forecast itself.
const DUST_WAIT: Duration = Duration::from_millis(400);

/// Why a look-up came to nothing.
#[derive(Debug)]
pub enum PlacesError {
    /// The service was not reached, or refused.
    Net(OutError),
    /// The service answered with something that is no JSON.
    Unreadable,
    /// The forecast cannot be told (`WeatherError`), or an answer has a shape the Python only fell over.
    Weather(WeatherError),
    /// The same for an answer about the way.
    Way(navigation::Error),
    /// There is no such place, in words.
    NotFound(String),
}

impl PlacesError {
    /// Python's `WeatherError`: the question goes to the search instead.
    pub fn is_weather(&self) -> bool {
        matches!(self, Self::Weather(WeatherError::Unusable(_) | WeatherError::InvalidField(_)))
    }

    /// Python's `LookupError`: he is told there is no such place, not that the service failed.
    pub fn is_lookup(&self) -> bool {
        matches!(
            self,
            Self::NotFound(_)
                | Self::Weather(WeatherError::Key | WeatherError::Index)
                | Self::Way(navigation::Error::Key | navigation::Error::Index)
        )
    }
}

impl fmt::Display for PlacesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Net(why) => write!(f, "{why}"),
            Self::Unreadable => f.write_str("the answer is no JSON"),
            Self::Weather(why) => write!(f, "{why}"),
            Self::Way(why) => write!(f, "{why:?}"),
            Self::NotFound(words) => f.write_str(words),
        }
    }
}

impl std::error::Error for PlacesError {}

impl From<OutError> for PlacesError {
    fn from(error: OutError) -> Self {
        Self::Net(error)
    }
}
impl From<WeatherError> for PlacesError {
    fn from(error: WeatherError) -> Self {
        Self::Weather(error)
    }
}
impl From<navigation::Error> for PlacesError {
    fn from(error: navigation::Error) -> Self {
        Self::Way(error)
    }
}

async fn ask(url: String, agent: &'static str, form: Option<String>, timeout_s: f64) -> Result<Vec<u8>, OutError> {
    let mut headers = Headers::default();
    headers.set("User-Agent", agent);
    let request = HttpReq {
        url: url.into(),
        method: if form.is_some() { Method::Post } else { Method::Get },
        headers,
        body: form.map(String::into_bytes),
        timeout_s,
        decode: net::Decode::Raw,
        error_body: false,
        ..HttpReq::default()
    };
    match net::http(request).await?.value {
        HttpValue::Raw(bytes) => Ok(bytes),
        HttpValue::Json(_) | HttpValue::Text(_) => Err(OutError::Decode("raw bytes were asked for".into())),
    }
}

/// Plain UTF-8 JSON, as `weather.py` reads it.
fn json(bytes: &[u8]) -> Result<Value, PlacesError> {
    serde_json::from_slice(bytes).map_err(|_why| PlacesError::Unreadable)
}

/// What a route service says; Python's `json.load` also takes a byte order mark.
async fn way(url: String, form: Option<String>) -> Result<Value, PlacesError> {
    let bytes = ask(url, CALLER, form, WAY_S).await?;
    json(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
}

type Towns = Arc<Mutex<HashMap<(u64, u64), String>>>;

/// The town he is in: kept by the place to two digits, for the source allows one request a second and towns do not move.
/// `None` when the service cannot say.
async fn town(towns: Towns, lat: Coordinate, lon: Coordinate) -> Result<Option<String>, PlacesError> {
    let digits = |c: Coordinate| {
        let exact = match c {
            Coordinate::Float(n) => n,
            Coordinate::Integer(n) => num::float_of(&n.to_string()).unwrap_or_default(),
        };
        // Adding zero makes -0.0 the same key as 0.0, as in a Python dict.
        (num::round_to(exact, 2).unwrap_or(exact) + 0.0).to_bits()
    };
    let near = (digits(lat), digits(lon));
    let known = || towns.lock().unwrap_or_else(PoisonError::into_inner).get(&near).cloned();
    if let Some(town) = known() {
        return Ok(Some(town));
    }
    let answer = match ask(weather::reverse_url(lat, lon), AGENT, None, WEATHER_S).await {
        // A body cut short is the one failure Python does not forgive here (`IncompleteRead` is no `OSError`).
        Err(why) if why.body_cut() => return Err(why.into()),
        Err(why) => Err(why.into()),
        Ok(bytes) => json(&bytes),
    };
    let found = match answer {
        Err(why) => {
            tracing::info!("no name for the place: {why}");
            None
        }
        Ok(data) => weather::town(&data),
    };
    if let Some(town) = &found {
        towns.lock().unwrap_or_else(PoisonError::into_inner).insert(near, town.clone());
    }
    Ok(found)
}

/// Places and the weather there, as the outside knows them.
#[derive(Default)]
pub struct Places {
    towns: Towns,
    /// What was asked and is not waited for any more: it goes on, as the Python's threads do, and may still learn a town.
    behind: Mutex<JoinSet<()>>,
}

impl Places {
    /// Starts `work` at once; it is finished even when the one who asked has left.
    fn start<T: Send + 'static>(&self, work: impl Future<Output = T> + Send + 'static) -> oneshot::Receiver<T> {
        let (tell, hear) = oneshot::channel();
        let mut behind = self.behind.lock().unwrap_or_else(PoisonError::into_inner);
        while behind.try_join_next().is_some() {}
        behind.spawn(async move { drop(tell.send(work.await)) });
        hear
    }

    /// Waits for what is still being asked.
    pub async fn settle(&self) {
        let behind = std::mem::take(&mut *self.behind.lock().unwrap_or_else(PoisonError::into_inner));
        behind.join_all().await;
    }

    /// The name of the town at a place.
    pub async fn place_name(&self, lat: Coordinate, lon: Coordinate) -> Result<Option<String>, PlacesError> {
        town(Arc::clone(&self.towns), lat, lon).await
    }

    /// Where a town he named is; `None` when the word is no town.
    pub async fn find_place(&self, name: &str) -> Result<Option<Town>, PlacesError> {
        let bare = name.strip_suffix('도').unwrap_or(name);
        for query in std::iter::once(name).chain((bare != name).then_some(bare)) {
            let found = json(&ask(weather::search_url(query), AGENT, None, WEATHER_S).await?)?;
            if let Some(town) = weather::found_town(&found, name)? {
                return Ok(Some(town));
            }
        }
        Ok(None)
    }

    /// Everything known about the weather at a place, `place` being what he called it.
    pub async fn look(&self, lat: Coordinate, lon: Coordinate, place: Option<&str>) -> Result<Facts, PlacesError> {
        let unfinished = || WeatherError::Unusable("weather request failed".into());
        let sky = self.start(ask(weather::forecast_url(lat, lon), AGENT, None, WEATHER_S));
        let named = place.is_none().then(|| self.start(town(Arc::clone(&self.towns), lat, lon)));
        let dust = self.start(ask(weather::air_url(lat, lon), AGENT, None, WEATHER_S));
        let failed = |why: PlacesError| WeatherError::Unusable(format!("weather request failed: {why}"));
        let mut data = sky.await.map_err(|_why| unfinished())?.map_err(PlacesError::from).and_then(|b| json(&b)).map_err(failed)?;
        let name = match named {
            Some(named) => named.await.map_err(|_why| unfinished())??,
            None => place.map(str::to_owned),
        };
        // The weather is worth telling without the dust in the air.
        let air = match timeout(DUST_WAIT, dust).await {
            Ok(Ok(Ok(bytes))) => json(&bytes).ok().as_ref().and_then(weather::dust),
            Ok(Ok(Err(why))) => {
                tracing::info!("went on without the dust in the air: {why}");
                None
            }
            Ok(Err(_)) | Err(_) => None,
        };
        if let (Some(air), Some(data)) = (air, data.as_object_mut()) {
            data.insert("air".into(), air);
        }
        Ok(weather::facts(&data, name.as_deref().unwrap_or("여기"))?)
    }

    /// The way from `start` to `end`, each (latitude, longitude).
    pub async fn route(&self, start: (Coordinate, Coordinate), end: (Coordinate, Coordinate), walk: bool) -> Result<Route, PlacesError> {
        let answer = way(navigation::router_url(start, end, walk), None).await?;
        Ok(navigation::parse_route(&answer)?)
    }

    /// The named place, or the closest one of a kind ("주유소"), as OpenStreetMap knows them: Nominatim ranks by renown, so that
    /// "해운대" is the beach and not a restaurant of that name next door; Photon finds what is written another way; Overpass what is
    /// closest of a kind. When one of them is away the next is asked.
    pub async fn destination(&self, to: &str, nearest: bool, here: (Coordinate, Coordinate)) -> Result<Destination, PlacesError> {
        let degrees = |c: Coordinate| match c {
            Coordinate::Float(n) => n,
            Coordinate::Integer(n) => num::float_of(&n.to_string()).unwrap_or_default(),
        };
        let at = (degrees(here.0), degrees(here.1));
        if nearest && let Some(tag) = navigation::tag_of(to) {
            let spots = match overpass(tag, here).await {
                Ok(spots) => spots,
                Err(why) => {
                    tracing::warn!("Overpass is away: {why}");
                    let spots = nominatim_tagged(tag, at).await?;
                    if spots.is_empty() {
                        return Err(why);
                    }
                    spots
                }
            };
            return navigation::choose(spots, to, at, true)?.ok_or_else(|| PlacesError::NotFound(format!("no {to} near here")));
        }
        let mut away = None;
        if !nearest {
            // What is around him goes first; what is not is found all the same.
            let url = navigation::nominatim_url(at, 0.3, &[("q", to), ("limit", "1")]);
            match way(url, None).await {
                // A hit that cannot be read is an error of its own, not a reason to ask Photon.
                Ok(found) => {
                    if let Some(found) = navigation::first_hit(&found, to)? {
                        return Ok(found);
                    }
                }
                Err(why) => {
                    tracing::warn!("Nominatim is away: {why}");
                    away = Some(why);
                }
            }
        }
        let spots = navigation::photon(&way(navigation::photon_url(to, here), None).await?)?;
        match navigation::choose(spots, to, at, nearest)? {
            Some(found) => Ok(found),
            // It was not looked for everywhere: that is no word about the place.
            None => Err(away.unwrap_or_else(|| PlacesError::NotFound(format!("no place called {to}")))),
        }
    }
}

/// What carries `tag` around him, by Overpass, which knows all of it.
async fn overpass(tag: &str, here: (Coordinate, Coordinate)) -> Result<Vec<navigation::Spot>, PlacesError> {
    for radius in [2000, 15000] {
        let answer = way(OVERPASS.to_owned(), Some(navigation::overpass_form(tag, radius, here))).await?;
        let spots = navigation::around(&answer)?;
        if !spots.is_empty() {
            return Ok(spots);
        }
    }
    Ok(Vec::new())
}

/// As `overpass`, by Nominatim: it names no more than some dozens, so it is asked close by first.
async fn nominatim_tagged(tag: &str, here: (f64, f64)) -> Result<Vec<navigation::Spot>, PlacesError> {
    let query = navigation::nominatim_query(tag);
    for half in [0.02, 0.15] {
        let url = navigation::nominatim_url(here, half, &[("q", &query), ("bounded", "1"), ("limit", "40")]);
        let spots = navigation::tagged(&way(url, None).await?)?;
        if !spots.is_empty() {
            return Ok(spots);
        }
    }
    Ok(Vec::new())
}
