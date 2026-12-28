//! Weather applied directly to a scene plan.
use crate::py::{
    num,
    re::{Flags, Re, ReError},
    text,
};
use crate::song_space::{Fault, Plan, Weather};
use std::{collections::BTreeMap, sync::LazyLock};

type Result<T, E = Fault> = std::result::Result<T, E>;
macro_rules! re {
    ($regex:expr) => {{
        static RE: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new($regex, Flags::EMPTY));
        RE.as_ref().map_err(|e| ReError { pos: e.pos, msg: e.msg.clone() })?
    }};
}

fn weather_shapes(kind: &str) -> Option<[&'static str; 3]> {
    Some(match kind {
        "rain" => ["mist", "threads", "sheets"],
        "snow" => ["powder", "flakes", "flurry"],
        "wind" => ["leaves", "petals", "dust"],
        "sun" => ["honey", "shafts", "glint"],
        "cloud" => ["veil", "banks", "storm"],
        _ => return None,
    })
}

pub fn read(value: &str) -> Result<Option<Weather>> {
    if value == "still" {
        return Ok(Some(Weather { kind: Some("still".into()), ..Weather::default() }));
    }
    let tokens = text::split(value);
    let [kind, shape, heading, force, intent, peak] = tokens.as_slice() else { return Ok(None) };
    let heading = match *heading {
        "right" => 90.0,
        "left" => -90.0,
        "towards" => 180.0,
        "away" => 0.0,
        "cross" => 55.0,
        _ => return Ok(None),
    };
    if !weather_shapes(kind).is_some_and(|all| all.contains(shape))
        || !matches!(*intent, "build" | "reveal" | "sweep" | "linger")
        || re!(r"\d{1,3}").fullmatch(force)?.is_none()
        || re!(r"\d{1,3}%?").fullmatch(peak)?.is_none()
    {
        return Ok(None);
    }
    Ok(Some(Weather {
        kind: Some((*kind).into()),
        shape: Some((*shape).into()),
        heading: Some(heading),
        force: Some(f64::from(u8::try_from(num::int_of(force)?.min(100)).map_err(|_| Fault::InvalidNumber)?) / 100.0),
        intent: Some((*intent).into()),
        peak: Some(
            f64::from(u8::try_from(num::int_of(text::rstrip_of(peak, "%"))?.clamp(15, 85)).map_err(|_| Fault::InvalidNumber)?) / 100.0,
        ),
        extra: BTreeMap::new(),
    }))
}
pub fn theme(words: &str, seed: i64, energy: f64) -> Result<Option<Weather>> {
    let patterns = [
        ("snow", re!(r"(?i)\bsnow(?:y|fall|flakes?)?\b|blizzard|눈이 내|눈 내|눈꽃|눈송|첫눈|함박눈|雪")),
        ("rain", re!(r"(?i)\brain(?:y|ing|fall|drops?)?\b|downpour|drizzle|비가|빗|장마|소나기|비 내|빗물|雨")),
        ("wind", re!(r"(?i)\bwind(?:s|y)?\b|\bgusts?\b|breeze|바람|흩날|風")),
        ("cloud", re!(r"(?i)overcast|cloud|mist|흐린|구름|안개|曇")),
        ("sun", re!(r"(?i)sunlight|sunshine|sunrise|sunbeam|햇살|해돋이|햇빛|陽")),
    ];
    for (kind, pattern) in patterns {
        if pattern.search(words)?.is_none() {
            continue;
        }
        let scaled = num::trunc(energy * 2.7)?.min(2);
        if scaled < -3 {
            return Err(Fault::IndexOutside);
        }
        let shapes = weather_shapes(kind).ok_or(Fault::Missing("weather shapes"))?;
        let shape = *num::cyclic(&shapes, i64::try_from(scaled).map_err(|_| Fault::IndexOutside)?).ok_or(Fault::IndexOutside)?;
        return Ok(Some(Weather {
            kind: Some(kind.into()),
            shape: Some(shape.into()),
            heading: Some(f64::from(
                u16::try_from(seed.rem_euclid(360).saturating_mul(137).rem_euclid(360)).map_err(|_| Fault::InvalidNumber)?,
            )),
            force: Some(num::round_to(0.18 + energy * 0.62, 2)?),
            intent: Some((*num::cyclic(&["linger", "build", "sweep", "reveal"], seed).ok_or(Fault::IndexOutside)?).into()),
            peak: Some(f64::from(u8::try_from(35i64.saturating_add(seed.rem_euclid(40))).map_err(|_| Fault::InvalidNumber)?) / 100.0),
            extra: BTreeMap::new(),
        }));
    }
    Ok(None)
}

