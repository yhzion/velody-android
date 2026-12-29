//! What `stage/finder.py` works out: what a title speaks of, the addresses it asks and what it reads in their answers, what it asks
//! the model and what it takes of the answer. Nothing here reaches anything; the stage asks and fetches.

pub mod catalogue;
pub mod model;

use crate::model_choice;
use crate::py::raised::{Raised, Result, re};
use crate::py::{json, num, text, url, value};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};
use std::borrow::Cow;
use unicode_normalization::{UnicodeNormalization, char::canonical_combining_class};

pub type Object = Map<String, Value>;

/// Bytes; anything larger cannot arrive in time.
pub const HEAVIEST: usize = 60_000_000;
/// Seconds nobody waits longer for a model; a slower search goes on by itself.
pub const PATIENCE: f64 = 6.0;
/// Seconds after which photos keep their background: whoever looks them up waits little longer (`lookup.PHOTO_PATIENCE`), and
/// one that comes too late is not seen at all.
pub const FREED_BY: f64 = 7.5;
/// How a thing first stands on the stage (`web/solids.js`).
pub const POSE: (&str, &str) = ("-0.5", "0.12");
/// Quarter turns that bring each side of a thing to the front.
pub const SIDES: [&str; 4] =
    ["[0, 0, 0, 1]", "[0, 0.7071067811865476, 0, 0.7071067811865476]", "[0, 1, 0, 0]", "[0, -0.7071067811865476, 0, 0.7071067811865476]"];
/// The same for a thing that was modelled lying down: its face is above.
pub const TOPS: [&str; 4] = [
    "[0.7071067811865476, 0, 0, 0.7071067811865476]",
    "[0.5, 0.5, 0.5, 0.5]",
    "[0, 0.7071067811865476, 0.7071067811865476, 0]",
    "[0.5, -0.5, -0.5, 0.5]",
];
/// Encyclopedias and the official artwork take no pictures with a mark on them.
pub const CLEAN: [&str; 4] = ["Wikipedia", "위키백과", "Wikimedia Commons", "포켓몬 공식 일러스트"];
/// They print their name across the picture.
const STOCK: [&str; 11] =
    ["alamy", "shutterstock", "istock", "gettyimages", "dreamstime", "freepik", "depositphotos", "123rf", "png", "adobe", "vecteezy"];
const SMALL_WORDS: [&str; 10] = ["the", "a", "an", "of", "and", "de", "la", "in", "at", ""];
/// `urllib.parse.quote(url, safe=...)` of an address before it is fetched.
const FETCH_SAFE: &str = "%/:=&?~#+!$,;'@()*[]";

fn type_error() -> Raised {
    Raised::Python("TypeError")
}

fn key_error() -> Raised {
    Raised::Python("KeyError")
}

/// `value[key]`.
pub fn item<'v>(of: &'v Value, key: &str) -> Result<&'v Value> {
    match of {
        Value::Object(map) => map.get(key).ok_or_else(key_error),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => Err(type_error()),
    }
}

/// `value.get(key)`.
fn get<'v>(of: &'v Value, key: &str) -> Result<Option<&'v Value>> {
    of.as_object().map(|map| map.get(key)).ok_or(Raised::Python("AttributeError"))
}

/// `of.get(key) or {}`, then used as a dict.
fn get_or_empty<'v>(of: &'v Value, key: &str) -> Result<Option<&'v Value>> {
    Ok(get(of, key)?.filter(|found| value::truthy(found)))
}

pub fn need_str(of: &Value) -> Result<&str> {
    of.as_str().ok_or_else(type_error)
}

/// `needle in value`.
fn contains(of: &Value, needle: &str) -> Result<bool> {
    match of {
        Value::Object(map) => Ok(map.contains_key(needle)),
        Value::Array(items) => Ok(items.iter().any(|one| one.as_str() == Some(needle))),
        Value::String(words) => Ok(words.contains(needle)),
        Value::Null | Value::Bool(_) | Value::Number(_) => Err(type_error()),
    }
}

