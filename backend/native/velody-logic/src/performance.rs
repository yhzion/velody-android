//! What a performance works out about its song, from `backend/stage/performance.py`: the sections and scenes, the clock, the lines
//! that go to the page, and what of all that still holds when something new is heard or wished. Tasks and the page are the service's.

use crate::cues;
use crate::py::{num, value};
use crate::sing_along::{self, Beats, Line, Moment, Turn};
use crate::song_space::{self, Lyric, Nullable, Scene, Sheet, Text};
use crate::type_direction::{self, SongTitle, TypeError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub type Object = Map<String, Value>;
/// Where each verse begins, and the numbers of its lines.
type Verses = (Vec<Option<f64>>, Vec<Vec<i64>>);

/// What the camera reaches sooner stays as it is: the page has it built already.
const AHEAD_S: f64 = 14.0;
/// What is heard this much ahead of the camera, or earlier, has been seen.
const SEEN_S: f64 = 2.0;
/// So much time before the first line is enough to read the title.
const TITLE_S: f64 = 4.0;
/// A line that begins a breath before the bar belongs to what follows.
const BREATH_S: f64 = 0.6;

/// What Python would fall over with.
#[derive(Debug)]
pub enum Fault {
    Key,
    Type,
    Value,
    Index,
    Overflow,
    Attribute,
    Memory,
    Space(song_space::Fault),
    Sing(sing_along::Fault),
    Letters(TypeError),
}
impl From<song_space::Fault> for Fault {
    fn from(error: song_space::Fault) -> Self {
        Self::Space(error)
    }
}
impl From<sing_along::Fault> for Fault {
    fn from(error: sing_along::Fault) -> Self {
        Self::Sing(error)
    }
}
impl From<TypeError> for Fault {
    fn from(error: TypeError) -> Self {
        Self::Letters(error)
    }
}
pub type Result<T, E = Fault> = std::result::Result<T, E>;

/// What he wishes of the songs, as far as the performance reads it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Wishes {
    pub translation: bool,
    pub looks: Vec<String>,
    /// Theirs; none for the director's.
    pub color: Option<String>,
}

/// A verse or a part of the song, with the numbers of its lines. No start until the voice has come to it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Section {
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub energy: Option<f64>,
    pub lines: Vec<i64>,
}

/// What has to be begun anew after his wishes have changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Redo {
    pub translation: bool,
    pub description: bool,
}

/// What the rules read and write of one play of a song. A task is there or not: a rule that takes one away means it to be stopped.
/// `clock` arguments are the clock that only runs forward, in seconds.
#[derive(Clone, Debug, Default)]
pub struct Performance {
    pub track: Object,
    /// The screen it is on: of every song what he wants off it (`velody`, `letters`). None while it is only prepared.
    pub session: Option<BTreeMap<String, BTreeSet<String>>>,
    pub wishes: Wishes,
    /// number -> what stands small under that line
    pub korean: BTreeMap<i64, String>,
    pub listening: bool,
    pub translating: bool,
    pub describing: bool,
    pub inviting: bool,
    pub beats: Option<Beats>,
    /// Every line by its number.
    pub text: Text,
    /// The verse or chorus each belongs to, in a song of our own.
    pub parts: Vec<Value>,
    /// Their times are only roughly known.
    pub rough: bool,
    /// Those that are really sung, in order.
    pub lines: Vec<Line>,
    /// number -> position in `lines`
    pub place: Vec<(i64, usize)>,
    pub sections: Vec<Section>,
    /// The recording is complete.
    pub whole: bool,
    /// Of the take, as the page has them or will get them.
    pub scenes: Vec<Object>,
    /// Beats and sections are there.
    pub measured: bool,
    pub heard: bool,
    /// The page's clock: position, and when it was there; nothing while it stands still.
    pub at: f64,
    pub since: Option<f64>,
    /// The moment in which she wants him to sing.
    pub along: Option<Moment>,
}

fn said(line: &Line, key: &str) -> Result<f64> {
    value::number(line.extra.get(key).ok_or(Fault::Key)?).ok_or(Fault::Type)
}

fn n_of(line: &Line) -> Result<i64> {
    line.n.ok_or(Fault::Key)
}

/// `int(x)` of a float.
fn whole(x: f64) -> Result<i64> {
    let whole = num::round(x.trunc()).map_err(|wrong| match wrong {
        num::NumError::Value => Fault::Value,
        num::NumError::Overflow => Fault::Overflow,
    })?;
    i64::try_from(whole).map_err(|_| Fault::Overflow)
}

