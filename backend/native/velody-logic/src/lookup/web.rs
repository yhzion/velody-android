//! The rules of what comes back from the web, from `backend/stage/lookup.py`: what of an answer is a page, an article or a headline.
//! The requests themselves stand in `velody_out::web`.

use super::{Error, Object, Page, Result, passages, plain, zone};
use crate::py::{
    date::DateTime,
    diff, num,
    raised::{Raised, re},
    text, url, value,
};
use serde::Serialize;
use serde_json::Value;

impl From<Raised> for Error {
    fn from(wrong: Raised) -> Self {
        match wrong {
            Raised::Pattern(wrong) => Self::Pattern(wrong),
            Raised::Python(_) | Raised::Ours(..) => Self::Value,
        }
    }
}

/// `urlencode` of these fields, in this order.
pub fn query(fields: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (name, value) in fields {
        if !out.is_empty() {
            out.push('&');
        }
        out.push_str(&text::quote_plus(name));
        out.push('=');
        out.push_str(&text::quote_plus(value));
    }
    out
}

/// The name of the site an address is on, as it is told to him.
pub fn site(address: &str) -> Result<String> {
    let netloc = url::urlsplit(address)?.netloc.unwrap_or_default();
    Ok(re!(r"^(?:www|m)\.").sub("", &netloc)?)
}

/// What Korea's search page itself shows (scores, prices, schedules and ranks of this minute) and the pages it leads to.
pub fn naver(page: &str, words: &str) -> Result<(Page, Vec<String>)> {
    let shown = plain(page)?;
    let body = shown.split_once("검색옵션 가이드").map_or(shown.as_str(), |(_, after)| after);
    let body = re!(r"(?m)^(?:Keep에 .*|.*바로가기|.*Keep에서.*|더보기|펼치기|접기|문서 저장하기|공유하기|저장하기|신고하기|정보확인.*|네이버 로그인|도움말)\n")
        .sub("", body)?;
    // answers a machine made up from blogs, up to the next real site: they had the palace open an hour longer than it is
    let body = re!(r"(?ms)^관련질문\nAI 생성\n.*?(?=^[^\n]+\n[\w.-]+ › |\Z)").sub("", &body)?;
    // one address for a host, in the order the hosts came: the longest is the article, the others its shelves
    let mut links: Vec<(String, String)> = Vec::new();
    for found in re!(r#"href="(https?://[^"]+)""#).finditer(page)? {
        let address = text::html_unescape(found.group(1).unwrap_or(""));
        let parts = url::urlsplit(&address)?;
        let host = parts.netloc.unwrap_or_default();
        // `urlparse` takes what follows a `;` in the last part of a path for something else
        let last = parts.path.rfind('/').unwrap_or(0);
        let end = parts.path.get(last..).and_then(|tail| tail.find(';')).map_or(parts.path.len(), |at| last.saturating_add(at));
        if end > 1 && (host == "m.blog.naver.com" || re!(r"naver\.|pstatic|navercorp").search(&host)?.is_none()) {
            if let Some((_, kept)) = links.iter_mut().find(|(known, _)| *known == host) {
                if address.chars().count() > kept.chars().count() {
                    *kept = address;
                }
            } else {
                links.push((host, address));
            }
        }
    }
    let shown = Page { name: "네이버".to_owned(), title: words.to_owned(), date: String::new(), text: body };
    Ok((shown, links.into_iter().take(5).map(|(_, address)| address).collect()))
}

