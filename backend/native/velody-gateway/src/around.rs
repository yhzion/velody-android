//! What speaking to people, a lesson and the way he is on reach around them (G22, G28): the actions, what other slices
//! do with a phone, the line to the stage and the outside. The Python hands `Speech`, `Teaching` and `Navigator` the
//! `actions` and a `session` and calls what they need of those. Here the same calls stand in one trait, which the
//! actions fill, so that the course of the three can be held against the Python's with all of this played.

use std::cell::RefCell;
use std::rc::Rc;

use futures_util::future::LocalBoxFuture;
use serde_json::{Map, Value};
use velody_logic::lookup::Page;
use velody_logic::navigation::{Destination, Route};
use velody_logic::weather::Coordinate;
use velody_out::places::PlacesError;
use velody_out::roles::Said;
use velody_serve::{Cancel, Stop, Turnstile};

use crate::actions::{ActionsRef, find, phones};
use crate::gateway::Core;
use crate::phone::{Answer, Button, PhoneRef};
use crate::shared::HANDED_S;
use crate::spawn::Tasks;
use crate::speech::Speech;
use crate::teaching::Teaching;
use crate::{haru, line, question, speak};

/// A call that is waited for.
pub type Call<'a, T> = LocalBoxFuture<'a, T>;

pub trait Around {
    fn core(&self) -> Rc<Core>;
    /// `actions.spawn`: work that outlives what started it.
    fn background(&self) -> Rc<Tasks>;

    // -- actions
    /// `actions.phones.get(device)`
    fn connected(&self, device: &str) -> Option<PhoneRef>;
    /// The line to answer on (`actions.phone`).
    fn phone(&self, session: &PhoneRef) -> PhoneRef;
    fn floor(&self, session: &PhoneRef) -> Turnstile;
    fn location(&self, session: &PhoneRef) -> Option<Map<String, Value>>;
    fn send<'a>(&'a self, session: &'a PhoneRef, payload: String) -> Call<'a, Result<(), Stop>>;
    fn tell<'a>(&'a self, session: &'a PhoneRef, text: &'a str) -> Call<'a, Result<(), Stop>>;
    fn keep_lesson(&self, lesson: &Rc<RefCell<Teaching>>) -> Result<(), Stop>;
    fn offer_lesson<'a>(&'a self, lesson: &'a Rc<RefCell<Teaching>>, text: &'a str) -> Call<'a, Result<(), Stop>>;

    // -- the phone, of other slices
    fn hold_haru<'a>(&'a self, phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>>;
    fn release_haru<'a>(&'a self, phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>>;
    fn report<'a>(&'a self, phone: &'a PhoneRef, words: &'a str, again: bool, passing: bool) -> Call<'a, Result<bool, Stop>>;
    fn ask<'a>(&'a self, phone: &'a PhoneRef, text: &'a str, buttons: Vec<Button>, ttl_s: f64) -> Call<'a, Result<Option<Answer>, Stop>>;
    fn end_question<'a>(&'a self, phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>>;
    fn address<'a>(&'a self, phone: &'a PhoneRef, speech: &'a Rc<Speech>) -> Call<'a, Result<(), Stop>>;
    fn send_json<'a>(&'a self, phone: &'a PhoneRef, payload: String) -> Call<'a, Result<bool, Stop>>;
    fn play_frame<'a>(&'a self, phone: &'a PhoneRef, audio: &'a [f32]) -> Call<'a, Result<bool, Stop>>;

    // -- the stage
    fn stage_connected(&self) -> bool;
    fn stage_teach(&self, device: &str, ask: &str, wait: &str, location: Option<Map<String, Value>>, kept: &str, before: &str) -> String;
    fn stage_begin(&self, moment: &str);
    fn stage_saying(&self, moment: &str, n: i64, first: usize, last: usize, wait: f64, lasts: f64);
    fn stage_said(&self, moment: &str);
    fn stage_answered(&self, moment: &str, n: i64, words: &str);
    fn stage_speech(&self, device: &str, to: &str, occasion: &str) -> String;
    fn stage_thought(&self, moment: &str, text: &str);
    fn stage_navigation(&self, device: &str, message: &Map<String, Value>);

    // -- the outside
    fn destination<'a>(&'a self, to: &'a str, nearest: bool, here: (Coordinate, Coordinate)) -> Call<'a, Result<Destination, PlacesError>>;
    fn route(&self, start: (Coordinate, Coordinate), end: (Coordinate, Coordinate), walk: bool) -> Call<'_, Result<Route, PlacesError>>;
    /// What the web says to these queries, the pages that speak of one of `names` first.
    fn sources<'a>(&'a self, queries: &'a [String], names: &'a [String]) -> Call<'a, Result<Vec<Page>, String>>;
    /// What the writer of a speech writes, piece by piece.
    fn write<'a>(&'a self, messages: &'a [Value], on: Box<dyn FnMut(&str) + 'a>) -> Call<'a, Result<(), String>>;
    /// The answer of the quick model, without thought, within `within` seconds.
    fn check<'a>(&'a self, messages: &'a [Value], within: f64) -> Call<'a, Result<String, String>>;
}