/// `for one in value`: a list's items, a string's letters, a dict's keys.
pub fn iterate(of: &Value) -> Result<Vec<Value>> {
    match of {
        Value::Array(items) => Ok(items.clone()),
        Value::String(words) => Ok(words.chars().map(|c| Value::String(c.into())).collect()),
        Value::Object(map) => Ok(map.keys().map(|key| Value::String(key.clone())).collect()),
        Value::Null | Value::Bool(_) | Value::Number(_) => Err(type_error()),
    }
}

/// `value[:n]`.
pub fn head(of: &Value, n: usize) -> Result<Vec<Value>> {
    match of {
        Value::Array(items) => Ok(items.iter().take(n).cloned().collect()),
        Value::String(words) => Ok(words.chars().take(n).map(|c| Value::String(c.into())).collect()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => Err(type_error()),
    }
}

/// The picture a number of the model names: `isinstance(i, int) and 0 < i <= count`; `True` is 1 there.
pub fn picked(number: &Value, count: usize) -> Option<usize> {
    let index = match number {
        Value::Bool(on) => u64::from(*on),
        Value::Number(n) => n.as_u64()?,
        Value::Null | Value::String(_) | Value::Array(_) | Value::Object(_) => return None,
    };
    usize::try_from(index).ok().filter(|index| (1..=count).contains(index))
}

/// The words of a name or title as the finder compares them.
pub fn words_of(words: &str) -> Vec<String> {
    let mut spaced = String::with_capacity(words.len());
    let mut before = ' ';
    for letter in words.nfkd() {
        if before.is_ascii_lowercase() && letter.is_ascii_uppercase() {
            spaced.push(' ');
        }
        if canonical_combining_class(letter) == 0 {
            spaced.push(letter);
        }
        before = letter;
    }
    text::lower(&spaced)
        .split(|c: char| !(c == '_' || text::is_alnum(c)))
        .filter(|word| !SMALL_WORDS.contains(word))
        .map(|word| if word.chars().count() >= 4 { word.strip_suffix('s').unwrap_or(word) } else { word }.to_owned())
        .collect()
}

/// Whether a title speaks of this name; Korean is written with and without spaces.
pub fn alike(name: &str, title: &str) -> bool {
    let (a, b) = (words_of(name).concat(), words_of(title).concat());
    !a.is_empty() && (b.contains(&a) || !b.is_empty() && a.contains(&b) && b.chars().count().saturating_mul(2) >= a.chars().count())
}

fn alike_value(name: &str, title: &Value) -> Result<bool> {
    Ok(alike(name, need_str(title)?))
}

fn digest(words: &str, letters: usize) -> String {
    let hex: String = Sha1::digest(words.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
    hex.chars().take(letters).collect()
}

/// Where the answer for this thing is kept, under `known/`. Both names count: a crane is a bird (두루미) or a machine (기중기).
pub fn known_name(name_en: &str, name_ko: &str) -> String {
    let mut words = words_of(name_en);
    words.push("/".to_owned());
    words.extend(words_of(name_ko));
    format!("{}.json", digest(&words.join(" "), 16))
}

/// The name of a kept photograph, without its ending.
pub fn photo_key(address: &str) -> String {
    digest(address, 12)
}

/// The name of a model's poster and of the model, without their endings.
pub fn solid_key(address: &str) -> String {
    format!("3d-{}", digest(address, 12))
}

/// `urllib.parse.quote(words, safe=safe)`.
pub fn quote(words: &str, safe: &str) -> String {
    let mut out = String::with_capacity(words.len());
    for byte in words.bytes() {
        if byte.is_ascii_alphanumeric() || b"_.-~".contains(&byte) || safe.as_bytes().contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The address as `fetch` sends it.
pub fn fetch_address(address: &str) -> String {
    quote(address, FETCH_SAFE)
}

/// Whether the address names somebody before its host, which `http.client` cannot open.
pub fn has_user(address: &str) -> bool {
    url::urlsplit(address).ok().and_then(|parts| parts.netloc).is_some_and(|netloc| netloc.contains('@'))
}

/// Whether the address names a kind at all; `urllib.request.Request` takes no other.
pub fn has_kind(address: &str) -> bool {
    address.find(['/', ':']).is_some_and(|at| at > 0 && address.get(at..).is_some_and(|rest| rest.starts_with(':')))
}

/// `urllib.parse.urlencode`.
fn form(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{}={}", text::quote_plus(k), text::quote_plus(v))).collect::<Vec<_>>().join("&")
}

/// `urllib.parse.unquote`.
fn unquote(words: &str) -> Cow<'_, str> {
    if !words.contains('%') {
        return words.into();
    }
    let mut out = Vec::with_capacity(words.len());
    let bytes = words.as_bytes();
    let hex = |at: usize| bytes.get(at).and_then(|&b| char::from(b).to_digit(16));
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if byte == b'%'
            && let (Some(high), Some(low)) = (hex(at.saturating_add(1)), hex(at.saturating_add(2)))
        {
            out.push(u8::try_from(high.saturating_mul(16).saturating_add(low)).unwrap_or(b'%'));
            at = at.saturating_add(3);
        } else {
            out.push(byte);
            at = at.saturating_add(1);
        }
    }
    String::from_utf8_lossy(&out).into_owned().into()
}

/// `urllib.parse.urlparse(address).netloc`.
pub fn netloc(address: &Value) -> Result<String> {
    Ok(url::urlsplit(address.as_str().ok_or(Raised::Python("AttributeError"))?)
        .map_err(|_wrong| Raised::Python("ValueError"))?
        .netloc
        .unwrap_or_default())
}

fn without_www(host: &str) -> &str {
    host.strip_prefix("www.").unwrap_or(host)
}

fn stock(words: &str) -> bool {
    STOCK.iter().any(|mark| words.contains(mark))
}

/// The address whose picture is fetched instead: originals of Wikimedia can be enormous.
pub fn thumb_address(address: &str) -> Result<Option<String>> {
    let found = re!(r"https://(?:upload|thumb)\.wikimedia\.org/(wikipedia/\w+)/(\w/\w\w)/([^/?]+)").match_(address)?;
    Ok(found.map(|found| {
        let [wiki, folder, file] = [1, 2, 3].map(|group| found.group(group).unwrap_or_default());
        let png = if file.ends_with(".svg") { ".png" } else { "" };
        format!("https://thumb.wikimedia.org/{wiki}/thumb/{folder}/{file}/1280px-{file}{png}")
    }))
}

/// The same file has many addresses: what stands for it.
pub fn file_of(address: &Value) -> Result<String> {
    let address = address.as_str().ok_or(Raised::Python("AttributeError"))?;
    let path = address.split('?').next().unwrap_or_default();
    let name = unquote(path.rsplit('/').next().unwrap_or_default());
    Ok(name.rsplit("px-").next().unwrap_or_default().to_owned())
}

fn encyclopedia(lang: &str) -> Result<&'static str> {
    match lang {
        "en" => Ok("Wikipedia"),
        "ko" => Ok("위키백과"),
        _ => Err(key_error()),
    }
}

/// The two ways `lead` asks: by the title, and by a search.
pub fn lead_address(lang: &str, name: &str, search: bool) -> String {
    let mut pairs = vec![
        ("action", "query"),
        ("format", "json"),
        ("redirects", "1"),
        ("prop", "pageimages|pageprops"),
        ("piprop", "original|thumbnail"),
        ("pithumbsize", "500"),
        ("pilicense", "any"),
        ("ppprop", "wikibase_item|disambiguation"),
    ];
    if search {
        pairs.extend([("generator", "search"), ("gsrsearch", name), ("gsrlimit", "1")]);
    } else {
        pairs.push(("titles", name));
    }
    format!("https://{lang}.wikipedia.org/w/api.php?{}", form(&pairs))
}

fn query_pages(answer: &Value) -> Result<Vec<Value>> {
    let Some(found) = get_or_empty(answer, "query")? else { return Ok(Vec::new()) };
    match get(found, "pages")? {
        None => Ok(Vec::new()),
        Some(Value::Object(pages)) => Ok(pages.values().cloned().collect()),
        Some(_) => Err(Raised::Python("AttributeError")),
    }
}

/// The picture that opens the article of the first page that is about exactly this thing; `None` when no page of the answer is.
pub fn lead_of(answer: &Value, lang: &str, name: &str, search: bool) -> Result<Option<Vec<Value>>> {
    for page in &query_pages(answer)? {
        let about = get(page, "pageprops")?.cloned().unwrap_or_else(|| json!({}));
        if contains(page, "missing")? || contains(&about, "disambiguation")? {
            continue;
        }
        if search {
            let title = item(page, "title")?;
            if !(alike_value(name, title)?
                && words_of(need_str(title)?).concat().chars().count() <= words_of(name).concat().chars().count().saturating_mul(2))
            {
                continue;
            }
        }
        if !contains(page, "thumbnail")? {
            let entry = get(&about, "wikibase_item")?.cloned().unwrap_or(Value::Null);
            return Ok(Some(vec![json!({ "item": entry })]));
        }
        let url = item(item(page, "original")?, "source")?.clone();
        let thumb = item(item(page, "thumbnail")?, "source")?.clone();
        let title = format!("lead picture of the article \"{}\"", value::str(item(page, "title")?));
        let source = encyclopedia(lang)?;
        let entry = get(&about, "wikibase_item")?.cloned().unwrap_or(Value::Null);
        return Ok(Some(vec![json!({"url": url, "thumb": thumb, "title": title, "source": source, "item": entry})]));
    }
    Ok(None)
}

pub fn illustrations_address(lang: &str, name: &str) -> String {
    format!("https://{lang}.wikipedia.org/api/rest_v1/page/media-list/{}", quote(&name.replace(' ', "_"), ""))
}

/// Pictures inside that article whose own caption carries the name.
pub fn illustrations(listing: &Value, lang: &str, name: &str) -> Result<Vec<Value>> {
    let items = get(listing, "items")?.map_or_else(|| Ok(Vec::new()), iterate)?;
    let mut out = Vec::new();
    for one in &items {
        let said = match get_or_empty(one, "caption")? {
            Some(caption) => get(caption, "text")?.cloned(),
            None => None,
        }
        .unwrap_or_else(|| json!(""));
        if item(one, "type")?.as_str() != Some("image") || !get(one, "srcset")?.is_some_and(value::truthy) {
            continue;
        }
        if !alike(name, &format!("{} {}", value::str(&said), value::str(item(one, "title")?))) {
            continue;
        }
        let set = item(one, "srcset")?.as_array().ok_or_else(type_error)?;
        let src = |entry: Option<&Value>| Ok::<_, Raised>(format!("https:{}", need_str(item(entry.ok_or_else(key_error)?, "src")?)?));
        let url = src(set.last())?;
        let thumb = src(set.first())?;
        let title = if value::truthy(&said) { said } else { item(one, "title")?.clone() };
        let source = encyclopedia(lang)?;
        out.push(json!({"url": url, "thumb": thumb, "title": title, "source": source}));
    }
    out.truncate(4);
    Ok(out)
}

/// Photographs that people have marked as depicting this very entry of Wikidata.
pub fn commons_address(entry: &Value) -> String {
    let search = format!("haswbstatement:P180={} filetype:bitmap filew:>900", value::str(entry));
    let pairs = [
        ("action", "query"),
        ("format", "json"),
        ("generator", "search"),
        ("gsrnamespace", "6"),
        ("gsrlimit", "6"),
        ("prop", "imageinfo"),
        ("gsrsearch", &search),
        ("iiprop", "url|size"),
        ("iiurlwidth", "500"),
    ];
    format!("https://commons.wikimedia.org/w/api.php?{}", form(&pairs))
}

/// `value[n:]` of the title of a file page.
fn tail(of: &Value, from: usize) -> Result<Value> {
    match of {
        Value::String(words) => Ok(Value::String(words.chars().skip(from).collect())),
        Value::Array(items) => Ok(Value::Array(items.iter().skip(from).cloned().collect())),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => Err(type_error()),
    }
}

pub fn commons(answer: &Value) -> Result<Vec<Value>> {
    let pages = query_pages(answer)?;
    let mut keyed = pages.iter().map(|page| Ok((item(page, "index")?, page))).collect::<Result<Vec<_>>>()?;
    let mut mixed = false;
    keyed.sort_by(|(a, _), (b, _)| match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64().partial_cmp(&b.as_f64()).unwrap_or(std::cmp::Ordering::Equal),
        (Value::String(a), Value::String(b)) => a.cmp(b),
        _ => {
            mixed = true;
            std::cmp::Ordering::Equal
        }
    });
    if mixed {
        return Err(type_error());
    }
    keyed
        .into_iter()
        .map(|(_, page)| {
            let first = item(page, "imageinfo")?.as_array().ok_or_else(type_error)?.first().ok_or(Raised::Python("IndexError"))?;
            let (url, thumb) = (item(first, "url")?, item(first, "thumburl")?);
            let title = tail(item(page, "title")?, 5)?;
            Ok(json!({"url": url, "thumb": thumb, "title": title, "source": "Wikimedia Commons"}))
        })
        .collect()
}