/// A page that was fetched here, as the open search would have told it.
pub fn read_page(address: &str, page: &str) -> Result<Page> {
    let title = re!(r"(?s)<title[^>]*>(.*?)</title>").search(page)?;
    let dated = re!(r#"published_time"[^>]*content="([\d-]{10})"#).search(page)?;
    let title = title.and_then(|found| found.group(1)).map(|title| text::strip(&text::html_unescape(title)).to_owned());
    let date = dated.and_then(|found| found.group(1)).map(str::to_owned);
    Ok(Page { name: site(address)?, title: title.unwrap_or_default(), date: date.unwrap_or_default(), text: plain(page)? })
}

/// What `http.client` can put on the line as it stands: an address with other letters than plain ones fails there, before anything is
/// asked.
pub fn sendable(address: &str) -> bool {
    let address = address.split_once('#').map_or(address, |(before, _)| before);
    let selector = address.split_once("//").map_or(address, |(_, rest)| rest.find(['/', '?']).and_then(|at| rest.get(at..)).unwrap_or(""));
    selector.trim_end_matches(|c: char| c.is_ascii_whitespace()).bytes().all(|byte| byte > 0x20 && byte < 0x7f)
}

/// What the open search answered.
pub enum Searched {
    Pages(Vec<Page>),
    /// It refused; `spent` when it speaks of a limit, and then it is not asked again for a while.
    Refused {
        spent: bool,
    },
}

fn item<'a>(value: &'a Value, key: &str) -> Result<&'a Value> {
    value.as_object().ok_or(Error::Type)?.get(key).ok_or(Error::Key)
}

fn first(value: &Value) -> Result<&Value> {
    match value {
        Value::Array(items) => items.first().ok_or(Error::Index),
        Value::Object(_) => Err(Error::Key),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Err(Error::Type),
    }
}

/// `str(value or "")` where the Python keeps whatever stands there: a page's words are words.
fn words(page: &Value, key: &str) -> Result<String> {
    match page.get(key).filter(|value| value::truthy(value)) {
        None => Ok(String::new()),
        Some(Value::String(said)) => Ok(said.clone()),
        Some(_) => Err(Error::Type),
    }
}

/// `"\n".join(value or [])`
fn lines(value: Option<&Value>) -> Result<String> {
    Ok(match value.filter(|value| value::truthy(value)) {
        None => String::new(),
        Some(Value::Array(items)) => items.iter().map(|item| item.as_str().ok_or(Error::Type)).collect::<Result<Vec<_>>>()?.join("\n"),
        Some(Value::String(said)) => said.chars().map(String::from).collect::<Vec<_>>().join("\n"),
        Some(Value::Object(map)) => map.keys().map(String::as_str).collect::<Vec<_>>().join("\n"),
        Some(Value::Null | Value::Bool(_) | Value::Number(_)) => return Err(Error::Type),
    })
}

pub fn searched(found: &Value) -> Result<Searched> {
    let errored = match found {
        Value::Object(map) => map.contains_key("error"),
        Value::Array(items) => items.iter().any(|item| item.as_str() == Some("error")),
        Value::String(said) => said.contains("error"),
        Value::Null | Value::Bool(_) | Value::Number(_) => return Err(Error::Type),
    };
    let refused = errored || item(found, "result")?.as_object().ok_or(Error::Attribute)?.get("isError").is_some_and(value::truthy);
    if refused {
        return Ok(Searched::Refused { spent: text::lower(&value::str(found)).contains("limit") });
    }
    let said = item(first(item(item(found, "result")?, "content")?)?, "text")?.as_str().ok_or(Error::Type)?;
    let answer: Value = serde_json::from_str(said).map_err(|_why| Error::Value)?;
    let pages = match item(&answer, "results")? {
        Value::Array(pages) => pages.as_slice(),
        Value::Object(map) if map.is_empty() => &[],
        Value::String(said) if said.is_empty() => &[],
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) | Value::String(_) => return Err(Error::Type),
    };
    let pages = pages.iter().map(|page| {
        let address = item(page, "url")?.as_str().ok_or(Error::Type)?;
        Ok(Page {
            name: site(address)?,
            title: words(page, "title")?,
            date: words(page, "publish_date")?,
            text: lines(page.get("excerpts"))?,
        })
    });
    Ok(Searched::Pages(pages.collect::<Result<_>>()?))
}

