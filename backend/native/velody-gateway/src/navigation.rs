//! G28, the way he is on (`navigation.py`): the route there, where he is on it, and what she says of it. The stage
//! draws it as a map that follows him; the phone reports where it is about once a second for as long as
//! `{"type":"navigation","on":true}` stands. What a fix means and what is told of it is `velody_logic::navigation`; what
//! is around the way is reached through [`Around`]. It runs beside everything else and speaks between.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use velody_logic::navigation::{self as rules, Destination, Guide, Place, Route, Trip};
use velody_logic::py::{num, value};
use velody_logic::weather::Coordinate;
use velody_out::places::PlacesError;
use velody_serve::{Cancelled, Stop};

use crate::actions::ActionsRef;
use crate::around::Around;
use crate::passed::NavError;
use crate::phone::PhoneRef;
use crate::spawn;
use velody_logic::protocol::msg;

/// The Python's logger of this module.
const LOG: &str = "velody.navigation";

/// Not sooner is a way found anew once more.
const AGAIN_S: f64 = 10.0;
const NO_PLACE_YET: &str = "지금 계신 곳을 아직 받지 못해서 안내를 시작하지 못했다. 잠시 뒤 다시 말해 달라고 한다";
const NO_ANSWER: &str = "길 찾기 서비스가 대답하지 않아 안내를 시작하지 못했다";

/// (latitude, longitude), as they were written.
type Here = (Coordinate, Coordinate);

/// The guide of the ways of all phones.
#[derive(Default)]
pub struct Navigator {
    state: RefCell<State>,
}

impl std::fmt::Debug for Navigator {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // where he goes is his
        out.write_str("Navigator")
    }
}

#[derive(Default)]
struct State {
    /// The way of each device; who is asked last stands last.
    trips: IndexMap<String, Rc<RefCell<Way>>>,
    /// Device: when, and how fast it was.
    speeds: HashMap<String, (f64, f64)>,
    /// The phones that are connected to a car, as their last fix told.
    cars: HashSet<String>,
    /// Device: the request whose way is looked for now; a later one, or an end, takes it away.
    asked: HashMap<String, u64>,
    requests: u64,
}

/// One way that is being gone.
struct Way {
    trip: Trip,
    /// The place as the search wrote it: the map is told it, and the router asked for it.
    goal: Destination,
    /// Where he was at the last fix.
    here: Here,
    /// When the way was last found anew.
    rerouted: f64,
}

/// Of `DeviceContext`, what only this slice reads and writes.
#[derive(Debug, Default)]
pub struct Context {
    /// The phone said in `hello` that it can follow a way.
    pub can_follow: bool,
}

/// A coordinate as a message or a search wrote it: a whole number stays one.
fn coordinate(value: &Value) -> Option<Coordinate> {
    num::Scalar::of(value).map(coordinate_of)
}

fn coordinate_of(number: num::Scalar) -> Coordinate {
    match number {
        num::Scalar::Integer(n) => Coordinate::Integer(n.into()),
        num::Scalar::Unsigned(n) => Coordinate::Integer(n.into()),
        num::Scalar::Float(n) => Coordinate::Float(n),
    }
}

fn point(lat: &Value, lon: &Value) -> Option<(f64, f64)> {
    Some((value::number(lat)?, value::number(lon)?))
}

/// `round(number)` and `round(number, digits)` for a message; `null` for what Python raises on.
fn whole(number: f64) -> Value {
    num::round(number).ok().and_then(|whole| i64::try_from(whole).ok()).map_or(Value::Null, Value::from)
}

fn six(number: f64) -> Value {
    num::round_to(number, 6).map_or(Value::Null, |number| json!(number))
}

fn spoken_distance(metres: f64) -> String {
    rules::spoken_distance(metres).unwrap_or_default()
}

impl Navigator {
    #[must_use]
    pub fn new() -> Rc<Self> {
        Rc::default()
    }

    fn way(&self, device: &str) -> Option<Rc<RefCell<Way>>> {
        self.state.borrow().trips.get(device).cloned()
    }

    fn in_car(&self, phone: &PhoneRef) -> bool {
        let phone = phone.borrow();
        phone.in_car || self.state.borrow().cars.contains(&phone.device)
    }

