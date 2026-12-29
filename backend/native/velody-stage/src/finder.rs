//! S18 and S19, the finder (`finder.py`). Names decide what is considered, eyes decide what is taken: a candidate must carry
//! the name in its own title, and a vision model must then recognise the thing in it. Finding nothing is an answer.
//! Addresses come from strangers' pages: every fetch goes through `velody_out::net::stranger`.

pub(crate) mod kit;
mod photo_choice;
pub(crate) mod photos;
pub(crate) mod prepare;
pub(crate) mod solid;
mod staged;
pub(crate) mod studio;

pub(crate) use kit::Process;