/// An index of a Python list, where a negative one counts from the end.
fn index(i: i64, len: usize) -> Option<usize> {
    let at = if i < 0 { len.checked_sub(usize::try_from(i.unsigned_abs()).ok()?)? } else { usize::try_from(i).ok()? };
    (at < len).then_some(at)
}

/// The bounds of a Python slice.
fn bound(i: i64, len: usize) -> usize {
    let n = usize::try_from(i.unsigned_abs()).unwrap_or(usize::MAX);
    if i < 0 { len.saturating_sub(n) } else { n.min(len) }
}

/// The text of every one of the first words of a song, by its number.
fn numbered(lyrics: &[Value]) -> Result<Text> {
    lyrics.iter().zip(0..).map(|(l, n)| Ok((n, l.get("text").ok_or(Fault::Key)?.as_str().ok_or(Fault::Type)?.to_owned()))).collect()
}

fn set<K: PartialEq, V>(dict: &mut Vec<(K, V)>, key: K, value: V) {
    match dict.iter_mut().find(|(had, _)| *had == key) {
        Some((_, old)) => *old = value,
        None => dict.push((key, value)),
    }
}

impl Performance {
    fn place_of(&self, n: i64) -> Option<usize> {
        self.place.iter().find(|(had, _)| *had == n).map(|(_, i)| *i)
    }

    fn line_of(&self, n: i64) -> Option<Result<&Line>> {
        self.place_of(n).map(|i| self.lines.get(i).ok_or(Fault::Index))
    }

    /// New measurements; those of a song that is still being sung cover its beginning only.
    pub fn learn(&mut self, part: &Object, clock: f64) -> Result<()> {
        if let Some(beats) = part.get("beats") {
            self.beats = serde_json::from_value(beats.clone()).map_err(|_| Fault::Type)?;
            self.measured = true;
        }
        if let Some(lyrics) = part.get("lyrics") {
            self.reword(lyrics.as_array().ok_or(Fault::Type)?)?;
        }
        if let Some(check) = part.get("lyrics_check") {
            self.track.insert("lyrics_check".to_owned(), check.clone());
        }
        let Some(lines) = part.get("lines") else { return Ok(()) };
        self.rough = false;
        // what has been seen does not move
        let mut passed = Vec::new();
        if self.session.is_some() {
            let seen = self.now(clock) + SEEN_S;
            for line in std::mem::take(&mut self.lines) {
                if said(&line, "t")? < seen {
                    passed.push(line);
                }
            }
        }
        let last = passed.last().map(n_of).transpose()?;
        for line in lines.as_array().ok_or(Fault::Type)? {
            let line = Line::deserialize(line).map_err(|_| Fault::Type)?;
            if match last {
                Some(last) => n_of(&line)? > last,
                None => true,
            } {
                passed.push(line);
            }
        }
        self.lines = passed;
        self.place = Vec::with_capacity(self.lines.len());
        for (i, line) in self.lines.iter().enumerate() {
            set(&mut self.place, n_of(line)?, i);
        }
        for line in &self.lines {
            set(&mut self.text, n_of(line)?, line.text.clone().ok_or(Fault::Key)?);
        }
        self.whole = !part.get("partial").is_some_and(value::truthy);
        self.heard = true;
        Ok(())
    }

    /// The words, which come only now: it may be prepared without them, or be on the stage already. True when it has to listen anew.
    pub fn take(&mut self, track: &Object, task_done: bool) -> Result<bool> {
        if !self.track.remove("lyrics_late").as_ref().is_some_and(value::truthy) || task_done {
            return Ok(false);
        }
        for key in ["lyrics", "lyrics_check"] {
            self.track.insert(key.to_owned(), track.get(key).cloned().unwrap_or(Value::Null));
        }
        if let Some(lyrics) = track.get("lyrics").filter(|v| value::truthy(v))
            && let Some(check) = track.get("lyrics_check").filter(|v| value::truthy(v))
            && check.as_object().ok_or(Fault::Attribute)?.get("confirmed").is_some_and(value::truthy)
        {
            self.reword(lyrics.as_array().ok_or(Fault::Type)?)?;
        }
        // else it has not begun
        Ok(std::mem::take(&mut self.listening))
    }