/// The official artwork among the models of the Pokémon, for the one world that has it for everybody.
pub fn pokemon(models: &[Object], name_en: &str, name_ko: &str) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for model in models {
        if model.get("source").ok_or_else(key_error)?.as_str() != Some("Pokémon 3D API") {
            continue;
        }
        let tags = model.get("tags").ok_or_else(key_error)?.as_str().ok_or(Raised::Python("AttributeError"))?;
        if !text::split(tags).contains(&name_ko) && !text::lower(&format!("{name_en} {name_ko}")).contains("pok") {
            continue;
        }
        let thumb = model.get("thumb").ok_or_else(key_error)?;
        let name = value::str(model.get("name").ok_or_else(key_error)?);
        out.push(json!({"url": thumb, "thumb": thumb, "title": format!("official artwork of the Pokémon {name}"),
                        "source": "포켓몬 공식 일러스트"}));
    }
    Ok(out)
}

pub fn naver_address(query: &str) -> String {
    format!("https://search.naver.com/search.naver?{}", form(&[("where", "image"), ("query", query)]))
}

/// `re.sub(r"<[^>]+>", "", html.unescape(title))`.
fn untagged(title: &str) -> Result<String> {
    Ok(re!(r"<[^>]+>").sub("", &text::html_unescape(title))?)
}

