//! What Python's own `re`, `str`, `float` and `json` do, under their names, where Rust does something else.

#[rustfmt::skip]
mod chars;
#[allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
pub mod num;
#[allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
pub mod re;
#[allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
pub mod text;
