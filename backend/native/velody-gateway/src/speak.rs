//! G3, speaking and the sounds of the phone (`voice_gateway.py`): `address`, `play_frame`, `music_requested`,
//! `music_reported`, `video_reported`, `_sound`, `_sound_ended`, `ack`, `report`, `let_haru_finish`,
//! `let_boss_finish`, `haru_answers`, `out_of_patience`, `words_begin`, `speak`, `watch_remute`,
//! `mute_under_question`, `_speak_locked`, `play_clip`, `_stopped`, `was_noise`, `show_said` and the captions. Needs
//! `haru` (G2) and `speech` (G22), which call into it.

use std::rc::Rc;

use velody_serve::{Stop, Task, not_yet};

use crate::handover::Handed;
use crate::phone::PhoneRef;
use crate::spawn::TaskRef;
use crate::speech::Speech;

/// Of `Phone`, what only this slice reads and writes.
#[derive(Debug)]
pub struct State {
    /// The answer that waits for him to finish,
    pub waits: Option<TaskRef>,
    /// how long it has in all,
    pub waited_s: f64,
    /// and how long since words of his were recognised.
    pub wordless_s: f64,
    /// When the phone will have played the clips it has been sent.
    pub plays_until: f64,
    pub said_seq: u64,
    /// The wait that ends the muting for a sound that has stopped, for music
    pub music_ends: Option<Task>,
    /// and for video.
    pub video_ends: Option<Task>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            waits: None,
            waited_s: 0.0,
            wordless_s: 0.0,
            plays_until: f64::NEG_INFINITY,
            said_seq: 0,
            music_ends: None,
            video_ends: None,
        }
    }
}

/// `talk` has her voice until it is over.
///
/// # Errors
/// What speaking raises.
pub async fn address(_phone: &PhoneRef, _talk: &Rc<Speech>) -> Result<(), Stop> {
    not_yet("G3", "address")
}

/// Returns when she may speak: not into his sentence, nor between two halves of it. Words of his after
/// `unless_words_since` end the wait.
///
/// # Errors
/// When what she would answer is a half sentence.
pub async fn let_boss_finish(_phone: &PhoneRef, _unless_words_since: f64) -> Result<(), Stop> {
    not_yet("G3", "let_boss_finish")
}

/// A short word while an action is still running.
///
/// # Errors
/// What speaking raises.
pub async fn ack(_phone: &PhoneRef, _text: &str) -> Result<(), Stop> {
    not_yet("G3", "ack")
}

/// One frame of her voice in a speech, at the pace it is played; no sound of the room cuts it. False once she has been
/// stopped.
///
/// # Errors
/// What sending raises.
pub async fn play_frame(_phone: &PhoneRef, _audio: &[f32]) -> Result<bool, Stop> {
    not_yet("G3", "play_frame")
}

/// Makes her say `speech` exactly, then keeps the conversation going; false when the phone went away before all of it
/// was said.
///
/// # Errors
/// What speaking raises.
pub async fn report(_phone: &PhoneRef, _speech: &str, _again: bool, _passing: bool) -> Result<bool, Stop> {
    not_yet("G3", "report")
}

/// Whether Haru has begun to answer his last words.
///
/// # Errors
/// When the wait cannot go on.
pub async fn haru_answers(_phone: &PhoneRef) -> Result<bool, Stop> {
    not_yet("G3", "haru_answers")
}

/// False when the phone went away before all of `text` was said.
///
/// # Errors
/// What speaking raises.
pub async fn speak(_phone: &PhoneRef, _text: &str, _then_idle: bool, _reopen: bool) -> Result<bool, Stop> {
    not_yet("G3", "speak")
}

/// A song was just sent to the phone: the conversation closes before it starts.
///
/// # Errors
/// What muting raises.
pub async fn music_requested(_phone: &PhoneRef) -> Result<(), Stop> {
    not_yet("G3", "music_requested")
}

/// What the phone says of playback.
///
/// # Errors
/// What muting raises.
pub async fn music_reported(_phone: &PhoneRef, _playing: bool) -> Result<(), Stop> {
    not_yet("G3", "music_reported")
}

/// # Errors
/// What muting raises.
pub async fn video_reported(_phone: &PhoneRef, _playing: bool) -> Result<(), Stop> {
    not_yet("G3", "video_reported")
}

/// Shows his words at once, then the corrected sentence when it is ready.
///
/// # Errors
/// What sending raises.
pub async fn show_said(_phone: &PhoneRef, _text: &str, _handed: Option<Rc<Handed>>) -> Result<(), Stop> {
    not_yet("G3", "show_said")
}

/// Takes the caption down again: the words were not for her.
///
/// # Errors
/// What sending raises.
pub async fn unshow_said(_phone: &PhoneRef, _handed: Option<Rc<Handed>>) -> Result<(), Stop> {
    not_yet("G3", "unshow_said")
}
