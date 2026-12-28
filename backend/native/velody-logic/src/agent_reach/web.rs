//! What the two tools of a job that reach the web make of what comes back, from `backend/agent_reach.py`. The requests themselves
//! stand in `velody_out::web`.

use crate::lookup;
use crate::py::{
    raised::{Raised, Result, re},
    text, url, value,
};
use serde_json::{Value, json};

use super::{plain_page, urls};

/// Which link of a page is opened says something, too: so few links.
const LINKS: usize = 120;

/// What is put on the line for a path and a query: `quote(urlunsplit(("", "", path or "/", query, "")), safe=...)`.
pub fn target(path: &str, query: Option<&str>) -> String {
    const SAFE: &[u8] = b"_.-~/%:@!$&'()*+,;=?";
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::new();
    let path = if path.is_empty() { "/" } else { path };
    let query = query.filter(|query| !query.is_empty());
    for byte in path.bytes().chain(query.into_iter().flat_map(|query| std::iter::once(b'?').chain(query.bytes()))) {
        if byte.is_ascii_alphanumeric() || SAFE.contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            for half in [byte >> 4, byte & 15] {
                out.extend(HEX.get(usize::from(half)).map(|digit| char::from(*digit)));
            }
        }
    }
    out
}

/// What the open search is asked.
pub fn search_body(words: &str, today: &str) -> String {
    let asked = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "web_search", "arguments": {
        "objective": format!("{words} (today is {today})"), "search_queries": [words]}}});
    crate::py::num::json_dumps(&asked, true, false, false)
}

/// What the open search told: the addresses it named, and the words for the model when all of them can be told.
#[derive(Default)]
pub struct Found {
    pub addresses: Vec<String>,
    pub told: Option<String>,
}

/// The `data:` line of an answer that came as server-sent events.
fn event_line(raw: &str) -> Result<Option<&str>> {
    Ok(re!(r"(?m)^data:\s*(\{.*)$").search(raw)?.and_then(|found| found.group(1)))
}

fn pages(raw: &str) -> Option<Vec<Value>> {
    let written = if text::lstrip(raw).starts_with('{') { raw } else { event_line(raw).ok()?? };
    let answer: Value = serde_json::from_str(written).ok()?;
    let said = answer.get("result")?.get("content")?.get(0)?.get("text")?.as_str()?;
    let results: Value = serde_json::from_str(said).ok()?;
    Some(results.get("results")?.as_array()?.iter().take(8).cloned().collect())
}

/// An answer of another shape is no answer: then Korea's search page is asked. An error only where the Python does not catch one.
pub fn searched(raw: &str) -> Result<Found> {
    let mut found = Found::default();
    let Some(pages) = pages(raw) else { return Ok(found) };
    for page in &pages {
        let Some(address) = page.as_object().and_then(|page| page.get("url")) else { return Ok(found) };
        // `_key` strips it: what is no text has nothing to strip
        found.addresses.push(address.as_str().ok_or(Raised::Python("AttributeError"))?.to_owned());
    }
    let mut told = Vec::new();
    for (page, address) in pages.iter().zip(&found.addresses) {
        let said = |key: &str| page.get(key).filter(|said| value::truthy(said)).map(value::str).unwrap_or_default();
        let excerpts = match page.get("excerpts").filter(|said| value::truthy(said)) {
            None => Some(String::new()),
            Some(Value::Array(lines)) => lines.iter().map(Value::as_str).collect::<Option<Vec<_>>>().map(|lines| lines.join("\n")),
            Some(Value::String(said)) => Some(said.chars().map(String::from).collect::<Vec<_>>().join("\n")),
            Some(Value::Object(map)) => Some(map.keys().map(String::as_str).collect::<Vec<_>>().join("\n")),
            Some(Value::Null | Value::Bool(_) | Value::Number(_)) => None,
        };
        let Some(excerpts) = excerpts else { return Ok(found) };
        let excerpts = text::slice_chars(&excerpts, None, Some(1500));
        told.push(format!("{}\n{address} {}\n{excerpts}", said("title"), said("publish_date")));
    }
    if !told.is_empty() {
        found.told = Some(told.join("\n\n"));
    }
    Ok(found)
}

