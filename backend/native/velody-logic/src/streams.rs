//! The rules of `backend/stage/streams.py`: one model stream, and an answer drawn by several of them at once. Asking the models,
//! the subscribers' queues, the tasks, the waiting for the light and for the words, and the clock (`now`, seconds of one that
//! only goes on) are the caller's. A method says what is to be started; what comes back from a model is handed to it cue by cue.

use crate::charts::{self, Chart, ChartError, Lead};
use crate::cues::{self, Box, FULL, Patterns};
use crate::prompts::{self, Material, PromptError, Size};
use crate::py::re::ReError;
use crate::py::{num, value};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// What shows a thing best, first: he gets a video only if he wants to watch one.
pub const KINDS: [&str; 3] = ["video", "solid", "photo"];
/// What is known of a thing in itself.
const ABOUT_IT: [&str; 8] = ["now", "asked", "not_found", "pending", "materials", "goods", "encyclopedia", "encyclopedia_en"];
/// How long an answer waits for its light, if its words are not there before.
pub const LIGHT_S: f64 = 5.0;
/// How long the great parts wait for what they are to show.
pub const NAMES_S: f64 = 8.0;
/// How long what is small waits for the words, so as not to say them again.
pub const WORDS_S: f64 = 4.0;
/// Who goes first: what the person waits for, what makes it better, what he may ask next.
pub const HANDS: i64 = 0;
pub const RICHER: i64 = 1;
pub const AHEAD: i64 = 2;
// In a room next to other answers there is nothing to compose: the words above, below them the picture and Velody or her child
const WORDS: Box = Box(0.0, 0.0, 1.0, 0.38);
const MAIN: Box = Box(0.0, 0.42, 0.7, 0.58);
const HER: Box = Box(0.73, 0.42, 0.27, 0.58);
// Where the great picture and Velody stand below the words if the light, which would have settled it, is late: tall, wide
const LATE: ((Box, Box), (Box, Box)) =
    ((Box(0.05, 0.31, 0.9, 0.46), Box(0.25, 0.79, 0.5, 0.2)), (Box(0.42, 0.32, 0.54, 0.64), Box(0.05, 0.36, 0.32, 0.58)));
// Where a chart and Velody stand below the words, tall and wide: known at once, so that figures wait for no light
const CHARTED: ((Box, Box), (Box, Box)) =
    ((Box(0.05, 0.31, 0.9, 0.47), Box(0.3, 0.8, 0.4, 0.19)), (Box(0.05, 0.34, 0.63, 0.63), Box(0.72, 0.42, 0.26, 0.5)));
/// The words, where nothing has settled their place.
const FIRST: Box = Box(0.06, 0.05, 0.88, 0.24);
// With a true map behind everything, its middle, where the place is marked, stays free
const ABOVE: Box = Box(0.05, 0.03, 0.9, 0.14);
const BELOW: Box = Box(0.3, 0.77, 0.4, 0.17);

/// How a material compares: not the solid he wants, a solid beside other facts, its kind.
type Rank = (bool, bool, usize);

/// What Python would raise, by its name; a pattern that fails is none of Python's.
#[derive(Debug)]
pub enum Wrong {
    Key,
    Type,
    Attribute,
    Index,
    Value,
    Prompt(PromptError),
    Chart(ChartError),
    Pattern(String),
}

impl Wrong {
    pub fn py_exception(&self) -> Option<&'static str> {
        Some(match self {
            Wrong::Key => "KeyError",
            Wrong::Type => "TypeError",
            Wrong::Attribute => "AttributeError",
            Wrong::Index => "IndexError",
            Wrong::Value => "ValueError",
            Wrong::Prompt(wrong) => wrong.py_exception(),
            Wrong::Chart(wrong) => wrong.name(),
            Wrong::Pattern(_) => return None,
        })
    }
}

impl From<PromptError> for Wrong {
    fn from(wrong: PromptError) -> Self {
        Wrong::Prompt(wrong)
    }
}

impl From<ChartError> for Wrong {
    fn from(wrong: ChartError) -> Self {
        Wrong::Chart(wrong)
    }
}

impl From<ReError> for Wrong {
    fn from(wrong: ReError) -> Self {
        Wrong::Pattern(wrong.to_string())
    }
}

/// A dict of Python: what is set again keeps its place.
#[derive(Clone, Debug, PartialEq)]
pub struct Ordered<K, V>(pub Vec<(K, V)>);

impl<K, V> Default for Ordered<K, V> {
    fn default() -> Self {
        Ordered(Vec::new())
    }
}

impl<K: PartialEq, V> Ordered<K, V> {
    pub fn get(&self, key: &K) -> Option<&V> {
        self.0.iter().find(|(one, _)| one == key).map(|(_, value)| value)
    }

    pub fn contains(&self, key: &K) -> bool {
        self.get(key).is_some()
    }

    pub fn insert(&mut self, key: K, value: V) {
        match self.0.iter_mut().find(|(one, _)| *one == key) {
            Some(at) => at.1 = value,
            None => self.0.push((key, value)),
        }
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let at = self.0.iter().position(|(one, _)| one == key)?;
        Some(self.0.remove(at).1)
    }
}

