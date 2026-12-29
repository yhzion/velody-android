//! What kind of music a song is, as its recording sounds (`taste.of`): soon from a part of it, then from the whole. The
//! record that is made of what is heard is `velody_logic::taste`.

use super::kit::Kit;
use serde_json::{Value, json};
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::task::Poll;
use tokio::sync::mpsc;
use velody_logic::director::Object;
use velody_logic::py::value;
use velody_logic::sys;
use velody_logic::taste::{self as rules, INSIDE, PART_S};
use velody_serve::{Cancel, Parts, Stop, Task, until};

/// One `taste.of`: whom it tells, and what ends it.
struct Hearing {
    kit: Rc<Kit>,
    /// The track as it is now: its words may come while it is heard.
    track: Box<dyn Fn() -> Object>,
    tell: mpsc::Sender<Result<Object, Stop>>,
    cancel: Cancel,
}

impl Hearing {
    /// Waits for `future`, unless the song is taken back or nobody listens any more.
    async fn wait<F: Future>(&self, future: F) -> Result<F::Output, Stop> {
        let mut future = pin!(future);
        let mut gone = pin!(self.tell.closed());
        let either = poll_fn(|cx| match future.as_mut().poll(cx) {
            Poll::Ready(out) => Poll::Ready(Some(out)),
            Poll::Pending => gone.as_mut().poll(cx).map(|()| None),
        });
        until(&self.cancel, either).await?.ok_or(Stop::Cancelled)
    }

    /// The first answer of the listener about a recording (`_heard`).
    async fn heard(&self, audio: &str, part: Option<f64>) -> Result<Object, Stop> {
        let mut question = Object::new();
        question.insert("audio".to_owned(), Value::from(audio));
        question.insert("part".to_owned(), part.map_or(Value::Null, |inside| json!([inside, PART_S])));
        let mut answer =
            self.wait(self.kit.palate.ask(question, self.cancel.clone())).await??.ok_or_else(|| Stop::Failed("no answer".into()))?;
        answer.insert("from".to_owned(), Value::from(if part.is_some() { "part" } else { "whole" }));
        Ok(answer)
    }

    /// Tells what is heard, and gives it back for the log.
    async fn say(&self, heard: &Object, measured: Option<&Object>) -> Result<Object, Stop> {
        let told = rules::record(heard, &(self.track)(), measured)?;
        self.wait(self.tell.send(Ok(told.clone()))).await?.map_err(|_nobody| Stop::Cancelled)?;
        // The generator of the Python goes on only when it is asked for more: not before what it gave has been taken,
        // and not at all when whoever took it has left.
        drop(self.wait(self.tell.reserve()).await?.map_err(|_nobody| Stop::Cancelled)?);
        if self.tell.is_closed() {
            return Err(Stop::Cancelled);
        }
        Ok(told)
    }

    async fn hear(&self, beats: Pin<Box<dyn Future<Output = Object>>>, singing: Option<Task>) -> Result<(), Stop> {
        let began = self.kit.models.clock.mono();
        let took = || self.kit.models.clock.mono() - began;
        let track = (self.track)();
        let audio = track.get("path").filter(|path| value::truthy(path)).or_else(|| track.get("url"));
        let audio = audio.and_then(Value::as_str).ok_or_else(|| Stop::Failed("KeyError: url".into()))?;
        let inside = if singing.is_some() {
            0.0
        } else {
            let length = track.get("duration_ms").filter(|length| value::truthy(length));
            let length = length.map_or(Some(0.0), value::number).ok_or_else(|| Stop::Failed("TypeError: duration_ms".into()))?;
            (INSIDE * (length / 1000.0 - f64::from(PART_S))).max(0.0)
        };
        let part = match &singing {
            Some(_) => rules::wave_of(audio).ok_or_else(|| Stop::Failed("ValueError: a recording with no name".into()))?,
            None => audio.to_owned(),
        };
        let told = self.say(&self.heard(&part, Some(inside)).await?, None).await?;
        let title = super::kit::title(&track);
        sys::report(format_args!("{title} sounds like {} after {:.1}s", likeliest(&told), took()));
        if let Some(singing) = &singing {
            self.wait(singing.done()).await?;
        }
        let measured = self.wait(beats).await?;
        let told = self.say(&self.heard(audio, None).await?, Some(&measured)).await?;
        let voice = told.get("voice").map(value::str).unwrap_or_default();
        let dance = told.get("dance").and_then(Value::as_f64).unwrap_or_default();
        sys::report(format_args!("{title} is {}, {voice} voice, dance {dance:.2}, after {:.1}s", likeliest(&told), took()));
        Ok(())
    }
}

/// `told["genre"][:3]`, as a log line says it.
fn likeliest(told: &Object) -> String {
    let genre = told.get("genre").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    value::repr(&Value::Array(genre.iter().take(3).cloned().collect()))
}

impl Kit {
    /// The taste of a track: soon, from a part of it; then from the whole and with its sections, when `beats` has
    /// measured them, because the ear needs the machine first. `singing` ends when the recording of a song of her own is
    /// complete. Nothing comes when it cannot be heard.
    pub(crate) fn taste_of(
        self: &Rc<Self>,
        track: Box<dyn Fn() -> Object>,
        beats: Pin<Box<dyn Future<Output = Object>>>,
        singing: Option<Task>,
        cancel: &Cancel,
    ) -> Parts<Object> {
        let (tell, parts) = mpsc::channel(1);
        let hearing = Hearing { kit: Rc::clone(self), track, tell, cancel: cancel.clone() };
        self.tasks.spawn("taste", |_own| async move {
            match hearing.hear(beats, singing).await {
                // whatever it was, the song goes on without it
                Err(Stop::Failed(why)) => {
                    let why: String = why.to_string().chars().take(200).collect();
                    let title = super::kit::title(&(hearing.track)());
                    sys::report(format_args!("{title}: nobody knows how it sounds: {why}"));
                    Ok(())
                }
                other => other,
            }
        });
        parts
    }
}