/// One entry of Naver's page; `Err(None)` for what is passed over (`ValueError`, `KeyError`).
fn naver_entry(entry: &Value) -> std::result::Result<Value, Option<Raised>> {
    let passed = |wrong: Raised| match wrong {
        Raised::Python("KeyError" | "ValueError") => None,
        wrong => Some(wrong),
    };
    let url = item(entry, "originalUrl").map_err(passed)?;
    let thumb = match get(entry, "thumb332").map_err(passed)?.filter(|t| value::truthy(t)) {
        Some(thumb) => thumb,
        None => item(entry, "thumb").map_err(passed)?,
    };
    let title = need_str(item(entry, "title").map_err(passed)?).map_err(passed)?;
    let title = untagged(title).map_err(Some)?;
    let source = match get(entry, "source").map_err(passed)? {
        Some(source) if !source.is_null() && !matches!(source.as_str(), Some("" | "웹")) => source.clone(),
        _ => {
            let link = item(entry, "link").map_err(passed)?;
            Value::String(without_www(&netloc(link).map_err(passed)?).to_owned())
        }
    };
    Ok(json!({"url": url, "thumb": thumb, "title": title, "source": source}))
}

/// What Naver's picture search shows, best first.
pub fn naver(page: &str) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for found in re!(r#"\{"type":\s*"image""#).finditer(page)? {
        let Some((start, _)) = found.byte_span(0) else { continue };
        let rest = page.get(start..).unwrap_or_default();
        let Some(entry) = json::parse_first(rest).map(|read| read.serde()) else { continue };
        match naver_entry(&entry) {
            Ok(entry) => out.push(entry),
            Err(None) => {}
            Err(Some(wrong)) => return Err(wrong),
        }
    }
    Ok(out)
}

