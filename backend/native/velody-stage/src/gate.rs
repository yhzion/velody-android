use crate::{Settings, blocking, http::Call};
use hmac::{Hmac, KeyInit, Mac};
use hyper::header::{COOKIE, HOST, ORIGIN};
use regex::Regex;
use sha2::Sha256;
use std::borrow::Cow;
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv6Addr};
use std::path::Path;
use std::sync::Arc;
use std::sync::LazyLock;
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

const NAMED: &[u8] = b"the phone he has named";
static SECRET_IO: Semaphore = Semaphore::const_new(16);

// The same cookie tokens SimpleCookie scans; attributes aren't credentials.
static COOKIE_PAIR: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"\A[ \t]*(?P<key>[A-Za-z0-9!#%&'~_`><@,:/$*+.\^|()?}{=\-]+?)"#,
        r#"(?:[ \t]*=[ \t]*(?P<value>"(?:[^"\\]|\\.)*"|(?:[A-Za-z0-9_]{3,6}day|[A-Za-z0-9_]{3}),[ \t]"#,
        r#"[A-Za-z0-9_ \t-]{9,11}[ \t][0-9:]{8}[ \t]GMT|[A-Za-z0-9!#%&'~_`><@,:/$*+.\^|()?}{=\[\]\-]*))?[ \t]*(?:[ \t]+|;|\z)"#,
    ))
    .ok()
});

pub(crate) struct Url<'a> {
    pub path: &'a [u8],
    pub query: &'a [u8],
    netloc: Option<&'a [u8]>,
}

impl<'a> Url<'a> {
    pub(crate) fn split(raw: &'a [u8]) -> Self {
        let raw = raw.trim_ascii_start();
        let raw = raw.split(|b| *b == b'#').next().unwrap_or_default();
        let (before, query) = split(raw, b'?').unwrap_or((raw, b""));
        let before = split(before, b':')
            .filter(|(scheme, _)| {
                scheme.first().is_some_and(u8::is_ascii_alphabetic)
                    && scheme.iter().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(b))
            })
            .map_or(before, |(_, rest)| rest);
        if let Some(rest) = before.strip_prefix(b"//") {
            let at = rest.iter().position(|b| *b == b'/').unwrap_or(rest.len());
            let (netloc, path) = rest.split_at(at);
            Self { netloc: Some(netloc), path, query }
        } else {
            Self { netloc: None, path: before, query }
        }
    }
}

fn split(bytes: &[u8], sep: u8) -> Option<(&[u8], &[u8])> {
    let at = bytes.iter().position(|b| *b == sep)?;
    Some((bytes.get(..at)?, bytes.get(at.saturating_add(1)..)?))
}

pub(crate) fn query(raw: &[u8]) -> impl Iterator<Item = (Cow<'_, str>, Cow<'_, str>)> {
    form_urlencoded::parse(raw).filter(|(_, value)| !value.is_empty())
}

pub(crate) fn first<'a>(raw: &'a [u8], name: &str) -> Option<Cow<'a, str>> {
    query(raw).find(|(key, _)| key == name).map(|(_, value)| value)
}

fn hostname(netloc: &str) -> Result<Cow<'_, str>, ()> {
    // urllib's hostname is lowercased, independent of userinfo and of port validity.
    let bare = netloc.rsplit_once('@').map_or(netloc, |(_, host)| host);
    let host = if let Some((prefix, rest)) = bare.split_once('[') {
        let (ip, port) = rest.split_once(']').ok_or(())?;
        if !prefix.is_empty() || (!port.is_empty() && !port.starts_with(':')) {
            return Err(());
        }
        let v6 = match ip.split_once('%') {
            Some((ip, scope)) if !scope.is_empty() && !scope.contains('%') => ip,
            Some(_) => return Err(()),
            None => ip,
        };
        if v6.parse::<Ipv6Addr>().is_err()
            && !ip.strip_prefix('v').is_some_and(|rest| {
                rest.split_once('.')
                    .is_some_and(|(digits, tail)| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit()) && !tail.is_empty())
            })
        {
            return Err(());
        }
        ip
    } else if bare.contains(']') {
        return Err(());
    } else {
        bare.split(':').next().unwrap_or_default()
    };
    if host.bytes().any(|b| b.is_ascii_uppercase()) { Ok(Cow::Owned(host.to_ascii_lowercase())) } else { Ok(Cow::Borrowed(host)) }
}

