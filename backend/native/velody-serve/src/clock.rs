use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rustix::time::{ClockId, clock_gettime};
use tokio::time::{Instant, error::Elapsed};
use velody_logic::sys;

/// The time, handed to whoever needs it. Waiting and `mono` follow tokio's time, so a test that has paused it moves
/// them with `tokio::time::advance`. The wall clock is apart: it may be set, forward or back.
#[derive(Clone, Debug)]
pub struct Clock {
    began: Instant,
    /// What `mono` said at `began`.
    mono: f64,
    /// What `wall` said at `began`, of a clock that is moved by hand; `None`: the system's.
    wall: Option<f64>,
    /// How far the wall clock has been set since, as the bits of an `f64`.
    jumped: Arc<AtomicU64>,
}

impl Clock {
    /// The clocks Python reads. `mono` is far from zero, as `time.monotonic()` is: the Python takes 0.0 for "long ago".
    #[must_use]
    pub fn system() -> Self {
        let at = clock_gettime(ClockId::Monotonic);
        Self::new(at.tv_sec as f64 + at.tv_nsec as f64 * 1e-9, None)
    }

    /// For a test: both clocks begin where it says and move only with tokio's paused time and `jump`.
    #[must_use]
    pub fn by_hand(mono: f64, wall: f64) -> Self {
        Self::new(mono, Some(wall))
    }

    fn new(mono: f64, wall: Option<f64>) -> Self {
        Self { began: Instant::now(), mono, wall, jumped: Arc::default() }
    }

    /// `time.monotonic()`.
    #[must_use]
    pub fn mono(&self) -> f64 {
        self.mono + self.began.elapsed().as_secs_f64()
    }

    /// `time.time()`.
    #[must_use]
    pub fn wall(&self) -> f64 {
        self.wall.map_or_else(sys::wall_secs, |wall| wall + self.began.elapsed().as_secs_f64())
            + f64::from_bits(self.jumped.load(Ordering::Relaxed))
    }

    /// Sets the wall clock of this and of every clone, as a person or the network does; `mono` does not move.
    pub fn jump(&self, seconds: f64) {
        let was = f64::from_bits(self.jumped.load(Ordering::Relaxed));
        self.jumped.store((was + seconds).to_bits(), Ordering::Relaxed);
    }

    /// `asyncio.sleep`: with nothing to wait for it lets the others run once.
    pub async fn sleep(&self, seconds: f64) {
        if seconds > 0.0 {
            tokio::time::sleep(span(seconds)).await;
        } else {
            tokio::task::yield_now().await;
        }
    }

    /// Sleeps until `mono` says `at`.
    pub async fn sleep_until(&self, at: f64) {
        self.sleep(at - self.mono()).await;
    }

    /// Gives `future` so long. When the time is up it is dropped: for a single wait, see the head of the crate.
    pub async fn timeout<F: Future>(&self, seconds: f64, future: F) -> Result<F::Output, Elapsed> {
        tokio::time::timeout(span(seconds), future).await
    }
}

fn span(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds.max(0.0)).unwrap_or(Duration::MAX)
}
