//! What the sources of `song_concept.py` ask for and what they take from the answers. The asking itself is the stage's.

use super::{Kind, published, sure};
use crate::music::names as music;
use crate::py::{
    raised::{Raised, re},
    re::{Flags, Re, ReError},
    text, value,
};
use serde_json::Value;
use std::collections::BTreeMap;

type Result<T, E = Raised> = std::result::Result<T, E>;

/// `map[key]`
fn field<'v>(map: &'v Value, key: &str) -> Result<&'v Value> {
    match map {
        Value::Object(map) => map.get(key).ok_or(Raised::Python("KeyError")),
        _ => Err(Raised::Python("TypeError")),
    }
}

/// `map[key]`, which has to be a text.
fn word<'v>(map: &'v Value, key: &str) -> Result<&'v str> {
    field(map, key)?.as_str().ok_or(Raised::Python("TypeError"))
}

/// `for x in value`, where each `x` is then read as a dict: a list, or nothing to go through.
fn items(value: &Value) -> Result<&[Value]> {
    match value {
        Value::Array(items) => Ok(items),
        Value::String(text) if text.is_empty() => Ok(&[]),
        Value::Object(map) if map.is_empty() => Ok(&[]),
        _ => Err(Raised::Python("TypeError")),
    }
}

/// What a text function of Python takes for `value or ""`: a text, or nothing for what is false; anything else it refuses.
fn given(value: &Value) -> Result<&str> {
    match value {
        Value::String(text) => Ok(text),
        _ if !value::truthy(value) => Ok(""),
        _ => Err(Raised::Python("TypeError")),
    }
}

/// `_sure` of values: the words that are nobody's version are looked for in whatever they are written as.
fn sure_of(name: &Value, by: &Value, title: &str, artist: &str) -> Result<u8> {
    if super::covered(&value::str(name), &value::str(by))? {
        return Ok(0);
    }
    Ok(sure(given(name)?, given(by)?, title, artist)?)
}

/// The first of each, in order (`dict.fromkeys`).
fn once<T: PartialEq>(all: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut out = Vec::new();
    for one in all {
        if !out.contains(&one) {
            out.push(one);
        }
    }
    out
}

/// `s[:n]`
pub fn cut(said: &str, n: usize) -> &str {
    said.char_indices().nth(n).and_then(|(end, _)| said.get(..end)).unwrap_or(said)
}

/// `urllib.parse.quote(s)`, whose safe characters have `/` among them.
pub fn quote(said: &str) -> String {
    text::quote_plus(said).replace('+', "%20").replace("%2F", "/")
}

// ---------------------------------------------------------------- Apple's catalogue

/// The names the artist is looked for by: native and Latin.
pub fn by_names(artist: &str) -> Result<Vec<String>> {
    Ok(once(std::iter::once(artist.to_owned()).chain(music::apart(artist)?)))
}

pub fn shop_url(by: &str, title: &str, country: &str) -> String {
    let term = text::quote_plus(&format!("{by} {title}"));
    format!("https://itunes.apple.com/search?term={term}&entity=song&limit=25&country={country}")
}

/// The songs of an answer of the shop that are this one, with how sure that is.
pub fn shop_fits(answer: &Value, title: &str, artist: &str) -> Result<Vec<(Value, u8)>> {
    let mut fits = Vec::new();
    for song in items(field(answer, "results")?)? {
        let sure = sure_of(field(song, "trackName")?, field(song, "artistName")?, title, artist)?;
        if sure > 0 {
            fits.push((song.clone(), sure));
        }
    }
    Ok(fits)
}

/// The songs that count: those by the artist, then those of a name in other letters that comes again and again.
pub fn shop_songs(fits: &[(Value, u8)]) -> Result<Vec<&Value>> {
    let mut by: BTreeMap<String, usize> = BTreeMap::new();
    for (song, _) in fits {
        let name = field(song, "artistName")?;
        // a list or a dict cannot be counted
        if name.is_array() || name.is_object() {
            return Err(Raised::Python("TypeError"));
        }
        let count = by.entry(value::repr(name)).or_default();
        *count = count.saturating_add(1);
    }
    let mut songs = Vec::new();
    for wanted in [2, 1] {
        for (song, sure) in fits {
            if *sure == wanted && (*sure == 2 || by.get(&value::repr(field(song, "artistName")?)).is_some_and(|n| *n > 1)) {
                songs.push(song);
            }
        }
    }
    Ok(songs)
}

