//! The sheet of a song: what is asked of the model that writes it, what becomes of its answer, and how the song is painted.

use super::{Kind, Sheet, read_sheet};
use crate::py::{
    num,
    raised::{Raised, re},
    text, value,
};
use crate::song_styles::{OTHER, STYLES};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

type Result<T, E = Raised> = std::result::Result<T, E>;

/// When this line is there, so is everything that a painter needs.
pub const ENOUGH: &str = "MOOD";
/// Of the artist.
pub const PHOTOS: usize = 3;
/// Characters of an article.
pub const WORDS_OF_A_PAGE: usize = 1800;
/// Of the video.
pub const FRAMES: usize = 16;
/// Of a piece that the painter sees; from larger ones he copies what is on them.
pub const ARTWORK_AREA: f64 = 512.0 * 512.0;
/// Pixels of such a piece, when there are people on it: colours and light are left.
pub const BLUR: f32 = 36.0;
/// What the sheet has a line for each of, whatever the model says of it.
const MUST: [(Kind, &str); 3] = [(Kind::Song, "SONG"), (Kind::Album, "ALBUM"), (Kind::Artist, "ARTIST")];

/// The system prompts of the two halves of a sheet. `genres`: the genres with what is meant by them.
pub fn prompts(genres: &str) -> [String; 2] {
    let intro = include_str!("intro.txt");
    let look = include_str!("look.txt").replace("{GENRES}", genres);
    [format!("{intro}{look}"), format!("{intro}{}", include_str!("meaning.txt"))]
}

/// Each picture once, however many places have it: the covers, the video, then the artist. `same` of two places in `kinds`.
pub fn chosen(kinds: &[Kind], same: impl Fn(usize, usize) -> bool) -> Vec<usize> {
    let rank = |kind| match kind {
        Kind::Song => 0,
        Kind::Album => 1,
        Kind::Video => 2,
        Kind::Artist => 3,
    };
    let mut order: Vec<(usize, Kind)> = kinds.iter().copied().enumerate().collect();
    order.sort_by_key(|&(_, kind)| rank(kind));
    let mut kept: Vec<(usize, Kind)> = Vec::new();
    for (at, kind) in order {
        let most = if kind == Kind::Artist { PHOTOS } else { 1 };
        if !kept.iter().any(|&(other, _)| same(at, other)) && kept.iter().filter(|(_, one)| *one == kind).count() < most {
            kept.push((at, kind));
        }
    }
    kept.into_iter().map(|(at, _)| at).collect()
}

/// The words of a track, each with its number.
pub fn lyrics(track: &Map<String, Value>) -> Result<Vec<String>> {
    let lines = match track.get("lyrics").filter(|v| value::truthy(v)) {
        None => return Ok(Vec::new()),
        Some(Value::Array(lines)) => lines,
        Some(_) => return Err(Raised::Python("TypeError")),
    };
    lines
        .iter()
        .zip(0_usize..)
        .map(|(line, n)| {
            let text = line.as_object().ok_or(Raised::Python("TypeError"))?.get("text").ok_or(Raised::Python("KeyError"))?;
            Ok(format!("{n}: {}", value::str(text)))
        })
        .collect()
}

/// What the model reads beside the pictures. `pictures`: caption and source; `texts`: where it was read and what it says.
pub fn question(
    track: &Map<String, Value>,
    lyrics: Vec<String>,
    pictures: &[(&str, &str)],
    frames: usize,
    official: bool,
    texts: &[(String, String)],
) -> Result<String> {
    let mut captions =
        pictures.iter().zip(1_usize..).map(|((caption, source), i)| format!("{i}. {caption} ({source})")).collect::<Vec<_>>().join("\n");
    if frames > 0 {
        let first = pictures.len().saturating_add(1);
        let last = pictures.len().saturating_add(frames);
        let whose = if official { "its official" } else { "that" };
        captions.push_str(&format!("\n{first} to {last}. frames of {whose} video, in their order"));
    }
    let mut said = texts.iter().map(|(place, said)| format!("[{place}]\n{said}")).collect::<Vec<_>>().join("\n\n");
    if said.is_empty() {
        said = "(nothing was found)".to_owned();
    }
    let title = value::str(track.get("title").ok_or(Raised::Python("KeyError"))?);
    let artist = value::str_or(track.get("artist"), "somebody unknown");
    let mut words = lyrics.join("\n");
    if words.is_empty() {
        words = "(not known)".to_owned();
    }
    Ok(format!(
        "The song: \"{title}\" by {artist}\n\nThe numbered pictures:\n{captions}\n\nWhat is said about it:\n{said}\n\nIts words:\n{words}"
    ))
}