/// The first ten of Naver's whose title carries the name and whose picture no agency has printed on.
pub fn naver_fit(entries: Vec<Value>, name: &str) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for entry in entries {
        if !alike_value(name, item(&entry, "title")?)? {
            continue;
        }
        let marked = format!("{}{}", need_str(item(&entry, "source")?)?, netloc(item(&entry, "url")?)?);
        if !stock(&marked) {
            out.push(entry);
        }
    }
    out.truncate(10);
    Ok(out)
}

pub fn bing_address(query: &str) -> String {
    format!("https://www.bing.com/images/async?{}", form(&[("q", query), ("first", "0"), ("count", "35")]))
}

/// The entries of Bing's page as it writes them.
fn bing_entries(page: &str) -> Result<Vec<String>> {
    Ok(re!(r#"class="iusc"[^>]*? m="([^"]+)""#)
        .finditer(page)?
        .iter()
        .filter_map(|found| found.group(1))
        .map(text::html_unescape)
        .collect())
}

/// `json.loads`, with Python's reading of what `serde_json` refuses.
pub fn loads(words: &str) -> Result<Value> {
    json::parse(words).map(|read| read.serde()).ok_or(Raised::Python("JSONDecodeError"))
}

/// Bing's pictures whose page title carries the name.
pub fn bing(page: &str, name: &str) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for entry in bing_entries(page)? {
        let entry = loads(&entry)?;
        let title = get(&entry, "t")?.cloned().unwrap_or_else(|| json!(""));
        if !alike_value(name, &title)? {
            continue;
        }
        let (page_host, file_host) = (netloc(item(&entry, "purl")?)?, netloc(item(&entry, "murl")?)?);
        if stock(&format!("{page_host}{file_host}")) {
            continue;
        }
        let source = without_www(&page_host);
        out.push(json!({"url": item(&entry, "murl")?, "thumb": item(&entry, "turl")?, "title": item(&entry, "t")?, "source": source}));
    }
    out.truncate(6);
    Ok(out)
}