    /// Guides him to `to` and returns what she says of it, "" when he has asked for another way or ended it while this
    /// one was looked for. `mode`: "walk" or "drive" as he said it, "" to tell it.
    ///
    /// # Errors
    /// What he is told instead.
    pub async fn start(
        self: &Rc<Self>,
        around: &Rc<dyn Around>,
        session: &PhoneRef,
        to: &str,
        nearest: bool,
        mode: &str,
    ) -> Result<String, NavError> {
        // where this phone says it is: what is kept of another day is no place to set out from
        let (device, location) = {
            let phone = session.borrow();
            (phone.device.clone(), phone.location.clone())
        };
        let here = location.as_ref().and_then(|at| {
            let (lat, lon) = (at.get("lat")?, at.get("lon")?);
            Some(((coordinate(lat)?, coordinate(lon)?), point(lat, lon)?))
        });
        let Some((here, at)) = here else { return Err(NavError::NoWay(NO_PLACE_YET.to_owned())) };
        let asked = {
            let mut state = self.state.borrow_mut();
            state.requests = state.requests.wrapping_add(1);
            let asked = state.requests;
            state.asked.insert(device.clone(), asked);
            asked
        };
        let found = self.look_for(around, session, to, nearest, mode, (here, at)).await;
        let still = {
            let mut state = self.state.borrow_mut();
            let still = state.asked.get(&device) == Some(&asked);
            if still {
                state.asked.remove(&device);
            }
            still
        };
        let (goal, walk, route) = match found {
            Ok(found) => found,
            Err(Lost::Cancelled) => return Err(NavError::Stop(Stop::Cancelled)),
            Err(Lost::Places(why)) if why.is_lookup() => {
                tracing::info!(target: LOG, "no such place");
                return Err(NavError::NoWay(format!("'{to}'이라는 곳을 찾지 못해서 길을 안내할 수 없다")));
            }
            Err(Lost::Places(why)) => {
                tracing::warn!(target: LOG, "no way: {why}");
                return Err(NavError::NoWay(NO_ANSWER.to_owned()));
            }
        };
        if !still {
            return Ok(String::new());
        }
        let name = value::str(&goal.name);
        let length = spoken_distance(route.length());
        let took = rules::spoken_duration(route.seconds()).unwrap_or_default();
        let had_car = self.in_car(session);
        let can_follow = session.borrow().context.borrow().navigation.can_follow;
        let trip = Trip {
            device: device.clone(),
            goal: Place {
                name: Some(name.clone()),
                lat: value::number(&goal.lat).unwrap_or_default(),
                lon: value::number(&goal.lon).unwrap_or_default(),
            },
            walk,
            guide: Guide::new(route, walk),
            said: 0,
            rerouting: false,
            auto: Some(mode.is_empty()),
            had_car: Some(had_car),
            top: None,
            streak: None,
            here: Some(at),
            choice: None,
        };
        let way = Rc::new(RefCell::new(Way { trip, goal, here, rerouted: f64::NEG_INFINITY }));
        {
            let mut state = self.state.borrow_mut();
            if let Some(old) = state.trips.get(&device) {
                let mut old = old.borrow_mut();
                old.trip.said = old.trip.said.saturating_add(1);
            }
            state.trips.insert(device.clone(), Rc::clone(&way));
        }
        draw(&**around, &way);
        follow(around, &device, true);
        let how = if walk { "걸어서" } else { "차로" };
        let way = format!("{name}까지 {length}, {how} 약 {took} 걸리는 길");
        Ok(if can_follow {
            format!("{way}로 안내할게요.")
        } else {
            format!("{way}을 띄웠는데, 따라가며 안내하려면 앱 업데이트가 필요해요.")
        })
    }

    async fn look_for(
        &self,
        around: &Rc<dyn Around>,
        session: &PhoneRef,
        to: &str,
        nearest: bool,
        mode: &str,
        (here, at): (Here, (f64, f64)),
    ) -> Result<(Destination, bool, Route), Lost> {
        let goal = spawn::wait(around.destination(to, nearest, here)).await??;
        let end = coordinate(&goal.lat).zip(coordinate(&goal.lon));
        let Some(end) = end else { return Err(Lost::Places(PlacesError::Unreadable)) };
        let walk = match mode {
            "walk" => true,
            "" => {
                let Some(to) = point(&goal.lat, &goal.lon) else { return Err(Lost::Places(PlacesError::Unreadable)) };
                let speed = self.state.borrow().speeds.get(&session.borrow().device).copied();
                !rules::drives(self.in_car(session), speed, at, to, around.core().clock.mono())
            }
            _ => false,
        };
        let route = spawn::wait(around.route(here, end, walk)).await??;
        Ok((goal, walk, route))
    }

