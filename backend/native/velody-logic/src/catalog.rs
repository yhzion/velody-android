//! The songs of the K-pop girl and boy groups whose choreographies are learned at night (`backend/stage/catalog.py`): who the groups
//! are, what a list of Melon says, and the order in which the songs are learned. Asking Melon is `velody_out::catalog`, keeping what
//! was told is `velody_store::dances`.

use crate::py::{
    raised::{Raised, Result},
    re::{Flags, Match, Re, ReError},
    text, value,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::LazyLock;

/// What was told is kept for a week.
const FRESH_S: f64 = 7.0 * 86400.0;
/// Of a group: its newest title, then the most heard.
const SONGS: usize = 12;
/// Songs of every group that must be done, before the others begin.
const MUST: usize = 5;

/// `groups.json`: `[name, name in Korean, artist number at Melon, members, must]`.
pub struct Group {
    pub name: String,
    pub ko: String,
    pub artist: i64,
    pub count: i64,
    pub must: bool,
}

static GROUPS: LazyLock<Option<Vec<Group>>> = LazyLock::new(|| {
    let rows: Vec<(String, String, i64, i64, u8)> = serde_json::from_str(include_str!("../../../stage/groups.json")).ok()?;
    Some(rows.into_iter().map(|(name, ko, artist, count, must)| Group { name, ko, artist, count, must: must != 0 }).collect())
});

/// # Errors
/// When the file that is built in cannot be read.
pub fn groups() -> Result<&'static [Group]> {
    GROUPS.as_deref().ok_or(Raised::Python("ValueError"))
}

macro_rules! pattern {
    ($pattern:expr, $flags:expr) => {{
        static RE: LazyLock<std::result::Result<Re, ReError>> = LazyLock::new(|| Re::new($pattern, $flags));
        RE.as_ref().map_err(Clone::clone)?
    }};
}

pub fn key(text: &str) -> String {
    text::lower(&text.chars().filter(|c| text::is_alnum(*c)).collect::<String>())
}

/// How many the group of this name has; 0 when it is no group that is known here.
fn group(artist: &str) -> Result<i64> {
    let mut said = HashSet::from([key(&pattern!(r"\(.*?\)", Flags::EMPTY).sub(" ", artist)?)]);
    for found in pattern!(r"\((.*?)\)", Flags::EMPTY).finditer(artist)? {
        said.extend(found.group(1).map(key));
    }
    said.insert(key(&pattern!(r"[^A-Za-z0-9&!*_ ]", Flags::EMPTY).sub(" ", artist)?));
    said.insert(key(&pattern!(r"[^가-힣 ]", Flags::EMPTY).sub(" ", artist)?));
    said.remove("");
    Ok(groups()?.iter().find(|group| said.contains(&key(&group.name)) || said.contains(&key(&group.ko))).map_or(0, |group| group.count))
}

/// How many the group of this name has, of several that are named together the largest; 1 when none is a group that is known here.
pub fn members(artist: &str) -> Result<i64> {
    let known = group(artist)?;
    if known != 0 {
        return Ok(known);
    }
    // several who sing: "A2O & A2O LITE"; "&TEAM" is one
    let together = pattern!(r"\s+(?:&|feat\.?|ft\.?)\s+|\s*,\s*", Flags::IGNORECASE);
    let mut largest = 0;
    for one in together.split(artist)?.into_iter().flatten() {
        largest = largest.max(group(&one)?);
    }
    Ok(if largest != 0 { largest } else { 1 })
}

/// The lists of an artist that are asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    MostHeard,
    ByDate,
}

pub fn list_url(order: Order, artist: i64) -> String {
    let order = match order {
        Order::MostHeard => "POPULAR_SONG_LIST",
        Order::ByDate => "ISSUE_DATE",
    };
    format!("https://www.melon.com/artist/songPaging.htm?startIndex=1&pageSize=50&listType=A&orderBy={order}&artistId={artist}")
}

/// A list that was asked for and did not come: the status, when Melon answered with one.
#[derive(Debug)]
pub struct Unasked {
    pub code: Option<u16>,
    pub why: String,
}

/// A song of a list: its title, and whether it is a title song.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Row(pub String, pub bool);

fn group_of<'t>(found: Option<Match<'t>>) -> Option<&'t str> {
    found.and_then(|found| found.group(1))
}