impl Around for ActionsRef {
    fn core(&self) -> Rc<Core> {
        Rc::clone(&self.borrow().core)
    }

    fn background(&self) -> Rc<Tasks> {
        Rc::clone(&self.borrow().background)
    }

    fn connected(&self, device: &str) -> Option<PhoneRef> {
        self.borrow().phones.get(device).cloned()
    }

    fn phone(&self, session: &PhoneRef) -> PhoneRef {
        phones::phone(self, session)
    }

    fn floor(&self, session: &PhoneRef) -> Turnstile {
        phones::floor(session)
    }

    fn location(&self, session: &PhoneRef) -> Option<Map<String, Value>> {
        phones::location(self, session)
    }

    fn send<'a>(&'a self, session: &'a PhoneRef, payload: String) -> Call<'a, Result<(), Stop>> {
        Box::pin(phones::send(self, session, payload, HANDED_S))
    }

    fn tell<'a>(&'a self, session: &'a PhoneRef, text: &'a str) -> Call<'a, Result<(), Stop>> {
        Box::pin(async move { phones::tell(self, session, text, false).await.map(drop) })
    }

    fn keep_lesson(&self, lesson: &Rc<RefCell<Teaching>>) -> Result<(), Stop> {
        find::keep_lesson(self, lesson)
    }

    fn offer_lesson<'a>(&'a self, lesson: &'a Rc<RefCell<Teaching>>, text: &'a str) -> Call<'a, Result<(), Stop>> {
        Box::pin(find::offer_lesson(self, lesson, text))
    }

    fn hold_haru<'a>(&'a self, phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>> {
        Box::pin(haru::hold_haru(phone))
    }

    fn release_haru<'a>(&'a self, phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>> {
        Box::pin(haru::release_haru(phone, true))
    }

    fn report<'a>(&'a self, phone: &'a PhoneRef, words: &'a str, again: bool, passing: bool) -> Call<'a, Result<bool, Stop>> {
        Box::pin(speak::report(phone, words, again, passing))
    }

    fn ask<'a>(&'a self, phone: &'a PhoneRef, text: &'a str, buttons: Vec<Button>, ttl_s: f64) -> Call<'a, Result<Option<Answer>, Stop>> {
        Box::pin(question::ask(phone, text, buttons, ttl_s, false))
    }

    fn end_question<'a>(&'a self, phone: &'a PhoneRef) -> Call<'a, Result<(), Stop>> {
        Box::pin(question::end_question(phone, None, None))
    }

    fn address<'a>(&'a self, phone: &'a PhoneRef, speech: &'a Rc<Speech>) -> Call<'a, Result<(), Stop>> {
        Box::pin(speak::address(phone, speech))
    }

    fn send_json<'a>(&'a self, phone: &'a PhoneRef, payload: String) -> Call<'a, Result<bool, Stop>> {
        Box::pin(line::send_json(phone, payload))
    }

    fn play_frame<'a>(&'a self, phone: &'a PhoneRef, audio: &'a [f32]) -> Call<'a, Result<bool, Stop>> {
        Box::pin(speak::play_frame(phone, audio))
    }

    fn stage_connected(&self) -> bool {
        let stage = Rc::clone(&self.borrow().stage);
        stage.connected()
    }

    fn stage_teach(&self, device: &str, ask: &str, wait: &str, location: Option<Map<String, Value>>, kept: &str, before: &str) -> String {
        let stage = Rc::clone(&self.borrow().stage);
        stage.teach(device, ask, wait, location, kept, before)
    }

    fn stage_begin(&self, moment: &str) {
        let stage = Rc::clone(&self.borrow().stage);
        stage.begin(moment);
    }

    fn stage_saying(&self, moment: &str, n: i64, first: usize, last: usize, wait: f64, lasts: f64) {
        let stage = Rc::clone(&self.borrow().stage);
        stage.saying(moment, n, first, last, wait, lasts);
    }

    fn stage_said(&self, moment: &str) {
        let stage = Rc::clone(&self.borrow().stage);
        stage.said(moment);
    }

    fn stage_answered(&self, moment: &str, n: i64, words: &str) {
        let stage = Rc::clone(&self.borrow().stage);
        stage.answered(moment, n, words);
    }

    fn stage_speech(&self, device: &str, to: &str, occasion: &str) -> String {
        let stage = Rc::clone(&self.borrow().stage);
        stage.speech(device, to, occasion)
    }

    fn stage_thought(&self, moment: &str, text: &str) {
        let stage = Rc::clone(&self.borrow().stage);
        stage.thought(moment, text);
    }

    fn stage_navigation(&self, device: &str, message: &Map<String, Value>) {
        let stage = Rc::clone(&self.borrow().stage);
        stage.navigation(device, message);
    }

    fn destination<'a>(&'a self, to: &'a str, nearest: bool, here: (Coordinate, Coordinate)) -> Call<'a, Result<Destination, PlacesError>> {
        let core = self.core();
        Box::pin(async move { core.places.destination(to, nearest, here).await })
    }

    fn route(&self, start: (Coordinate, Coordinate), end: (Coordinate, Coordinate), walk: bool) -> Call<'_, Result<Route, PlacesError>> {
        let core = self.core();
        Box::pin(async move { core.places.route(start, end, walk).await })
    }

    fn sources<'a>(&'a self, queries: &'a [String], names: &'a [String]) -> Call<'a, Result<Vec<Page>, String>> {
        let core = self.core();
        // `lookup.sources` with its own room and number of passages
        Box::pin(async move { core.lookups.sources(queries, names, 1100, 9).await.map_err(|why| why.to_string()) })
    }

    fn write<'a>(&'a self, messages: &'a [Value], mut on: Box<dyn FnMut(&str) + 'a>) -> Call<'a, Result<(), String>> {
        let core = self.core();
        Box::pin(async move {
            let stop = Cancel::new(); // whoever gives up drops the future
            let written = core.roles.stream("speech", messages, 4000, false, &stop, |said| {
                if let Said::Piece(piece) = said {
                    on(piece);
                }
            });
            written.await.map_err(|why| why.message)
        })
    }

    fn check<'a>(&'a self, messages: &'a [Value], within: f64) -> Call<'a, Result<String, String>> {
        let core = self.core();
        Box::pin(async move {
            let model = core.models.chosen("fast").map_err(|why| why.to_string())?;
            core.models.ask(&model, messages, 2, Some("none"), within).await.map_err(|why| why.to_string())
        })
    }
}
