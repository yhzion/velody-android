//! An `asyncio.Future` of the loop thread: set once, read by whoever waits, as often as he likes.

use std::cell::OnceCell;

use velody_serve::{Cancel, Cancelled, until};

#[derive(Debug)]
pub struct Promise<T> {
    value: OnceCell<T>,
    set: Cancel,
}

impl<T> Default for Promise<T> {
    fn default() -> Self {
        Self { value: OnceCell::new(), set: Cancel::new() }
    }
}

impl<T> Promise<T> {
    /// `set_result` unless `done()`: the first value counts, and `false` says that this one did not.
    pub fn set(&self, value: T) -> bool {
        let first = self.value.set(value).is_ok();
        self.set.cancel();
        first
    }

    /// `result()` of one that is `done()`.
    pub fn get(&self) -> Option<&T> {
        self.value.get()
    }

    /// Awaiting it.
    ///
    /// # Errors
    ///
    /// When `cancel` comes before the value.
    pub async fn wait(&self, cancel: &Cancel) -> Result<&T, Cancelled> {
        until(cancel, self.set.cancelled()).await?;
        self.value.get().ok_or(Cancelled)
    }
}