/// Korea's search page for the words, when the open search has nothing.
pub fn naver_address(words: &str) -> String {
    format!("https://m.search.naver.com/search.naver?{}", lookup::query(&[("query", words)]))
}

/// What that page says, and the addresses it names.
pub fn naver(page: &str) -> Result<(String, Vec<String>)> {
    let mut links: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for found in re!(r#"href="(https?://[^"]+)""#).finditer(page)? {
        let address = text::html_unescape(found.group(1).unwrap_or_default());
        let own = re!(r"//[^/]*(?:naver\.|pstatic|navercorp)").search(&address)?.is_some() && !address.contains("blog.naver");
        if seen.insert(address.clone()) && !own && links.len() < 25 {
            links.push(address);
        }
    }
    let shown = text::slice_chars(&plain_page(page)?, None, Some(9000));
    Ok((format!("{shown}\n\n주소:\n{}", links.join("\n")), links))
}

/// The name a fetched file gets, from its address.
pub fn file_name(address: &str) -> Result<String> {
    let path = url::urlsplit(address)?.path;
    let last = path.rsplit('/').next().unwrap_or_default();
    let written = url::unquote_plus(&last.replace('+', "%2B"));
    let clean = re!(r"[^\w.\-가-힣]").sub("_", &written)?;
    let clean = text::slice_chars(&clean, Some(-80), None);
    let clean = clean.trim_start_matches('.');
    Ok(if clean.is_empty() { "file".to_owned() } else { clean.to_owned() })
}

