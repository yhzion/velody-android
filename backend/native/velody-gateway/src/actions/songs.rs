//! G15, songs made ready (`actions.py`): `stop_music`, `silence`, `curate`, `album`, `_which_album`, `_recordings`,
//! `_search`, `_likely`, `_fetch_early`, `_read_picks`, `_uploads`, `_found`, `_fill`, `_all_found`,
//! `_forget_unfound`, `sound`, `ready`, `_prepare`, `_look_for_words`, `_with_recording`, `_at_hand`, `_perform`,
//! `_stage_ahead`, `_forget_unplayed`, `with_words`, `get_ready`. Needs G8, O9 and O10.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use velody_serve::{Stop, Task, not_yet};

use crate::actions::{ActionsRef, Lyrics, SongReady};
use crate::answer::TurnRef;
use crate::device::Track;
use crate::passed::{Picked, SongError};
use crate::phone::PhoneRef;

/// Of `Actions`, what only this slice reads and writes.
#[derive(Default)]
pub struct State {
    /// What is being fetched, by track.
    pub sounds: HashMap<String, SongReady>,
    /// The lyrics that are still looked for, by track.
    pub words: HashMap<String, Task>,
    /// Searches for the songs that follow a named one.
    pub filling: Vec<Task>,
}

/// Stops the music on the phone.
///
/// # Errors
/// What sending it raises.
pub async fn stop_music(_actions: &ActionsRef, _phone: &PhoneRef) -> Result<(), Stop> {
    not_yet("G15", "stop_music")
}

/// He is done with this playlist: nothing of it may start or be staged any more.
pub fn silence(_actions: &ActionsRef, _phone: &PhoneRef, _invalidate: bool) {
    not_yet("G15", "silence")
}

/// Real songs for a wish, picked as a DJ does.
///
/// # Errors
/// What searching raises.
pub async fn curate(
    _actions: &ActionsRef,
    _phone: &PhoneRef,
    _query: &str,
    _text: &str,
    _declined: &[Track],
    _count: usize,
    _alone: bool,
) -> Result<Picked, SongError> {
    not_yet("G15", "curate")
}

/// The songs of an album in its order.
///
/// # Errors
/// What searching raises.
pub async fn album(_actions: &ActionsRef, _phone: &PhoneRef, _singer: &str, _title: &str) -> Result<Picked, SongError> {
    not_yet("G15", "album")
}

/// Returns once the searches for the songs that follow a named one are over (`_all_found`).
///
/// # Errors
/// When the wait cannot go on.
pub async fn all_found(_actions: &ActionsRef) -> Result<(), Stop> {
    not_yet("G15", "_all_found")
}

/// What was found for a request that was dropped is forgotten (`_forget_unfound`).
///
/// # Errors
/// When the wait cannot go on.
pub async fn forget_unfound(_actions: &ActionsRef, _turn: &TurnRef) -> Result<(), Stop> {
    not_yet("G15", "_forget_unfound")
}

/// Fetches a recording once, whoever asks for it meanwhile.
pub fn sound(_actions: &ActionsRef, _track_id: &str) {
    not_yet("G15", "sound")
}

/// The track with its recording, once per track and play; its lyrics may still be late.
///
/// # Errors
/// Why it cannot be had.
pub async fn ready(_actions: &ActionsRef, _track: Track) -> Result<Track, SongError> {
    not_yet("G15", "ready")
}

/// The track with its recording and its lyrics.
///
/// # Errors
/// Why it cannot be had.
pub async fn with_words(_actions: &ActionsRef, _track: Track) -> Result<Track, SongError> {
    not_yet("G15", "with_words")
}

/// Begins to look for the lyrics of a track (`_look_for_words`).
pub fn look_for_words(_actions: &ActionsRef, _track: &Track) -> Lyrics {
    not_yet("G15", "_look_for_words")
}

/// The track with its recording at `path`, and with its lyrics if they are found; else the stage is given them when
/// they are (`_with_recording`). `started`: when the fetch began.
pub fn with_recording(_actions: &ActionsRef, _track: Track, _path: &Path, _words: Lyrics, _started: f64) -> Track {
    not_yet("G15", "_with_recording")
}

/// The song as it has been made ready for the play that is coming (`_at_hand`).
#[must_use]
pub fn at_hand(_actions: &ActionsRef, _track_id: &str) -> Option<Track> {
    not_yet("G15", "_at_hand")
}

/// Puts a song on the stage (`_perform`).
pub fn perform(_actions: &ActionsRef, _device: &str, _track: Track, _anew: bool) {
    not_yet("G15", "_perform")
}

/// The stage begins with a song that is to come (`_stage_ahead`).
pub fn stage_ahead(_actions: &ActionsRef, _device: &str, _track: Track) {
    not_yet("G15", "_stage_ahead")
}

/// What was found for songs he did not hear after all is not kept (`_forget_unplayed`), but for `but`.
pub fn forget_unplayed(_actions: &ActionsRef, _but: &HashSet<String>) {
    not_yet("G15", "_forget_unplayed")
}

/// The song and, on the stage, its performance; one that cannot be fetched is left as it is.
///
/// # Errors
/// When the wait cannot go on.
pub async fn get_ready(_actions: &ActionsRef, _phone: &PhoneRef, _track: Track) -> Result<Track, Stop> {
    not_yet("G15", "get_ready")
}
