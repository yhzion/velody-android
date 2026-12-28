//! What whoever stages a song has to know to let Velody act (`song_acting.feelings`): the names are read from the page's
//! own file.

use super::kit::Kit;
use std::fs;
use velody_logic::song_acting;
use velody_serve::Stop;

impl Kit {
    pub(crate) fn feelings(&self) -> Result<String, Stop> {
        if let Some(known) = self.feelings.get() {
            return Ok(known.clone());
        }
        let found = song_acting::feelings(&fs::read_to_string(self.web.join("face.js"))?)?;
        Ok(self.feelings.get_or_init(|| found).clone())
    }
}
