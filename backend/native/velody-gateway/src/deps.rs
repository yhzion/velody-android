//! Python's `voice_gateway.Deps`: what the gateway asks of others. `server::make_deps` and `actions::phones::install`
//! fill it; a test fills what it needs, as Python lets all of them but the ear be `None`. The wake and stop words are
//! `velody_logic::phrases`; `clock` is `Core::clock`.

use std::rc::Rc;
use std::sync::Arc;

use futures_util::future::LocalBoxFuture;
use serde_json::{Map, Value};
use velody_logic::side_talk::Sing;
use velody_serve::Stop;
use velody_store::memory::Memory;

use crate::gateway::Core;
use crate::phone::{PhoneRef, Role};
use crate::support::Support;

/// An answer that comes later, on the loop thread.
pub type Later<T> = LocalBoxFuture<'static, T>;
/// Recognition: a WAV file in, the words out (`stt_transcribe`).
pub type Transcribe = Rc<dyn Fn(Vec<u8>) -> Later<Result<String, Stop>>>;
/// The same for conversation support: with likely words, and private (`overhear`).
pub type Overhear = Rc<dyn Fn(Vec<u8>, String) -> Later<Result<String, Stop>>>;
/// Text in her voice (`tts_synthesize`).
pub type Synthesize = Rc<dyn Fn(String) -> Later<Result<Rc<[f32]>, Stop>>>;
/// Readback alone borrows the words and owns the samples. Neither goes to the ordinary cache.
pub type PrivateSynthesis = Rc<dyn for<'a> Fn(&'a str) -> LocalBoxFuture<'a, Option<Vec<f32>>>>;
/// Whether words, after those turns and with music or without, are for Velody (`side_talk.ask_ear`).
pub type ForHer = Rc<dyn Fn(Rc<Core>, String, Vec<(Role, String)>, bool) -> Later<Result<bool, Stop>>>;
/// Whether he sings along where she has asked him to (`side_talk.ask_singing`).
pub type Singing = Rc<dyn Fn(Rc<Core>, String, Sing) -> Later<Result<bool, Stop>>>;
/// What was said before that may answer a question, at most so many (`recall.py`).
pub type Recall = Rc<dyn Fn(String, usize) -> Later<Result<Vec<Map<String, Value>>, Stop>>>;
/// Conversation support for a phone that has said who it is.
pub type MakeSupport = Rc<dyn Fn(&PhoneRef) -> Result<Rc<Support>, Stop>>;
/// The words of his that are for her, done as the boss's request.
pub type OnUserText = Rc<dyn Fn(PhoneRef, String) -> Later<Result<(), Stop>>>;
/// A message of the phone that the actions take.
pub type OnControl = Rc<dyn Fn(PhoneRef, Map<String, Value>) -> Later<Result<(), Stop>>>;
/// A caption put right by a model, with the lines before it.
pub type Polish = Rc<dyn Fn(String, Vec<(Role, String)>) -> Later<Result<String, Stop>>>;
/// What is begun once the loop runs.
pub type OnStart = Box<dyn Fn(&Rc<Core>)>;
/// A waiting question goes to the stage server through this.
pub type ToStage = Rc<dyn Fn(Value)>;

#[derive(Default)]
pub struct Deps {
    /// Her memory of him and of their talks; `None` when it could not be opened: then she goes on without it.
    pub memory: Option<Arc<Memory>>,
    /// `None` until `make_deps` (with the ear of O8).
    pub transcribe: Option<Transcribe>,
    pub overhear: Option<Overhear>,
    /// `None`: what she says is shown.
    pub synthesize: Option<Synthesize>,
    /// Present only after a positive health check. No error body or ordinary speech fallback.
    pub synthesize_private: Option<PrivateSynthesis>,
    pub for_her: Option<ForHer>,
    pub singing: Option<Singing>,
    pub recall: Option<Recall>,
    pub support: Option<MakeSupport>,
    pub on_user_text: Option<OnUserText>,
    pub on_control: Option<OnControl>,
    pub polish: Option<Polish>,
    /// Called once, on the running loop, when the gateway listens.
    pub on_start: Option<OnStart>,
    pub to_stage: Option<ToStage>,
}
