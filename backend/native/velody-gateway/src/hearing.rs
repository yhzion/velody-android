//! G4, hearing: from frames to a request (`voice_gateway.py`): `on_audio` but for the refusal of half a sample
//! (`line`), `track_speech`, `early_check`, `hold_if_checked`, `early_watchdog`, `began`, `piece_begins`,
//! `piece_ends`, `close_speech`, `open_sentence`, `enqueue_segment`, `recognise`, `hearing`, `still_thinks`, `follow`,
//! `window`, `advance`, `hand_over`, `closing`, `take_back`, `take`, `on_user_text` and what stands around it, and the
//! workers `pump`, `ticker`, `hearing` with `guarded`. Needs `haru` (G2), `speak` (G3), `side_talk` (G5), `support`
//! (G18) and B1.

use std::rc::Rc;

use velody_serve::socket::Bytes;
use velody_serve::{Stop, Task, Turnstile, not_yet};

use crate::config::Config;
use crate::handover::{Frame, SentenceRef};
use crate::phone::PhoneRef;

/// Of `Phone`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct State {
    /// `FrameAssembler`: the samples that do not fill a frame yet.
    pub uplink: Vec<f32>,
    /// What he has said of the utterance that is open, for the looks ahead,
    pub speech: Vec<Frame>,
    pub speech_frames: usize,
    /// the frame the last look ahead went out on,
    pub early_frame: usize,
    /// and the look that is under way.
    pub early_task: Option<Task>,
    /// Requests are taken up in the order he said them, however long one takes.
    pub turns: Turnstile,
    /// The sentence in a tap that is a request by now, and since when.
    pub whole_since: Option<(SentenceRef, f64)>,
    /// Frames of his segment heard while music or a video played.
    pub sound_frames: u32,
    /// His voiced frames since the utterance began.
    pub voiced_frames: u32,
}

/// One message of sound from the phone.
///
/// # Errors
/// On half a sample, and what hearing it raises.
pub async fn on_audio(_phone: &PhoneRef, _sound: Bytes) -> Result<(), Stop> {
    not_yet("G4", "on_audio")
}

/// Hands over what he said so far as it is.
pub fn close_speech(_phone: &PhoneRef) {
    not_yet("G4", "close_speech")
}

/// He cannot go on. `line_lost`: the line has dropped, and a request he had finished is still carried out.
///
/// # Errors
/// What taking it back raises.
pub async fn sentence_ends(_phone: &PhoneRef, _line_lost: bool) -> Result<(), Stop> {
    not_yet("G4", "sentence_ends")
}

/// Words that did not come through the microphone, handled as if he had said them; `touched`: a button of the screen.
///
/// # Errors
/// What the request raises.
pub async fn unheard(_phone: &PhoneRef, _text: &str, _touched: bool) -> Result<(), Stop> {
    not_yet("G4", "unheard")
}

/// His words for an action, done beside the talk.
///
/// # Errors
/// What the request raises.
pub async fn act(_phone: &PhoneRef, _text: &str) -> Result<(), Stop> {
    not_yet("G4", "act")
}

/// Recognition: a WAV file in, the words out. `words`: what is likely to be said; `private`.
///
/// # Errors
/// When the ear does not answer.
pub async fn stt_transcribe(_config: &Config, _wav: Vec<u8>, _words: &str, _private: bool) -> Result<String, Stop> {
    not_yet("G4", "stt_transcribe")
}

/// The same for conversation support.
///
/// # Errors
/// When the ear does not answer.
pub async fn overhear(_config: &Config, _wav: Vec<u8>, _words: &str) -> Result<String, Stop> {
    not_yet("G4", "overhear")
}

/// `text` in her voice.
///
/// # Errors
/// When the voice does not answer.
pub async fn tts_synthesize(_config: &Config, _text: &str) -> Result<Rc<[f32]>, Stop> {
    not_yet("G4", "tts_synthesize")
}
