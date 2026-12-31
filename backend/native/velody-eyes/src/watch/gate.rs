//! The voice and the pictures come first: beside this work she began to speak a quarter of a second later, and a picture took a
//! quarter longer.

use serde_json::Value;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};
use velody_logic::sys;

/// What is busy for longer hangs, or is no sentence and no picture, and is not waited for.
const MOST: Duration = Duration::from_secs(8);
/// The server that paints the pictures of the stage.
const PAINTER: u16 = 8188;

/// Closed while she speaks or a picture is painted.
#[derive(Default)]
pub(super) struct Gate {
    busy: Mutex<[bool; 2]>,
    calm: Condvar,
}

impl Gate {
    fn tell(&self, place: usize, busy: bool) {
        let mut held = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(one) = held.get_mut(place) {
            *one = busy;
        }
        drop(held);
        self.calm.notify_all();
    }

    pub(super) fn wait(&self) {
        let held = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        drop(self.calm.wait_while(held, |busy| busy.contains(&true)).unwrap_or_else(PoisonError::into_inner));
    }
}

/// Whether somebody is connected to the server that speaks. It says a sentence at a time and closes, so that is while it speaks.
fn spoken(port: u16, table: &str) -> bool {
    let place = format!(":{port:04X}");
    table.lines().any(|row| {
        let mut words = row.split_whitespace().skip(1);
        words.next().is_some_and(|here| here.ends_with(&place)) && words.nth(1) == Some("01")
    })
}

fn painted() -> Option<bool> {
    let patience = Duration::from_secs(2);
    let mut line = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, PAINTER)), patience).ok()?;
    line.set_read_timeout(Some(patience)).ok()?;
    line.set_write_timeout(Some(patience)).ok()?;
    line.write_all(format!("GET /queue HTTP/1.0\r\nHost: 127.0.0.1:{PAINTER}\r\n\r\n").as_bytes()).ok()?;
    let mut answer = String::new();
    line.take(1 << 24).read_to_string(&mut answer).ok()?;
    let (head, body) = answer.split_once("\r\n\r\n")?;
    head.split_whitespace().nth(1).filter(|status| status.starts_with('2'))?;
    let told: Value = serde_json::from_str(body).ok()?;
    told.get("queue_running").map(velody_logic::py::value::truthy)
}

/// Asks again and again, until nobody else holds the gate.
#[expect(clippy::disallowed_methods, reason = "a thread of its own, that does nothing else")]
fn give_way(gate: &Arc<Gate>, place: usize, pause: Duration, ask: impl Fn() -> bool) {
    let mut since: Option<Instant> = None;
    while Arc::strong_count(gate) > 2 {
        since = ask().then(|| since.unwrap_or_else(Instant::now));
        gate.tell(place, since.is_some_and(|since| since.elapsed() < MOST));
        std::thread::sleep(pause);
    }
}

pub(super) fn watched() -> Result<Arc<Gate>, String> {
    let port = sys::env_var("VELODY_DANCE_VOICE").ok().and_then(|port| port.trim().parse().ok()).unwrap_or(18765);
    let gate = Arc::new(Gate::default());
    let (voice, painter) = (Arc::clone(&gate), Arc::clone(&gate));
    let speaks = move || std::fs::read_to_string("/proc/net/tcp").is_ok_and(|table| spoken(port, &table));
    sys::thread_named("voice", move || give_way(&voice, 0, Duration::from_millis(30), speaks)).map_err(|why| why.to_string())?;
    let paints = || painted().unwrap_or(false);
    sys::thread_named("painter", move || give_way(&painter, 1, Duration::from_millis(60), paints)).map_err(|why| why.to_string())?;
    Ok(gate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_to_the_voice_is_a_sentence_and_a_listener_is_none() {
        let row = |port: &str, state: &str| {
            format!("  sl  local_address rem_address   st\n   0: 0100007F:{port} 0100007F:D431 {state} 00000000:0\n")
        };
        assert!(spoken(18765, &row("494D", "01")));
        assert!(!spoken(18765, &row("494D", "0A")));
        assert!(!spoken(18765, &row("494E", "01")));
    }
}
