//! Where she wants him to sing along (`sing_along.choose`): a model that knows the song says whether an audience would,
//! and code holds that against what has been measured (`velody_logic::sing_along`).

use super::kit::{Kit, title};
use serde_json::Value;
use velody_logic::director::Object;
use velody_logic::sing_along::{self as rules, Beats, Choice, Fault, Ground, Line, Sheet, Track};
use velody_logic::sys;
use velody_serve::{Cancel, Stop};

/// For one model; the song goes on without the moment.
const PLAN_S: f64 = 40.0;
/// Of the song: the moment comes after that.
const LATE: f64 = 2.0 / 3.0;
const NO_ROOM: &str =
    "those words are not sung late and loud there, or nobody rests long enough before them for a call, or the call is one of the words.";
const PROMPT: &str = include_str!("sing_along.txt");

fn failed(why: Fault) -> Stop {
    Stop::Failed(format!("sing_along: {why:?}").into())
}

/// Whether a short call fits anywhere late in the song.
fn room(ground: &Ground) -> Result<bool, Stop> {
    let duration = ground.duration.unwrap_or_default();
    for (k, &(a, _)) in (0..).zip(ground.spans.iter().flatten()) {
        if rules::_roomy(ground, k).map_err(failed)? && a >= LATE * duration {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Kit {
    /// The choice of a model that knows the song.
    pub(crate) async fn choose_moment(
        &self,
        track: &Object,
        lines: Vec<Value>,
        beats: Value,
        sheet: &Sheet,
        cancel: &Cancel,
    ) -> Result<Option<Value>, Stop> {
        let lines: Vec<Line> = serde_json::from_value(Value::Array(lines))?;
        let beats: Beats = serde_json::from_value(beats)?;
        let ground = Ground::new(lines.clone(), beats.clone()).map_err(failed)?;
        if !room(&ground)? {
            return Ok(None); // nobody need be asked: there is no room for a call
        }
        let song: Track = serde_json::from_value(Value::Object(track.clone()))?;
        let asked = rules::question(&song, &ground, Some(sheet)).map_err(failed)?;
        let fits = |chosen: &Choice| -> Result<bool, Stop> {
            Ok(rules::fit(Some(chosen), lines.clone(), beats.clone()).map_err(failed)?.is_some())
        };
        let title = title(track);
        for model in self.pool("song")? {
            let mut chosen = self.answer(&title, &model, &asked, cancel).await?;
            // it is told once what did not go
            if let Some(first) = chosen.as_ref().filter(|first| first.sing == Some(true))
                && !fits(first)?
            {
                let (line, words) = (first.line.unwrap_or_default(), first.words.as_deref().unwrap_or_default());
                let again = format!(
                    "{asked}\n\nYou chose line {line}, \"{words}\". She cannot do it there: {NO_ROOM} Choose another line that is marked ROOM and that a crowd would sing, or answer no."
                );
                let second = self.answer(&title, &model, &again, cancel).await?;
                chosen = match second {
                    Some(second) if second.sing == Some(false) || fits(&second)? => Some(second),
                    _ => Some(Choice { sing: Some(false), why: Some(format!("no room at line {line}")), ..Choice::default() }),
                };
            }
            if let Some(chosen) = chosen {
                return Ok(Some(serde_json::to_value(chosen)?));
            }
        }
        Ok(None)
    }

    /// What one model answers (`_asked`); none when it is no answer.
    async fn answer(&self, title: &str, model: &str, asked: &str, cancel: &Cancel) -> Result<Option<Choice>, Stop> {
        let began = self.models.clock.mono();
        let said = self.said(title, model, (PROMPT, asked, 400), PLAN_S, cancel).await?;
        let chosen = rules::read(&said).map_err(failed)?;
        if let Some(chosen) = &chosen {
            let took = self.models.clock.mono() - began;
            let told = serde_json::to_string(chosen)?;
            sys::report(format_args!("{title}: {model} after {took:.1}s: {told}"));
        }
        Ok(chosen)
    }
}
