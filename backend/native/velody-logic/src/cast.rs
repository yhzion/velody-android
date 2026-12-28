//! What the relay of the phone's screen keeps and hands on, from `backend/stage/cast.py`. The sockets are the service's: these rules
//! only fill each receiver's line and keep what one that comes late needs to begin.

use crate::py::json;
use std::collections::VecDeque;
use std::sync::Arc;

/// The kinds of a binary message, its first byte: video settings, a whole picture, what changed in it, sound settings, sound.
const VIDEO: u8 = 1;
const WHOLE: u8 = 2;
const PART: u8 = 3;
const TUNE: u8 = 4;
const SOUND: u8 = 5;
/// Kind and time.
const HEAD: usize = 9;
/// A receiver that has this much waiting is too slow for the pictures: it begins anew with the next whole one.
const LATE: usize = 3_000_000;
/// A text that is longer is none of the phone's or the slides' (the real ones are a few dozen bytes).
const TEXT: usize = 4096;
/// Of the answers of the clock, a waiting receiver keeps this many; of `state` and `quiet` the newest.
const CLOCKS: usize = 16;
/// What a receiver may tell the phone, and what the phone may tell the receivers.
const ASKED: [&str; 3] = ["hears", "key", "clock"];
const ANSWERED: [&str; 3] = ["state", "quiet", "clock"];

/// A binary message, shared by all who get it.
pub type Frame = Arc<[u8]>;

/// What waits in a receiver's line, and what comes from the phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Frame(Frame),
    /// A text under the kind it says of itself, of which only the newest few wait.
    Text(String, Arc<str>),
}

/// The kind a text of the phone or the slides says it is of, when it is one of `kinds`; a longer text is none of theirs.
fn kind_in(raw: &str, kinds: [&'static str; 3]) -> Option<&'static str> {
    if raw.chars().nth(TEXT).is_some() {
        return None;
    }
    let kind = json::parse(raw)?.get("type")?.render()?;
    kinds.into_iter().find(|k| kind.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) == Some(k))
}

/// What a receiver asks of the phone, when it is a text that is handed on.
pub fn asked(raw: &str) -> Option<&'static str> {
    kind_in(raw, ASKED)
}

/// Python fell over a binary message with nothing in it.
#[derive(Debug, PartialEq, Eq)]
pub struct Empty;

fn kind_of(m: &[u8]) -> Result<u8, Empty> {
    m.first().copied().ok_or(Empty)
}

/// A window of the slides: a line of its own, so that one that is slow holds back nobody else, and not the phone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Receiver {
    pub line: VecDeque<Said>,
    /// The bytes of the pictures and sound in the line.
    pub weight: usize,
    /// Pictures are dropped until a new beginning.
    pub lost: bool,
    /// There is something to send.
    pub more: bool,
    /// It has no whole picture yet: what changed in one is of no use to it.
    pub bare: bool,
}

impl Receiver {
    /// Texts of a kind stay in the order of their last words.
    pub fn put(&mut self, said: Said) {
        match &said {
            Said::Frame(m) => self.weight = self.weight.saturating_add(m.len()),
            Said::Text(kind, _) => {
                let same = |x: &Said| matches!(x, Said::Text(had, _) if had == kind);
                let cap = if kind == "clock" { CLOCKS } else { 1 };
                let mut over = self.line.iter().filter(|x| same(x)).count().saturating_add(1).saturating_sub(cap);
                self.line.retain(|x| {
                    let goes = over > 0 && same(x);
                    over = over.saturating_sub(usize::from(goes));
                    !goes
                });
            }
        }
        self.line.push_back(said);
        self.more = true;
    }

    /// What is said stays: it is small, and it is about now.
    pub fn drop_pictures(&mut self) {
        self.line.retain(|m| !matches!(m, Said::Frame(_)));
        (self.weight, self.lost) = (0, true);
    }
}

/// What one device casts, as far as it is kept, and its receivers, of which the newest is the last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cast {
    pub receivers: Vec<Receiver>,
    /// The last `state` and `quiet`, as they were said.
    pub sending: Option<Arc<str>>,
    pub quiet: Option<Arc<str>>,
    /// The last settings of each.
    pub video: Option<Frame>,
    pub tune: Option<Frame>,
    /// The last whole picture and all of it that follows.
    pub tail: Vec<Frame>,
    pub weight: usize,
    /// The last receiver has gone: what is on its way from the phone is not kept.
    pub idle: bool,
}