/// (title, whether it is a title song) of what an artist sings, in the order of the page, without other takes.
pub fn rows(page: &[u8], artist: i64) -> Result<Vec<Row>> {
    let page = text::utf8_ignore(page);
    // another take of a song that is there, or one for another country: it has the same dance
    let variant = pattern!(
        r"\b(?:inst(?:rumental)?|remix|mix|edit|ver(?:sion)?|tv size|sped|slowed|acoustic|live|karaoke|english|japanese|chinese|jpn|eng|mr)\b|리믹스",
        Flags::IGNORECASE
    );
    let extra = pattern!(r"[(\[].*?[)\]]|\s-\s.*$|-[^-]*\bver\b[^-]*-", Flags::IGNORECASE);
    let kana = pattern!(r"[\u3040-\u30ff]", Flags::EMPTY);
    let artist = artist.to_string();
    let body = page.split_once("<tbody").map_or("", |(_, body)| body);
    let mut out = Vec::new();
    for row in pattern!(r"<tr[^>]*>(.*?)</tr>", Flags::DOTALL).finditer(body)? {
        let Some(row) = row.group(1) else { continue };
        let Some(title) = group_of(pattern!(r#"class="fc_gray"[^>]*>(.*?)</a>"#, Flags::DOTALL).search(row)?) else { continue };
        // the first two names: A2O LITE stands behind its label, and a group that is only a guest further back
        let mut singers: Vec<&str> = Vec::with_capacity(2);
        for singer in pattern!(r"goArtistDetail\('(\d+)'\)", Flags::EMPTY).finditer(row)? {
            if let Some(singer) = singer.group(1)
                && singers.len() < 2
                && !singers.contains(&singer)
            {
                singers.push(singer);
            }
        }
        if !singers.contains(&artist.as_str()) {
            continue;
        }
        let name = text::html_unescape(title).replace('\u{a0}', " ");
        let name = text::strip(&name);
        if kana.search(name)?.is_some() {
            continue;
        }
        let takes: Vec<&str> = extra.finditer(name)?.iter().filter_map(|found| found.group(0)).collect();
        if variant.search(&takes.join(" "))?.is_none() {
            out.push(Row(name.to_owned(), row.contains("icon_song title")));
        }
    }
    Ok(out)
}

/// The songs of a group: its newest title song, then its title songs as they are heard, then the others.
pub fn songs(most_heard: &[Row], by_date: &[Row]) -> Result<Vec<String>> {
    let extra = pattern!(r"[(\[].*?[)\]]|\s-\s.*$|-[^-]*\bver\b[^-]*-", Flags::IGNORECASE);
    let newest = by_date.iter().find(|row| row.1).or_else(|| by_date.first()).filter(|row| !row.0.is_empty());
    let titles = most_heard.iter().filter(|row| row.1);
    let others = most_heard.iter().filter(|row| !row.1);
    let mut seen = HashSet::new();
    let mut named = Vec::with_capacity(SONGS);
    for Row(name, _) in newest.into_iter().chain(titles).chain(others) {
        let bare = key(&extra.sub("", name)?);
        if seen.insert(if bare.is_empty() { key(name) } else { bare }) {
            named.push(name.clone());
            if named.len() == SONGS {
                break;
            }
        }
    }
    Ok(named)
}

/// What the kept file holds: when everybody was asked last, and the songs of each group.
pub struct Kept {
    pub at: Value,
    pub songs: Value,
}

impl Kept {
    /// What the file says; a file that is no JSON says nothing.
    ///
    /// # Errors
    /// Where Python falls over JSON that is not as it was written: no dict, or without `at` or `songs`.
    pub fn read(text: Option<&str>) -> Result<Self> {
        let Some(said) = text.and_then(|text| serde_json::from_str::<Value>(text).ok()) else {
            return Ok(Self { at: 0.into(), songs: Value::Object(serde_json::Map::new()) });
        };
        let Value::Object(mut said) = said else { return Err(Raised::Python("TypeError")) };
        let mut take = |key: &str| said.remove(key).ok_or_else(|| Raised::Ours("KeyError", text::repr_str(key)));
        Ok(Self { songs: take("songs")?, at: take("at")? })
    }

    /// Whether all is older than a week.
    pub fn stale(&self, now: f64) -> Result<bool> {
        Ok(now - value::number(&self.at).ok_or(Raised::Python("TypeError"))? > FRESH_S)
    }

    /// Whether the songs of this group were told before (`name in songs`).
    pub fn told(&self, name: &str) -> Result<bool> {
        match &self.songs {
            Value::Object(songs) => Ok(songs.contains_key(name)),
            Value::Array(songs) => Ok(songs.iter().any(|one| one.as_str() == Some(name))),
            Value::String(songs) => Ok(songs.contains(name)),
            _ => Err(Raised::Python("TypeError")),
        }
    }

    /// `songs[name] = told`
    pub fn tell(&mut self, name: &str, told: Vec<String>) -> Result<()> {
        let Value::Object(songs) = &mut self.songs else { return Err(Raised::Python("TypeError")) };
        songs.insert(name.to_owned(), told.into());
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct Wanted {
    pub artist: &'static str,
    pub title: Value,
    pub members: i64,
}

/// `songs.get(name, [])`: how many there are, and the one at `r`.
fn nth(songs: &serde_json::Map<String, Value>, name: &str, r: usize) -> Result<Option<Value>> {
    Ok(match songs.get(name) {
        None => None,
        Some(Value::Array(songs)) => songs.get(r).cloned(),
        Some(Value::String(songs)) => songs.chars().nth(r).map(|c| c.to_string().into()),
        // a dict has a length but no number among its keys
        Some(Value::Object(songs)) if r < songs.len() => return Err(Raised::Python("KeyError")),
        Some(Value::Object(_)) => None,
        Some(Value::Null | Value::Bool(_) | Value::Number(_)) => return Err(Raised::Python("TypeError")),
    })
}

/// The songs in the order of learning: first the newest and the most heard of the groups that must be done, then round after round
/// through all of them, those groups in front.
pub fn wanted(songs: &Value) -> Result<Vec<Wanted>> {
    let mut ranked: Vec<&Group> = groups()?.iter().collect();
    ranked.sort_by_key(|group| !group.must);
    let first = (0..MUST).flat_map(|r| ranked.iter().filter(|group| group.must).map(move |group| (r, *group)));
    let rounds = (0..SONGS).flat_map(|r| ranked.iter().map(move |group| (r, *group)));
    let Value::Object(songs) = songs else { return Err(Raised::Python("AttributeError")) };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (r, group) in first.chain(rounds) {
        if let Some(title) = nth(songs, &group.name, r)?
            && seen.insert((group.name.as_str(), r))
        {
            out.push(Wanted { artist: &group.name, title, members: group.count });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{Row, groups, rows, songs};
    use crate::py::raised::Raised;

    #[test]
    fn the_cache_names_the_first_missing_field() {
        for (cache, missing) in [("{}", "'songs'"), (r#"{"at": 0}"#, "'songs'"), (r#"{"songs": {}}"#, "'at'")] {
            let why = super::Kept::read(Some(cache)).err().expect("incomplete cache");
            assert!(matches!(&why, Raised::Ours("KeyError", words) if words == missing), "{cache}: {why:?}");
        }
    }

    #[test]
    fn a_page_gives_the_titles_of_the_artist_without_other_takes() {
        let row = |singer: u32, title: &str, more: &str| {
            format!(
                r#"<tr><a href="javascript:melon.link.goArtistDetail('{singer}');">x</a><a class="fc_gray" href="x">{title}</a>{more}</tr>"#
            )
        };
        let page = [
            "<table><thead><tr></tr></thead><tbody>".to_owned(),
            row(7, "Paper&nbsp;Boats", r#"<span class="icon_song title"></span>"#),
            row(7, "Paper Boats (Remix)", ""),
            row(7, "ペーパー", ""),
            row(8, "Another", ""),
        ]
        .concat();
        assert_eq!(rows(page.as_bytes(), 7).ok(), Some(vec![Row("Paper Boats".to_owned(), true)]));
    }

    #[test]
    fn the_newest_title_comes_first_and_no_song_twice() {
        let row = |name: &str, lead| Row(name.to_owned(), lead);
        let heard = [row("Old", true), row("B side", false), row("New (English)", true)];
        let dated = [row("Extra", false), row("New", true)];
        assert_eq!(songs(&heard, &dated).ok(), Some(vec!["New".to_owned(), "Old".to_owned(), "B side".to_owned()]));
        assert!(groups().is_ok_and(|groups| !groups.is_empty()));
    }
}