/// The lines that are whole of the two halves that are being written.
pub fn so_far(halves: &[String; 2]) -> String {
    let whole = |half: &str| -> String { half.rfind('\n').and_then(|end| half.get(..=end)).unwrap_or_default().to_owned() };
    format!("{}\n{}", whole(&halves[0]), whole(&halves[1]))
}

/// Whether a painter can begin with a sheet of these lines.
pub fn usable<'a>(get: impl Fn(&str) -> Option<&'a str>) -> bool {
    text::split(get("PALETTE").unwrap_or_default()).len() == 5
        && ["INK", "PAINT", "COLOURS", "STUFF", "TYPE"].iter().all(|key| get(key).is_some())
}

/// Whether a first half that is written to its end can be painted with.
pub fn usable_text(written: &str) -> Result<bool> {
    Ok(read_sheet(written)?.usable())
}

/// The sheet with what the search knows, the files of the artwork and where its pictures come from.
pub fn whole(sheet: &Sheet, has: impl Fn(Kind) -> bool, files: &str, tone: &str, sources: &str) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = sheet.0.iter().cloned().collect();
    for (kind, key) in MUST {
        if !has(kind) {
            out.insert(key.to_owned(), "not found".to_owned());
        } else if out.get(key).is_some_and(|said| text::lower(said).starts_with("not found")) {
            out.remove(key);
        }
    }
    out.insert("ARTWORK".to_owned(), files.to_owned());
    out.insert("TONE".to_owned(), tone.to_owned());
    out.insert("SOURCES".to_owned(), sources.to_owned());
    out.retain(|_, said| !said.is_empty());
    out
}

/// The pictures that the painter gets, by their place among the found ones and the frames, at most two; `true`: nothing of
/// anybody is on it, so it may be sharp. Only the covers and what the official video shows.
pub fn artwork(sheet: &Sheet, pictures: &[Kind], official: bool, frames: usize) -> Result<Vec<(usize, bool)>> {
    let is_cover = |kind: Kind| matches!(kind, Kind::Song | Kind::Album);
    let covers: Vec<String> = pictures.iter().zip(1_usize..).filter(|(kind, _)| is_cover(**kind)).map(|(_, n)| n.to_string()).collect();
    let digits = re!(r"\d+");
    let mut wrong: BTreeSet<String> =
        digits.finditer(sheet.get("WRONG").unwrap_or_default())?.iter().filter_map(|m| m.group(0).map(str::to_owned)).collect();
    // those are sure
    wrong.retain(|n| !covers.contains(n));
    let all = pictures.len().saturating_add(if official { frames } else { 0 });
    let fine: &[Kind] = if official { &[Kind::Song, Kind::Album, Kind::Video] } else { &[Kind::Song, Kind::Album] };
    let known: Vec<String> = (1..=all)
        .filter(|&n| {
            !wrong.contains(&n.to_string())
                && (n > pictures.len() || pictures.get(n.saturating_sub(1)).is_some_and(|kind| fine.contains(kind)))
        })
        .map(|n| n.to_string())
        .collect();
    let mut named: Vec<(String, bool)> = Vec::new();
    let pattern = re!(r"(\d+)\W*(empty)?");
    for m in pattern.finditer(sheet.get("ARTWORK").unwrap_or_default())? {
        let Some(n) = m.group(1).filter(|n| known.iter().any(|one| one == n)) else { continue };
        let empty = m.group(2).is_some();
        match named.iter_mut().find(|(one, _)| one == n) {
            Some((_, old)) => *old = empty,
            None => named.push((n.to_owned(), empty)),
        }
    }
    if named.is_empty() {
        named = covers.into_iter().map(|n| (n, false)).collect();
    }
    named
        .into_iter()
        .take(2)
        .map(|(n, empty)| {
            let n: usize = n.parse().map_err(|_large| Raised::Python("IndexError"))?;
            Ok((n.checked_sub(1).ok_or(Raised::Python("IndexError"))?, empty))
        })
        .collect()
}