pub(crate) async fn welcome(settings: &Arc<Settings>, call: &Arc<Call>, path: &[u8]) -> Result<bool, ()> {
    let host = call.one(HOST).map_err(|_refused| ())?.unwrap_or_default();
    let origin = call.one(ORIGIN).map_err(|_refused| ())?;
    let host_url = format!("//{host}");
    let authority = Url::split(host_url.as_bytes()).netloc.unwrap_or_default();
    let name = hostname(std::str::from_utf8(authority).map_err(|_refused| ())?)?;
    let here = call.peer == IpAddr::from([127, 0, 0, 1]) && matches!(name.as_ref(), "127.0.0.1" | "::1" | "localhost");
    if matches!(path, b"/control" | b"/casting") {
        return Ok(here && origin.is_none());
    }
    if let Some(origin) = origin
        && Url::split(origin.as_bytes()).netloc.unwrap_or_default() != host.as_bytes()
    {
        return Ok(false);
    }
    if here {
        return Ok(true);
    }
    let by_address = name.parse::<IpAddr>().is_ok()
        || name.split_once('%').is_some_and(|(ip, scope)| ip.parse::<Ipv6Addr>().is_ok() && !scope.is_empty() && !scope.contains('%'));
    let named = settings.trusted.trusted(call.peer) && by_address;
    if named && matches!(path, b"/" | b"/ws" | b"/cast" | b"/eyes") {
        return Ok(true);
    }
    let settings = Arc::clone(settings);
    let call = Arc::clone(call);
    on_secrets(move || Ok((named && has_pass(&settings.token, &call)?) || token_of(&settings.token, &call)?.is_some()))
        .await
        .map_err(|_refused| ())
}

pub(crate) async fn on_secrets<T: Send + 'static>(work: impl FnOnce() -> io::Result<T> + Send + 'static) -> io::Result<T> {
    blocking(&SECRET_IO, work).map_err(io::Error::other)?.await.map_err(io::Error::other)?
}