impl Cast {
    /// What the sender that counted before had said is no more.
    pub fn forget(&mut self) {
        (self.sending, self.quiet, self.video, self.tune) = (None, None, None, None);
        self.tail.clear();
        self.weight = 0;
    }

    /// A binary message of the sender that counts.
    pub fn take_frame(&mut self, m: &Frame) -> Result<(), Empty> {
        if m.len() >= HEAD && (VIDEO..=SOUND).contains(&kind_of(m)?) {
            self.keep(m)?;
            self.tell_receivers(&Said::Frame(m.clone()))?;
        }
        Ok(())
    }

    /// A text of the sender that counts.
    pub fn take_text(&mut self, raw: &str) -> Result<(), Empty> {
        let Some(kind) = kind_in(raw, ANSWERED) else { return Ok(()) };
        let raw: Arc<str> = raw.into();
        match kind {
            "state" => self.sending = Some(raw.clone()),
            "quiet" => self.quiet = Some(raw.clone()),
            _ => {}
        }
        self.tell_receivers(&Said::Text(kind.to_owned(), raw))
    }

    /// What a receiver that comes late is given.
    pub fn keep(&mut self, m: &Frame) -> Result<(), Empty> {
        match kind_of(m)? {
            TUNE => self.tune = Some(m.clone()),
            // a new size ends the pictures of the old one
            VIDEO => {
                self.video = Some(m.clone());
                self.tail.clear();
                self.weight = 0;
            }
            _ if self.idle => {}
            WHOLE => {
                self.tail = vec![m.clone()];
                self.weight = m.len();
            }
            // what follows a whole picture
            _ if !self.tail.is_empty() => {
                self.tail.push(m.clone());
                self.weight = self.weight.saturating_add(m.len());
                if self.weight > LATE {
                    // the phone gives no whole picture: none is better than a pile that never ends
                    self.tail.clear();
                    self.weight = 0;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn tell_receivers(&mut self, said: &Said) -> Result<(), Empty> {
        let frame = match said {
            Said::Frame(m) => Some((m, kind_of(m)?)),
            Said::Text(..) => None,
        };
        let begins = frame.is_some_and(|(_, kind)| kind == VIDEO || kind == WHOLE);
        for r in &mut self.receivers {
            if let Some((_, kind)) = frame
                && (r.lost && !begins || r.bare && kind == PART)
            {
                continue;
            }
            r.bare = r.bare && !begins;
            if let Some((m, kind)) = frame
                && begins
                && (r.lost || r.weight.saturating_add(m.len()) > LATE)
            {
                // it begins anew, with the settings that it has not got
                r.drop_pictures();
                r.lost = false;
                let settings =
                    if kind == VIDEO { [None, Some(m), self.tune.as_ref()] } else { [self.video.as_ref(), self.tune.as_ref(), Some(m)] };
                for settings in settings.into_iter().flatten().filter(|s| !s.is_empty()) {
                    r.put(Said::Frame(settings.clone()));
                }
                continue;
            }
            r.put(said.clone());
            if r.weight > LATE {
                r.drop_pictures();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Cast, Frame, LATE, Receiver, Said};

    // The judge cannot write down a line that Python has made anew (a `deque`), so what is dropped is pinned here.
    #[test]
    fn a_receiver_too_far_behind_begins_anew_with_the_settings() {
        let frame = |kind: u8| -> Frame { [kind, 0, 0, 0, 0, 0, 0, 0, 0].into() };
        let text = Said::Text("state".to_owned(), "{}".into());
        let late = Receiver { line: [Said::Frame(frame(3)), text.clone()].into(), weight: LATE, ..Receiver::default() };
        let mut cast = Cast { receivers: vec![late], video: Some(frame(1)), tune: Some(frame(4)), ..Cast::default() };
        assert_eq!(cast.tell_receivers(&Said::Frame(frame(2))), Ok(()));
        let line = [text.clone(), Said::Frame(frame(1)), Said::Frame(frame(4)), Said::Frame(frame(2))];
        assert_eq!(
            cast.receivers.first().map(|r| (r.line.iter().cloned().collect::<Vec<_>>(), r.lost, r.weight)),
            Some((line.to_vec(), false, 27))
        );
        // a change that tips the scale drops the pictures and waits for a whole one
        cast.receivers.iter_mut().for_each(|r| r.weight = LATE);
        assert_eq!(cast.tell_receivers(&Said::Frame(frame(5))), Ok(()));
        assert_eq!(
            cast.receivers.first().map(|r| (r.line.iter().cloned().collect::<Vec<_>>(), r.lost, r.weight)),
            Some((vec![text], true, 0))
        );
    }
}
