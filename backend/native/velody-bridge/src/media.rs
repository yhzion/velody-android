//! A cached song: found by its id, sent from the one file opened by name, as `Range` asks, in chunks, with no limit of time.

use http_body_util::BodyExt;
use hyper::body::{Body, Bytes, Frame};
use hyper::header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, HeaderValue};
use hyper::http::{Response, StatusCode};
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use tokio::fs::File;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, ReadBuf};

use crate::http::{self, Answer, NOT_FOUND};

const CHUNK: usize = 64 * 1024;

/// `/media/<id>[.<ext>]`: the id rule, then the first file of the folder named `<id>.<anything>`, as `glob` lists it.
pub async fn send(rest: &str, range: Option<&[u8]>, music: &Path) -> Result<Response<Answer>, io::Error> {
    // A value that is no UTF-8 names no range today, so the whole file goes out as to any other.
    let range = range.map(|value| String::from_utf8_lossy(value).into_owned()).filter(|value| !value.is_empty());
    let Some(target) = id(rest).and_then(|id| find(music, id)) else {
        return http::head(StatusCode::NOT_FOUND, "application/json", http::full(NOT_FOUND));
    };
    // Today holds the bytes before it answers; a file gone since then closes the line, as its exception does.
    let Ok(mut file) = File::open(&target).await else { return Err(io::Error::other("the line closes")) };
    let Ok(size) = file.metadata().await.map(|kind| kind.len()) else { return Err(io::Error::other("the line closes")) };
    let (start, end) = span(size, range.as_deref().unwrap_or(""));
    let length = length(start, end);
    if length > 0 {
        file.seek(io::SeekFrom::Start(start)).await?;
    }
    let code = if range.is_some() { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK };
    let mut response = http::head(code, kind(&target), Song(file.take(length), None).boxed())?;
    let headers = response.headers_mut();
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if range.is_some() {
        headers.insert(CONTENT_RANGE, header(&format!("bytes {start}-{end}/{size}"))?);
    }
    headers.insert(CONTENT_LENGTH, header(&length.to_string())?);
    Ok(response)
}

/// The id is what follows `/media/`, with an extension split off at the first dot: 6 to 20 of `[A-Za-z0-9_-]`, never a podcast.
fn id(rest: &str) -> Option<&str> {
    let id = rest.split(['?', '.']).next().unwrap_or(rest);
    let fits = (6..=20).contains(&id.len())
        && !id.starts_with("velody-pod-")
        && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    fits.then_some(id)
}

/// The first entry of the folder whose name begins with `<id>.` and is a file; a folder that is not there has nothing.
fn find(music: &Path, id: &str) -> Option<PathBuf> {
    std::fs::read_dir(music).ok()?.flatten().map(|entry| entry.path()).find(|path| {
        path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(format!("{id}.").as_bytes())) && path.is_file()
    })
}

/// `mimetypes` for the names the cache gives: `audio/mpeg` for an mp3, `audio/mp4` for the rest.
fn kind(path: &Path) -> &'static str {
    let mp3 = path.file_name().is_some_and(|name| name.as_encoded_bytes().to_ascii_lowercase().ends_with(b".mp3"));
    if mp3 { "audio/mpeg" } else { "audio/mp4" }
}

/// Today's `bytes=(\d*)-(\d*)` from the start of the `Range` value, with Python's whole numbers: the first digits, then a `-`, then digits;
/// a `-` not at once, or both empty, names no range and the whole file goes out. The end is before the first byte of an empty file, as
/// `size - 1` says there. A number too large for u64 is one past every file (decided 3).
fn span(size: u64, value: &str) -> (u64, i128) {
    let end = (size as i128).saturating_sub(1);
    let (first, rest) = digits(value.strip_prefix("bytes=").unwrap_or(""));
    let (first, last) = match rest.strip_prefix('-') {
        Some(after) => (first, digits(after).0),
        None => ("", ""),
    };
    if first.is_empty() {
        return (if last.is_empty() { 0 } else { size.saturating_sub(number(last)) }, end);
    }
    let end = if last.is_empty() { end } else { (number(last) as i128).min(end) };
    (number(first), end)
}

/// What goes out: from `start` through `end`, nothing when `end` is before `start` (today prints a negative length there).
fn length(start: u64, end: i128) -> u64 {
    end.saturating_sub(start as i128).saturating_add(1).max(0) as u64
}

fn digits(text: &str) -> (&str, &str) {
    text.split_at(text.bytes().take_while(|byte| byte.is_ascii_digit()).count())
}

fn header(value: &str) -> io::Result<HeaderValue> {
    HeaderValue::from_str(value).map_err(io::Error::other)
}

fn number(text: &str) -> u64 {
    text.parse().unwrap_or(u64::MAX)
}

/// The song as a body: the file read in chunks of 64 KiB, never whole, into a buffer kept between polls; a caller who goes away drops it.
struct Song(tokio::io::Take<File>, Option<Vec<u8>>);

impl Body for Song {
    type Data = Bytes;
    type Error = io::Error;
    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        let Song(file, chunk) = self.get_mut();
        let mut filled = ReadBuf::new(chunk.get_or_insert_with(|| vec![0u8; CHUNK]));
        let read = ready!(Pin::new(file).poll_read(cx, &mut filled)).map(|()| filled.filled().len());
        Poll::Ready(match read {
            Ok(0) => None,
            Ok(n) => {
                let mut bytes = std::mem::take(chunk).unwrap_or_default();
                bytes.truncate(n);
                Some(Ok(Frame::data(Bytes::from(bytes))))
            }
            Err(error) => Some(Err(error)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_come_out_as_today_works_them_out() {
        for (value, size, want) in [
            ("", 64, (0, 63, 64)),
            ("bytes=2-6", 64, (2, 6, 5)),
            ("bytes=10-", 64, (10, 63, 54)),
            ("bytes=-4", 64, (60, 63, 4)),
            ("bytes=-999", 64, (0, 63, 64)),
            ("bytes=0-1,3-4", 64, (0, 1, 2)),
            ("bytes=", 64, (0, 63, 64)),
            ("bytes=-", 64, (0, 63, 64)),
            ("bytes=2 - 6", 64, (0, 63, 64)),
            ("bytes=2--6", 64, (2, 63, 62)),
            ("bytes=007-010", 64, (7, 10, 4)),
            ("bytes=64-", 64, (64, 63, 0)),
            ("bytes=30-20", 64, (30, 20, 0)),
            ("bytes=99999999999999999999-", 64, (u64::MAX, 63, 0)),
            ("bytes=5-9", 0, (5, -1, 0)),
        ] {
            let (start, end) = span(size, value);
            assert_eq!((start, end, length(start, end)), want, "{value:?} on {size}");
        }
    }

    #[test]
    fn the_id_rule() {
        for (rest, want) in [("AbCdEfGh1234.m4a", "AbCdEfGh1234"), ("AbCdEfGh1234.a.b.c", "AbCdEfGh1234"), ("zz-zz_zz-99", "zz-zz_zz-99")] {
            assert_eq!(id(rest), Some(want));
        }
        for rest in ["velody-pod-abc123", "short", "aaaaaaaaaaaaaaaaaaaaa", "Ab%43dEfGh1234", "AbCdEfGh12\u{ff}"] {
            assert_eq!(id(rest), None, "{rest}");
        }
    }
}
