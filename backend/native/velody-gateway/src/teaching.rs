//! G28, a lesson he is given (`teaching.py`). Needs `speak` (G3), `stage_link` (G19), O11 and the actions, which call
//! into it.

use crate::phone::PhoneRef;

/// One lesson on one phone. Here is what the actions read of it; the rest comes with G28.
pub struct Teaching {
    pub session: PhoneRef,
    pub moment: String,
    pub ask: String,
    /// When it is ready, its title and the key it is kept by.
    pub title: String,
    pub key: String,
    pub preparing: bool,
}
