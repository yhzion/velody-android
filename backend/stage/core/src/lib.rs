//! What the song screen works out for every frame, apart from drawing it: letters that fall, the fields of letters, and the liquid form
//! of Velody. The page reads and writes the numbers directly in this module's memory; `web/tumble.js`, `web/field.js` and
//! `web/liquid.js` give them names. Built with `tools/stage/core.sh`.
#![allow(
    unsafe_code,
    unreachable_pub,
    reason = "what the page calls, and the memory that it shares with this module"
)]
#![allow(
    clippy::arithmetic_side_effects,
    clippy::integer_division,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::chunks_exact_to_as_chunks,
    clippy::needless_range_loop,
    reason = "reckoning over grids of a fixed size for every frame; no state of a service, no file, no waiting"
)]
mod field;
mod form;
mod tumble;
