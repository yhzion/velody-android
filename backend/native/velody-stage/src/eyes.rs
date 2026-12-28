//! S8, the phone's camera on a way (`eyes.py`).

use crate::state::Session;
use std::cell::RefCell;
use std::rc::Rc;
use velody_serve::socket::{Incoming, Sender};

/// The camera of one phone (`link`). Its pictures are read and dropped.
pub(crate) async fn link(_session: Rc<RefCell<Session>>, _ws: Sender, mut incoming: Incoming) {
    while incoming.recv().await.is_some() {}
}
