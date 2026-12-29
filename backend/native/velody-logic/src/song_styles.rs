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

/// So many songs are remembered.
const KEPT: usize = 300;

/// The genres and what is meant by them, as the prompt of a sheet names them (`song_concept.py`).
pub fn genres_asked() -> String {
    let named = |genre: &Genre| if genre.meant.is_empty() { genre.name.to_owned() } else { format!("{} ({})", genre.name, genre.meant) };
    GENRES.iter().map(named).collect::<Vec<_>>().join(", ")
}

/// Why a play has no style.
#[derive(Debug)]
pub enum Chosen<E> {
    Pattern(ReError),
    /// What draws one of them has failed.
    Picking(E),
}

/// The style of this play (`choose`): what he asked for, else one that suits the genre, neither the song's last one nor
/// that of the song before. `had`: song -> the style it had last, the newest song at the end, so that the next play is
/// another. `pick` draws one of a list that is not empty.
pub fn choose<E>(
    genre: &str,
    song: &str,
    looks: &[String],
    had: &mut Vec<(String, &'static str)>,
    pick: impl FnOnce(&[&'static str]) -> Result<&'static str, E>,
) -> Result<&'static str, Chosen<E>> {
    let (want, against) = wished(looks).map_err(Chosen::Pattern)?;
    let row = |name: &str| GENRES.iter().find(|genre| genre.name == name).map(|genre| genre.styles.as_slice());
    let suits = row(genre).or_else(|| row(OTHER)).unwrap_or_default();
    let mut row: Vec<&str> = [ARTWORK].into_iter().chain(suits.iter().copied()).filter(|name| !against.contains(name)).collect();
    if row.is_empty() {
        row.push(ARTWORK);
    }
    let before = had.last().map(|(_, style)| *style);
    let at = had.iter().position(|(known, _)| known == song);
    let last = at.map(|at| had.remove(at).1);
    let style = match want {
        Some(want) => want,
        None => {
            let fresh: Vec<&str> = row.iter().copied().filter(|name| Some(*name) != before && Some(*name) != last).collect();
            pick(if fresh.is_empty() { &row } else { &fresh }).map_err(Chosen::Picking)?
        }
    };
    had.push((song.to_owned(), style));
    if had.len() > KEPT {
        had.remove(0);
    }
    Ok(style)
}
