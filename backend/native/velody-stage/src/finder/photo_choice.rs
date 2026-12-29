//! A second opinion on marks in public product thumbnails (`backend/stage/photo_choice.py`). `VELODY_CLEF_PHOTOS_TOKEN_FILE`
//! names the token file of the local Decisions bridge and so opts in; the bridge holds the provider credential. A busy bridge
//! check never queues another sheet.

use super::kit::{Kit, Wrong};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustix::fs::OFlags;
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;
use tokio::sync::{Semaphore, oneshot};
use tokio::time::{Instant, timeout_at};
use velody_logic::photo_choice as rules;
use velody_out::net::{self, Decode, Headers, HttpReq, HttpValue, Method, Redirects};

/// The loopback bridge.
pub(crate) const BRIDGE: &str = "http://127.0.0.1:8193/v1/systemone";

/// The one second look that may be in flight.
static SLOT: Semaphore = Semaphore::const_new(1);

/// The token file, when the second look is wanted.
pub(crate) fn token_file() -> Option<OsString> {
    std::env::var_os("VELODY_CLEF_PHOTOS_TOKEN_FILE").filter(|file| !file.is_empty())
}

fn token(file: &Path) -> io::Result<String> {
    let flags = i32::try_from((OFlags::NONBLOCK | OFlags::NOFOLLOW).bits()).map_err(io::Error::other)?;
    let held = File::options().read(true).custom_flags(flags).open(file)?;
    if !held.metadata()?.is_file() {
        return Err(io::Error::other("expected a token file"));
    }
    let mut raw = Vec::new();
    held.take(1025).read_to_end(&mut raw)?;
    let token = raw.trim_ascii();
    if token.is_empty() || raw.len() > 1024 || !token.iter().all(|&byte| byte == b' ' || byte.is_ascii_graphic()) {
        return Err(io::Error::other("invalid bridge credential"));
    }
    String::from_utf8(token.to_vec()).map_err(io::Error::other)
}

/// The bridge's opinion; `None` if it has none by `deadline`.
async fn second(bridge: &str, sheet: Vec<u8>, count: usize, file: OsString, deadline: Instant) -> Option<HashSet<i64>> {
    let asked = async {
        let token = token(Path::new(&file)).ok()?;
        let body = serde_json::to_vec(&rules::payload(&STANDARD.encode(&sheet), count)).ok()?;
        let mut headers = Headers::default();
        headers.set("Authorization", format!("Bearer {token}"));
        headers.set("Content-Type", "application/json");
        let request = HttpReq {
            url: bridge.to_owned().into(),
            method: Method::Post,
            headers,
            body: Some(body),
            timeout_s: deadline.saturating_duration_since(Instant::now()).as_secs_f64(),
            max_bytes: Some(rules::MAX_REPLY),
            redirects: Redirects::None,
            use_proxy: false,
            decode: Decode::Raw,
            error_body: false,
            ..HttpReq::default()
        };
        let answer = net::http(request).await.ok()?;
        let HttpValue::Raw(reply) = answer.value else { return None };
        if answer.status != 200 {
            return None;
        }
        rules::marks(&reply, count).map(|marked| marked.into_iter().collect())
    };
    // a reply that was already there is read before the timer is looked at
    timeout_at(deadline, asked).await.ok().flatten().filter(|_| Instant::now() <= deadline)
}

fn later(from: Instant, seconds: f64) -> Instant {
    from.checked_add(Duration::from_secs_f64(seconds)).unwrap_or(from)
}

type Usual = Result<HashSet<i64>, Wrong>;

fn heard(said: Result<Usual, oneshot::error::RecvError>) -> Usual {
    said.unwrap_or(Err(Wrong::Gone))
}

/// Whether the ordinary look answered and did not reject the first picture.
fn clear(said: Option<&Usual>) -> bool {
    matches!(said, Some(Ok(marked)) if !marked.contains(&1))
}

