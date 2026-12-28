//! The services she reads for him, from `backend/connectors.py`: how the settings word a time. The cards themselves are made of what the
//! files of the sign-ins say and stay in Python until those are read here.

use crate::company_read::seoul;
use crate::py::{
    date::DateTime,
    raised::{Raised, Result},
};

pub fn title(name: &str) -> Result<&'static str> {
    match name {
        "mail" => Ok("email"),
        "calendar" => Ok("calendar"),
        _ => Err(Raised::Python("KeyError")),
    }
}

/// Oct 3, 2:05 PM; with the year when it is another one than `now`'s.
pub fn moment(at: f64, now: f64) -> Result<String> {
    let zone = seoul()?;
    let when = DateTime::from_timestamp_in(at, &zone)?;
    let this_year = DateTime::from_timestamp_in(now, &zone)?.date().year();
    let year = when.date().year();
    let year = if year == this_year { String::new() } else { format!(" {year},") };
    let hour = Some(when.hour() % 12).filter(|hour| *hour != 0).unwrap_or(12);
    Ok(format!("{} {},{year} {hour}:{}", when.strftime("%b")?, when.date().day(), when.strftime("%M %p")?))
}

/// When something was last read there; `at` 0: never.
pub fn ago(at: f64, now: f64) -> Result<String> {
    if at == 0.0 {
        return Ok("Not read yet".to_owned());
    }
    let minutes = (now - at) / 60.0;
    if minutes.is_nan() {
        return Err(Raised::Python("ValueError"));
    }
    if minutes.is_infinite() {
        return Err(Raised::Python("OverflowError"));
    }
    let minutes = minutes.trunc();
    Ok(if minutes < 1.0 {
        "Just read".to_owned()
    } else if minutes < 60.0 {
        format!("Last read {minutes} min ago")
    } else {
        format!("Last read {}", moment(at, now)?)
    })
}
