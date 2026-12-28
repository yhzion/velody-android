//! What the Python backend works out, apart from Python. No Python here, so the queue service uses it too.
#![allow(
    clippy::map_err_ignore,
    clippy::match_wildcard_for_single_variants,
    clippy::wildcard_enum_match_arm,
    reason = "pure reckoning over JSON, judged by its kept cases: what is no text or no number is one case, and an error has one kind for its caller"
)]
pub mod access;
pub mod actions;
pub mod agent_acts;
pub mod agent_box;
pub mod answer;
pub mod atmosphere;
pub mod booked;
pub mod calendars;
pub mod cards;
pub mod cast;
pub mod charts;
pub mod company_calendar;
pub mod consent;
pub mod cues;
pub mod dev_loop;
pub mod director;
pub mod editions;
pub mod eyes;
pub mod figures;
pub mod foresight;
pub mod handover;
pub mod lesson;
#[cfg(feature = "line")]
pub mod line;
pub mod lookup;
pub mod memory;
pub mod model_choice;
pub mod music;
pub mod navigation;
pub mod paper;
pub mod performance;
pub mod phrases;
pub mod point_dance;
pub mod premium_scout;
pub mod private_read;
pub mod prompts;
pub mod py;
pub mod recall;
pub mod rex_observer;
pub mod roles;
pub mod side_talk;
pub mod sing_along;
pub mod song_concept;
pub mod song_library;
pub mod song_space;
pub mod song_styles;
pub mod speech;
pub mod stage_link;
pub mod streams;
pub mod support;
#[cfg(feature = "line")]
pub mod sys;
pub mod type_direction;
pub mod voice_gateway;
pub mod weather;
