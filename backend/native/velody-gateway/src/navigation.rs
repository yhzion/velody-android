//! G28, the way he is on (`navigation.py`). Needs `speak` (G3), `stage_link` (G19), O11 and the actions, which call
//! into it.

/// The guide of the ways of all phones. Its fields and course come with G28.
#[derive(Debug)]
pub struct Navigator {}

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct Context {
    /// The phone said in `hello` that it can follow a way.
    pub can_follow: bool,
}
