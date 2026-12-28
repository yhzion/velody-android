//! O9 and O10: `velody_out::music`, asked as `slices/music.py` asks the Python.

use serde::Serialize;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use velody_logic::music::lyrics::Line;
use velody_logic::music::pick::AlbumSong;
use velody_logic::sys;
use velody_out::model_choice::{BASE_URL, Models};
use velody_out::music::fetch::{Config, MusicError, Songs};
use velody_out::music::lyrics::{Sung, Words};

/// What one case has: the service's songs and words, made at the first call that needs them.
pub(crate) struct State {
    config: Config,
    made: Option<(Arc<Songs>, Arc<Words>)>,
}

fn home() -> PathBuf {
    PathBuf::from(sys::env_var("HOME").unwrap_or_default())
}

impl Default for State {
    fn default() -> Self {
        let home = home();
        let script = home.join("helper.py");
        let helper: Vec<OsString> = if script.exists() {
            vec!["/usr/bin/python3".into(), "-u".into(), script.into_os_string()]
        } else {
            vec!["/nonexistent-helper".into()]
        };
        Self { config: Config::new(home, helper), made: None }
    }
}

impl State {
    fn made(&mut self) -> (Arc<Songs>, Arc<Words>) {
        let config = &self.config;
        let (songs, words) = self.made.get_or_insert_with(|| {
            let songs = Arc::new(Songs::new(config.clone()));
            let choice = config.home.join(".config/velody/models.json");
            let mut words = Words::new(Arc::clone(&songs), Arc::new(Models::new(BASE_URL, choice)));
            words.search_id = "0".repeat(32);
            (songs, Arc::new(words))
        });
        (Arc::clone(songs), Arc::clone(words))
    }

    pub(crate) async fn settle(&self) {
        if let Some((songs, words)) = &self.made {
            songs.settle().await;
            words.settle().await;
        }
    }
}

fn said(error: &MusicError) -> Value {
    let cut = |text: String| {
        ["yt-dlp could not run", "yt-dlp returned invalid JSON"]
            .iter()
            .find(|start| text.starts_with(**start))
            .map_or(text, |start| (*start).to_owned())
    };
    match error {
        MusicError::SignIn { why, signed } => json!({"raises": "SignInRequired", "signed": signed, "text": why}),
        MusicError::Failed(why) => json!({"raises": "MusicError", "text": cut(why.clone())}),
        MusicError::InvalidId(_) => json!({"raises": "ValueError", "text": error.to_string()}),
        MusicError::File(_) | MusicError::Net(_) | MusicError::Unread => json!({"raises": "failed"}),
    }
}

fn told(result: Result<impl Serialize, MusicError>) -> Value {
    match result {
        Ok(value) => serde_json::to_value(value).map_or_else(|why| json!({"not_said": why.to_string()}), |v| json!({"got": v})),
        Err(error) => said(&error),
    }
}

fn lines(value: Option<&Value>) -> Option<Vec<Vec<Line>>> {
    serde_json::from_value(value?.clone()).ok()
}

fn set(config: &mut Config, how: &Value) {
    let seconds = |key| how.get(key).and_then(Value::as_f64).map(Duration::from_secs_f64);
    if let Some(cap) = how.get("cap").and_then(Value::as_u64) {
        config.cache_cap = cap;
    }
    if let Some(patience) = seconds("patience_s") {
        config.patience = patience;
    }
    if let Some(patience) = seconds("search_s") {
        config.search_patience = patience;
    }
    if let Some(patience) = seconds("mac_s") {
        config.mac_patience = patience;
    }
}

/// Sets how old a file of the home is.
fn age(path: &str, seconds: u64) -> io::Result<()> {
    let since = Duration::from_secs(1_700_000_000_u64.saturating_sub(seconds));
    let then = SystemTime::UNIX_EPOCH.checked_add(since).ok_or_else(|| io::Error::other("no such time"))?;
    let file = std::fs::File::options().write(true).open(home().join(path))?;
    file.set_times(std::fs::FileTimes::new().set_accessed(then).set_modified(then))
}

