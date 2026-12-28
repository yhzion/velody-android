//! What she dances to a song (`choreo.plan`): the choice of a model, else that of the rules. The rules and what the
//! model is told of the song are `velody_logic::choreo`.

use super::kit::{Kit, title};
use serde_json::Value;
use std::collections::BTreeMap;
use velody_logic::choreo;
use velody_logic::director::Object;
use velody_logic::py::num;
use velody_logic::sys;
use velody_serve::{Cancel, Stop};

/// For one model, and what is there by then counts; until then she dances by rule.
const PLAN_S: f64 = 40.0;
/// Characters of a model's answer, as it is asked for.
const MOST_TOKENS: u32 = 6000;
const PROMPT: &str = include_str!("choreo.txt");

impl Kit {
    /// The choice of a model, or that of the rules; made anew for every play.
    pub(crate) async fn plan(
        &self,
        track: &Object,
        sections: &[Value],
        words: &BTreeMap<i64, String>,
        sheet: &BTreeMap<String, String>,
        beats: Option<&Object>,
        cancel: &Cancel,
    ) -> Result<Object, Stop> {
        let rule = choreo::by_rule(track, Some(sheet))?;
        let asked = choreo::song(track, sections, words, sheet, beats)?;
        let (title, sections) = (title(track), i64::try_from(sections.len()).unwrap_or(i64::MAX));
        for model in self.pool("dance")? {
            let repertoire = self.repertoire()?;
            let system = PROMPT.replace("{DANCES}", &repertoire.told()?);
            let began = self.models.clock.mono();
            let said = self.said(&title, &model, (&system, &asked, MOST_TOKENS), PLAN_S, cancel).await?;
            let chosen = repertoire.read(&said, sections)?;
            // only what is true is in it
            if chosen.contains_key("styles") && chosen.contains_key("hook") {
                let took = self.models.clock.mono() - began;
                let told = num::json_dumps_object(&chosen);
                sys::report(format_args!("{title}: choreography by {model} after {took:.1}s: {told}"));
                return Ok(chosen);
            }
        }
        Ok(rule)
    }
}