/// A clear first choice wins at once. A rejection of the first picture, or a slow answer, earns one more look within the
/// same budget.
#[expect(clippy::significant_drop_tightening, reason = "the slot is held until both looks are over")]
pub(crate) async fn product_marks(
    kit: &Rc<Kit>,
    bridge: String,
    file: OsString,
    sheet: Vec<u8>,
    count: usize,
    ordinary: impl Future<Output = Usual> + 'static,
) -> Usual {
    let slot = if (1..=rules::MOST_PICTURES).contains(&count) { SLOT.try_acquire().ok() } else { None };
    let Some(slot) = slot else { return ordinary.await };
    // Held until both looks are over, however this one ends.
    let slot = Rc::new(slot);
    let end = later(Instant::now(), rules::PATIENCE_S);
    let held = Rc::clone(&slot);
    let mut usual = kit.submit(None, async move {
        let said = ordinary.await;
        drop(held);
        said
    });
    let mut ready = timeout_at(later(Instant::now(), rules::HEAD_START_S), &mut usual).await.ok().map(heard);
    if clear(ready.as_ref())
        && let Some(said) = ready
    {
        return said;
    }
    let until = end.min(later(Instant::now(), rules::CLEF_LIMIT_S));
    let mut extra = kit.submit(None, async move {
        let said = second(&bridge, sheet, count, file, until).await;
        drop(slot);
        said
    });
    let mut opinion = None;
    if ready.is_none() {
        tokio::select! {
            biased; // both done at once: the ordinary look counts first
            said = &mut usual => ready = Some(heard(said)),
            said = &mut extra => opinion = Some(said.ok().flatten()),
            () = tokio::time::sleep_until(until) => {}
        }
        if clear(ready.as_ref())
            && let Some(said) = ready
        {
            return said;
        }
    }
    if opinion.is_none() {
        opinion = timeout_at(until, &mut extra).await.ok().map(|said| said.ok().flatten());
    }
    if let Some(Some(marked)) = opinion {
        return Ok(marked);
    }
    match ready {
        Some(said) => said,
        None => timeout_at(end, usual).await.map_or(Err(Wrong::Late), heard),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finder::kit::{Cutter, Places};
    use serde_json::json;
    use std::cell::{Cell, RefCell};
    use std::io::Write as _;
    use std::pin::Pin;
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::TcpListener;
    use velody_logic::sys;
    use velody_serve::{Clock, Stop};

    struct NoCutter;

    impl Cutter for NoCutter {
        fn cut(&self, photo: String, _patience_s: f64) -> Pin<Box<dyn Future<Output = Result<String, Stop>>>> {
            Box::pin(async move { Ok(photo) })
        }
    }

    type Reply = Rc<RefCell<(Duration, String)>>;

    /// A bridge that answers every request with `reply` after its delay, and counts those that carry the token.
    async fn bridge(reply: Reply) -> (String, Rc<Cell<usize>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}/v1/systemone", listener.local_addr().unwrap());
        let asked = Rc::new(Cell::new(0usize));
        let counted = Rc::clone(&asked);
        drop(sys::local(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let (delay, body) = reply.borrow().clone();
                let counted = Rc::clone(&counted);
                drop(sys::local(async move {
                    let mut rows = BufReader::new(stream);
                    let (mut line, mut length, mut authorized) = (String::new(), 0usize, false);
                    while line != "\r\n" {
                        line.clear();
                        rows.read_line(&mut line).await.unwrap();
                        let lower = line.to_ascii_lowercase();
                        if let Some(said) = lower.strip_prefix("content-length:") {
                            length = said.trim().parse().unwrap();
                        }
                        authorized |= lower.trim_end() == "authorization: bearer test-bridge-token";
                    }
                    let mut sent = vec![0; length];
                    rows.read_exact(&mut sent).await.unwrap();
                    counted.set(counted.get().saturating_add(usize::from(authorized)));
                    tokio::time::sleep(delay).await;
                    let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    // the asker may have gone
                    drop(rows.get_mut().write_all(answer.as_bytes()).await);
                }));
            }
        }));
        (at, asked)
    }

    fn decision(first: f64, second: f64) -> String {
        json!({"model": "clef-2-bf16", "answers": {"1": {"type": "noul", "noul": first}, "2": {"type": "noul", "noul": second}}})
            .to_string()
    }

    async fn after(seconds: f64, marked: &[i64]) -> Usual {
        tokio::time::sleep(Duration::from_secs_f64(seconds)).await;
        Ok(marked.iter().copied().collect())
    }

    /// The single slot is shared, so the cases run one after another.
    #[test]
    fn a_second_look_only_ever_overturns_a_rejection_with_a_clear_answer() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("token");
        std::fs::File::create(&file).unwrap().write_all(b"test-bridge-token\n").unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        tokio::task::LocalSet::new().block_on(&runtime, async move {
            let places = Places {
                materials: dir.path().into(),
                house: dir.path().into(),
                vendor: dir.path().into(),
                chat_url: String::new(),
                choice: dir.path().join("models.json"),
            };
            let kit = Kit::new(places, Clock::system(), Rc::new(NoCutter));
            let reply: Reply = Rc::new(RefCell::new((Duration::ZERO, decision(0.01, 0.99))));
            let (at, asked) = bridge(Rc::clone(&reply)).await;
            let ask = |ordinary| product_marks(&kit, at.clone(), file.clone().into(), b"sheet".to_vec(), 2, ordinary);
            let marked = |said: Usual| {
                let mut said: Vec<i64> = said.unwrap().into_iter().collect();
                said.sort_unstable();
                said
            };
            let idle = async || drop(SLOT.acquire().await.unwrap());

            assert_eq!(marked(ask(after(0.0, &[2])).await), [2]);
            assert_eq!(asked.get(), 0, "a clear first choice costs no second request");
            idle().await;

            assert_eq!(marked(ask(after(0.0, &[1])).await), [2], "a rejected first choice can be restored");
            assert_eq!(asked.get(), 1, "the bridge was asked once, with its token");
            idle().await;

            reply.borrow_mut().1 = decision(0.01, 0.45);
            assert_eq!(marked(ask(after(0.0, &[1])).await), [1], "doubt leaves the rejection");
            idle().await;

            reply.borrow_mut().0 = Duration::from_secs(4);
            let began = std::time::Instant::now();
            assert!(matches!(ask(after(5.0, &[])).await, Err(Wrong::Late)), "both looks share one deadline");
            assert!(began.elapsed() < Duration::from_millis(2850));
            let before = asked.get();
            assert_eq!(marked(ask(after(0.0, &[1])).await), [1], "a busy second look queues nothing");
            assert_eq!(asked.get(), before);
        });
    }
}