    /// The first words, or others than before: they are numbered anew, and nothing that was made for the old ones is used.
    pub fn reword(&mut self, lyrics: &[Value]) -> Result<()> {
        self.text = numbered(lyrics)?;
        self.parts.clear();
        self.lines.clear();
        self.place.clear();
        self.korean.clear();
        self.along = None;
        (self.describing, self.inviting, self.translating) = (false, false, false);
        Ok(())
    }

    /// The sections, each with the numbers of its lines. In a song of our own they are its verses and choruses, known before a note
    /// is sung.
    pub fn divide(&mut self) -> Result<()> {
        // a dict with nothing in it is none
        let b = self.beats.as_ref().filter(|b| {
            b.energy.is_some()
                || b.vocal.is_some()
                || b.beats.is_some()
                || b.duration.is_some()
                || b.fps.is_some()
                || b.tempo.is_some()
                || b.sections.is_some()
                || !b.extra.is_empty()
        });
        let (starts, groups) = if self.parts.first().is_some_and(|part| !part.is_null()) {
            self.verses()?
        } else if let Some(b) = b {
            let starts = b.sections.as_ref().ok_or(Fault::Key)?;
            let duration = b.duration.ok_or(Fault::Key)?;
            let ends = starts.iter().skip(1).copied().chain([duration]);
            let groups = starts.iter().zip(ends).map(|(a, z)| self.sung_between(*a, z)).collect::<Result<_>>()?;
            (starts.iter().copied().map(Some).collect(), groups)
        } else {
            return Ok(());
        };
        let mut sections = Vec::with_capacity(groups.len());
        for (k, (start, lines)) in starts.iter().zip(groups).enumerate() {
            let mut section = Section { start: *start, end: None, energy: None, lines };
            if let (Some(b), Some(start)) = (b, *start) {
                let end = match starts.iter().skip(k).skip(1).find_map(|x| *x) {
                    Some(end) => end,
                    None => b.duration.ok_or(Fault::Key)?,
                };
                section.end = Some(end);
                let energy = b.energy.as_ref().ok_or(Fault::Key)?;
                let fps = b.fps.ok_or(Fault::Key)?;
                let (from, to) = (bound(whole(start * fps)?, energy.len()), bound(whole(end * fps)?, energy.len()));
                let level = energy.get(from..to).unwrap_or_default();
                section.energy = u32::try_from(level.len()).ok().filter(|n| *n > 0).map(|n| sing_along::sum(level) / f64::from(n));
            }
            sections.push(section);
        }
        self.sections = sections;
        Ok(())
    }

    /// The numbers of the lines between two bars.
    fn sung_between(&self, a: f64, z: f64) -> Result<Vec<i64>> {
        let mut group = Vec::new();
        for line in &self.lines {
            let t = said(line, "t")?;
            if a - BREATH_S <= t && t < z - BREATH_S {
                group.push(n_of(line)?);
            }
        }
        Ok(group)
    }

    /// Where the verses of a song of our own begin, and their lines.
    fn verses(&self) -> Result<Verses> {
        let mut seen: Vec<&Value> = Vec::new();
        let mut groups: Vec<Vec<i64>> = Vec::new();
        for (part, n) in self.parts.iter().zip(0..) {
            match seen.iter().position(|had| *had == part).and_then(|k| groups.get_mut(k)) {
                Some(group) => group.push(n),
                None => {
                    seen.push(part);
                    groups.push(vec![n]);
                }
            }
        }
        let mut starts = vec![Some(0.0)];
        for (before, group) in groups.iter().zip(groups.iter().skip(1)) {
            let first = group.iter().find_map(|n| self.line_of(*n)).transpose()?;
            let first = match first.map(|line| line.extra.get("t").ok_or(Fault::Key)) {
                Some(t) => Some(t?).filter(|t| !t.is_null()).map(|t| value::number(t).ok_or(Fault::Type)).transpose()?,
                None => None,
            };
            starts.push(first.map(|first| self.bar_before(before, first)).transpose()?);
        }
        Ok((starts, groups))
    }