pub(crate) fn token_of(file: &Path, call: &Call) -> io::Result<Option<String>> {
    let cookie = cookie(call, "velody")?;
    let url = Url::split(&call.target);
    let given = first(url.query, "token").or(cookie).unwrap_or_default();
    match fs::read_to_string(file) {
        Ok(secret) => {
            let secret = secret.trim();
            Ok((bool::from(secret.as_bytes().ct_eq(given.as_bytes())) && !secret.is_empty()).then(|| secret.to_owned()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn named_pass(file: &Path) -> io::Result<String> {
    match fs::read(file) {
        Ok(key) => mac(trim_key(&key), NAMED).ok_or_else(|| io::Error::other("invalid key")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

pub(crate) fn trim_key(key: &[u8]) -> &[u8] {
    const SPACE: &[u8] = b" \t\n\r\x0b\x0c";
    let start = key.iter().position(|b| !SPACE.contains(b)).unwrap_or(key.len());
    let end = key.iter().rposition(|b| !SPACE.contains(b)).map_or(start, |i| i.saturating_add(1));
    key.get(start..end).unwrap_or_default()
}

fn has_pass(file: &Path, call: &Call) -> io::Result<bool> {
    let Some(shown) = cookie(call, "velody-named")? else {
        return Ok(false);
    };
    let right = named_pass(file)?;
    Ok(!right.is_empty() && bool::from(shown.as_bytes().ct_eq(right.as_bytes())))
}

pub(crate) fn mac(key: &[u8], message: &[u8]) -> Option<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).ok()?;
    mac.update(message);
    use std::fmt::Write;
    let mut encoded = String::with_capacity(64);
    for byte in mac.finalize().into_bytes().iter() {
        write!(encoded, "{byte:02x}").ok()?;
    }
    Some(encoded)
}

fn cookie<'a>(call: &'a Call, wanted: &str) -> io::Result<Option<Cow<'a, str>>> {
    let mut rest = call.one(COOKIE).map_err(|_twice| io::Error::other("duplicate cookie header"))?.unwrap_or_default();
    let pattern = COOKIE_PAIR.as_ref().ok_or_else(|| io::Error::other("invalid cookie pattern"))?;
    let mut found = None;
    let mut has_cookie = false;
    while let Some(pair) = pattern.captures(rest) {
        let Some(whole) = pair.get(0) else {
            break;
        };
        let Some(key) = pair.name("key").map(|m| m.as_str()) else {
            break;
        };
        let value = pair.name("value").map(|m| m.as_str());
        rest = rest.get(whole.end()..).unwrap_or_default();
        if key.starts_with('$') {
            continue;
        }
        match key.to_ascii_lowercase().as_str() {
            "expires" | "path" | "comment" | "domain" | "max-age" | "version" | "samesite" | "secure" | "httponly" | "partitioned" => {
                if !has_cookie
                    || (value.is_none() && !["secure", "httponly", "partitioned"].iter().any(|flag| key.eq_ignore_ascii_case(flag)))
                {
                    return Ok(None);
                }
            }
            _ => {
                let Some(value) = value else {
                    return Ok(None);
                };
                has_cookie = true;
                if key == wanted {
                    found = Some(
                        value.strip_prefix('"').and_then(|value| value.strip_suffix('"')).map_or(Cow::Borrowed(value), unquote_cookie),
                    );
                }
            }
        }
    }
    Ok(found)
}

fn unquote_cookie(value: &str) -> Cow<'_, str> {
    if !value.contains('\\') {
        return Cow::Borrowed(value);
    }
    let mut chars = value.chars();
    let mut plain = String::with_capacity(value.len());
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            plain.push(ch);
            continue;
        }
        let Some(first) = chars.next() else {
            break;
        };
        if matches!(first, '0'..='3') {
            let mut next = chars.clone();
            if let (Some(b), Some(c)) = (next.next().and_then(|ch| ch.to_digit(8)), next.next().and_then(|ch| ch.to_digit(8))) {
                let byte = first.to_digit(8).unwrap_or_default().saturating_mul(64).saturating_add(b.saturating_mul(8)).saturating_add(c);
                if let Some(ch) = char::from_u32(byte) {
                    plain.push(ch);
                }
                chars = next;
                continue;
            }
        }
        plain.push(first);
    }
    Cow::Owned(plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::{HeaderMap, HeaderValue};

    #[test]
    fn cookie_requires_a_morsel_and_decodes_quoted_values() -> io::Result<()> {
        let mut call = Call { target: Arc::from(b"/".as_slice()), peer: IpAddr::from([127, 0, 0, 1]), headers: HeaderMap::new() };
        let cases = [
            (r#"velody=first; velody="abc\073def"; HttpOnly"#, Some("abc;def")),
            ("Secure; velody=first", None),
            ("$Version=1; velody=first; $Path=/", Some("first")),
        ];
        for (raw, expected) in cases {
            call.headers.insert(COOKIE, HeaderValue::from_static(raw));
            assert_eq!(cookie(&call, "velody")?.as_deref(), expected);
        }
        Ok(())
    }

    #[test]
    fn host_is_not_an_address_if_the_ipv6_brackets_are_malformed() {
        assert!(hostname("spoof[::1]").is_err());
        assert!(hostname("[::1]spoof:8122").is_err());
        assert_eq!(hostname("[::1]:8122").ok().as_deref(), Some("::1"));
    }
}
