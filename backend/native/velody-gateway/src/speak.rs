//! G3, speaking and the sounds of the phone (`voice_gateway.py`): `address`, `play_frame`, `music_requested`,
//! `music_reported`, `video_reported`, `_sound`, `_sound_ended`, `ack`, `report`, `let_haru_finish`,
//! `let_boss_finish`, `haru_answers`, `out_of_patience`, `words_begin`, `speak`, `watch_remute`,
//! `mute_under_question`, `_speak_locked`, `play_clip`, `_stopped`, `was_noise`, `show_said` and the captions. Needs
//! `haru` (G2) and `speech` (G22), which call into it.

use velody_serve::Task;

use crate::spawn::TaskRef;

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