    /// He has said by the switch on the screen how he goes.
    pub fn set_mode(self: &Rc<Self>, around: &Rc<dyn Around>, device: &str, mode: &str) {
        let Some(way) = self.way(device) else { return };
        if mode != "walk" && mode != "drive" {
            return;
        }
        {
            let mut way = way.borrow_mut();
            way.trip.auto = Some(false);
            way.trip.choice = Some(mode == "walk");
        }
        self.as_chosen(around, &way);
    }

    /// Finds the way anew when the switch was last touched for the other way of going; while one is looked for, that
    /// follows it.
    fn as_chosen(self: &Rc<Self>, around: &Rc<dyn Around>, way: &Rc<RefCell<Way>>) {
        let (choice, here) = {
            let mut way = way.borrow_mut();
            let Some(choice) = way.trip.choice.filter(|choice| *choice != way.trip.walk && !way.trip.rerouting) else { return };
            way.trip.rerouting = true;
            (choice, way.here)
        };
        let words = if choice { "걷는 길로 바꿨어요." } else { "자동차 길로 바꿨어요." };
        self.reroute(around, way, here, choice, words);
    }

    /// Ends the way of this device; false when there is none.
    pub fn stop(self: &Rc<Self>, around: &Rc<dyn Around>, device: &str) -> bool {
        let (looked_for, way) = {
            let mut state = self.state.borrow_mut();
            (state.asked.remove(device).is_some(), state.trips.shift_remove(device))
        };
        let Some(way) = way else { return looked_for };
        {
            let mut way = way.borrow_mut();
            way.trip.said = way.trip.said.saturating_add(1);
        }
        around.stage_navigation(device, &object("off", Value::Bool(true)));
        follow(around, device, false);
        true
    }

    /// Where the phone is now, on a way or not: how fast, and whether in a car, is remembered for the next way.
    pub fn position(self: &Rc<Self>, around: &Rc<dyn Around>, session: &PhoneRef, data: &Map<String, Value>) {
        let device = session.borrow().device.clone();
        if around.connected(&device).is_some_and(|newest| !Rc::ptr_eq(&newest, session)) {
            return; // a line the phone has left says nothing of it any more
        }
        let core = around.core();
        let number = |key: &str| data.get(key).and_then(value::number);
        let measure = |key: &str| data.get(key).and_then(num::Scalar::of);
        let pace = measure("speed");
        let speed = pace.map(num::Scalar::number);
        let car = data.get("car") == Some(&Value::Bool(true));
        {
            let mut state = self.state.borrow_mut();
            if let Some(speed) = speed {
                state.speeds.insert(device.clone(), (core.clock.mono(), speed));
            }
            if data.contains_key("lat") {
                // a phone says with every fix whether it is in a car
                if car {
                    state.cars.insert(device.clone());
                } else {
                    state.cars.remove(&device);
                }
            }
        }
        let Some(way) = self.way(&device) else { return };
        if data.get("off").is_some_and(value::truthy) {
            self.stop(around, &device);
            self.say(around, &way, "위치를 알 수 없어서 길 안내를 마칠게요.".to_owned());
            return;
        }
        let Some((lat, lon)) = measure("lat").zip(measure("lon")) else { return };
        let here = (coordinate_of(lat), coordinate_of(lon));
        let fix = {
            let mut way = way.borrow_mut();
            way.here = here;
            way.trip.here = Some((lat.number(), lon.number()));
            way.trip.guide.update((lat, lon), number("accuracy"), pace, measure("heading"))
        };
        let fix = match fix {
            Ok(fix) => fix,
            Err(why) => {
                tracing::warn!(target: LOG, "a fix cannot be placed on the way: {}", why.name());
                return;
            }
        };
        around.stage_navigation(&device, &object("at", serde_json::to_value(&fix.at).unwrap_or_default()));
        if fix.arrived {
            self.state.borrow_mut().trips.shift_remove(&device);
            let (name, words) = {
                let way = way.borrow();
                (way.goal.name.clone(), format!("{}에 도착했어요. 길 안내를 마칠게요.", value::str(&way.goal.name)))
            };
            around.stage_navigation(&device, &object("arrived", json!({"name": name})));
            follow(around, &device, false);
            self.say(around, &way, words);
            return;
        }
        let (other, rerouting, walk, rerouted) = {
            let mut way = way.borrow_mut();
            let other = way.trip.other_way(speed, car);
            (other, way.trip.rerouting, way.trip.walk, way.rerouted)
        };
        if other && !rerouting {
            {
                let mut way = way.borrow_mut();
                way.trip.streak = Some(0);
                way.trip.rerouting = true;
            }
            let words = if walk {
                "차로 이동하시는 것 같아 자동차 길로 바꿨어요."
            } else {
                "걸어가시는 것 같아 걷는 길로 바꿨어요."
            };
            self.reroute(around, &way, here, !walk, words);
        } else if fix.off && !rerouting && core.clock.mono() - rerouted >= AGAIN_S {
            way.borrow_mut().trip.rerouting = true;
            self.reroute(around, &way, here, walk, "길을 벗어나서 새 길로 안내할게요.");
        } else if let Some(words) = fix.say {
            self.say(around, &way, words);
        }
    }