fn name(result: Result<PathBuf, MusicError>) -> Value {
    told(result.map(|path| path.file_name().map(|name| name.to_string_lossy().into_owned())))
}

pub(crate) async fn call(state: &mut State, asked: &str, args: &[Value]) -> Value {
    let text = |at: usize| args.get(at).and_then(Value::as_str);
    let flag = |at: usize| args.get(at).and_then(Value::as_bool);
    let count = |at: usize| args.get(at).and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok());
    match asked {
        "music.set" => {
            if let Some(how) = args.first() {
                set(&mut state.config, how);
            }
            return json!({"got": null});
        }
        "music.age" => {
            let done = text(0).zip(args.get(1).and_then(Value::as_u64)).map(|(path, seconds)| age(path, seconds).is_ok());
            return json!({"got": done});
        }
        _ => {}
    }
    let (songs, words) = state.made();
    let answer = async {
        Some(match asked {
            "music.warm" => {
                songs.warm();
                tokio::time::sleep(Duration::from_millis(300)).await;
                json!({"got": null})
            }
            "music.search" => told(songs.search(text(0)?, count(1)?).await),
            "music.playlist" => told(songs.playlist(text(0)?, count(1)?).await),
            "music.album" => {
                let mut offered = None;
                let choice = count(2);
                let result = songs
                    .album(text(0)?, text(1)?, |names| {
                        offered = Some(names);
                        std::future::ready(choice)
                    })
                    .await;
                told(result.map(|songs| json!({"songs": songs, "offered": offered})))
            }
            "music.recording" => {
                let song = args.first()?;
                let words = |key| song.get(key).and_then(Value::as_str).map(str::to_owned);
                let song = AlbumSong {
                    title: words("title")?,
                    artist: words("artist")?,
                    by: words("by")?,
                    duration_ms: song.get("duration_ms")?.as_number()?.clone(),
                };
                told(songs.recording(&song).await)
            }
            "music.under_the_name" => told(songs.under_the_name(text(0)?, text(1)?).await),
            "music.prepare" => name(songs.prepare(text(0)?, flag(1).unwrap_or(true)).await),
            "music.here" => json!({"got": songs.here(text(0)?)}),
            "music.refused" => json!({"got": songs.refused()}),
            // all ask at once, and the first one leaves before there is an answer
            "music.sound" => {
                let mut askers: Vec<_> = args.iter().filter_map(Value::as_str).map(|id| songs.prepare(id, true)).collect();
                if askers.is_empty() {
                    return None;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
                drop(askers.remove(0));
                let mut got = Vec::new();
                for asker in askers {
                    got.push(name(asker.await));
                }
                json!({"got": got})
            }
            // a search while a recording is being fetched
            "music.beside" => {
                let fetch = songs.prepare(text(0)?, true);
                tokio::time::sleep(Duration::from_millis(300)).await;
                let found = told(songs.search(text(1)?, 3).await);
                json!({"got": [found, name(fetch.await)]})
            }
            "lyrics.lyrics" => told(words.lyrics(text(0)?, text(1)?, args.get(2)?.as_f64()?).await.map(|best| best.map(json_of))),
            "lyrics.other" => {
                let track = args.first()?;
                let of = |at: &Value, key: &str| at.get(key).and_then(Value::as_str).map(str::to_owned);
                let (id, title, artist) = (of(track, "id")?, of(track, "title")?, of(track, "artist")?);
                let video = track.get("video")?;
                let (called, channel) = (of(video, "title")?, of(video, "channel")?);
                let sung = Sung {
                    id: &id,
                    title: &title,
                    artist: &artist,
                    duration_ms: track.get("duration_ms")?.as_f64()?,
                    video: (&called, &channel),
                };
                let result = words.other_lyrics(&sung, lines(args.get(1))?, lines(args.get(2))?).await;
                told(result.map(|(others, silent)| json!([others.into_iter().map(json_of).collect::<Vec<_>>(), silent])))
            }
            _ => return None,
        })
    }
    .await;
    answer.unwrap_or_else(|| json!({"not_asked": asked}))
}

fn json_of(words: velody_logic::music::lyrics::Lyrics) -> Value {
    serde_json::to_value(words).unwrap_or_default()
}