/// The page of an answer of Wikipedia that really speaks of `title`; `by_title` when it was asked for under that name.
pub fn article<'a>(found: &'a Value, title: &str, by_title: bool) -> Result<Option<&'a Object>> {
    let found = found.as_object().ok_or(Error::Attribute)?;
    let Some(asked) = found.get("query").filter(|value| value::truthy(value)) else { return Ok(None) };
    let Some(pages) = asked.as_object().ok_or(Error::Attribute)?.get("pages").filter(|value| value::truthy(value)) else {
        return Ok(None);
    };
    let page = match pages {
        Value::Array(pages) => pages.first().and_then(Value::as_object).ok_or(Error::Attribute)?,
        Value::Object(_) | Value::String(_) => return Err(Error::Attribute),
        Value::Null | Value::Bool(_) | Value::Number(_) => return Err(Error::Type),
    };
    let Some(extract) = page.get("extract").filter(|value| value::truthy(value)) else { return Ok(None) };
    let ambiguous = match page.get("pageprops").filter(|value| value::truthy(value)) {
        None => false,
        Some(Value::Object(props)) => props.contains_key("disambiguation"),
        Some(Value::Array(props)) => props.iter().any(|item| item.as_str() == Some("disambiguation")),
        Some(Value::String(props)) => props.contains("disambiguation"),
        Some(Value::Null | Value::Bool(_) | Value::Number(_)) => return Err(Error::Type),
    };
    if ambiguous {
        return Ok(None);
    }
    if by_title {
        return Ok(Some(page));
    }
    let wanted = text::lower(title);
    let head = text::slice_chars(extract.as_str().ok_or(Error::Attribute)?, None, Some(800));
    if text::lower(&head).contains(&wanted) {
        return Ok(Some(page));
    }
    let called = page.get("title").ok_or(Error::Key)?.as_str().ok_or(Error::Attribute)?;
    Ok((diff::ratio(&wanted, &text::lower(called), true) > 0.6).then_some(page))
}

#[derive(Debug, Serialize)]
pub struct Encyclopedia {
    pub title: String,
    pub text: String,
    pub source: &'static str,
    pub edited: String,
}

/// What of an article is read for `about`.
pub fn encyclopedia(page: &Object, lang: &str, about: &str) -> Result<Encyclopedia> {
    let extract = page.get("extract").ok_or(Error::Key)?.as_str().ok_or(Error::Type)?;
    let ends = re!(r"\n== (?:같이 보기|각주|외부 링크|참고 문헌|See also|References|Notes) ==").search(extract)?;
    let body = ends.and_then(|found| found.byte_span(0)).and_then(|(start, _)| extract.get(..start)).unwrap_or(extract);
    let title = page.get("title").ok_or(Error::Key)?.as_str().ok_or(Error::Type)?.to_owned();
    let text = passages(body, about, 2200)?;
    let revision = first(page.get("revisions").ok_or(Error::Key)?)?;
    let edited = item(revision, "timestamp")?.as_str().ok_or(Error::Type)?;
    let source = if lang == "ko" { "위키백과" } else { "Wikipedia" };
    Ok(Encyclopedia { title, text, source, edited: text::slice_chars(edited, None, Some(10)) })
}

#[derive(Debug, Serialize)]
pub struct Headline {
    pub title: String,
    pub source: String,
    pub at: String,
}

/// The text of a feed as `ElementTree` reads its bytes: by the byte order mark or the encoding its first line names.
fn decoded(feed: &[u8]) -> Result<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let (pairs, odd) = rest.as_chunks::<2>();
        let said = String::from_utf16(&pairs.iter().map(|pair| unit(*pair)).collect::<Vec<_>>()).map_err(|_why| Error::Value)?;
        if odd.is_empty() { Ok(Cow::Owned(said)) } else { Err(Error::Value) }
    };
    match feed {
        [0xff, 0xfe, rest @ ..] => return utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => return utf16(rest, u16::from_be_bytes),
        _ => {}
    }
    let feed = feed.strip_prefix(b"\xef\xbb\xbf").unwrap_or(feed);
    let head: String = feed.iter().take(200).map(|byte| char::from(*byte)).collect();
    let named = re!(r#"\A<\?xml[^>]*?\sencoding\s*=\s*["']([A-Za-z0-9._-]+)["']"#).search(&head)?;
    match named.and_then(|found| found.group(1)).map(str::to_ascii_lowercase).as_deref() {
        None | Some("utf-8") => std::str::from_utf8(feed).map(Cow::Borrowed).map_err(|_why| Error::Value),
        Some("iso-8859-1" | "latin-1" | "latin1") => Ok(Cow::Owned(feed.iter().map(|byte| char::from(*byte)).collect())),
        Some("us-ascii" | "ascii") if feed.is_ascii() => std::str::from_utf8(feed).map(Cow::Borrowed).map_err(|_why| Error::Value),
        // The other single bytes that Python knows are refused here: no news feed uses them.
        Some(_) => Err(Error::Value),
    }
}