fn gathers(song: &Value) -> Result<bool> {
    Ok(crate::song_library::gathered(word(song, "collectionName")?)?)
}

fn single(song: &Value) -> Result<bool> {
    Ok(word(song, "collectionName")?.ends_with("- Single"))
}

/// The single and the album among them.
pub fn shop_releases<'v>(songs: &[&'v Value]) -> Result<(Option<&'v Value>, Option<&'v Value>)> {
    let mut alone = Vec::new();
    for &song in songs {
        if single(song)? && !gathers(song)? {
            alone.push(song);
        }
    }
    let mut albums = Vec::new();
    for &song in songs {
        if !alone.contains(&song) && !gathers(song)? {
            albums.push(song);
        }
    }
    if albums.is_empty() {
        for &song in songs {
            if !single(song)? {
                albums.push(song);
            }
        }
    }
    Ok((alone.first().copied(), albums.first().copied()))
}

/// The artist as the shop writes them, and, when it is asked for, the name of the album.
pub fn shop_artist(songs: &[&Value]) -> Result<Option<String>> {
    songs.first().map(|song| Ok(value::str(field(song, "artistName")?))).transpose()
}

pub fn shop_album_name(album: Option<&Value>) -> Result<String> {
    let Some(album) = album else { return Ok(String::new()) };
    let name = word(album, "collectionName")?;
    Ok(name.strip_suffix(" - EP").unwrap_or(name).to_owned())
}

/// What a cover of the shop is called, where it is and since when the song is out.
pub fn shop_picture(kind: Kind, song: &Value) -> Result<(String, String)> {
    let what = if kind == Kind::Song { "single" } else { "album" };
    let album = value::str(field(song, "collectionName")?);
    let by = value::str(field(song, "artistName")?);
    let year = cut(word(song, "releaseDate")?, 4);
    let genre = value::str(field(song, "primaryGenreName")?);
    let caption = format!("cover of the {what} \"{album}\" by {by}, {year}, {genre}");
    let art = word(song, "artworkUrl100")?.replace("100x100", "600x600");
    Ok((caption, art))
}

pub fn shop_released(song: &Value) -> Result<String> {
    Ok(cut(word(song, "releaseDate")?, 10).to_owned())
}

// ---------------------------------------------------------------- Genius

pub fn genius_queries(title: &str, artist: &str) -> Result<Vec<String>> {
    let mut queries = vec![format!("{artist} {title}")];
    queries.extend(music::apart(artist)?.iter().map(|name| format!("{name} {title}")));
    queries.push(title.to_owned());
    Ok(once(queries))
}

pub fn genius_search(query: &str) -> String {
    format!("https://genius.com/api/search/song?per_page=10&q={}", quote(query))
}

/// The first hit of a search that is the song.
pub fn genius_song(answer: &Value, title: &str, artist: &str) -> Result<Option<Value>> {
    let mut hits = Vec::new();
    for part in items(field(field(answer, "response")?, "sections")?)? {
        for hit in items(field(part, "hits")?)? {
            hits.push(field(hit, "result")?);
        }
    }
    for song in hits {
        let by = word(song, "artist_names")?;
        if !by.contains("Genius") && sure_of(field(song, "title")?, field(song, "artist_names")?, title, artist)? > 0 {
            return Ok(Some(song.clone()));
        }
    }
    Ok(None)
}

/// The cover of a hit, unless it is the site's own stand-in: the caption and the large picture's address.
pub fn genius_cover(song: &Value) -> Result<Option<(String, String)>> {
    let url = word(song, "song_art_image_thumbnail_url")?;
    if url.contains("default") {
        return Ok(None);
    }
    let caption = format!("cover of the song \"{}\" by {}", value::str(field(song, "title")?), value::str(field(song, "artist_names")?));
    Ok(Some((caption, url.replace(".300x300x", ".1000x1000x"))))
}

pub fn genius_page(song: &Value) -> Result<String> {
    Ok(format!("https://genius.com/api/songs/{}?text_format=plain", value::str(field(song, "id")?)))
}

pub fn genius_referents(song: &Value) -> Result<String> {
    Ok(format!("https://genius.com/api/referents?song_id={}&per_page=20&text_format=plain", value::str(field(song, "id")?)))
}

pub struct About<'v> {
    album: Value,
    artist: &'v Value,
}

