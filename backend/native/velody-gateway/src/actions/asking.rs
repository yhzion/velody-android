//! G12, one thing at a time with him (`actions.py`): `put`, `in_line`, `_work_line`, `_keep`, `_let_go`, `back`,
//! `offer_for`, `undecided`, `_ask`, `_take_the_floor`, `reader`, `_read_out`, `_settled`, `by_button`, `go_on`,
//! `carry_out`, `offer`, `entrust`. Needs G8 and `speak` (G3).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use velody_serve::{Stop, Task};

use crate::answer::Question;
use crate::deps::Later;
use crate::phone::PhoneRef;

/// What settles something with him, when it is its turn.
pub type Settle = Box<dyn FnOnce() -> Later<Result<(), Stop>>>;

/// What waits to be settled: the question it is about, if it is about one, and what does it.
pub type InLine = (Option<Rc<RefCell<Question>>>, Settle);

/// Of `Actions`, what only this slice reads and writes.
#[derive(Default)]
pub struct State {
    /// What is to be settled with him, one after the other, by device.
    pub line: HashMap<String, VecDeque<InLine>>,
    /// The task that works through the line of a device.
    pub asker: HashMap<String, Task>,
    /// The session whose turn is kept from a reply until what follows it has been said, by device.
    pub kept: HashMap<String, PhoneRef>,
}