/// The size of a piece of the artwork: of the area the painter is meant to see, in steps of 16.
pub fn piece_size(width: u32, height: u32) -> (u32, u32) {
    let scale = (ARTWORK_AREA / (f64::from(width) * f64::from(height))).powf(0.5);
    let side = |of: u32| {
        let steps = num::round_half_even(f64::from(of) * scale / 16.0);
        u32::try_from(steps).unwrap_or(u32::MAX).saturating_mul(16)
    };
    (side(width), side(height))
}

/// The size of the piece that only has the colours.
pub fn tone_size(width: u32, height: u32) -> (u32, u32) {
    let side = |of: u32| of.checked_div(32).unwrap_or(0).saturating_mul(16);
    (side(width), side(height))
}

/// Which picture stands for the song in a list: of the cover of the single and of the album, one whose release is known,
/// the album's first. `released`: per place, kind and whether it is known since when.
pub fn sleeve(pictures: impl IntoIterator<Item = (Kind, bool)>) -> Option<usize> {
    pictures
        .into_iter()
        .enumerate()
        .filter(|(_, (kind, _))| matches!(kind, Kind::Song | Kind::Album))
        .min_by_key(|(_, (kind, released))| (!released, *kind != Kind::Album))
        .map(|(at, _)| at)
}

// ---------------------------------------------------------------- the hand

/// The genre of a song. What is written about it goes before what the ear hears in it, `[[genre, probability], ...]`, the
/// best first; unless the ear is sure of one and hears nothing of the other. Nobody hears that a song is of a film or for
/// Christmas.
pub fn genre(track: &Map<String, Value>, said: Option<&str>) -> Result<String> {
    let taste = track.get("taste").filter(|v| value::truthy(v));
    let heard = match taste {
        None => None,
        Some(Value::Object(taste)) => taste.get("genre").filter(|v| value::truthy(v)),
        Some(_) => return Err(Raised::Python("AttributeError")),
    };
    let said = said.filter(|said| !said.is_empty());
    if let Some(heard) = heard {
        let heard = heard.as_array().ok_or(Raised::Python("TypeError"))?;
        let pair = |one: &Value| -> Result<(String, f64)> {
            let [name, p] = one.as_array().map(Vec::as_slice).ok_or(Raised::Python("TypeError"))? else {
                return Err(Raised::Python("ValueError"));
            };
            Ok((value::str(name), value::number(p).ok_or(Raised::Python("TypeError"))?))
        };
        let (first, sure) = pair(heard.first().ok_or(Raised::Python("IndexError"))?)?;
        let other = match said {
            None => true,
            Some(said) if sure > 0.5 => {
                let mut near = vec!["soundtrack".to_owned(), "carol".to_owned()];
                for one in heard {
                    let (name, p) = pair(one)?;
                    if p > 0.1 {
                        near.push(name);
                    }
                }
                !near.iter().any(|name| name == said)
            }
            Some(_) => false,
        };
        if other {
            return Ok(first);
        }
    }
    Ok(said.unwrap_or(OTHER).to_owned())
}

/// The `STYLE` line of the sheet as the hands read it; empty when there is none to say. `paint`: the sheet's `PAINT`.
pub fn style_line(style: &str, paint: Option<&str>, asked: bool) -> String {
    let look = match STYLES.iter().find(|one| one.name == style) {
        Some(known) => format!("{style}: {}", known.hand),
        None => match paint {
            Some(paint) if !style.is_empty() => format!("that of the artwork: {paint}"),
            _ => String::new(),
        },
    };
    if asked { format!("he has asked for it: {look}") } else { look }
}

/// Whether he wants another hand than the one that paints: asked for another, or not this one.
pub fn another(style: &str, want: Option<&str>, against: &BTreeSet<&str>) -> bool {
    !style.is_empty() && (want.is_some_and(|want| want != style) || against.contains(style))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_ear_wins_only_when_it_is_sure_and_hears_nothing_of_what_is_said() -> Result<()> {
        let track = json!({"taste": {"genre": [["rock", 0.8], ["pop", 0.2]]}});
        let track = track.as_object().ok_or(Raised::Python("TypeError"))?;
        assert_eq!(genre(track, Some("ballad"))?, "rock");
        assert_eq!(genre(track, Some("pop"))?, "pop");
        assert_eq!(genre(track, Some("carol"))?, "carol");
        assert_eq!(genre(track, None)?, "rock");
        Ok(())
    }
}