    /// The last bar that begins between the two voices.
    fn bar_before(&self, before: &[i64], first: f64) -> Result<f64> {
        let mut last: Option<f64> = None;
        for line in before.iter().filter_map(|n| self.line_of(*n)) {
            let end = *line?.chars.as_ref().ok_or(Fault::Key)?.last().ok_or(Fault::Index)?;
            last = Some(last.filter(|last| *last >= end).unwrap_or(end));
        }
        let last = last.unwrap_or(0.0);
        let b = self.beats.as_ref().ok_or(Fault::Type)?;
        let downbeats = b.extra.get("downbeats").ok_or(Fault::Key)?.as_array().ok_or(Fault::Type)?;
        let mut bar: Option<f64> = None;
        for i in downbeats {
            let beats = b.beats.as_ref().ok_or(Fault::Key)?;
            let x = *index(i.as_i64().ok_or(Fault::Type)?, beats.len()).and_then(|i| beats.get(i)).ok_or(Fault::Index)?;
            if last < x && x <= first + 0.2 {
                bar = Some(bar.filter(|bar| *bar >= x).unwrap_or(x));
            }
        }
        Ok(bar.unwrap_or(first - 0.2))
    }

    /// The scenes of the take as the song divides itself; before anything is measured, one for every half minute.
    pub fn scenes(&self) -> Result<Vec<Scene>> {
        let section = |start: Option<f64>, end: Option<f64>, energy, lines| song_space::Section {
            start: Some(Nullable(start)),
            end: Some(Nullable(end)),
            energy,
            lines,
        };
        let sections = if self.sections.iter().any(|s| s.start.is_some()) {
            self.sections.iter().map(|s| section(s.start, s.end, s.energy, s.lines.clone())).collect()
        } else {
            let (starts, duration) = self.unheard()?;
            let ends = starts.iter().skip(1).copied().chain([duration]);
            starts
                .iter()
                .zip(ends)
                .map(|(a, z)| Ok(section(Some(*a), Some(z), None, self.sung_between(*a, z)?)))
                .collect::<Result<Vec<_>>>()?
        };
        let lyrics = self
            .lines
            .iter()
            .map(|l| Lyric {
                n: l.n,
                t: l.extra.get("t").and_then(value::number),
                end: l.extra.get("end").and_then(value::number),
                chars: l.chars.clone(),
            })
            .collect::<Vec<_>>();
        Ok(song_space::scenes_of(&sections, &self.text, &lyrics)?)
    }

    /// What is known of the bars of a recording without listening (`songs.unheard`): a section every 25 s, and how long it is.
    fn unheard(&self) -> Result<(Vec<f64>, f64)> {
        let duration = match self.track.get("duration_ms").filter(|v| value::truthy(v)) {
            Some(ms) => value::number(ms).ok_or(Fault::Type)? / 1000.0,
            None => 0.0,
        };
        let duration = if duration == 0.0 { 240.0 } else { duration };
        // Python holds a number for every second of it: of a song of thirty years it cannot
        if duration > 1e9 {
            return Err(Fault::Memory);
        }
        let last = u32::try_from(whole(duration)?.saturating_sub(10).max(1)).map_err(|_| Fault::Overflow)?;
        let starts = (0..last).step_by(25).map(f64::from).collect();
        Ok((starts, duration))
    }

    /// The ink and the palette of the song, the same for every play of it.
    pub fn colours(&self, sheet: &Sheet) -> Result<(String, Vec<String>)> {
        let of = |key| Some(self.track.get(key).map_or_else(|| "None".to_owned(), value::str));
        let seed = song_space::track_seed(&song_space::Track { title: of("title"), artist: of("artist") });
        Ok(song_space::colours(sheet, &seed)?)
    }

    /// The first scene that can still be another.
    pub fn next(&self, parts: &[Scene], clock: f64) -> Result<usize> {
        if self.session.is_none() {
            return Ok(0);
        }
        let soonest = self.now(clock) + AHEAD_S;
        for (k, scene) in parts.iter().enumerate() {
            if scene.t.ok_or(Fault::Key)? >= soonest {
                return Ok(k);
            }
        }
        Ok(parts.len())
    }

    /// He wishes it otherwise: words change where they stand, the space from where the camera will be in a moment.
    pub fn wish(&mut self, wanted: Wishes) -> Result<Redo> {
        let old = std::mem::replace(&mut self.wishes, wanted);
        let mut redo = Redo::default();
        if !self.listening {
            // it has not begun
            return Ok(redo);
        }
        if self.wishes.translation != old.translation {
            self.translating = false;
            self.korean.clear();
            redo.translation = self.wishes.translation && !self.text.is_empty();
        }
        if !self.away()?.is_empty() {
            self.along = None; // nobody is there to ask him to sing, or nothing to sing from
        }
        if self.wishes.looks != old.looks && self.describing {
            self.describing = false;
            redo.description = true;
        }
        Ok(redo)
    }

