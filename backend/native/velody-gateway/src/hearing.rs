//! G4, hearing: from frames to a request (`voice_gateway.py`): `on_audio` but for the refusal of half a sample
//! (`line`), `track_speech`, `early_check`, `hold_if_checked`, `early_watchdog`, `began`, `piece_begins`,
//! `piece_ends`, `close_speech`, `open_sentence`, `enqueue_segment`, `recognise`, `hearing`, `still_thinks`, `follow`,
//! `window`, `advance`, `hand_over`, `closing`, `take_back`, `take`, `on_user_text` and what stands around it, and the
//! workers `pump`, `ticker`, `hearing` with `guarded`. Needs `haru` (G2), `speak` (G3), `side_talk` (G5), `support`
//! (G18) and B1.

use velody_serve::{Task, Turnstile};

use crate::handover::{Frame, SentenceRef};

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
