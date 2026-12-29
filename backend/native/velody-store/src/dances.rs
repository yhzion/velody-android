//! The dance catalogue (`backend/stage/catalog.py`): the songs of the groups as Melon told them, kept for a week in `catalog.json`,
//! and the order in which they are learned. The rules are `velody_logic::catalog`; asking Melon is the caller's (`page`).

use std::path::Path;

use serde_json::{Map, Value};
use velody_logic::catalog::{self as rules, Kept, Order, Unasked, Wanted};
use velody_logic::py::num::json_dumps;
use velody_logic::sys;

use crate::Result;

/// The songs in the order of learning. A group that is new, or all after a week, is asked again with `page`, with a `pause` after
/// each group; one that cannot be asked keeps what was told before, and when Melon has been asked too often the others wait for
/// another night.
///
/// # Errors
///
/// When the kept file is not as it is written here, or cannot be written.
pub async fn wanted(
    file: &Path,
    now: impl Fn() -> f64,
    mut page: impl AsyncFnMut(Order, i64) -> std::result::Result<Vec<u8>, Unasked>,
    mut pause: impl AsyncFnMut(),
) -> Result<Vec<Wanted>> {
    // a file that is not there or cannot be read says nothing
    let mut kept = Kept::read(std::fs::read_to_string(file).ok().as_deref())?;
    let stale = kept.stale(now())?;
    let mut asked = Vec::new();
    for group in rules::groups()? {
        if stale || !kept.told(&group.name)? {
            asked.push(group);
        }
    }
    if asked.is_empty() {
        return Ok(rules::wanted(&kept.songs)?);
    }
    let mut left = asked.len();
    for group in asked {
        let lists = match page(Order::MostHeard, group.artist).await {
            Ok(most_heard) => page(Order::ByDate, group.artist).await.map(|by_date| (most_heard, by_date)),
            Err(why) => Err(why),
        };
        match lists {
            Ok((most_heard, by_date)) => {
                let songs = rules::songs(&rules::rows(&most_heard, group.artist)?, &rules::rows(&by_date, group.artist)?)?;
                if !songs.is_empty() {
                    kept.tell(&group.name, songs)?;
                }
                left = left.saturating_sub(1);
            }
            Err(why) => {
                tracing::info!("{}: its songs are not told: {}", group.name, why.why.chars().take(120).collect::<String>());
                if why.code == Some(406) {
                    break; // asked too often: the rest another night
                }
            }
        }
        pause().await;
    }
    let at = if stale && left == 0 { Value::from(now()) } else { kept.at };
    let mut whole = Map::new();
    whole.insert("at".to_owned(), at);
    whole.insert("songs".to_owned(), kept.songs);
    let whole = Value::Object(whole);
    // `write_text`: who may read it is left to the umask
    sys::replace_file(file, 0o666, json_dumps(&whole, false, false, false).as_bytes())?;
    Ok(rules::wanted(whole.get("songs").unwrap_or(&Value::Null))?)
}
