//! The hand a song is painted with, from `backend/stage/song_styles.py`: every genre has a few styles that suit it.

use crate::py::re::{Flags, Re, ReError};
use std::collections::BTreeSet;
use std::sync::LazyLock;

/// The look of the release itself; it belongs to every genre.
pub const ARTWORK: &str = "album artwork";
/// The genre of a song of which nothing is known.
pub const OTHER: &str = "other";
/// Said within the names of others, so looked for after them.
const WIDE: [&str; 6] = ["oil painting", "film photograph", "watercolour", "black-and-white film photograph", "cartoon", "cel animation"];

/// A key of the ear or of the sheet of a song.
pub struct Genre {
    pub name: &'static str,
    /// What it means, when the key does not say it itself.
    pub meant: &'static str,
    pub styles: Vec<&'static str>,
}
pub static GENRES: LazyLock<Vec<Genre>> = LazyLock::new(|| {
    include_str!("song_styles/genres.tsv")
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some(Genre { name: fields.next()?, meant: fields.next()?, styles: fields.next()?.split('|').collect() })
        })
        .collect()
});

/// A picture reads "medium: motif, hand. Colours: those of the song".
pub struct Style {
    pub name: &'static str,
    pub medium: &'static str,
    pub hand: &'static str,
    pub coloured: bool,
    /// How he asks for it, a pattern.
    spoken: &'static str,
}
pub static STYLES: LazyLock<Vec<Style>> = LazyLock::new(|| {
    include_str!("song_styles/styles.tsv")
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let (name, medium, hand) = (fields.next()?, fields.next()?, fields.next()?);
            Some(Style { name, medium, hand, coloured: fields.next()? == "coloured", spoken: fields.next()? })
        })
        .collect()
});

/// Each name with how it is asked for, and refused: "수채화 말고", "not a cartoon".
static NAMES: LazyLock<Result<Vec<(&str, Re)>, ReError>> = LazyLock::new(|| {
    let named = |name: &str| STYLES.iter().find(|style| style.name == name);
    STYLES
        .iter()
        .filter(|style| !WIDE.contains(&style.name))
        .chain(WIDE.into_iter().filter_map(named))
        .map(|style| (style.name, style.spoken))
        .chain([(ARTWORK, "앨범|아트워크|album|artwork")])
        .map(|(name, spoken)| {
            let pattern = format!(
                r"((?:\bno\b|\bnot\b|without|instead of)\s+(?:\w+\s+){{0,2}})?(?:{spoken})([^,.]{{0,8}}?(?:말고|빼|싫|아니|없이|그만|하지 ?마))?"
            );
            Ok((name, Re::new(&pattern, Flags::IGNORECASE)?))
        })
        .collect()
});

/// Which style he has asked for, and which he does not want; what he said last counts.
pub fn wished(looks: &[String]) -> Result<(Option<&'static str>, BTreeSet<&'static str>), ReError> {
    let names = NAMES.as_ref().map_err(Clone::clone)?;
    let (mut want, mut against) = (None, BTreeSet::new());
    for look in looks {
        let mut text = look.clone();
        for (name, spoken) in names {
            let Some(said) = spoken.search(&text)? else {
                continue;
            };
            if said.group(1).is_some() || said.group(2).is_some() {
                against.insert(*name);
                want = want.filter(|w| w != name);
            } else {
                want = Some(*name);
                against.remove(name);
            }
            // "흑백 만화" is not a cartoon as well
            if let Some((before, after)) = said.byte_span(0).and_then(|(from, to)| Some((text.get(..from)?, text.get(to..)?))) {
                text = format!("{before}, {after}");
            }
        }
    }
    Ok((want, against))
}
