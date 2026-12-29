use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

#[derive(Debug, Default)]
struct Line {
    next: u64,
    /// Places in the order they were taken; the first one has the turn, or gets it when it is asked.
    waiting: VecDeque<(u64, Option<Waker>)>,
    /// The place that has been given the turn.
    taken: Option<u64>,
}

/// A fair lock of the loop thread. The place is taken at the call, not when the future is first asked, so the order
/// is that of the calls and not the one in which tokio runs the tasks. A clone is the same lock.
#[derive(Clone, Debug, Default)]
pub struct Turnstile(Rc<RefCell<Line>>);

impl Turnstile {
    /// Takes a place now; the future waits until it is at the front. Dropping the future, or the turn it gives,
    /// leaves the place. The turn may be held across awaits.
    pub fn enter(&self) -> impl Future<Output = Turn> + use<> {
        let turn = {
            let mut line = self.0.borrow_mut();
            let place = line.next;
            line.next = place.wrapping_add(1);
            line.waiting.push_back((place, None));
            Turn { line: Rc::clone(&self.0), place }
        };
        async move {
            poll_fn(|cx| turn.front(cx)).await;
            turn
        }
    }

    /// `Lock.locked()`: someone has the turn. Not between two of them, while the next one has yet to take it.
    #[must_use]
    pub fn locked(&self) -> bool {
        self.0.borrow().taken.is_some()
    }
}

/// The turn, until it is dropped.
#[derive(Debug)]
pub struct Turn {
    line: Rc<RefCell<Line>>,
    place: u64,
}

impl Turn {
    fn front(&self, cx: &Context<'_>) -> Poll<()> {
        let mut line = self.line.borrow_mut();
        match line.waiting.binary_search_by_key(&self.place, |&(place, _)| place) {
            Ok(0) => {
                line.taken = Some(self.place);
                Poll::Ready(())
            }
            Ok(at) => {
                if let Some((_, waker)) = line.waiting.get_mut(at) {
                    *waker = Some(cx.waker().clone());
                }
                Poll::Pending
            }
            // A place is in the line as long as its turn lives.
            Err(_) => Poll::Pending,
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let next = {
            let mut line = self.line.borrow_mut();
            let Ok(at) = line.waiting.binary_search_by_key(&self.place, |&(place, _)| place) else { return };
            line.waiting.remove(at);
            line.taken.take_if(|place| *place == self.place);
            // The new first one is woken; one that was never asked finds itself at the front when it is.
            if at == 0 { line.waiting.front_mut().and_then(|(_, waker)| waker.take()) } else { None }
        };
        if let Some(waker) = next {
            waker.wake();
        }
    }
}
