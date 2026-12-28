//! The journal of a service of his own user, as `growth.journal` of `backend/growth.py` reads it.

use crate::run::{CollectSpec, CommandSpec, Decode, OutError, OutputData, collect};
use std::time::Duration;
use velody_logic::py::text;

/// The messages of `service` since `since` ("yesterday"), a line each.
pub async fn lines(service: &str, since: &str) -> Result<Vec<String>, OutError> {
    let unit = format!("{service}.service");
    let argv = ["journalctl", "--user", "-u", &unit, "--since", since, "-o", "cat", "--no-pager"].map(Into::into).into();
    let spec = CollectSpec {
        command: CommandSpec { argv, ..CommandSpec::default() },
        decode: Decode::Utf8Lossy,
        timeout: Some(Duration::from_secs(60)),
        ..CollectSpec::default()
    };
    Ok(match collect(&spec).await?.stdout {
        Some(OutputData::Text(said)) => text::splitlines(&said),
        Some(OutputData::Bytes(_) | OutputData::OsBytes(_)) | None => Vec::new(),
    })
}