/// The album and the artist of a song's page, and its name of the album (empty when it names none).
pub fn genius_about(answer: &Value) -> Result<(About<'_>, &Value)> {
    let whole = field(field(answer, "response")?, "song")?;
    let album = match whole.as_object().ok_or(Raised::Python("AttributeError"))?.get("album") {
        Some(album) if value::truthy(album) => album.clone(),
        _ => Value::Object(serde_json::Map::new()),
    };
    let artist = field(whole, "primary_artist")?;
    Ok((About { album, artist }, whole))
}

impl About<'_> {
    pub fn album_name(&self) -> Result<String> {
        let album = self.album.as_object().ok_or(Raised::Python("AttributeError"))?;
        Ok(album.get("name").filter(|name| value::truthy(name)).map(value::str).unwrap_or_default())
    }

    /// The album's cover: its caption and its address, empty when there is none.
    pub fn album_picture(&self) -> Result<(String, Option<String>)> {
        let album = self.album.as_object().ok_or(Raised::Python("AttributeError"))?;
        let name = album.get("name").map_or_else(|| "None".to_owned(), value::str);
        Ok((format!("cover of the album \"{name}\""), address(album.get("cover_art_url"))?))
    }

    /// The picture of the artist: its caption and its address.
    pub fn artist_picture(&self) -> Result<(String, Option<String>)> {
        let name = value::str(field(self.artist, "name")?);
        let artist = self.artist.as_object().ok_or(Raised::Python("AttributeError"))?;
        Ok((format!("{name}, the picture that listeners keep of the artist"), address(artist.get("image_url"))?))
    }
}

/// An address that is there and is not the site's own stand-in.
fn address(url: Option<&Value>) -> Result<Option<String>> {
    match url.filter(|url| value::truthy(url)) {
        None => Ok(None),
        Some(url) => {
            let url = url.as_str().ok_or(Raised::Python("TypeError"))?;
            Ok((!url.contains("default")).then(|| url.to_owned()))
        }
    }
}

/// What the page says of the song, when it is more than a few words.
pub fn genius_said(whole: &Value) -> Result<Option<String>> {
    let said = text::strip(word(field(whole, "description")?, "plain")?);
    Ok((said.chars().count() > 20).then(|| cut(said, super::sheet::WORDS_OF_A_PAGE).to_owned()))
}

/// What readers make of single lines.
pub fn genius_notes(answer: &Value) -> Result<Option<String>> {
    // `[:10]` takes a list and a text, not a dict
    let referents = field(field(answer, "response")?, "referents")?;
    let lines = if referents.is_object() { return Err(Raised::Python("TypeError")) } else { items(referents)? };
    let mut said = Vec::new();
    for r in lines.iter().take(10) {
        let fragment = cut(word(r, "fragment")?, 90);
        let note = items(field(r, "annotations")?)?.first().ok_or(Raised::Python("IndexError"))?;
        let body = cut(word(field(note, "body")?, "plain")?, 260);
        said.push(format!("\"{fragment}\": {body}"));
    }
    let said = said.join("\n");
    Ok((!said.is_empty()).then(|| said.replace("\n\n", " ")))
}

// ---------------------------------------------------------------- the artist

/// The names of the artist, those of the catalogues included.
pub fn artist_names(artist: &str, found: &[String]) -> Result<Vec<String>> {
    let all = std::iter::once(artist.to_owned()).chain(music::apart(artist)?).chain(found.iter().cloned());
    Ok(once(all.filter(|name| !name.is_empty())))
}

/// With which names and words the artist of this release is looked for: in Latin letters, then in their own.
pub fn artist_queries(names: &[String], release: &str, artist: &str, title: &str) -> Result<Vec<(String, String)>> {
    let first = names.first().ok_or(Raised::Python("IndexError"))?;
    let latin = names.iter().find(|name| text::isascii(name)).unwrap_or(first);
    let native = names.iter().find(|name| !text::isascii(name)).unwrap_or(first);
    let kana = re!(r"[\u3040-\u30ff]").search(&format!("{artist}{title}"))?.is_some();
    let photo = if kana { "アーティスト写真" } else { "컨셉 포토" };
    Ok(once([(latin.clone(), format!("{latin} {release} concept photo")), (native.clone(), format!("{native} {release} {photo}"))]))
}

