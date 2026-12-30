//! The voice gateway (`backend/voice_gateway.py`, `actions.py` and what they stand on), the frame of its port.
//!
//! All state lives on the loop thread (`velody_serve`): a [`phone::Phone`] for each line in a `Rc<RefCell<_>>`, the
//! [`device::DeviceContext`] that one phone's lines hand on, [`actions::Actions`] once for all. A borrow is one stretch
//! without an await. Tasks are started through [`spawn::Tasks`] alone. What the rules decide is
//! `velody_logic`; `design.md` section 5 says how a server hands them its state.
//!
//! One file for each slice of the port (`slices.md`): a slice writes its own, and a field that it alone uses goes
//! there.

// the frame: what more than one slice reads or writes
pub mod config;
pub mod deps;
pub mod device;
pub mod gateway;
pub mod handover;
pub mod log;
pub mod passed;
pub mod phone;
pub mod promise;
pub mod shared;
pub mod spawn;
// G1
pub mod access;
pub mod accounts;
pub mod acts;
mod android_tasks;
pub mod line;
pub mod server;
// G2, G3, G4, G5
pub mod hearing;
pub mod modes;
pub mod question;
pub mod side_talk;
pub mod speak;
// what G22 and G28 reach around them
pub mod around;
// G6, G7
pub mod answer;
// G8 to G17
pub mod actions;
// G18 to G22
pub mod agent_jobs;
pub mod job_queue;
pub mod speech;
pub mod stage_link;
pub mod support;
// G23 to G28
pub mod dev;
pub mod navigation;
pub mod observer;
pub mod teaching;
