//! S19, models in 3D and the headless browser: the rest of `finder.py`.
#![allow(unused_variables, dead_code, reason = "declared signatures: the slice takes this away with its marks")]

use crate::state::Stage;
use std::cell::RefCell;
use std::rc::Rc;
use velody_logic::director::Object;
use velody_serve::{Cancel, Stop, not_yet};

/// A ready public 3D model of exactly this thing, with its poster.
pub(crate) async fn solid(stage: &Rc<RefCell<Stage>>, name_en: String, name_ko: String, cancel: &Cancel) -> Result<Option<Object>, Stop> {
    not_yet("S19", "solid")
}