    /// Where the page is in the song.
    pub fn now(&self, clock: f64) -> f64 {
        self.at + self.since.filter(|since| *since != 0.0).map_or(0.0, |since| clock - since)
    }

    /// What the page says.
    pub fn clock(&mut self, t: f64, playing: bool, clock: f64) {
        (self.at, self.since) = (t, playing.then_some(clock));
    }

    /// Every line that is sung, with its Korean, and the title where there is time for it: name -> cue, in the order they are told.
    pub fn cues(&self, p: &cues::Patterns, sheet: &Sheet) -> Result<Vec<(String, String)>> {
        let mut acts: BTreeMap<i64, Option<&str>> = BTreeMap::new();
        for scene in &self.scenes {
            for (n, line) in scene.get("lines").ok_or(Fault::Key)?.as_object().ok_or(Fault::Attribute)? {
                if let Some(act) = line.get("act") {
                    let n = num::int_of(n).ok().and_then(|n| i64::try_from(n).ok()).ok_or(Fault::Value)?;
                    acts.insert(n, act.as_str());
                }
            }
        }
        let along = self.along.as_ref();
        let mut turns: BTreeMap<i64, &Turn> = BTreeMap::new();
        if let Some(along) = along {
            // what he is to read stands still
            let (from, till) = (along.from, along.till);
            let mut moving = BTreeMap::new();
            for (n, act) in acts {
                let stands = match self.line_of(n) {
                    Some(line) => {
                        let t = said(line?, "t")?;
                        from.ok_or(Fault::Key)? - 1.0 < t && t < till.ok_or(Fault::Key)?
                    }
                    None => false,
                };
                if !stands {
                    moving.insert(n, act);
                }
            }
            acts = moving;
            for turn in along.turns.as_ref().ok_or(Fault::Key)? {
                turns.insert(turn.n.ok_or(Fault::Key)?, turn);
            }
        }
        let loud: BTreeMap<i64, Option<f64>> = self.sections.iter().flat_map(|s| s.lines.iter().map(|n| (*n, s.energy))).collect();
        let color = self.wishes.color.as_deref().filter(|c| !c.is_empty());
        let mut out = Vec::new();
        for (n, _) in &self.place {
            let words = self.text.iter().find(|(had, _)| had == n).map(|(_, words)| words.as_str()).ok_or(Fault::Key)?;
            let act = acts.get(n).copied().flatten();
            let mut cue = type_direction::verse(*n, words, Some(sheet), loud.get(n).copied().flatten(), act, Some(&self.text))?;
            if let Some(turn) = turns.get(n) {
                cue = sing_along::asked(&cue, words, turn)?;
            }
            if let Some(color) = color {
                cue = cues::with_attr(p, &cue, "color", color).map_err(sing_along::Fault::Pattern)?.ok_or(Fault::Type)?;
            }
            set(&mut out, format!("l{n}"), cue);
            set(&mut out, format!("l{n}-ko"), self.korean.get(n).map_or_else(String::new, |korean| type_direction::below(korean)));
        }
        if let Some(first) = self.lines.first()
            && said(first, "t")? > TITLE_S
        {
            let name = |key| match self.track.get(key).filter(|v| value::truthy(v)) {
                Some(said) => said.as_str().map(str::to_owned).ok_or(Fault::Type),
                None => Ok(String::new()),
            };
            let song = SongTitle { title: name("title")?, artist: name("artist")? };
            set(&mut out, "title".to_owned(), type_direction::title(&song, Some(sheet))?);
        }
        if let Some(along) = along {
            let mut calls: Vec<(String, String)> = sing_along::cues(along, Some(sheet))?.into_iter().collect();
            // Python tells them in the order of the calls: `call2` before `call10`
            calls.sort_by_key(|(name, _)| (name.len(), name.clone()));
            for (name, cue) in calls {
                set(&mut out, name, cue);
            }
        }
        Ok(out)
    }

    /// What he wants off the screen as long as this song plays: her, the words.
    pub fn away(&self) -> Result<Vec<&str>> {
        let Some(away) = &self.session else { return Ok(Vec::new()) };
        let song = self.track.get("id").ok_or(Fault::Key)?;
        Ok(song.as_str().and_then(|id| away.get(id)).map(|off| off.iter().map(String::as_str).collect()).unwrap_or_default())
    }
}