/// `element.text`: what stands before the first element inside it; comments are not there for `ElementTree`.
fn element_text(element: roxmltree::Node<'_, '_>) -> String {
    element.children().take_while(|child| !child.is_element()).filter_map(|child| child.text().filter(|_| child.is_text())).collect()
}

/// `item.findtext(name)`
fn found_text(item: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    item.children()
        .find(|child| child.is_element() && child.tag_name().namespace().is_none() && child.tag_name().name() == name)
        .map(element_text)
}

/// The first headlines of a news feed.
pub fn headlines(feed: &[u8]) -> Result<Vec<Headline>> {
    let written = decoded(feed)?;
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..roxmltree::ParsingOptions::default() };
    let feed = roxmltree::Document::parse_with_options(&written, options).map_err(|_why| Error::Syntax)?;
    let items = feed
        .root_element()
        .descendants()
        .skip(1)
        .filter(|node| node.is_element() && node.tag_name().namespace().is_none() && node.tag_name().name() == "item");
    items
        .take(9)
        .map(|item| {
            let source = found_text(item, "source").unwrap_or_default();
            let title = found_text(item, "title").unwrap_or_default();
            let title = title.strip_suffix(&format!(" - {source}")).map(str::to_owned).unwrap_or(title);
            let at = seoul_time(&found_text(item, "pubDate").ok_or(Error::Value)?)?;
            Ok(Headline { title, source, at })
        })
        .collect()
}

/// A date of a mail or a feed, as `email.utils.parsedate_to_datetime` reads it, told as a month, day and time in Seoul.
fn seoul_time(said: &str) -> Result<String> {
    let (at, offset) = mail_date(said).ok_or(Error::Value)?;
    let at = DateTime::naive(at)?;
    let seconds = match offset {
        None => at.timestamp()?,
        Some(offset) => {
            // Python's `timezone` holds less than a day either way.
            if !(-86_399..=86_399).contains(&offset) {
                return Err(Error::Value);
            }
            at.timestamp_in(&jiff::tz::TimeZone::UTC)? - f64::from(offset)
        }
    };
    Ok(DateTime::from_timestamp_in(seconds, &zone("Asia/Seoul")?)?.strftime("%m-%d %H:%M")?)
}

