//! S2, what the files' side asks the loop before it answers (`director.py` `process_request`): `cover`,
//! `beside_the_phone` and `being_made`. These run on the files' runtime.

use crate::config::Config;
use crate::gate;
use crate::loop_thread::ToLoop;
use crate::state::Painting;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::timeout;
use velody_logic::{py::text, sys};
use velody_serve::ask;

/// Whether a phone's screen is on the slides now.
pub(crate) async fn casting(to_loop: &mpsc::Sender<ToLoop>) -> bool {
    ask(to_loop, ToLoop::Casting).await.unwrap_or(false)
}

/// Where a browser goes that opens the screen of a phone which shows it already: there it may look on.
pub(crate) async fn beside_the_phone(to_loop: &mpsc::Sender<ToLoop>, query: &[u8]) -> Option<String> {
    let device = gate::first(query, "device")?;
    if gate::first(query, "app").is_some() {
        return None;
    }
    let shown = ask(to_loop, |answer| ToLoop::Apps { device: device.clone().into_owned(), answer }).await?;
    if !shown {
        return None;
    }
    let mut seen = HashSet::new();
    let mut out = form_urlencoded::Serializer::new(String::new());
    let mut watch = false;
    for (key, value) in gate::query(query) {
        if key == "device" || !seen.insert(key.clone()) {
            continue;
        }
        if key == "watch" {
            watch = true;
            out.append_pair("watch", &device);
        } else {
            out.append_pair(&key, &value);
        }
    }
    if !watch {
        out.append_pair("watch", &device);
    }
    // urllib.quote_plus escapes '*' and preserves '~'.
    Some(format!("/?{}", out.finish().replace('*', "%2A").replace("%7E", "~")))
}

/// The album cover of a song in the playlist that has not been played yet.
pub(crate) async fn cover(to_loop: &mpsc::Sender<ToLoop>, query: &[u8]) -> Option<PathBuf> {
    let asked = |name| gate::first(query, name).map(|said| text::strip(&said).chars().take(200).collect::<String>()).unwrap_or_default();
    let (title, artist) = (asked("title"), asked("artist"));
    if title.is_empty() || artist.is_empty() {
        return None;
    }
    let mut sleeve = ask(to_loop, |answer| ToLoop::Sleeve { title: title.clone(), artist, answer }).await??;
    let found = sleeve.wait_for(Option::is_some).await.ok()?.clone()?;
    match found {
        Ok(file) => file,
        Err(why) => {
            // The row has a colour of its own.
            sys::report(format_args!("no cover for {title}: {why:.160}"));
            None
        }
    }
}

/// What is making this file, if anything.
pub(crate) async fn painting(to_loop: &mpsc::Sender<ToLoop>, file: &Path) -> Option<Painting> {
    let name = file.file_name()?.to_str()?.to_owned();
    ask(to_loop, |answer| ToLoop::Painting { name, answer }).await?
}

/// A picture, drawing or 3D thing that is still being made is worth waiting for. False: a shared tile of the NAS is not
/// there in time, and the request is told that the storage is away.
pub(crate) async fn being_made(
    config: &Config,
    to_loop: &mpsc::Sender<ToLoop>,
    file: &Path,
    mut job: Painting,
    shared: bool,
    seconds: f64,
) -> bool {
    let made = match timeout(Duration::from_secs_f64(seconds), job.wait_for(Option::is_some)).await {
        Ok(Ok(said)) => said.clone().unwrap_or(Ok(())),
        Ok(Err(_)) => Err(Arc::from("it was given up")),
        Err(_) if config.nas.is_some() && shared => return false,
        Err(_) => Err(Arc::from("")),
    };
    if let Err(why) = made
        && let Some(name) = file.file_name().and_then(|name| name.to_str())
    {
        // The page does without it.
        sys::report(format_args!("{name} was not made: {why:.200}"));
        // Shared tiles outlive a viewer who leaves: only their maker takes them off.
        if !shared {
            drop(to_loop.send(ToLoop::NotMade { name: name.to_owned(), job }).await);
        }
    }
    true
}