    /// What the mind knows of the way, so that "얼마나 남았어?" is answered at once.
    #[must_use]
    pub fn about(&self, device: &str) -> String {
        self.way(device).map_or_else(String::new, |way| way.borrow().trip.about().unwrap_or_default())
    }

    /// A phone says hello: whether it can follow a way, and whether it is still doing so.
    pub fn phone_arrived(&self, around: &Rc<dyn Around>, session: &PhoneRef, hello: &Map<String, Value>) {
        let device = {
            let phone = session.borrow();
            phone.context.borrow_mut().navigation.can_follow = hello.get("navigation") == Some(&Value::Bool(true));
            phone.device.clone()
        };
        if self.way(&device).is_some() {
            follow(around, &device, true);
        } else if hello.get("navigating").is_some_and(value::truthy) {
            follow(around, &device, false);
        }
    }

    /// The stage has forgotten the ways.
    pub fn stage_is_back(&self, around: &Rc<dyn Around>) {
        for way in self.state.borrow().trips.values() {
            draw(&**around, way);
        }
    }

    /// Looks for the way anew, for `walk`, and says `words` when it is there.
    fn reroute(self: &Rc<Self>, around: &Rc<dyn Around>, way: &Rc<RefCell<Way>>, here: Here, walk: bool, words: &'static str) {
        let navigator = Rc::clone(self);
        let way = Rc::clone(way);
        let around_then = Rc::clone(around);
        around.background().spawn("navigation: a new way", |_| async move {
            let goal = {
                let way = way.borrow();
                coordinate(&way.goal.lat).zip(coordinate(&way.goal.lon))
            };
            let found = match goal {
                Some(goal) => spawn::wait(around_then.route(here, goal, walk)).await.map(Result::ok),
                None => Ok(None),
            };
            {
                let mut way = way.borrow_mut();
                way.trip.rerouting = false;
                way.rerouted = around_then.core().clock.mono();
            }
            // the old way stays on the screen, and is left again if he is still away from it
            let route = found?;
            if route.is_none() {
                tracing::warn!(target: LOG, "no new way");
            }
            navigator.found(&around_then, &way, route, walk, words);
            Ok(())
        });
    }

    fn found(self: &Rc<Self>, around: &Rc<dyn Around>, way: &Rc<RefCell<Way>>, route: Option<Route>, walk: bool, words: &str) {
        let device = way.borrow().trip.device.clone();
        if !self.way(&device).is_some_and(|current| Rc::ptr_eq(&current, way)) {
            return;
        }
        let choice = way.borrow().trip.choice;
        if choice.is_some_and(|choice| choice != walk) {
            // the switch was touched for the other way meanwhile: this one is not wanted
            self.as_chosen(around, way);
            return;
        }
        let Some(route) = route else {
            way.borrow_mut().trip.choice = None; // it cannot be had now: the way he is on is still found anew when he leaves it
            return;
        };
        {
            let mut way = way.borrow_mut();
            way.trip.walk = walk;
            way.trip.guide = Guide::new(route, walk);
        }
        draw(&**around, way);
        self.say(around, way, words.to_owned());
    }

