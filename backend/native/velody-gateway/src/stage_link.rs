//! G19, the line to the stage (`stage_link.py`), for the actions. What it decides is `velody_logic::stage_link`.
//! Needs nothing but the frame.

use std::rc::Rc;

use serde_json::{Map, Value};
use velody_serve::{Stop, not_yet};

use crate::device::Track;
use crate::passed::{ShowWhat, StageHands};

/// The one line to the stage server. Its fields and course come with G19.
#[derive(Debug)]
pub struct StageLink {}

impl StageLink {
    #[must_use]
    pub fn new(_url: &str, _hands: StageHands) -> Rc<Self> {
        not_yet("G19", "StageLink.__init__")
    }

    /// Whether the stage holds the line now.
    #[must_use]
    pub fn connected(&self) -> bool {
        not_yet("G19", "connected")
    }

    /// Begins to hold the line.
    pub fn start(&self) {
        not_yet("G19", "start")
    }

    /// Puts an answer on the phone's screen and returns its id.
    pub fn show(&self, _device: &str, _ask: &str, _what: ShowWhat, _location: Option<Map<String, Value>>) -> String {
        not_yet("G19", "show")
    }

    /// Has a lesson prepared and returns its id.
    pub fn teach(
        &self,
        _device: &str,
        _ask: &str,
        _wait: &str,
        _location: Option<Map<String, Value>>,
        _kept: &str,
        _before: &str,
    ) -> String {
        not_yet("G19", "teach")
    }

    /// She speaks to people who are there; returns the id of the screen.
    pub fn speech(&self, _device: &str, _to: &str, _occasion: &str) -> String {
        not_yet("G19", "speech")
    }

    /// The one thought of a speech that they are to remember.
    pub fn thought(&self, _moment: &str, _text: &str) {
        not_yet("G19", "thought")
    }

    pub fn begin(&self, _moment: &str) {
        not_yet("G19", "begin")
    }

    pub fn saying(&self, _moment: &str, _n: i64, _first: usize, _last: usize, _wait: f64, _lasts: f64) {
        not_yet("G19", "saying")
    }

    pub fn said(&self, _moment: &str) {
        not_yet("G19", "said")
    }

    pub fn answered(&self, _moment: &str, _n: i64, _words: &str) {
        not_yet("G19", "answered")
    }

    pub fn facts(&self, _moment: &str, _data: &Map<String, Value>, _private: bool) {
        not_yet("G19", "facts")
    }

    pub fn outside(&self, _device: &str, _location: Option<Map<String, Value>>) {
        not_yet("G19", "outside")
    }

    pub fn perform(&self, _device: &str, _track: &Track) {
        not_yet("G19", "perform")
    }

    pub fn prepare(&self, _device: &str, _track: &Track) {
        not_yet("G19", "prepare")
    }

    pub fn scout(&self, _tracks: &[Track]) {
        not_yet("G19", "scout")
    }

    /// What the stage has of the dance of a song.
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn dance(&self, _track: &Track, _limit: f64) -> Result<String, Stop> {
        not_yet("G19", "dance")
    }

    pub fn lyrics(&self, _track: &Track) {
        not_yet("G19", "lyrics")
    }

    /// What he asks of the songs while they play: what cannot be done, `None` when the stage does not answer.
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn wish(&self, _device: &str, _wish: &Map<String, Value>, _limit: f64) -> Result<Option<Vec<String>>, Stop> {
        not_yet("G19", "wish")
    }

    pub fn support(&self, _device: &str, _state: &Map<String, Value>) {
        not_yet("G19", "support")
    }

    pub fn queue(&self, _device: &str, _jobs: &[Value]) {
        not_yet("G19", "queue")
    }

    pub fn card(&self, _device: &str, _card: &Value) {
        not_yet("G19", "card")
    }

    /// Takes the card `id` away, or all of them for "".
    pub fn card_away(&self, _device: &str, _id: &str) {
        not_yet("G19", "card_away")
    }

    pub fn navigation(&self, _device: &str, _message: &Map<String, Value>) {
        not_yet("G19", "navigation")
    }

    pub fn clear(&self, _device: &str, _anew: bool, _song: bool) {
        not_yet("G19", "clear")
    }

    /// The facts found for `moment`; `None` when the stage has not answered within `limit` seconds.
    ///
    /// # Errors
    /// When the wait cannot go on.
    pub async fn looked_up(&self, _moment: &str, _limit: f64) -> Result<Option<Map<String, Value>>, Stop> {
        not_yet("G19", "looked_up")
    }
}
