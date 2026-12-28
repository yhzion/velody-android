//! S8, the phone's screen and sound on their way to the slides (`cast.py`).

use crate::state::Stage;
use std::cell::RefCell;
use std::rc::Rc;
use velody_serve::socket::{Incoming, Sender};

/// What one device casts.
#[derive(Default)]
pub(crate) struct Cast {
    pub rules: velody_logic::cast::Cast,
    /// The line of the phone's app, and that of the tool that stands in for it.
    pub app: Option<Sender>,
    pub tool: Option<Sender>,
}

impl Cast {
    /// Whether it is on the slides now: somebody sends and somebody receives.
    pub(crate) fn under_way(&self) -> bool {
        !self.rules.receivers.is_empty() && (self.tool.is_some() || self.app.is_some())
    }
}

/// One socket of `/cast` whose query names a device (`link`). Its messages are read and dropped.
pub(crate) async fn link(_stage: Rc<RefCell<Stage>>, _ws: Sender, mut incoming: Incoming, _query: &[u8]) {
    while incoming.recv().await.is_some() {}
}
