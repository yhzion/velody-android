use std::sync::atomic::Ordering;

use serde::Deserialize;

use crate::store::reads;

use super::{AppState, Failure, Reply, decimal, episode_id, json, storage};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    order_no: String,
    after: String,
    #[serde(default)]
    episode: String,
}

pub(super) fn get(app: &AppState, query: Option<&str>) -> Reply {
    use serde::de::value::{Error, MapDeserializer};
    let invalid = || Failure::invalid("snapshot");
    let pairs = query
        .ok_or_else(invalid)?
        .split('&')
        .map(|term| term.split_once('='));
    let pairs = pairs.collect::<Option<Vec<_>>>().ok_or_else(invalid)?;
    let query = Query::deserialize(MapDeserializer::<_, Error>::new(pairs.into_iter())).map_err(
        |error| {
            tracing::debug!("snapshot query: {error}");
            invalid()
        },
    )?;
    let order_no = decimal(&query.order_no).ok_or_else(invalid)?;
    let after = decimal(&query.after).ok_or_else(invalid)?;
    let episode = (!query.episode.is_empty()).then_some(query.episode.as_str());
    if episode.is_some_and(|s| !episode_id(s)) {
        return Err(invalid());
    }
    let answer = storage(app, None, |conn| {
        let answer = reads::snapshot(conn, order_no, after, episode)?;
        app.runner.snapshot_taken.store(true, Ordering::Relaxed);
        Ok(answer)
    })?;
    app.wake();
    Ok(json(200, answer))
}
