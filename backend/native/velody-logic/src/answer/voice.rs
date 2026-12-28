//! What a `Voice` knows of its own words without making a sound.

use super::{Line, SAY_CHARS};
use crate::phrases;

/// The task that speaks, as those that wait for it see it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Task {
    pub done: bool,
    pub cancelled: bool,
    pub failed: bool,
    /// Whether he has had it all; `None` for a task that came to nothing of the kind.
    pub result: Option<bool>,
}

/// What a phone was given to say: how it stands in its conversation, and how often it stood there before.
#[derive(Clone, Debug)]
pub struct Given {
    pub transcript: Vec<(String, Line)>,
    pub line: (String, String),
    pub before: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Voice {
    /// Characters taken on.
    pub said: i64,
    /// The last sentence taken on.
    pub last: String,
    pub ready: Vec<String>,
    pub closed: bool,
    /// Whether the speaker has been woken for something new.
    pub changed: bool,
    pub task: Option<Task>,
    pub line: Option<Given>,
}

impl Voice {
    /// Where the conversation holds these words since they were given to the phone.
    #[must_use]
    pub fn spoken(&self) -> Vec<usize> {
        let Some(given) = &self.line else { return Vec::new() };
        let (role, line) = &given.line;
        let found: Vec<usize> =
            given.transcript.iter().enumerate().filter(|(_, (who, said))| who == role && said.text == *line).map(|(at, _)| at).collect();
        // Python's `found[before:]`
        let count = i64::try_from(found.len()).unwrap_or(i64::MAX);
        let from = if given.before < 0 { count.saturating_add(given.before).max(0) } else { given.before };
        found.into_iter().skip(usize::try_from(from).unwrap_or(usize::MAX)).collect()
    }

    /// Whether any of it has sounded; `None` when none has and no task was ever started.
    #[must_use]
    pub fn begun(&self) -> Option<bool> {
        if !self.spoken().is_empty() {
            return Some(true);
        }
        self.task.map(|task| task.done && !task.cancelled)
    }

    /// Whether he has heard it, but for its last word at most. What Haru says herself does not stand there, and is not cut
    /// by a sound. `None`: the task's own answer, which it has not got.
    #[must_use]
    pub fn whole(&self) -> Option<bool> {
        if let Some((_, said)) = self.spoken().last().and_then(|&at| self.line.as_ref()?.transcript.get(at)) {
            let head = said.text.rsplit_once(' ').map_or("", |(head, _)| head);
            return Some(said.heard().contains(head));
        }
        match self.task {
            Some(Task { done: true, cancelled: false, failed: false, result }) => result,
            _ => Some(false),
        }
    }

    /// Takes a sentence on; whether it was taken. The caller then wakes the speaker or starts it.
    pub fn add(&mut self, phrases: &phrases::Patterns, sentence: &str) -> bool {
        let sentence: String = phrases.spoken(sentence).chars().take(SAY_CHARS).collect();
        let long = i64::try_from(sentence.chars().count()).unwrap_or(i64::MAX);
        let limit = i64::try_from(SAY_CHARS).unwrap_or(i64::MAX);
        if self.closed || sentence.is_empty() || sentence.contains("{\"") || self.said != 0 && self.said.saturating_add(long) > limit {
            return false;
        }
        self.said = self.said.saturating_add(long);
        self.last.clone_from(&sentence);
        self.ready.push(sentence);
        self.changed = true;
        true
    }

    pub fn close(&mut self) {
        self.closed = true;
        self.changed = true;
    }

    /// Nothing more of this is wanted; words already being spoken end by themselves.
    pub fn discard(&mut self) {
        self.ready.clear();
        self.close();
    }
}
