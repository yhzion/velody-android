use super::{Attempt, Effects, Halt, Measured, Videos};
use crate::dance::judge::Judge;
use crate::dance::point::{self, Dancing, Places, Scouts};
use crate::dance::study;
use crate::premium_night;
use serde_json::Value;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use velody_logic::director::Object;
use velody_logic::music::lyrics::{Check, Line, Lyrics};
use velody_logic::sys;
use velody_out::music::fetch::{Config, Songs};
use velody_out::music::lyrics::Words;
use velody_out::run::DetachedChild;
use velody_out::web::Lookups;

use super::listen::Listeners;

pub(super) struct Lessons {
    dancing: Arc<Dancing>,
    scouts: Scouts,
    words: Arc<Words>,
    listeners: Listeners,
}

impl Lessons {
    pub(super) fn new() -> io::Result<(Self, Config)> {
        let backend = sys::backend()?;
        let scripts = backend.join("stage");
        let home = sys::home_dir();
        let share = home.join(".local/share/velody");
        let data = std::env::var_os("CUE_DATA").map_or_else(|| share.join("stage"), PathBuf::from);
        let dance = std::env::var_os("VELODY_DANCE").map_or_else(|| share.join("dance"), PathBuf::from);
        let helper = vec!["/usr/bin/python3".into(), backend.join("music.py").into_os_string(), "helper".into()];
        let config = Config::new(home, helper);
        let songs = Arc::new(Songs::new(config.clone()));
        let words = Arc::new(Words::without_reader(Arc::clone(&songs)));
        let native_palate = (std::env::var_os("VELODY_NATIVE_PALATE").as_deref() == Some(std::ffi::OsStr::new("1")))
            .then(|| std::env::current_exe().map(|path| path.with_file_name("velody-eyes")))
            .transpose()?;
        let listeners = Listeners::new(&share, &scripts, native_palate.as_deref());
        let dancing = Arc::new(Dancing {
            places: Places::new(&data, dance, scripts),
            songs,
            lookups: Arc::new(Lookups::default()),
            judge: Judge::from_env(),
        });
        Ok((Self { dancing, scouts: Scouts::default(), words, listeners }, config))
    }

    pub(super) async fn run(&self, args: &[OsString], config: Config) -> ExitCode {
        let result = super::main(args, &self.dancing.songs, config, self).await;
        self.scouts.settle().await;
        self.words.settle().await;
        self.dancing.lookups.settle().await;
        result
    }
}

impl From<point::Halt> for Halt {
    fn from(why: point::Halt) -> Self {
        match why {
            point::Halt::Unlearned { why, again_s } => Self::Unlearned { why, again_s },
            point::Halt::Broken(why) | point::Halt::Crash(why) => Self::Broken(why),
        }
    }
}

struct Host<'a>(&'a dyn Fn() -> bool);

impl study::Host for Host<'_> {
    fn step(&self, name: &str, seconds: f64) {
        tracing::debug!(name, seconds, "night lesson");
    }
    fn ready(&self, file: &Path) {
        tracing::debug!(saved = file.is_file(), "night lesson ready");
    }
    fn wanted(&self) -> bool {
        (self.0)()
    }
}

impl Effects for Lessons {
    type Sweep = DetachedChild;

    fn known(&self, track: &Object) -> Attempt<Option<PathBuf>> {
        Ok(point::known(&self.dancing.places, track)?)
    }
    fn head_of(&self, file: &Path) -> Option<Object> {
        point::head_of(file)
    }
    fn not_yet(&self, track: &Object) -> Attempt<Option<String>> {
        Ok(point::not_yet(&self.dancing.places, track)?)
    }
    fn failed(&self, track: &Object, why: &str, again_s: f64) -> Attempt<()> {
        Ok(point::failed(&self.dancing.places, track, why, again_s)?)
    }
    async fn scout(&self, track: &Object, learning: bool, patience: Duration) -> Attempt<Videos> {
        let mut scout = self.scouts.scout(&self.dancing, track, learning)?;
        Ok(point::result(&mut scout.videos, patience).await?)
    }
    async fn broom(&self, folder: &Path) -> Attempt<DetachedChild> {
        Ok(study::broom(folder).await?)
    }
    async fn lyrics_without_reader(&self, title: &str, artist: &str, duration_ms: f64) -> Attempt<Option<Lyrics>> {
        Ok(self.words.lyrics(title, artist, duration_ms).await?)
    }
    async fn hear(
        &self,
        track: &Object,
        words: &[Line],
        check: Option<&Check>,
        give: &mut dyn FnMut(Object) -> Attempt<()>,
    ) -> Attempt<()> {
        self.listeners.hear(track, words, check, give).await
    }
    async fn taste(&self, track: &Object, beats: &Value) -> Attempt<Option<Object>> {
        Ok(self.listeners.taste(track, beats).await)
    }
    async fn stop_listeners(&self) -> Attempt<()> {
        self.listeners.stop().await
    }
    async fn learn(&self, track: &Object, heard: Measured, wanted: &dyn Fn() -> bool, whole: bool) -> Attempt<()> {
        let song = Arc::new(study::Song::new(heard.audio, &heard.beats, &heard.lines)?);
        study::learn(&self.dancing, &self.scouts, track, async { Ok(song) }, &Host(wanted), whole).await?;
        Ok(())
    }
    async fn discover(&self, quiet: &dyn Fn() -> bool, end: f64) -> io::Result<()> {
        premium_night::discover(quiet, end).await
    }
    async fn night(&self, quiet: &dyn Fn() -> bool, end: f64) -> io::Result<Value> {
        premium_night::night(quiet, end).await
    }
}
