//! The hand a song is painted with in this play (`song_styles.choose`); the styles and the rule are
//! `velody_logic::song_styles`.

use super::kit::Kit;
use velody_logic::song_styles::{self, ARTWORK, Chosen};
use velody_serve::Stop;

impl Kit {
    /// What he asked for, else one that suits the genre, neither the song's last one nor that of the song before.
    pub(crate) fn choose_style(&self, genre: &str, song: &str, looks: &[String]) -> Result<String, Stop> {
        let pick = |row: &[&'static str]| self.chance.choice(row).map(|drawn| drawn.copied().unwrap_or(ARTWORK));
        match song_styles::choose(genre, song, looks, &mut self.had.borrow_mut(), pick) {
            Ok(style) => Ok(style.to_owned()),
            Err(Chosen::Pattern(why)) => Err(why.into()),
            Err(Chosen::Picking(why)) => Err(Stop::Failed(why.to_string().into())),
        }
    }
}
