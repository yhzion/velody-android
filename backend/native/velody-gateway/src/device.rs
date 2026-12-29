//! `session.context` of the Python: what is kept of one device across its connections. `Actions.phone_arrived` hands it
//! from the old connection to the new one. Here is what more than one slice reads or writes; what one slice alone uses
//! is in its file and held here as a whole.
//!
//! An `Option` is `None` where the Python has no such key.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use serde_json::{Map, Value};
use velody_logic::side_talk::Sing;

use crate::answer::{Deed, Question, Turn};
use crate::phone::Button;
use crate::{actions, navigation, speech};

/// A song as the music code and the phone's contract write it.
pub type Track = Map<String, Value>;
/// One track dict of the Python, held in several places at once: a place in a list is filled (`_fill`) and a song made
/// ready (`_with_recording`) after it was handed on, and all who hold it see that.
pub type Song = Rc<RefCell<Track>>;
pub type PlaylistRef = Rc<RefCell<Playlist>>;

#[derive(Default)]
pub struct DeviceContext {
    /// How much he has said.
    pub words: u64,
    /// When he said the last of it, on the monotonic clock.
    pub words_at: f64,
    /// Words a page wrote, not he, that wait for their request.
    pub touched: Vec<String>,
    /// Words that a song or a video may have said, that wait for their request.
    pub over_sound: Vec<String>,
    /// Typed or injected words, until their request has taken them.
    pub unheard: Option<String>,
    /// Set by `go_on` for those words: they answer a question.
    pub reply: Option<Rc<Reply>>,
    /// The requests that are being worked on.
    pub working: Vec<Rc<RefCell<Turn>>>,
    /// The people she has spoken to.
    pub guests: Option<Rc<RefCell<speech::Guests>>>,
    /// The number of the request for music that counts.
    pub music_request: i64,
    pub now_playing: Option<String>,
    pub playlist: Option<PlaylistRef>,
    pub played_at: f64,
    /// What he may agree to.
    pub offers: Offers,
    /// What was last found for a wish for songs.
    pub songs_found: Option<SongsFound>,
    /// What was last looked up, as the mind reads it.
    pub research: String,
    /// When the request for it was made.
    pub research_at: f64,
    /// It holds what stands in his mail or a calendar.
    pub private_last: bool,
    /// Until when she has told him from his mail or calendar a moment ago.
    pub private_until: Option<f64>,
    /// ... and of his files.
    pub files_until: Option<f64>,
    /// When he is asked to sing.
    pub sing: Option<Sing>,
    pub phones: actions::phones::Context,
    pub turn: actions::turn::Context,
    pub check: actions::check::Context,
    pub queue: actions::queue::Context,
    pub speech: speech::Context,
    pub navigation: navigation::Context,
}

impl std::fmt::Debug for DeviceContext {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // what it holds is his
        out.write_str("DeviceContext")
    }
}

/// The songs on the phone, as she sent them.
#[derive(Debug)]
pub struct Playlist {
    pub tracks: Vec<Song>,
    /// Songs still being looked for.
    pub coming: Vec<Song>,
    pub query: String,
    pub preparing: bool,
    pub token: Option<String>,
    /// The song at which the radio has filled the list.
    pub filled_at: Option<String>,
    /// The song the phone was told comes next, and the stage has been told of.
    pub up_next: Option<String>,
    /// What the phone last said plays and comes next (`track_id`, `next_id`).
    pub report: Option<(Value, Value)>,
}

#[derive(Debug)]
pub struct SongsFound {
    pub at: f64,
    pub tracks: Vec<Song>,
}

/// Python's dict of an offer: one object, which whoever holds it reads and changes, and knows again by `is`.
pub type OfferRef = Rc<RefCell<Offer>>;

/// One offer of each kind.
#[derive(Default)]
pub struct Offers {
    pub action: Option<OfferRef>,
    pub update: Option<OfferRef>,
    pub dev: Option<OfferRef>,
}

/// Something he may agree to, by a button or in words, for a while.
pub struct Offer {
    pub at: f64,
    /// How it was asked.
    pub question: Option<String>,
    pub buttons: Vec<Button>,
    /// What a yes does.
    pub run: Option<Deed>,
    /// The question that offers it, to put it again.
    pub again: Option<Rc<RefCell<Question>>>,
    /// The songs it would play.
    pub tracks: Vec<Song>,
    /// Of a change of the app.
    pub task_id: String,
    pub version: String,
    pub request: String,
    /// It has waited since an earlier day.
    pub old: bool,
}

/// What a `go_on` says of the words it hands to the next request.
pub struct Reply {
    /// The question that these words answer.
    pub to: String,
    /// He pressed a button.
    pub pressed: bool,
    /// Written by the request: whether the words were meant for Velody.
    pub meant: Cell<bool>,
    pub on: Option<Rc<RefCell<Question>>>,
    /// What the question offered to choose from.
    pub choices: String,
}