/// Reaction pictures of Bing's page: a broken entry is simply not a picture. `name` empty: any title.
pub fn memes(page: &str, name: &str) -> Result<Vec<Value>> {
    let mut found = Object::new();
    for entry in bing_entries(page)? {
        let one = || -> Result<Option<(String, Value)>> {
            let entry = loads(&entry)?;
            let address = item(&entry, "murl")?;
            let title = get(&entry, "t")?.filter(|t| value::truthy(t)).cloned().unwrap_or_else(|| json!(""));
            let purl = get(&entry, "purl")?.filter(|p| value::truthy(p)).cloned().unwrap_or_else(|| json!(""));
            let host = netloc(&purl)?;
            if !value::truthy(address) {
                return Ok(None);
            }
            let address = address.as_str().ok_or_else(type_error)?;
            if found.contains_key(address) || stock(&format!("{host}{}", netloc(&json!(address))?)) {
                return Ok(None);
            }
            if !name.is_empty() {
                let lower = text::lower(name);
                let title = need_str(&title)?;
                if !(alike(name, title) || text::lower(title).contains(&lower) || text::lower(address).contains(&lower)) {
                    return Ok(None);
                }
            }
            let thumb = get(&entry, "turl")?.filter(|t| value::truthy(t)).cloned().unwrap_or_else(|| json!(address));
            let host = without_www(&host);
            let source = if host.is_empty() { without_www(&netloc(&json!(address))?).to_owned() } else { host.to_owned() };
            Ok(Some((address.to_owned(), json!({"url": address, "thumb": thumb, "title": title, "source": source}))))
        };
        if let Ok(Some((address, entry))) = one() {
            found.insert(address, entry);
        }
    }
    Ok(found.into_iter().map(|(_, entry)| entry).collect())
}