/// Whether a picture of this page may be press.
pub fn press(source: &str) -> Result<bool> {
    let not = re!(
        r"youtu|tiktok|lyric|pinterest|akbo|spotify|soundcloud|amazon|ebay|etsy|redbubble|aliexpress|shop|store|sheet|academy|behance|dribbble|deviantart|reddit|wallpaper|aladin|yes24|chordify"
    );
    Ok(not.search(source)?.is_none())
}

pub fn web_caption(name: &str, photo: &Value) -> Result<String> {
    Ok(format!("{name}: {}", cut(word(photo, "title")?, 90)))
}

/// What the model is asked about the numbered pictures, each with its caption and its source.
pub fn looked_prompt(name: &str, release: &str, title: &str, pictures: &[(String, String)]) -> String {
    let captions: Vec<String> = pictures.iter().zip(1_usize..).map(|((caption, source), i)| format!("{i}. {caption} ({source})")).collect();
    let captions = captions.join("\n");
    format!(
        "Numbered pictures and their captions:\n{captions}\n\nWhich of them are official concept, press or stage pictures of the music artist \"{name}\", by caption and look, first those of the release \"{release}\" with the song \"{title}\"? Leave out everything else: buttons, icons, pages and screenshots with text, album covers and goods, other people, fans, dance schools, drawings by fans, whatever does not fit its caption. JSON only: {{\"fit\": [numbers, best first]}}, or {{\"fit\": []}}."
    )
}

/// Which of the pictures the model takes (from 0), at most so many of them.
pub fn fit(said: &Value, pictures: usize) -> Result<Vec<usize>> {
    let fit = field(said, "fit")?;
    let numbers: &[Value] = match fit {
        Value::Array(numbers) => numbers,
        // a text or an object is gone through and holds no number
        Value::String(_) | Value::Object(_) => &[],
        _ => return Err(Raised::Python("TypeError")),
    };
    let mut chosen = Vec::new();
    for i in numbers {
        // `isinstance(True, int)`
        let i = i.as_bool().map(u64::from).or_else(|| i.as_u64());
        if let Some(at) = i.and_then(|i| usize::try_from(i).ok()).filter(|i| *i > 0 && *i <= pictures) {
            chosen.push(at.saturating_sub(1));
        }
    }
    chosen.truncate(super::sheet::PHOTOS);
    Ok(chosen)
}

// ---------------------------------------------------------------- Namuwiki

pub fn namu_url(page: &str) -> String {
    format!("https://namu.wiki/w/{}", quote(page).replace('/', "%2F"))
}

/// A page as words.
pub fn article(raw: &str) -> Result<String> {
    let bare = re!(r"(?s)<(script|style)\b.*?</\1>").sub(" ", raw)?;
    let bare = re!(r"<[^>]+>").sub(" ", &bare)?;
    Ok(re!(r"\s+").sub(" ", &text::html_unescape(&bare))?)
}

