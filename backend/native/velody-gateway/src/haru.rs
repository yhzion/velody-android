//! G2, the modes of a phone and, when it is ported, the Haru conversation (`voice_gateway.py`): `lyrics_now`, `as_wav`,
//! `goes_silent`, `may_speak`, `set_state`, `set_mode`, `mute`, `fall_silent`, `transcript_text`, `boss_context`,
//! `open_haru`, `resume_session`, `close_haru`, `hold_haru`, `rest`, `release_haru`, `addressed`, `distill`. The
//! state queries of the Python are in `phone`. Needs `speak` (G3), `hearing` (G4), `support` (G18) and `speech` (G22),
//! which call into it.

/// Of `Phone`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct State {
    /// An action asked to hold the conversation (#87).
    pub holding: bool,
    /// Whether the conversation was open when she fell silent for conversation support.
    pub open_before: bool,
}