/// What one model stream has written, kept so that late subscribers can replay it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Stream {
    pub user: String,
    pub cues: Vec<String>,
    pub started: f64,
    /// How long after its start the first cue came.
    pub first_cue: Option<f64>,
    pub rank: i64,
}

impl Stream {
    /// What the model is asked; after an interruption also what is on the screen already.
    pub fn prompt(&self) -> String {
        if self.cues.is_empty() {
            return self.user.clone();
        }
        format!(
            "{}\n\nYou were interrupted after these cues, which are on screen. Go on from there without repeating them:\n{}",
            self.user,
            self.cues.join("\n")
        )
    }

    pub fn emit(&mut self, cue: String, now: f64) {
        self.cues.push(cue);
        self.first_cue.get_or_insert(now - self.started);
    }
}

/// The greatest part of an answer: a picture, the thing itself as it was found, what he has to choose from, or a true map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Great {
    #[default]
    Main,
    Thing,
    Choices,
    World,
}

impl Great {
    pub fn as_str(self) -> &'static str {
        match self {
            Great::Main => "main",
            Great::Thing => "thing",
            Great::Choices => "choices",
            Great::World => "world",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Next {
    pub key: Option<String>,
    pub ask: Option<String>,
}

/// What is to be started once a part has been named.
#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    Nothing,
    /// A task that draws the part once more, richer.
    Richer,
    /// A task in which its own hand draws it.
    Hand,
}

/// What the opening of an answer means.
#[derive(Debug, PartialEq)]
pub enum Opening {
    /// A light that was not asked for before: it is shown, and then the plan is made.
    Light(String),
    Show(String),
    Nothing,
}

/// One answer drawn by several hands. While the facts are looked up its light is made, and with it the place of everything; a
/// short opening then puts the answer itself on the screen and names the great picture and what Velody does; every part is written
/// by its own stream the moment it is named, and the great ones once more, richer, when they can see the others.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub stream: Stream,
    pub id: String,
    pub ask: String,
    /// The facts.
    pub data: Value,
    pub hello: Value,
    /// He wants the thing itself, whatever else is known of it.
    pub in_3d: bool,
    pub choices: Vec<Value>,
    pub optional: bool,
    pub room: Room,
    /// Brought by a child of Velody, next to other answers.
    pub kid: bool,
    /// The light it stands in.
    pub scene: String,
    pub lit: bool,
    /// The words of the answer are written; he waits for them, so they do not wait for the light.
    pub worded: bool,
    /// The words of the answer are up.
    pub told: bool,
    /// What its first part shows.
    pub idea: String,
    /// What the great picture and Velody are to show.
    pub named: Ordered<String, String>,
    pub great: Great,
    /// The material that shows what he asked about.
    pub thing: Option<Material>,
    /// What of it is on the screen.
    pub up: Vec<Material>,
    /// The true map that lies behind everything.
    pub ground: Option<Material>,
    pub opened: bool,
    pub running: bool,
    /// What is on the screen, by id.
    pub now: Ordered<Option<String>, String>,
    /// name -> (place, brief)
    pub hands: Ordered<String, (String, String)>,
    pub taken: Ordered<String, Box>,
    pub refined: BTreeSet<String>,
    pub enough: bool,
    pub changes: Vec<String>,
    /// What can be measured in its facts.
    pub chart: Option<Chart>,
    /// The parts that code has made of the facts; no hand touches them.
    pub exact: BTreeSet<String>,
    pub nexts: Vec<Next>,
    /// When it was asked for.
    pub asked: f64,
}

/// The room of an answer on the screen: all of it unless others share it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room(pub Box);

impl Default for Room {
    fn default() -> Self {
        Room(FULL)
    }
}

fn get<'a>(data: &'a Value, name: &str) -> Option<&'a Value> {
    data.get(name)
}

fn truthy<'a>(data: &'a Value, name: &str) -> Option<&'a Value> {
    get(data, name).filter(|one| value::truthy(one))
}

fn size(place: &str, space: &Value) -> Result<(i64, i64), Wrong> {
    let Size { w, h } = prompts::size_of(place, space)?;
    Ok((w.as_i64().ok_or(Wrong::Type)?, h.as_i64().ok_or(Wrong::Type)?))
}

impl Answer {
    fn attr(&self, p: &Patterns, cue: &str, name: &str) -> Result<Option<String>, Wrong> {
        Ok(cues::attr(p, cue, name)?)
    }

    /// Which of the tall and the wide arrangement fits the screen.
    fn wide(&self) -> Result<bool, Wrong> {
        let side = |name| value::number(get(&self.hello, name).ok_or(Wrong::Key)?).ok_or(Wrong::Type);
        Ok(side("w")? > side("h")?)
    }

    /// Whether the greatest part of it is a chart; its place is known without the light.
    pub fn charted(&mut self) -> Result<bool, Wrong> {
        Ok(self.chart.is_some() && self.main()? == Great::Main)
    }