/// `re.escape`, but that white space, which stands for itself either way, is left as it is.
fn escape(said: &str) -> String {
    let mut out = String::with_capacity(said.len());
    for c in said.chars() {
        if "()[]{}?*+-|^$\\.&~#".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The pages of the song, one after another: an article may name the page that is meant.
pub struct Wiki {
    title: String,
    /// The names of the artist, as a pattern.
    names: String,
    pub pages: Vec<String>,
}

/// What an article gave.
pub enum Read {
    /// What it says of the song: enough.
    Said(String),
    /// Nothing of this song there.
    Nothing,
}

impl Wiki {
    pub fn new(title: &str, artist: &str) -> Result<Self> {
        // Python joins a set, in an order of its own each run; which of the names stands first changes nothing that is read
        let names = by_names(artist)?.iter().filter(|name| !name.is_empty()).map(|name| escape(name)).collect::<Vec<_>>().join("|");
        Ok(Self { title: title.to_owned(), names, pages: vec![title.to_owned(), format!("{title}({artist})")] })
    }

    fn found(text: &str, heading: &str) -> Result<Option<String>> {
        let found = Re::new(&format!(r"\d\.\s?{heading} \[편집\]"), Flags::EMPTY)?.search(text)?;
        Ok(found.and_then(|found| {
            let (_, end) = found.byte_span(0)?;
            text.get(end..).map(|rest| cut(rest, super::sheet::WORDS_OF_A_PAGE).to_owned())
        }))
    }

    fn names(&self) -> Result<Re, ReError> {
        Re::new(&self.names, Flags::IGNORECASE)
    }

    /// The article of `pages[at]`, as words.
    pub fn read(&mut self, at: usize, text: &str) -> Result<Read> {
        let Some(page) = self.pages.get(at).cloned() else { return Ok(Read::Nothing) };
        let first = self.pages.iter().take(2).any(|one| *one == page);
        let title = escape(&self.title);
        let headings = if first {
            vec!["개요".to_owned(), "(?:가사의 의미|해석|의미)".to_owned()]
        } else {
            vec![format!(r"[^\[]{{0,40}}{title}[^\[]{{0,40}}")]
        };
        let mut said = Vec::new();
        for heading in &headings {
            said.extend(Self::found(text, heading)?);
        }
        let ours = match said.first() {
            None => false,
            Some(_) if !first => true,
            Some(overview) => {
                let names = self.names()?;
                names.search(overview)?.is_some()
                    || re!("노래|싱글|수록곡|앨범|음반").search(cut(overview, 200))?.is_some() && names.search(text)?.is_some()
            }
        };
        if ours {
            return Ok(Read::Said(said.join("\n")));
        }
        if page == self.title {
            let meant = Re::new(&format!(r"(?:{})[^:]{{0,8}}: ([^:]{{1,60}}?) 문서의", self.names), Flags::IGNORECASE)?;
            if let Some(other) = meant.search(cut(text, 4000))?.and_then(|found| found.group(1).map(str::to_owned)) {
                self.pages.push(text::strip(&other).to_owned());
            }
        }
        Ok(Read::Nothing)
    }
}

// ---------------------------------------------------------------- the video

pub fn video_search(title: &str, artist: &str) -> String {
    format!("ytsearch8:{artist} {title} official MV")
}

/// What a search of yt-dlp has to say of a video.
pub struct Found {
    pub id: String,
    pub title: String,
    pub channel: Value,
}

/// `_official` over what yt-dlp printed.
pub fn official_of(listed: &str, title: &str, artist: &str) -> Result<Option<Found>> {
    let listed: Value = serde_json::from_str(listed).map_err(|_wrong| Raised::Python("JSONDecodeError"))?;
    let mut entries = Vec::new();
    let mut videos = Vec::new();
    for entry in items(field(&listed, "entries")?)? {
        // a long one is passed over before anything else of it is read
        let duration = match entry.get("duration").filter(|v| value::truthy(v)) {
            None => 0.0,
            Some(v) => value::number(v).ok_or(Raised::Python("TypeError"))?,
        };
        if duration < 900.0 {
            let channel = entry.get("channel").unwrap_or(&Value::Null);
            videos.push(super::Video {
                title: given(field(entry, "title")?)?.to_owned(),
                channel: Some(given(channel)?.to_owned()),
                duration: Some(duration),
                view_count: entry.get("view_count").and_then(Value::as_i64),
            });
            entries.push(entry);
        }
    }
    let Some(entry) = super::official(&videos, title, artist)?.and_then(|at| entries.get(at)) else { return Ok(None) };
    Ok(Some(Found {
        id: value::str(field(entry, "id")?),
        title: given(field(entry, "title")?)?.to_owned(),
        channel: entry.get("channel").cloned().unwrap_or_default(),
    }))
}

impl Found {
    /// The video as a text that is read by a model names it.
    pub fn about(&self) -> String {
        format!("\"{}\" by {}", self.title, value::str(&self.channel))
    }

    /// Whether one of these names has published it: the artist, or the label.
    pub fn published_by(&self, artist: &str) -> Result<bool> {
        let video = super::Video {
            title: self.title.clone(),
            channel: value::truthy(&self.channel).then(|| value::str(&self.channel)),
            duration: None,
            view_count: None,
        };
        Ok(published(&video, artist)?)
    }
}

/// How yt-dlp is asked what YouTube says of a video, without looking for anything to play.
pub fn about_args(video_id: &str, extractor: &str, more: &[&str]) -> Vec<String> {
    let mut args = vec!["--skip-download".to_owned(), "--dump-single-json".to_owned(), "--ignore-no-formats-error".to_owned()];
    args.extend(more.iter().map(|&one| one.to_owned()));
    args.push("--extractor-args".to_owned());
    args.push(format!("youtube:player_client=web;player_skip=js,configs;skip=hls,dash,translated_subs{extractor}"));
    args.push(format!("https://www.youtube.com/watch?v={video_id}"));
    args
}

/// The extractor's words for the comments that most people like, and yt-dlp's.
pub const COMMENTS_EXTRACTOR: &str = ";comment_sort=top;max_comments=20,20,0,0";
pub const COMMENTS_ARGS: [&str; 1] = ["--write-comments"];

/// The comments of what yt-dlp said, one under another.
pub fn comments(info: &Value) -> Result<Option<String>> {
    let info = info.as_object().ok_or(Raised::Python("AttributeError"))?;
    let comments = match info.get("comments").filter(|v| value::truthy(v)) {
        Some(comments) => items(comments)?,
        None => return Ok(None),
    };
    let mut said = Vec::with_capacity(comments.len());
    for comment in comments {
        said.push(format!("- {}", cut(&re!(r"\s+").sub(" ", word(comment, "text")?)?, 240)));
    }
    Ok(Some(said.join("\n")))
}

pub fn comments_where(about: &str) -> String {
    format!("the comments under {about} that most people like")
}

/// YouTube's pictures along the time line of a video: sheets of small frames.
pub struct Board {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// Of the video, in seconds.
    pub length: f64,
    pub parts: Vec<Value>,
}

/// `value.get(key) or 0`, which has to be a number.
fn number(map: &serde_json::Map<String, Value>, key: &str) -> Result<f64> {
    match map.get(key).filter(|v| value::truthy(v)) {
        None => Ok(0.0),
        Some(v) => value::number(v).ok_or(Raised::Python("TypeError")),
    }
}

fn side(map: &Value, key: &str) -> Result<u32> {
    let side = field(map, key)?.as_u64().ok_or(Raised::Python("TypeError"))?;
    u32::try_from(side).map_err(|_large| Raised::Python("ValueError"))
}

/// The widest of the storyboards that are wide enough; none when there is none.
pub fn board(about: &Value) -> Result<Option<Board>> {
    let about = about.as_object().ok_or(Raised::Python("AttributeError"))?;
    let formats = match about.get("formats").filter(|v| value::truthy(v)) {
        Some(formats) => items(formats)?,
        None => &[],
    };
    let mut widest: Option<(f64, &Value)> = None;
    for format in formats {
        let map = format.as_object().ok_or(Raised::Python("AttributeError"))?;
        if map.get("format_note").and_then(Value::as_str) == Some("storyboard") {
            let width = number(map, "width")?;
            if width >= 160.0 && widest.is_none_or(|(most, _)| width > most) {
                widest = Some((width, format));
            }
        }
    }
    let Some((_, board)) = widest else { return Ok(None) };
    let fps = board.as_object().map_or(Ok(0.0), |map| number(map, "fps"))?;
    let parts = items(field(board, "fragments")?)?.to_vec();
    Ok(Some(Board { width: side(board, "width")?, height: side(board, "height")?, fps, length: number(about, "duration")?, parts }))
}

pub fn part_url(part: &Value) -> Result<&str> {
    word(part, "url")
}

/// How many of the frames that were cut out are of the video.
pub fn shot_count(shots: usize, fps: f64, length: f64) -> Result<usize> {
    if fps == 0.0 || length == 0.0 {
        return Ok(shots);
    }
    let told = crate::py::num::round(length * fps).map_err(|_overflow| Raised::Python("OverflowError"))?;
    let all = i128::try_from(shots).unwrap_or(i128::MAX);
    // a negative count cuts from the end, as a slice does
    let count = if told < 0 { told.saturating_add(all).max(0) } else { told.min(all) };
    Ok(usize::try_from(count).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_article_that_names_another_page_is_followed() -> Result<()> {
        let mut wiki = Wiki::new("밤편지", "아이유 (IU)")?;
        assert!(matches!(wiki.read(0, "아이유의 노래: 밤편지(노래) 문서의 다른 뜻")?, Read::Nothing));
        assert_eq!(wiki.pages.get(2).map(String::as_str), Some("밤편지(노래)"));
        assert!(matches!(wiki.read(2, "3. 밤편지 (2017) [편집] 가사")?, Read::Said(said) if said == " 가사"));
        Ok(())
    }

    #[test]
    fn what_is_escaped_is_read_as_written() -> Result<()> {
        let found = Re::new(&escape("a+b (c) #1 &~x"), Flags::EMPTY)?.search("say a+b (c) #1 &~x now")?;
        assert!(found.is_some());
        Ok(())
    }
}
