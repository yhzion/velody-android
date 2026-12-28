//! G16, songs played and the screen's touches (`actions.py`): `play`, `prefetch`, `continue_local`, `_radio`,
//! `remember_played`, `keep_playlist`, `restage`, `stage_is_back`, `offer_repairs`, `decide_repair`, `on_support`,
//! `on_playback`, `_stage_local`, `song_due`, `clear_stage`, `on_song`, `on_sing`, `on_next`. Needs G15 and
//! `stage_link` (G19).

use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::actions::ActionsRef;
use crate::device::Track;
use crate::passed::SongError;
use crate::phone::PhoneRef;

/// Starts a playlist; false when its first song could not be fetched.
///
/// # Errors
/// [`SongError::SignIn`] when YouTube refuses this computer.
pub async fn play(_actions: &ActionsRef, _phone: &PhoneRef, _tracks: Vec<Track>, _query: &str) -> Result<bool, SongError> {
    not_yet("G16", "play")
}

/// Fills the tail of the playlist from what was played before.
pub fn continue_local(_actions: &ActionsRef, _phone: &PhoneRef, _report: &Map<String, Value>) {
    not_yet("G16", "continue_local")
}

/// The stage has forgotten what it showed.
pub fn stage_is_back(_actions: &ActionsRef) {
    not_yet("G16", "stage_is_back")
}

/// Asks him in quiet moments about mistakes of hers that come again, for as long as the gateway lives.
///
/// # Errors
/// What ends it.
pub async fn offer_repairs(_actions: &ActionsRef) -> Result<(), Stop> {
    not_yet("G16", "offer_repairs")
}

/// What he has touched on the screen about conversation support, a repair or a card.
pub fn on_support(_actions: &ActionsRef, _device: &str, _message: &Map<String, Value>) {
    not_yet("G16", "on_support")
}

/// The phone went on to its next song by itself.
pub fn on_playback(_actions: &ActionsRef, _phone: &PhoneRef, _track_id: Option<&str>, _next_id: Option<&str>) {
    not_yet("G16", "on_playback")
}

/// A song of the phone's own library goes on the stage (`_stage_local`); `perform`: it plays now.
pub fn stage_local(_actions: &ActionsRef, _phone: &PhoneRef, _track: Track, _perform: bool) {
    not_yet("G16", "_stage_local")
}

/// The stage says nothing when a song fails: she must notice that it never came.
pub fn song_due(_actions: &ActionsRef, _phone: &PhoneRef, _about: &str) {
    not_yet("G16", "song_due")
}

/// What was on the screen, and a song that was still to come, are not wanted any more.
pub fn clear_stage(_actions: &ActionsRef, _phone: &PhoneRef, _anew: bool, _song: bool) {
    not_yet("G16", "clear_stage")
}

/// Her song is recorded, or `None`: it has failed.
///
/// # Errors
/// What playing it raises.
pub async fn on_song(_actions: &ActionsRef, _device: &str, _track: Option<Track>) -> Result<(), Stop> {
    not_yet("G16", "on_song")
}

/// In this song she will hold the microphone out to him.
pub fn on_sing(_actions: &ActionsRef, _device: &str, _moment: &Map<String, Value>) {
    not_yet("G16", "on_sing")
}

/// What may be asked next of the screen of this device.
pub fn on_next(_actions: &ActionsRef, _device: &str, _asks: Vec<String>) {
    not_yet("G16", "on_next")
}
