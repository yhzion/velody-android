//! O11: `velody_out::places`, asked as `slices/places.py` asks the Python.

use serde::Serialize;
use serde_json::{Value, json};
use velody_logic::weather::Coordinate;
use velody_out::places::{Places, PlacesError};

fn said(error: &PlacesError) -> Value {
    if error.is_weather() {
        let text = error.to_string();
        let text = if text.starts_with("weather request failed") { "weather request failed" } else { &text };
        return json!({"raises": "WeatherError", "text": text});
    }
    if error.is_lookup() {
        let words = if let PlacesError::NotFound(words) = error { words.as_str() } else { "" };
        return json!({"raises": "LookupError", "text": words});
    }
    json!({"raises": "failed"})
}

fn told(result: Result<impl Serialize, PlacesError>) -> Value {
    match result {
        Ok(value) => serde_json::to_value(value).map_or_else(|why| json!({"not_said": why.to_string()}), |v| json!({"got": v})),
        Err(error) => said(&error),
    }
}

fn coordinate(value: Option<&Value>) -> Option<Coordinate> {
    let number = value?.as_number()?;
    number.as_i64().map(|n| Coordinate::Integer(n.into())).or_else(|| number.as_f64().map(Coordinate::Float))
}

fn pair(value: Option<&Value>) -> Option<(Coordinate, Coordinate)> {
    let place = value?;
    Some((coordinate(place.get(0))?, coordinate(place.get(1))?))
}

pub(crate) async fn call(places: &Places, name: &str, args: &[Value]) -> Value {
    let text = |at: usize| args.get(at).and_then(Value::as_str);
    let flag = |at: usize| args.get(at).and_then(Value::as_bool);
    let number = |at: usize| coordinate(args.get(at));
    let answer = async {
        Some(match name {
            "weather.look" => told(places.look(number(0)?, number(1)?, text(2)).await),
            "weather.place_name" => told(places.place_name(number(0)?, number(1)?).await),
            "weather.find_place" => told(places.find_place(text(0)?).await),
            "navigation.fetch" => told(places.route(pair(args.first())?, pair(args.get(1))?, flag(2)?).await),
            "navigation.destination" => {
                let location = args.get(2)?;
                let here = (coordinate(location.get("lat"))?, coordinate(location.get("lon"))?);
                told(places.destination(text(0)?, flag(1)?, here).await)
            }
            _ => return None,
        })
    }
    .await;
    answer.unwrap_or_else(|| json!({"not_asked": name}))
}