/// `EFFORT.get(provider(model), "none")`: the fastest start a provider has; the others take "none".
fn effort(model: &str) -> &'static str {
    match crate::models::provider(model) {
        "anthropic" | "zai" => "minimal",
        _ => "none",
    }
}

/// The body of one question to the fast model, about a JPEG or not (`_ask`).
pub fn question_body(model: &str, question: &str, picture: Option<&[u8]>) -> Result<String> {
    let effort = effort(model);
    let mut question = Cow::Borrowed(question);
    // It thinks unseen, for longer than there is, unless it is told not to.
    if effort != "none" {
        question.to_mut().push_str("\nDecide at once and answer without thinking it over: the first character of your answer is {.");
    }
    let mut content = vec![json!({"type": "text", "text": question})];
    if let Some(picture) = picture {
        let data = format!("data:image/jpeg;base64,{}", STANDARD.encode(picture));
        content.insert(0, json!({"type": "image_url", "image_url": {"url": data}}));
    }
    let mut body = Object::new();
    body.insert("model".into(), json!(model));
    body.insert("max_tokens".into(), json!(900));
    body.insert("reasoning_effort".into(), json!(effort));
    if effort == "none" {
        body.insert("temperature".into(), json!(0));
    }
    body.insert("messages".into(), json!([{"role": "user", "content": content}]));
    let body = model_choice::shaped(body).map_err(|_wrong| type_error())?;
    Ok(num::json_dumps(&Value::Object(body), true, false, false))
}

/// The JSON object in the model's reply to a question.
pub fn answer_of(reply: &[u8]) -> Result<Value> {
    let reply = reply.strip_prefix(b"\xef\xbb\xbf").unwrap_or(reply);
    let reply = loads(std::str::from_utf8(reply).map_err(|_wrong| Raised::Python("UnicodeDecodeError"))?)?;
    let choice = item(&reply, "choices")?.as_array().ok_or_else(type_error)?.first().ok_or(Raised::Python("IndexError"))?;
    let content = item(item(choice, "message")?, "content")?;
    let said = if value::truthy(content) { need_str(content)? } else { "" };
    let found = re!(r"(?s)\{.*\}").search(said)?.and_then(|found| found.group(0)).ok_or_else(type_error)?;
    loads(found)
}

pub fn also_called_question(name_en: &str, name_ko: &str) -> String {
    format!(
        "Thing: \"{name_en}\" ({name_ko}). Answer with JSON only: {{\"names\": [up to 4 short English titles, 1-3 words each, under which people \
publish 3D models of exactly this thing: usual name, spelling variants, the plain name without maker, model year or brackets if it stays \
unmistakable. Never a broader kind, a part, or a similar thing]}}"
    )
}

/// The other names in the answer to that question.
pub fn other_names(answer: &Value) -> Result<Vec<String>> {
    Ok(iterate(item(answer, "names")?)?.into_iter().filter_map(|name| name.as_str().map(str::to_owned)).collect())
}

/// Saying first what both are keeps the model from guessing.
pub fn same_thing_question(name_en: &str, name_ko: &str, seen: &str) -> String {
    format!(
        "A: {name_en} ({name_ko}), in the usual meaning of both names together. B: {seen}. JSON only, in this order: {{\"a\": \"what A is\", \"b\": \"what B is\", \
\"b_can_be_a\": true if B is the same as A, a variety of A, a figure of the person A, or a vaguer description that fits A; false if B is another thing}}"
    )
}