    /// Takes of the materials the one that shows what he asked about best.
    pub fn choose(&mut self) -> Result<(), Wrong> {
        let keys = self.data.as_object().ok_or(Wrong::Attribute)?;
        // beside other facts the true photo comes before a model of it
        let real = keys.contains_key("goods") || !keys.keys().all(|key| ABOUT_IT.contains(&key.as_str()));
        let materials = truthy(&self.data, "materials").map_or(Ok(&[][..]), |all| all.as_array().map(Vec::as_slice).ok_or(Wrong::Type))?;
        // of equals the first stays
        let mut best: Option<(Rank, &Map<String, Value>)> = None;
        for material in materials {
            let material = material.as_object().ok_or(Wrong::Type)?;
            let kind = material.get("kind").ok_or(Wrong::Key)?;
            let Some(place) = KINDS.iter().position(|one| kind.as_str() == Some(one)) else {
                continue;
            };
            let solid = kind.as_str() == Some("solid");
            let key = (self.in_3d && !solid, real && solid, place);
            if best.is_none_or(|(least, _)| key < least) {
                best = Some((key, material));
            }
        }
        self.thing = best.map(|(_, material)| Material(material.clone()));
        Ok(())
    }

    /// What the greatest part is: what he has to choose from, the thing itself as it was found, or a picture.
    pub fn main(&mut self) -> Result<Great, Wrong> {
        self.choose()?;
        if !self.choices.is_empty() {
            return Ok(Great::Choices);
        }
        if prompts::the_map(&self.data)?.is_some() {
            return Ok(Great::World);
        }
        // of several products their photos and names say more than rows
        let listed = !prompts::entries(&self.data)?.is_empty()
            && match truthy(&self.data, "goods") {
                None => true,
                Some(Value::Array(goods)) => goods.len() < 2,
                Some(Value::Object(goods)) => goods.len() < 2,
                Some(Value::String(goods)) => goods.chars().nth(1).is_none(),
                Some(_) => return Err(Wrong::Type),
            };
        // A chart and a list tell what he asked. A drawing tells nothing, so whatever else is known, it does not take the place of the true photo.
        let video = match &self.thing {
            Some(thing) => thing.0.get("kind").ok_or(Wrong::Key)?.as_str() == Some("video"),
            None => false,
        };
        let only = self.in_3d || video || !(listed || self.chart.is_some());
        if !only {
            return Ok(Great::Main);
        }
        if self.thing.is_some() {
            return Ok(Great::Thing);
        }
        for label in truthy(&self.data, "pending").map_or(Ok(Vec::new()), labels)? {
            if self.in_3d || prompts::is_look(label.as_str().ok_or(Wrong::Attribute)?) {
                return Ok(Great::Thing);
            }
        }
        Ok(Great::Main)
    }

    pub fn words_at(&self, p: &Patterns) -> Result<Box, Wrong> {
        if self.room.0 != FULL {
            return Ok(WORDS);
        }
        if prompts::the_map(&self.data)?.is_some() {
            return Ok(ABOVE);
        }
        if self.chart.is_some() || self.scene.is_empty() {
            return Ok(FIRST);
        }
        Ok(cues::box_(p, self.attr(p, &self.scene, "lead")?.as_deref()).unwrap_or(FIRST))
    }

    /// The screen as a hand has to see it: when others share it, only this answer's room.
    pub fn space(&self) -> Result<Value, Wrong> {
        if self.room.0 == FULL {
            return Ok(self.hello.clone());
        }
        let (w, h) = prompts::safe_size(&self.hello)?;
        let part =
            |whole: i128, share: f64| Ok::<_, Wrong>(num::int_value(num::round(whole as f64 * share).map_err(|_wrong| Wrong::Value)?));
        let (w, h) = (part(w, self.room.0.2)?, part(h, self.room.0.3)?);
        Ok(json!({"w": w, "h": h, "safe": {"x": 0, "y": 0, "w": w, "h": h}}))
    }

