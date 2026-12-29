//! What Python's own `re`, `str`, `float` and `json` do, under their names, where Rust does something else.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::integer_division,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::wildcard_enum_match_arm,
    clippy::match_wildcard_for_single_variants,
    reason = "pure Python-value reckoning; offsets and numbers are bounded by the input text and the parity tests"
)]

#[rustfmt::skip]
mod chars;
pub mod date;
pub mod diff;
pub mod json;
pub mod num;
pub mod os;
pub mod raised;
pub mod re;
pub mod text;
pub mod url;
pub mod value;