/// The numbered lines of the pictures on a sheet: `title` cut to 110 letters where asked, then the source.
fn captions(shown: &[&Value], title_of: impl Fn(&Value) -> Result<String>) -> Result<String> {
    let lines = shown.iter().enumerate().map(|(i, one)| Ok(format!("{}. {}", i.saturating_add(1), title_of(one)?)));
    Ok(lines.collect::<Result<Vec<_>>>()?.join("\n"))
}

pub fn pick_question(models: &[&Value], name_en: &str, name_ko: &str) -> Result<String> {
    let titles = captions(models, |m| Ok(format!("\"{}\" ({})", value::str(item(m, "name")?), value::str(item(m, "source")?))))?;
    Ok(format!(
        "Numbered pictures of 3D models and their titles:\n{titles}\n\nWanted: a model of {name_en} ({name_ko}). \
A model qualifies only if it truly is this very thing, whole and alone. Not a part, a souvenir, statue, skeleton or costume of it (a person \
may be a statue or bust, an invented character a figure), something merely named after it, a scene around it, or another kind. \
Prefer the most faithful, detailed and coloured one. Answer with JSON only: {{\"best\": [up to 2 numbers, best first]}} or {{\"best\": []}} if none qualifies."
    ))
}

pub fn photos_question(photos: &[&Value], name_en: &str, name_ko: &str, n: usize) -> Result<String> {
    let titles = captions(photos, |p| {
        let title = head(item(p, "title")?, 110)?;
        let title = match item(p, "title")? {
            Value::String(_) => title.iter().filter_map(Value::as_str).collect(),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => value::repr(&Value::Array(title)),
        };
        Ok(format!("{title} ({})", value::str(item(p, "source")?)))
    })?;
    let most = n.saturating_add(2);
    Ok(format!(
        "Numbered pictures and their captions:\n{titles}\n\nWanted: true pictures of {name_en} ({name_ko}). \
Choose only pictures in which this very thing, in the usual meaning of its name, is whole, uncropped, alone, large and clear, as it really looks. \
Captions tell who a person is and what a product is called. Leave out everything else, even if that leaves one picture: other things or brands \
of the same name, other versions, parts and inside views, maps, plans, collages, screenshots, watermarks or lettering over the picture, \
souvenirs, sketches and outlines, fan drawings when a real or official picture is there. Under \"whole\" name those of them whose surroundings are part of what is \
wanted: a painting or other flat artwork, a landscape, view or room, a screen, poster or logo. \
Answer with JSON only: {{\"best\": [up to {most} numbers, best first], \"whole\": [numbers]}}, or {{\"best\": []}} if none is right."
    ))
}

pub const OVERPRINTED_QUESTION: &str = "Numbered pictures. On which of them has a publisher, agency, shop or photographer laid lettering, a logo or a watermark over the picture, even a small \
or pale one in a corner? Signs and writing that belong to the scene or the thing itself do not count. JSON only: {\"marked\": [numbers]}, or {\"marked\": []}.";

/// The question about a model that is shown from `views` sides; `low`: some of them look down on it.
pub fn look_question(views: usize, low: bool) -> String {
    let mut question = format!(
        "One 3D model, photographed from {views} directions. Judge only what you see. Answer with JSON only: \
{{\"is\": \"the most exact name of what it shows (species, make and model, building, person, character, dish), 1-5 words\", \
\"finished\": false if it is broken, blank, bare grey clay, a skeleton, a cut-out face or lies in rubble, \
\"likeness\": 1 to 5, how close its form, detail and colours come to the real one (1: a few crude blocks, 3: clearly it, 5: like a photograph), \
\"front\": number of the picture to begin with. Animals, vehicles, buildings and furniture: \
on their feet, wheels or ground, face or front towards us, never from above. Instruments upright with the strings towards us; \
flat things such as a pizza: their top}}"
    );
    if low {
        question.push_str(" Pictures 5 to 8 look down on it from above; begin with one of them only for flat things and instruments.");
    }
    question
}