/// The encoding a page names for itself near its head.
pub fn charset(content: &[u8]) -> Result<Option<String>> {
    let head: String = content.iter().take(3000).map(|byte| char::from(*byte)).collect();
    Ok(re!(r#"(?i)charset=["']?([A-Za-z0-9_-]+)"#).search(&head)?.and_then(|found| found.group(1)).map(str::to_owned))
}

/// `urllib.parse.urljoin`: an address as a page writes it, from where the page is.
pub fn urljoin(base: &str, written: &str) -> Result<String> {
    const RELATIVE: [&str; 20] = [
        "", "ftp", "http", "gopher", "nntp", "imap", "wais", "file", "https", "shttp", "mms", "prospero", "rtsp", "rtsps", "rtspu", "sftp",
        "svn", "svn+ssh", "ws", "wss",
    ];
    if base.is_empty() {
        return Ok(written.to_owned());
    }
    if written.is_empty() {
        return Ok(base.to_owned());
    }
    let from = url::urlsplit(base)?;
    let to = url::urlsplit(written)?;
    let scheme = to.scheme.clone().or_else(|| from.scheme.clone());
    let named = scheme.as_deref().unwrap_or_default();
    if scheme != from.scheme || (!named.is_empty() && !RELATIVE.contains(&named)) {
        return Ok(written.to_owned());
    }
    // every scheme that is relative has a netloc
    if to.netloc.as_deref().is_some_and(|netloc| !netloc.is_empty()) {
        return Ok(put_together(scheme.as_deref(), to.netloc.as_deref(), &to.path, to.query.as_deref(), to.fragment.as_deref()));
    }
    let netloc = from.netloc;
    if to.path.is_empty() {
        let (query, fragment) = match to.query {
            Some(query) => (Some(query), to.fragment),
            None => (from.query, to.fragment.or(from.fragment)),
        };
        return Ok(put_together(scheme.as_deref(), netloc.as_deref(), &from.path, query.as_deref(), fragment.as_deref()));
    }
    let mut base_parts: Vec<&str> = from.path.split('/').collect();
    if base_parts.last().is_some_and(|last| !last.is_empty()) {
        base_parts.pop();
    }
    let segments: Vec<&str> = if to.path.starts_with('/') {
        to.path.split('/').collect()
    } else {
        base_parts.extend(to.path.split('/'));
        let end = base_parts.len().saturating_sub(1);
        base_parts.into_iter().enumerate().filter(|(at, part)| *at == 0 || *at == end || !part.is_empty()).map(|(_, part)| part).collect()
    };
    let mut resolved: Vec<&str> = Vec::new();
    for segment in &segments {
        match *segment {
            ".." => {
                resolved.pop();
            }
            "." => {}
            segment => resolved.push(segment),
        }
    }
    if matches!(segments.last(), Some(&("." | ".."))) {
        resolved.push("");
    }
    let path = resolved.join("/");
    let path = if path.is_empty() { "/" } else { path.as_str() };
    Ok(put_together(scheme.as_deref(), netloc.as_deref(), path, to.query.as_deref(), to.fragment.as_deref()))
}

fn put_together(scheme: Option<&str>, netloc: Option<&str>, path: &str, query: Option<&str>, fragment: Option<&str>) -> String {
    let mut out = match netloc {
        Some(netloc) if !path.is_empty() && !path.starts_with('/') => format!("//{netloc}/{path}"),
        Some(netloc) => format!("//{netloc}{path}"),
        None if path.starts_with("//") => format!("//{path}"),
        None => path.to_owned(),
    };
    if let Some(scheme) = scheme.filter(|scheme| !scheme.is_empty()) {
        out = format!("{scheme}:{out}");
    }
    if let Some(query) = query {
        out = format!("{out}?{query}");
    }
    if let Some(fragment) = fragment {
        out = format!("{out}#{fragment}");
    }
    out
}

/// What a page that is open says to the model, and the addresses it names for him; none of them when the job has read something of
/// his (`shy`).
pub fn opened(kind: &str, page: &str, address: &str, shy: bool) -> Result<(String, Vec<String>)> {
    if !kind.contains("html") {
        let shown = text::slice_chars(page, None, Some(60_000));
        let named = if shy { Vec::new() } else { urls(&shown)?.into_iter().take(LINKS).map(str::to_owned).collect() };
        return Ok((shown, named));
    }
    let shown = text::slice_chars(&plain_page(page)?, None, Some(40_000));
    if shy {
        return Ok((shown, Vec::new()));
    }
    let mut links: Vec<(String, String)> = Vec::new();
    let mut at = std::collections::HashSet::new();
    for found in re!(r#"(?is)<a\b[^>]*\bhref=["']([^"'#][^"']*)["'][^>]*>(.*?)</a>"#).finditer(page)? {
        // an address that cannot be read is no link
        let Ok(link) = urljoin(address, &text::html_unescape(found.group(1).unwrap_or_default())) else { continue };
        if at.insert(link.clone()) {
            let label = plain_page(found.group(2).unwrap_or_default())?.replace('\n', " ");
            links.push((link, text::slice_chars(&label, None, Some(80))));
        }
    }
    links.retain(|(link, label)| link.starts_with("http") && !label.is_empty());
    links.truncate(LINKS);
    let listed: Vec<_> = links.iter().map(|(link, label)| format!("{label}: {link}")).collect();
    let told = format!("{shown}\n\n이 페이지의 링크:\n{}", listed.join("\n"));
    Ok((told, links.into_iter().map(|(link, _)| link).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_joined_as_python_joins_it() -> Result<()> {
        let base = "https://site.example/a/b/c?q=1";
        for (written, joined) in [
            ("d", "https://site.example/a/b/d"),
            ("../한 글", "https://site.example/a/한 글"),
            ("/x/./y/..", "https://site.example/x/"),
            ("//other.example", "https://other.example"),
            ("?z", "https://site.example/a/b/c?z"),
            ("mailto:a@b", "mailto:a@b"),
            ("https:e", "https://site.example/a/b/e"),
        ] {
            assert_eq!(urljoin(base, written)?, joined, "{written}");
        }
        Ok(())
    }

    #[test]
    fn what_goes_on_the_line_is_quoted_as_python_quotes_it() {
        assert_eq!(target("/a|b[c]%20'", Some("x=^&y={1}")), "/a%7Cb%5Bc%5D%20'?x=%5E&y=%7B1%7D");
        assert_eq!(target("", Some("")), "/");
    }
}