    /// Says `words` of the way, unless something newer of it is to be said meanwhile.
    fn say(&self, around: &Rc<dyn Around>, way: &Rc<RefCell<Way>>, words: String) {
        let number = {
            let mut way = way.borrow_mut();
            way.trip.said = way.trip.said.saturating_add(1);
            way.trip.said
        };
        let way = Rc::clone(way);
        let around_then = Rc::clone(around);
        around.background().spawn("navigation: a turn", |_| async move {
            let device = way.borrow().trip.device.clone();
            let Some(session) = around_then.connected(&device) else { return Ok(()) };
            let floor = around_then.floor(&session);
            let _turn = spawn::wait(floor.enter()).await?;
            let phone = around_then.phone(&session);
            // a turn that was overtaken while she spoke is not told any more
            if number == way.borrow().trip.said && !phone.borrow().closed {
                around_then.report(&phone, &words, true, true).await?;
            }
            Ok::<(), Stop>(())
        });
    }
}

/// Why no way was found.
enum Lost {
    Cancelled,
    Places(PlacesError),
}

impl From<Cancelled> for Lost {
    fn from(_: Cancelled) -> Self {
        Self::Cancelled
    }
}

impl From<PlacesError> for Lost {
    fn from(why: PlacesError) -> Self {
        Self::Places(why)
    }
}

fn object(key: &str, value: Value) -> Map<String, Value> {
    let mut object = Map::new();
    object.insert(key.to_owned(), value);
    object
}

/// Has the map drawn.
fn draw(around: &dyn Around, way: &Rc<RefCell<Way>>) {
    let (device, message) = {
        let way = way.borrow();
        let route = way.trip.guide.route();
        let line: Vec<Value> = route.line().iter().map(|&(lat, lon)| json!([six(lon), six(lat)])).collect();
        let steps: Vec<Value> = route
            .steps()
            .iter()
            .map(|step| json!({"at": whole(step.at), "icon": step.icon, "label": step.sign, "road": step.road, "point": [step.lon, step.lat]}))
            .collect();
        let route = json!({
            "line": line, "to": way.goal, "walk": way.trip.walk, "length": whole(route.length()), "seconds": whole(route.seconds()), "steps": steps,
        });
        (way.trip.device.clone(), object("route", route))
    };
    around.stage_navigation(&device, &message);
}

/// Tells the phone of this device to report where it is, or to stop.
fn follow(around: &Rc<dyn Around>, device: &str, on: bool) {
    let Some(session) = around.connected(device) else { return };
    let around_then = Rc::clone(around);
    around
        .background()
        .spawn("navigation: follow", |_| async move { around_then.send(&session, msg("navigation", [("on", Value::Bool(on))])).await });
}

/// The actions' navigator, and they as what is around it.
fn of(actions: &ActionsRef) -> (Rc<Navigator>, Rc<dyn Around>) {
    (Rc::clone(&actions.borrow().navigator), Rc::new(Rc::clone(actions)))
}

/// Guides him to `to` and returns what she says of it, "" when he has asked for another way meanwhile. `mode`:
/// "walk", "drive" or "" to tell it.
///
/// # Errors
/// What he is told instead.
pub async fn start(actions: &ActionsRef, phone: &PhoneRef, to: &str, nearest: bool, mode: &str) -> Result<String, NavError> {
    let (navigator, around) = of(actions);
    navigator.start(&around, phone, to, nearest, mode).await
}

/// He has said by the switch on the screen how he goes.
pub fn set_mode(actions: &ActionsRef, device: &str, mode: &str) {
    let (navigator, around) = of(actions);
    navigator.set_mode(&around, device, mode);
}

/// Ends the way of this device; false when there is none.
pub fn stop(actions: &ActionsRef, device: &str) -> bool {
    let (navigator, around) = of(actions);
    navigator.stop(&around, device)
}

/// Whether this device is on a way (`device in navigator.trips`).
#[must_use]
pub fn on_the_way(actions: &ActionsRef, device: &str) -> bool {
    of(actions).0.state.borrow().trips.contains_key(device)
}

/// Where the phone is now.
pub fn position(actions: &ActionsRef, phone: &PhoneRef, data: &Map<String, Value>) {
    let (navigator, around) = of(actions);
    navigator.position(&around, phone, data);
}

/// The way of this device in words, "" when there is none.
#[must_use]
pub fn about(actions: &ActionsRef, device: &str) -> String {
    of(actions).0.about(device)
}

/// A phone says hello: whether it can follow a way, and whether it still does.
pub fn phone_arrived(actions: &ActionsRef, phone: &PhoneRef, hello: &Map<String, Value>) {
    let (navigator, around) = of(actions);
    navigator.phone_arrived(&around, phone, hello);
}

/// The stage has forgotten the ways.
pub fn stage_is_back(actions: &ActionsRef) {
    let (navigator, around) = of(actions);
    navigator.stage_is_back(&around);
}
