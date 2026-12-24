//! What the song screen works out for every frame, apart from drawing it: letters that fall, the fields of letters, and the liquid form
//! of Velody. The page reads and writes the numbers directly in this module's memory; `web/tumble.js`, `web/field.js` and
//! `web/liquid.js` give them names. Built with `tools/stage/core.sh`.
mod field;
mod form;
mod tumble;