    /// Where everything else than `but` stands.
    pub fn places<'a>(&'a self, but: &'a str) -> impl Iterator<Item = (&'a str, String)> {
        self.taken.0.iter().filter(move |(name, _)| name != but).map(|(name, place)| (name.as_str(), cues::spot(*place)))
    }

    /// The light it stands in; `host`: that of the answer whose light it shares.
    pub fn light_here<'a>(&'a self, host: Option<&'a str>) -> &'a str {
        host.unwrap_or(&self.scene)
    }

    fn all_taken(&self) -> Vec<Box> {
        self.taken.0.iter().map(|(_, place)| *place).collect()
    }

    fn place(&mut self, name: &str, area: Option<Box>) {
        let taken = self.all_taken();
        let place = area.map_or_else(|| cues::free_room(&taken), |area| cues::yield_room(area, &taken));
        self.taken.insert(name.to_owned(), place);
    }

    fn planned(&self, p: &Patterns, name: &str) -> Result<Option<Box>, Wrong> {
        if self.scene.is_empty() {
            return Ok(None);
        }
        Ok(cues::box_(p, self.attr(p, &self.scene, name)?.as_deref()))
    }

    fn taken_spot(&self, name: &str) -> Result<String, Wrong> {
        Ok(cues::spot(*self.taken.get(&name.to_owned()).ok_or(Wrong::Key)?))
    }

    /// The place of the answer is known, and with it the room for everything else. The caller then starts the hands of the great
    /// parts and the small one.
    pub fn compose(&mut self, p: &Patterns, lead: Box, now: f64) -> Result<(), Wrong> {
        self.great = self.main()?;
        let shared = self.room.0 != FULL;
        self.taken.insert("lead".to_owned(), lead);
        self.lay_ground(p, now)?;
        let waiting = self.now.get(&Some("velody".to_owned())).cloned();
        let wide = self.wide()?;
        let (main, her) = if wide { LATE.1 } else { LATE.0 };
        let charted = self.great == Great::Main && self.chart.is_some();
        if self.great == Great::World {
            self.taken.insert("velody".to_owned(), if shared { HER } else { BELOW });
        } else if charted && !shared {
            let (main, her) = if wide { CHARTED.1 } else { CHARTED.0 };
            self.taken.insert("main".to_owned(), main);
            self.taken.insert("velody".to_owned(), her);
        } else if !shared && self.great == Great::Main && !prompts::entries(&self.data)?.is_empty() {
            // a list needs all the room there is
            let Box(x, y, w, h) = cues::free_room(&[lead]);
            self.taken.insert("main".to_owned(), Box(x, y + h * 0.02, w, h * 0.78));
            self.taken.insert("velody".to_owned(), Box(x, y + h * 0.82, w, h * 0.18));
        } else {
            let great = match self.scene.is_empty() {
                _ if shared => Some(MAIN),
                false => self.planned(p, "main")?,
                true => Some(main),
            };
            self.place(self.great.as_str(), great);
            if !shared && let Some(area) = self.planned(p, "aside")? {
                self.place("aside", Some(area));
            }
            let her = match &waiting {
                _ if shared => Some(HER),
                _ if self.scene.is_empty() => Some(her),
                Some(cue) if !cue.is_empty() => cues::box_(p, self.attr(p, cue, "place")?.as_deref()),
                _ => None,
            };
            self.place("velody", her);
        }
        let cue = waiting.filter(|cue| !cue.is_empty()).unwrap_or_else(|| r#"<cue op="velody" id="velody"></cue>"#.to_owned());
        let cue = cues::with_attr(p, &cue, "place", &self.taken_spot("velody")?)?.ok_or(Wrong::Type)?;
        self.show(p, cue, now)?;
        if self.great != Great::Thing {
            self.thing = None;
        } else if self.thing.is_some() {
            // it does not wait for a hand
            self.put_up(p, now)?;
        } else {
            let place = self.taken_spot("thing")?;
            self.stream.emit(format!(r#"<cue op="hand" id="thing" place="{place}"></cue>"#), now);
        }
        if charted {
            // nor does what can be measured
            self.chart_up(p, now)?;
        } else if self.great == Great::Main && !prompts::one_day(&self.data).is_empty() {
            // nor his day
            let cue = prompts::day_cue(&self.data, &self.taken_spot("main")?, &self.space()?)?;
            self.show(p, cue, now)?;
        }
        Ok(())
    }

    /// The words of the answer in their place, as large as it allows.
    pub fn set(&self, p: &Patterns, said: &Lead, fonts: &BTreeMap<String, String>) -> Result<String, Wrong> {
        let place = match self.taken.get(&"lead".to_owned()) {
            Some(place) => *place,
            None => self.words_at(p)?,
        };
        let place = cues::spot(place);
        Ok(charts::typeset(said, &place, size(&place, &self.space()?)?, fonts)?)
    }

    /// The words of an answer that is nothing but a figure; false when it needs somebody to say it.
    pub fn say_exactly(&mut self, p: &Patterns, fonts: &BTreeMap<String, String>, now: f64) -> Result<bool, Wrong> {
        let facts = self.data.as_object().ok_or(Wrong::Attribute)?;
        let Some(said) = charts::words(&self.ask, facts)?.filter(|said| !said.is_empty()) else {
            return Ok(false);
        };
        self.exact.insert("lead".to_owned());
        let cue = self.set(p, &Lead::Lines(said), fonts)?;
        self.show(p, cue, now)?;
        Ok(true)
    }

    pub fn chart_up(&mut self, p: &Patterns, now: f64) -> Result<(), Wrong> {
        self.exact.insert("main".to_owned());
        let place = self.taken_spot("main")?;
        let chart = self.chart.as_ref().ok_or(Wrong::Attribute)?;
        let cue = charts::cue(chart, "main", &place, size(&place, &self.space()?)?)?;
        self.show(p, cue, now)
    }

    /// A true map lies behind everything as soon as it is there.
    pub fn lay_ground(&mut self, p: &Patterns, now: f64) -> Result<(), Wrong> {
        let Some(found) = prompts::the_map(&self.data)?.filter(|found| !found.0.is_empty()) else {
            return Ok(());
        };
        if self.ground.as_ref().is_some_and(|ground| ground.0 == found.0) {
            return Ok(());
        }
        if let Some(&lead) = self.taken.get(&"lead".to_owned()) {
            self.ground = Some(found.clone());
            for cue in prompts::map_cues(&found, lead, &self.space()?)? {
                self.show(p, cue, now)?;
            }
        }
        Ok(())
    }

    /// What he asked about stands on the screen as soon as it is there, and gives way only to what shows it better.
    pub fn put_up(&mut self, p: &Patterns, now: f64) -> Result<(), Wrong> {
        let things = prompts::shown(&self.data, self.thing.as_ref())?;
        let taken = self.taken.contains(&"thing".to_owned());
        let same = self.up.len() == things.len() && self.up.iter().zip(&things).all(|(a, b)| a.0 == b.0);
        if !things.is_empty() && taken && !same {
            let cue = prompts::thing_cue(&things, &self.taken_spot("thing")?, &self.space()?)?;
            self.up = things;
            self.show(p, cue, now)?;
        }
        Ok(())
    }

    /// Whether a part is to be drawn once more now.
    pub fn make_richer(&mut self, name: &str) -> Result<bool, Wrong> {
        // what is drawn fully the first time
        let whole = prompts::ONCE.contains(&name) || name == "main" && !prompts::entries(&self.data)?.is_empty();
        // its true photo stays as it is
        let kept = name == "thing" && self.data.as_object().ok_or(Wrong::Type)?.contains_key("goods");
        if self.enough || self.stream.rank == AHEAD || !self.now.contains(&Some(name.to_owned())) || whole || kept {
            return Ok(false);
        }
        self.refined.insert(name.to_owned());
        Ok(true)
    }

    /// A part has a name: its hand begins, unless the stage or the facts draw it.
    pub fn name(&mut self, name: &str, place: &str, brief: &str, now: f64) -> Result<Start, Wrong> {
        let mut brief = brief;
        if charts::asks_for_one(brief)? {
            // no hand draws a chart
            let Some((_, instead)) = UNNAMED.iter().find(|(one, _)| *one == name) else {
                return Ok(Start::Nothing);
            };
            brief = instead;
        }
        if name == self.great.as_str() {
            brief.clone_into(&mut self.idea);
        }
        self.hands.insert(name.to_owned(), (place.to_owned(), brief.to_owned()));
        if name == "thing" {
            // it stands there already if there is a picture of it
            return Ok(if self.make_richer(name)? { Start::Richer } else { Start::Nothing });
        }
        if name != "velody" || !self.kid {
            self.stream.emit(format!(r#"<cue op="hand" id="{name}" place="{place}"></cue>"#), now);
        }
        Ok(Start::Hand)
    }

    /// The hands of the great picture and of Velody, once both have a name: what to name, with place and brief.
    pub fn great_parts(&self) -> Result<Vec<(&'static str, String, String)>, Wrong> {
        let mut out = Vec::new();
        let great = self.great.as_str();
        let up = self.great == Great::Main && self.now.contains(&Some("main".to_owned()));
        let parts: &[&'static str] = if self.great == Great::World || up { &["velody"] } else { &[great, "velody"] };
        let named = |name: &str| self.named.get(&name.to_owned()).filter(|brief| !brief.is_empty());
        for &part in parts {
            let unnamed = UNNAMED.iter().find(|(one, _)| *one == part).map(|(_, brief)| *brief);
            let brief = named(if part == "velody" { "velody" } else { "main" }).map(String::as_str).or(unnamed).ok_or(Wrong::Key)?;
            out.push((part, self.taken_spot(part)?, brief.to_owned()));
        }
        if self.room.0 == FULL
            && self.ground.is_none()
            && let Some(world) = named("world")
        {
            let soft = " Soft light and matter alone: no lines, waves or bands, because a chart stands in front of it.";
            let brief = format!("{world}{}", if self.chart.is_some() { soft } else { "" });
            out.push(("world", "full".to_owned(), brief));
        }
        Ok(out)
    }

    /// Puts a cue on the screen.
    pub fn show(&mut self, p: &Patterns, cue: String, now: f64) -> Result<(), Wrong> {
        let op = self.attr(p, &cue, "op")?.filter(|op| !op.is_empty()).unwrap_or_else(|| "add".to_owned());
        let mut name = self.attr(p, &cue, "id")?;
        let mut cue = cue;
        if name.as_deref() == Some("world")
            && let Some(ground) = self.ground.as_ref().filter(|ground| !ground.0.is_empty())
        {
            // nothing painted takes the place of the true map
            let key = ground.0.get("key").ok_or(Wrong::Key)?.as_str().ok_or(Wrong::Type)?;
            if !cue.contains(key) {
                return Ok(());
            }
        }
        match op.as_str() {
            "scene" => {
                self.scene.clone_from(&cue);
                self.lit = true;
            }
            "remove" => {
                self.now.remove(&name);
            }
            _ => {
                if op == "velody" && self.kid {
                    // inside its own answer a child is simply Velody
                    let inner = cues::with_attr(p, &cue, "parent", "velody")?.ok_or(Wrong::Type)?;
                    cue = cues::with_attr(p, &inner, "id", "kid")?.ok_or(Wrong::Type)?;
                    name = Some("velody".to_owned());
                }
                self.told |= name.as_deref() == Some("lead");
                self.now.insert(name, cue.clone());
            }
        }
        self.stream.emit(cue, now);
        Ok(())
    }

    /// A prepared answer has been asked for; run it again when it is done, and it gets its richer form. The streams that
    /// draw for it go first as well.
    pub fn wanted(&mut self, now: f64) {
        self.stream.rank = HANDS;
        self.asked = now;
    }

    /// What he asked about can be shown now, or better than before. True: the thing is to be drawn richer.
    pub fn see(&mut self, p: &Patterns, materials: Value, now: f64) -> Result<bool, Wrong> {
        self.data.as_object_mut().ok_or(Wrong::Type)?.insert("materials".to_owned(), materials);
        if self.running {
            self.lay_ground(p, now)?;
        }
        if self.taken.contains(&"thing".to_owned()) {
            self.choose()?;
            if self.running {
                self.put_up(p, now)?;
                if self.hands.contains(&"thing".to_owned()) && !self.refined.contains("thing") {
                    return self.make_richer("thing");
                }
            }
        }
        Ok(false)
    }

    /// Its facts or its room are not what they were. Before the opening that is simply how it begins. True: what is being
    /// drawn richer stops.
    pub fn change(&mut self, why: &str) -> bool {
        if self.opened {
            let all: Vec<&str> = std::iter::once(why).chain(self.changes.iter().map(String::as_str)).collect();
            self.changes = vec![all.join(" ")];
            self.enough = true;
        }
        self.opened
    }

    /// The rest of the facts came after it had begun. The parts that are still to be drawn know them; the words are corrected at
    /// once or never, because he is reading them. The revision to start, if any, and the only part it may change.
    pub fn add(&self) -> Option<(&'static str, &'static str)> {
        let why = "More has become known since; what is true above includes it. Only the words may change, and only if they do not answer him yet or are wrong now; otherwise write nothing.";
        (self.opened && self.running).then_some((why, "lead"))
    }

    /// The facts that were waited for, under what was known before them.
    pub fn know(&mut self, found: Map<String, Value>) -> Result<(), Wrong> {
        let known = self.data.as_object().ok_or(Wrong::Type)?;
        let mut all = found;
        all.extend(known.iter().map(|(name, one)| (name.clone(), one.clone())));
        self.data = Value::Object(all);
        Ok(())
    }

    /// Whether a stream of it may have pictures painted, and photos changed: what was looked up is shown as it was found, and
    /// what is sold by its true photos alone, not even changed when he asks for it.
    pub fn may(&self) -> Result<(bool, bool), Wrong> {
        let goods = self.data.as_object().ok_or(Wrong::Type)?.contains_key("goods");
        Ok((!goods && !prompts::looked_up(&self.data)?, !goods))
    }

    /// A cue of the plan: the names of the two great parts, the first gesture, the light.
    pub fn planned_cue(&mut self, p: &Patterns, cue: String, now: f64) -> Result<(), Wrong> {
        let (op, name) = (self.attr(p, &cue, "op")?, self.attr(p, &cue, "id")?);
        if op.as_deref() == Some("hand")
            && let Some(name @ ("main" | "velody" | "world")) = name.as_deref()
        {
            let words = cues::words(p, &cue)?;
            self.named.insert(name.to_owned(), words);
        } else if op.as_deref() == Some("velody") && !name.as_ref().is_some_and(|name| self.hands.contains(name)) {
            let mut cue = cue;
            // the light took so long that she has already been sent somewhere
            if let Some(placed) = self.now.get(&Some("velody".to_owned())).filter(|placed| !placed.is_empty()) {
                // Python falls over a place that is not there
                let place = self.attr(p, placed, "place")?.ok_or(Wrong::Attribute)?;
                cue = cues::with_attr(p, &cue, "place", &place)?.ok_or(Wrong::Type)?;
            }
            self.show(p, cue, now)?;
        } else if op.as_deref() == Some("scene") && self.scene.is_empty() {
            self.show(p, cue, now)?;
        }
        Ok(())
    }

    /// A cue of the opening.
    pub fn opening(&self, p: &Patterns, cue: String, fonts: &BTreeMap<String, String>) -> Result<Opening, Wrong> {
        let mut op = self.attr(p, &cue, "op")?.filter(|op| !op.is_empty()).unwrap_or_else(|| "add".to_owned());
        let id = self.attr(p, &cue, "id")?.filter(|id| !id.is_empty());
        let mut cue = cue;
        let lead = id.as_deref() == Some("lead");
        if lead {
            // some models call the words a scene
            "add".clone_into(&mut op);
            cue = cues::with_attr(p, &cue, "op", "add")?.ok_or(Wrong::Type)?;
        }
        Ok(match op.as_str() {
            "scene" if self.optional => Opening::Light(cue),
            "add" | "velody" if lead => Opening::Show(self.set(p, &Lead::Cue(cue), fonts)?),
            "add" | "velody" => Opening::Show(cue),
            _ => Opening::Nothing,
        })
    }

    /// What is on the screen already when the small part is asked for, and where that part is to stand.
    pub fn seen_by_more(&self, host: Option<&str>) -> (Vec<String>, String) {
        let lead = self.now.get(&Some("lead".to_owned())).map(String::as_str);
        let light = self.light_here(host).to_owned();
        let taken =
            self.taken.0.iter().filter(|(name, _)| name != "aside").map(|(name, place)| format!("- \"{name}\" at {}", cues::spot(*place)));
        let world = std::iter::once(light).chain(lead.filter(|lead| !lead.is_empty()).map(str::to_owned)).chain(taken).collect();
        let area = self.taken.get(&"aside".to_owned()).map(|area| cues::spot(*area)).unwrap_or_default();
        (world, area)
    }

    /// A cue of the small part and of what he may say next; the name and place of the small part when it has one now.
    pub fn more_cue(&mut self, p: &Patterns, cue: &str, now: f64) -> Result<Option<(String, String)>, Wrong> {
        let op = self.attr(p, cue, "op")?;
        let area = self.taken.get(&"aside".to_owned()).copied();
        if op.as_deref() == Some("hand")
            && self.attr(p, cue, "id")?.as_deref() == Some("aside")
            && let Some(area) = area.filter(|_| !self.hands.contains(&"aside".to_owned()))
        {
            return Ok(Some((cues::spot(area), cues::words(p, cue)?)));
        }
        if op.as_deref() == Some("next")
            && let Some(ask) = self.attr(p, cue, "ask")?.filter(|ask| !ask.is_empty())
        {
            let n = self.nexts.len().saturating_add(1);
            let key = format!("{}.{n}", self.id);
            let cue = cues::with_attr(p, cue, "key", &key)?.ok_or(Wrong::Type)?;
            let cue = cues::with_attr(p, &cue, "id", &format!("n{n}"))?.ok_or(Wrong::Type)?;
            self.nexts.push(Next { key: Some(key), ask: Some(ask) });
            self.stream.emit(cue, now);
        }
        Ok(None)
    }

    /// A cue of the hand of `name`, put where that part belongs.
    pub fn drawn_cue(&mut self, p: &Patterns, name: &str, cue: String, now: f64) -> Result<(), Wrong> {
        let place = self.hands.get(&name.to_owned()).ok_or(Wrong::Key)?.0.clone();
        let area = cues::box_(p, Some(&place));
        let op = self.attr(p, &cue, "op")?.filter(|op| !op.is_empty()).unwrap_or_else(|| "add".to_owned());
        let mut id = self.attr(p, &cue, "id")?.filter(|id| !id.is_empty()).unwrap_or_else(|| name.to_owned());
        if (op == "velody") != (name == "velody") || !matches!(op.as_str(), "add" | "velody") {
            return Ok(());
        }
        if name == "thing"
            && let Some(first) = self.up.first()
        {
            // it has changed since this was begun
            if !cue.contains(first.0.get("key").ok_or(Wrong::Key)?.as_str().ok_or(Wrong::Type)?) {
                return Ok(());
            }
        }
        if name == "velody" || !self.now.contains(&Some(name.to_owned())) {
            name.clone_into(&mut id);
        } else if id != name && !id.strip_prefix(name).is_some_and(|rest| rest.starts_with('-')) {
            id = format!("{name}-{id}");
        }
        let cue = cues::with_attr(p, &cue, "id", &id)?.ok_or(Wrong::Type)?;
        let cue = match area {
            Some(area) => {
                let own = cues::box_(p, self.attr(p, &cue, "place")?.as_deref());
                let place = cues::spot(own.map_or(area, |own| cues::within(own, area)));
                cues::with_attr(p, &cue, "place", &place)?.ok_or(Wrong::Type)?
            }
            None => {
                let full = cues::with_attr(p, &cue, "place", "full")?.ok_or(Wrong::Type)?;
                cues::with_attr(p, &full, "layer", "back")?.ok_or(Wrong::Type)?
            }
        };
        let cue = prompts::drawn(&cue, &self.data, prompts::size_of(&place, &self.space()?)?)?;
        self.show(p, cue, now)
    }

    /// What a hand that draws `name` once more is told: its own cues, and what is around them.
    pub fn around(&self, p: &Patterns, name: &str, host: Option<&str>) -> Result<(Vec<String>, Vec<String>), Wrong> {
        let prefix = format!("{name}-");
        let mut mine = Vec::new();
        for (id, cue) in &self.now.0 {
            let id = id.as_deref();
            if id == Some(name) || id.ok_or(Wrong::Attribute)?.starts_with(&prefix) {
                mine.push(cue.clone());
            }
        }
        let lead = self.now.get(&Some("lead".to_owned())).map(String::as_str);
        let mut around: Vec<String> =
            [Some(self.light_here(host)), lead].into_iter().flatten().filter(|cue| !cue.is_empty()).map(str::to_owned).collect();
        let head = around.len();
        for (_, cue) in &self.now.0 {
            if !mine.contains(cue) && !around.iter().take(head).any(|one| one == cue) {
                around.push(cues::outline(p, cue)?);
            }
        }
        for (other, (place, brief)) in &self.hands.0 {
            if other == name {
                continue;
            }
            let line = format!(r#"- id="{other}" place="{place}" {brief}"#);
            // Python reads the name back out of the line
            if line.split('"').nth(1).is_some_and(|quoted| !self.now.contains(&Some(quoted.to_owned()))) {
                around.push(line);
            }
        }
        Ok((mine, around))
    }

    /// Begins to say again what must change; `None`: the words that code has made were all of it. Returns what is on the screen.
    pub fn revision(&mut self, p: &Patterns, only: &str, fonts: &BTreeMap<String, String>, now: f64) -> Result<Option<Vec<String>>, Wrong> {
        if self.exact.contains("main") && self.taken.contains(&"main".to_owned()) {
            let facts = self.data.as_object().ok_or(Wrong::Attribute)?;
            if let Some(chart) = charts::of(&self.ask, facts)? {
                self.chart = Some(chart);
            }
            self.chart_up(p, now)?;
        }
        if self.exact.contains("lead") && self.say_exactly(p, fonts, now)? && only == "lead" {
            return Ok(None);
        }
        let mut shown = Vec::new();
        for (name, cue) in &self.now.0 {
            let exact = name.as_ref().is_some_and(|name| self.exact.contains(name));
            shown.push(if exact { cues::outline(p, cue)? } else { cue.clone() });
        }
        Ok(Some(shown))
    }

    /// A cue of that revision.
    pub fn revised(&mut self, p: &Patterns, cue: String, only: &str, fonts: &BTreeMap<String, String>, now: f64) -> Result<(), Wrong> {
        let op = self.attr(p, &cue, "op")?.filter(|op| !op.is_empty()).unwrap_or_else(|| "add".to_owned());
        let name = self.attr(p, &cue, "id")?;
        if !only.is_empty() && name.as_deref() != Some(only) || name.as_ref().is_some_and(|name| self.exact.contains(name)) {
            return Ok(());
        }
        let mut cue = cue;
        if name.as_deref() == Some("lead") && op == "add" {
            cue = self.set(p, &Lead::Cue(cue), fonts)?;
        }
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            return Ok(());
        };
        if matches!(op.as_str(), "add" | "remove" | "velody") || op == "scene" && self.room.0 == FULL {
            let drawn = prompts::drawn(&cue, &self.data, Size::ints(400, 200))?;
            self.show(p, drawn, now)?;
            if self.taken.contains(&name)
                && let Some(area) = cues::box_(p, self.attr(p, &cue, "place")?.as_deref())
            {
                self.taken.insert(name, area);
            }
        }
        Ok(())
    }

    /// The brief of a part that is drawn once more: the thing is told what stands there.
    pub fn richer_brief(&self, name: &str) -> Result<String, Wrong> {
        let (place, brief) = self.hands.get(&name.to_owned()).ok_or(Wrong::Key)?;
        match self.up.first() {
            Some(first) if name == "thing" => Ok(prompts::thing_brief(first, brief, place, &self.space()?)?),
            _ => Ok(brief.clone()),
        }
    }

    /// The hand of a part is done: nobody has to wait for what has not come up. True: what has is to be drawn richer.
    pub fn hand_done(&mut self, name: &str, now: f64) -> Result<bool, Wrong> {
        if !self.now.contains(&Some(name.to_owned())) {
            self.stream.emit(format!(r#"<cue op="remove" id="{name}"></cue>"#), now);
            return Ok(false);
        }
        self.make_richer(name)
    }

    /// What is taken off the screen when it has run.
    pub fn leave(&mut self, now: f64) {
        if self.kid && self.now.remove(&Some("velody".to_owned())).is_some_and(|cue| !cue.is_empty()) {
            let after = self.now.0.last().map(|(id, _)| format!(r#" at="after:{}+2.5s""#, id.as_deref().unwrap_or("None")));
            self.stream.emit(format!(r#"<cue op="remove" id="kid"{}></cue>"#, after.unwrap_or_default()), now);
        }
        let thing = "thing".to_owned();
        if self.taken.contains(&thing) && !self.now.contains(&Some(thing)) {
            // there is no picture of it
            self.stream.emit(r#"<cue op="remove" id="thing"></cue>"#.to_owned(), now);
        }
    }
}

/// Whether somebody waits for the first word of the stream of that name, which is short: worth a place before others.
pub fn eager(name: &str, rank: i64) -> bool {
    matches!(name, "light" | "open") && rank != AHEAD
}

/// The parts of `prompts.UNNAMED`.
const UNNAMED: [(&str, &str); 4] = [
    ("main", "The one great picture of this answer."),
    ("thing", "A calm light around it."),
    ("choices", "His possible answers."),
    ("velody", "Yourself, glad to bring this answer."),
];

/// The labels of what is still looked up, as Python goes through them.
fn labels(pending: &Value) -> Result<Vec<Value>, Wrong> {
    Ok(match pending {
        Value::Array(labels) => labels.clone(),
        Value::String(text) => text.chars().map(|c| Value::String(c.to_string())).collect(),
        Value::Object(map) => map.keys().cloned().map(Value::String).collect(),
        _ => return Err(Wrong::Type),
    })
}
