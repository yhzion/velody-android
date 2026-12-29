use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use tokio::sync::Notify;

/// What a `put` into a full queue does.
#[derive(Clone, Copy, Debug)]
pub enum WhenFull {
    /// The new one is not taken in.
    Refuse,
    /// The one that waited longest makes room.
    DropOldest,
}

#[derive(Debug)]
struct Inner<T> {
    items: RefCell<VecDeque<T>>,
    news: Notify,
    room: usize,
}

/// `asyncio.Queue` of the loop thread. A clone is the same queue.
#[derive(Debug)]
pub struct Queue<T>(Rc<Inner<T>>);

impl<T> Clone for Queue<T> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

impl<T> Queue<T> {
    #[must_use]
    pub fn bounded(room: usize) -> Self {
        Self(Rc::new(Inner { items: RefCell::new(VecDeque::new()), news: Notify::new(), room }))
    }

    /// For the queues that have no bound today.
    #[must_use]
    pub fn unbounded() -> Self {
        Self::bounded(usize::MAX)
    }

    /// Never waits. Returns what a full queue does not keep, `item` or the oldest one, for the log.
    pub fn put(&self, item: T, when_full: WhenFull) -> Option<T> {
        let mut items = self.0.items.borrow_mut();
        let out = if items.len() < self.0.room {
            None
        } else {
            match when_full {
                WhenFull::Refuse => return Some(item),
                WhenFull::DropOldest => items.pop_front(),
            }
        };
        items.push_back(item);
        self.0.news.notify_one();
        out
    }

    /// Whether both are the same queue.
    #[must_use]
    pub fn is(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// `get_nowait()`.
    pub fn try_get(&self) -> Option<T> {
        self.0.items.borrow_mut().pop_front()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.items.borrow().is_empty()
    }

    /// Waits for the next one. A waiter that is dropped takes nothing with it: the next one is woken for it.
    pub async fn get(&self) -> T {
        loop {
            if let Some(item) = self.try_get() {
                return item;
            }
            self.0.news.notified().await;
        }
    }
}
