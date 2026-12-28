//! `urllib.parse` of Python 3.14, as far as the rules need it.

use super::raised::{Raised, Result, re};
use super::text;
use std::net::Ipv6Addr;

/// What `urlsplit` makes of an address. An absent part is `None`, an empty one is there.
pub struct Split {
    pub scheme: Option<String>,
    pub netloc: Option<String>,
    pub path: String,
    pub query: Option<String>,
    pub fragment: Option<String>,
}

const BAD: Raised = Raised::Python("ValueError");

fn check_bracketed(netloc: &str) -> Result<()> {
    let host_and_port = netloc.rsplit_once('@').map_or(netloc, |(_, rest)| rest);
    let host = if let Some((before, bracketed)) = host_and_port.split_once('[') {
        let (host, port) = bracketed.split_once(']').unwrap_or((bracketed, ""));
        if !before.is_empty() || !port.is_empty() && !port.starts_with(':') {
            return Err(BAD);
        }
        host
    } else {
        host_and_port.split_once(':').map_or(host_and_port, |(host, _)| host)
    };
    if host.starts_with('v') {
        return if re!(r"\Av[a-fA-F0-9]+\..+\z").search(host)?.is_some() { Ok(()) } else { Err(BAD) };
    }
    let address = match host.split_once('%') {
        Some((_, zone)) if zone.is_empty() || zone.contains('%') => return Err(BAD),
        Some((address, _)) => address,
        None => host,
    };
    address.parse::<Ipv6Addr>().map(drop).map_err(|_not_v6| BAD)
}

/// A netloc that would read otherwise once written the common way is refused.
fn check_netloc(netloc: &str) -> Result<()> {
    if netloc.is_ascii() {
        return Ok(());
    }
    let bare: String = netloc.chars().filter(|c| !matches!(c, '@' | ':' | '#' | '?')).collect();
    let common = text::normalize("NFKC", &bare).map_err(|_unknown| BAD)?;
    if bare != common && common.contains(['/', '?', '#', '@', ':']) { Err(BAD) } else { Ok(()) }
}

pub fn urlsplit(url: &str) -> Result<Split> {
    let url: String = url.trim_start_matches(|c| c <= ' ').chars().filter(|c| !matches!(c, '\t' | '\r' | '\n')).collect();
    let mut rest = url.as_str();
    let mut scheme = None;
    if let Some((before, after)) = rest.split_once(':')
        && before.starts_with(|c: char| c.is_ascii_alphabetic())
        && before.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        scheme = Some(before.to_ascii_lowercase());
        rest = after;
    }
    let mut netloc = None;
    if let Some(after) = rest.strip_prefix("//") {
        let (name, after) = after.split_at_checked(after.find(['/', '?', '#']).unwrap_or(after.len())).ok_or(BAD)?;
        rest = after;
        if name.contains('[') != name.contains(']') {
            return Err(BAD);
        }
        if name.contains('[') {
            check_bracketed(name)?;
        }
        netloc = Some(name.to_owned());
    }
    let (rest, fragment) = rest.split_once('#').map_or((rest, None), |(rest, fragment)| (rest, Some(fragment.to_owned())));
    let (path, query) = rest.split_once('?').map_or((rest, None), |(path, query)| (path, Some(query.to_owned())));
    check_netloc(netloc.as_deref().unwrap_or_default())?;
    Ok(Split { scheme, netloc, path: path.to_owned(), query, fragment })
}

/// `urldefrag(url).url`: what has no `#` stays as it is; the rest is put together again without what follows it.
pub fn urldefrag(url: &str) -> Result<String> {
    if !url.contains('#') {
        return Ok(url.to_owned());
    }
    let parts = urlsplit(url)?;
    let mut out = parts.path;
    if let Some(netloc) = parts.netloc {
        if !out.is_empty() && !out.starts_with('/') {
            out.insert(0, '/');
        }
        out = format!("//{netloc}{out}");
    } else if out.starts_with("//") {
        out.insert_str(0, "//");
    }
    if let Some(scheme) = parts.scheme {
        out = format!("{scheme}:{out}");
    }
    if let Some(query) = parts.query {
        out = format!("{out}?{query}");
    }
    Ok(out)
}

/// `unquote_plus`: what a form has written.
pub fn unquote_plus(written: &str) -> String {
    let mut out = Vec::with_capacity(written.len());
    let mut bytes = written.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'+' => out.push(b' '),
            b'%' => {
                let mut ahead = bytes.clone();
                let digit = |b: Option<u8>| b.and_then(|b| char::from(b).to_digit(16)).and_then(|d| u8::try_from(d).ok());
                if let (Some(high), Some(low)) = (digit(ahead.next()), digit(ahead.next())) {
                    out.push(high.wrapping_shl(4) | low);
                    bytes = ahead;
                } else {
                    out.push(byte);
                }
            }
            byte => out.push(byte),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