pub fn light(plan: &mut Plan, day: bool, indoor: bool, seed: i64) -> Result<()> {
    let event = plan.weather.take().and_then(|v| v.0);
    if indoor {
        return Ok(());
    }
    let event = if let Some(event) = event.filter(|v| v != &Weather::default()) {
        event
    } else {
        let air = plan.air.as_deref().ok_or(Fault::Missing("air"))?;
        if !matches!(air, "rain" | "snow") {
            return Ok(());
        }
        theme(air, seed, 0.45)?.ok_or(Fault::Missing("weather"))?
    };
    let kind = event.kind.as_deref().ok_or(Fault::Missing("kind"))?;
    if kind == "still" {
        plan.air = Some("none".into());
        return Ok(());
    }
    if kind == "sun" && !day {
        return Ok(());
    }
    plan.atmosphere = Some(event.clone());
    let sky = plan.sky.as_mut().ok_or(Fault::Missing("sky"))?;
    let sun = plan.light.as_mut().ok_or(Fault::Missing("light"))?;
    let force = event.force.ok_or(Fault::Missing("force"))?;
    match kind {
        "rain" | "snow" | "cloud" => {
            let coverage = match event.shape.as_deref().ok_or(Fault::Missing("shape"))? {
                "veil" => 0.5,
                "banks" => 0.76,
                "storm" => 1.0,
                _ => 0.68,
            };
            sky.clouds = Some((coverage + 0.22 * force).min(1.0));
            sky.disc = Some(false);
            sky.stars = Some(0.0);
            sun.strong = Some(sun.strong.ok_or(Fault::Missing("strong"))? * (1.0 - coverage * 0.7));
            sun.fill = Some((sun.fill.ok_or(Fault::Missing("fill"))? + 0.15 * coverage).min(0.85));
            plan.haze = Some(plan.haze.ok_or(Fault::Missing("haze"))?.max(0.24 + 0.32 * force));
            plan.air = Some(if kind == "cloud" { "none" } else { kind }.into());
            if kind == "rain" {
                let floor = plan
                    .matters
                    .as_ref()
                    .and_then(|m| m.get("floor"))
                    .and_then(|m| m.kind.as_deref())
                    .ok_or(Fault::Missing("floor kind"))?;
                if !matches!(floor, "grass" | "sand" | "snow") {
                    let g = plan.ground.as_mut().ok_or(Fault::Missing("ground"))?;
                    g.wet = Some(g.wet.ok_or(Fault::Missing("wet"))?.max(0.65 + 0.35 * force));
                }
            }
        }
        "wind" => plan.air = Some(event.shape.ok_or(Fault::Missing("shape"))?),
        "sun" => {
            let shape = event.shape.as_deref().ok_or(Fault::Missing("shape"))?;
            sky.disc = Some(true);
            sky.clouds = Some(if shape == "shafts" { 0.46 } else { 0.18 });
            sun.from = Some(event.heading.ok_or(Fault::Missing("heading"))?);
            sun.strong = Some(0.88 + 0.4 * force);
            if shape == "honey" {
                sun.color = Some("#ffce91".into());
                sun.height = Some(16.0);
            }
            plan.air = Some("dust".into());
        }
        _ => {}
    }
    Ok(())
}