/// `email._parseaddr._parsedate_tz`: the time on the clock, and how far it is from UTC in seconds when it says so.
fn mail_date(said: &str) -> Option<(jiff::civil::DateTime, Option<i32>)> {
    const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    const MONTHS: [&str; 24] = [
        "jan",
        "feb",
        "mar",
        "apr",
        "may",
        "jun",
        "jul",
        "aug",
        "sep",
        "oct",
        "nov",
        "dec",
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    const ZONES: [(&str, i32); 12] = [
        ("UT", 0),
        ("UTC", 0),
        ("GMT", 0),
        ("Z", 0),
        ("AST", -400),
        ("ADT", -300),
        ("EST", -500),
        ("EDT", -400),
        ("CST", -600),
        ("CDT", -500),
        ("MST", -700),
        ("MDT", -600),
    ];
    let mut data = text::split(said);
    let head = *data.first()?;
    if head.ends_with(',') || DAYS.contains(&text::lower(head).as_str()) {
        data.remove(0);
    } else if let (Some((_, after)), Some(first)) = (head.rsplit_once(','), data.first_mut()) {
        *first = after;
    }
    if let [date, time, place] = data.as_slice() {
        let parts: Vec<_> = date.split('-').collect();
        if let [day, month, year] = parts.as_slice() {
            data = vec![day, month, year, time, place];
        }
    }
    if let [_, _, _, time] = data.as_slice() {
        let at = time.find('+').or_else(|| time.find('-'));
        let (time, place) = at.filter(|at| *at > 0).and_then(|at| time.split_at_checked(at)).unwrap_or((time, ""));
        if let Some(last) = data.last_mut() {
            *last = time;
        }
        data.push(place);
    }
    let [day, month, year, time, place, ..] = data.as_slice() else { return None };
    let (mut day, mut year, mut time, mut place) = ((*day).to_owned(), *year, *time, *place);
    if day.is_empty() || month.is_empty() || year.is_empty() {
        return None;
    }
    let mut month = text::lower(month);
    if !MONTHS.contains(&month.as_str()) {
        (day, month) = (month, text::lower(&day));
        if !MONTHS.contains(&month.as_str()) {
            return None;
        }
    }
    let month = MONTHS.iter().position(|name| *name == month)? % 12;
    let day = day.strip_suffix(',').unwrap_or(&day);
    if year.find(':').is_some_and(|at| at > 0) {
        (year, time) = (time, year);
    }
    if let Some(shorter) = year.strip_suffix(',') {
        year = shorter;
    }
    if !text::is_digit(year.chars().next()?) {
        (year, place) = (place, year);
    }
    let time = time.strip_suffix(',').unwrap_or(time);
    let mut clock: Vec<_> = time.split(':').collect();
    if let [only] = clock.as_slice() {
        if !only.contains('.') {
            return None;
        }
        clock = only.split('.').collect();
    }
    let (hour, minute, second) = match clock.as_slice() {
        [hour, minute] => (*hour, *minute, "0"),
        [hour, minute, second] => (*hour, *minute, *second),
        _ => return None,
    };
    let whole = |said: &str| num::int_of(said).ok();
    let mut year = whole(year)?;
    if year < 100 {
        year = year.checked_add(if year > 68 { 1900 } else { 2000 })?;
    }
    let small = |said: &str| whole(said).and_then(|n| i8::try_from(n).ok());
    let at = jiff::civil::DateTime::new(
        i16::try_from(year).ok()?,
        i8::try_from(month).ok()?.checked_add(1)?,
        small(day)?,
        small(hour)?,
        small(minute)?,
        small(second)?,
        0,
    )
    .ok()?;
    let place = text::upper(place);
    let named =
        ZONES.iter().chain([("PST", -800), ("PDT", -700)].iter()).find(|(name, _)| *name == place).map(|(_, offset)| i128::from(*offset));
    let offset = named.or_else(|| whole(&place).filter(|offset| *offset != 0 || !place.starts_with('-')));
    let offset = match offset {
        None => None,
        Some(written) => {
            let (sign, written) = (written.signum(), written.checked_abs()?);
            let minutes = written.checked_div(100)?.checked_mul(60)?.checked_add(written.checked_rem(100)?)?;
            Some(i32::try_from(minutes.checked_mul(60)?.checked_mul(sign)?).ok()?)
        }
    };
    Some((at, offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feed_is_read_as_element_tree_reads_it() -> Result<()> {
        let feed = "<rss><channel><item><title>One - Paper</title><source>Paper</source><pubDate>Mon, 22 Dec 2025 07:00:00 GMT</pubDate></item>\
                    <item><title><!-- - -->Tw<!-- - -->o<b>not</b> this</title><pubDate>22-Dec-25 23:30 -0130</pubDate></item></channel></rss>";
        let told: Vec<_> = headlines(feed.as_bytes())?.into_iter().map(|h| format!("{}|{}|{}", h.title, h.source, h.at)).collect();
        assert_eq!(told, ["One|Paper|12-22 16:00", "Two||12-23 10:00"]);
        assert!(headlines(b"<rss><item></rss>").is_err());
        assert!(headlines(b"<rss><item><title>no date</title></item></rss>").is_err());
        Ok(())
    }

    #[test]
    fn a_link_of_the_house_engine_is_not_followed() -> Result<()> {
        let page = concat!(
            r#"<a href="https://search.naver.com/a">x</a><a href="https://m.blog.naver.com/p/1">b</a>"#,
            r#"<a href="https://news.example/a">n</a><a href="https://news.example/a/longer&amp;x">n</a><a href="https://bare.example/">r</a>"#
        );
        let (_, links) = naver(page, "q")?;
        assert_eq!(links, ["https://m.blog.naver.com/p/1", "https://news.example/a/longer&x"]);
        Ok(())
    }

    #[test]
    fn an_address_with_other_letters_is_not_sendable() {
        assert!(sendable("https://한글.example/a%20b?q=1#위"));
        assert!(!sendable("https://site.example/한글"));
        assert!(!sendable("https://site.example/a b"));
    }
}
