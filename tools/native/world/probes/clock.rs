//! Run under the preload with a moved clock: what Rust's std reads and how long its waits take in real time.
use std::sync::{Condvar, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The kernel's own count since boot, which the preload does not move.
fn ticks() -> f64 {
    let text = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
    text.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0.0)
}

fn real(wait: impl FnOnce()) -> f64 {
    let start = ticks();
    wait();
    ((ticks() - start) * 100.0).round() / 100.0
}

fn main() {
    let wait = Duration::from_millis(200);
    let wall = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    // An Instant says nothing by itself; its Debug form holds the seconds of the clock it was read from.
    let steady = format!("{:?}", Instant::now());
    let sleep = real(|| std::thread::sleep(wait));
    let park = real(|| std::thread::park_timeout(wait));
    let condvar = real(|| {
        let (lock, cond) = (Mutex::new(()), Condvar::new());
        if let Ok(held) = lock.lock() {
            drop(cond.wait_timeout(held, wait));
        }
    });
    let channel = real(|| {
        let (_keep, ends) = mpsc::sync_channel::<()>(1);
        let _ = ends.recv_timeout(wait);
    });
    println!(
        r#"{{"read": {{"time": {wall}, "steady": {steady:?}}}, "waits": {{"sleep": {sleep}, "park": {park}, "condvar": {condvar}, "channel": {channel}}}}}"#
    );
}
