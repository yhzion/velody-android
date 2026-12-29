//! The words of what Python raises when a file or a program cannot be had: they reach him inside a task's error.

use super::text;
use std::io;
use std::path::Path;

/// `str(OSError)` with a file name: `[Errno 2] No such file or directory: '/path'`.
#[must_use]
pub fn error(wrong: &io::Error, path: &Path) -> String {
    let Some(number) = wrong.raw_os_error() else { return wrong.to_string() };
    let said = io::Error::from_raw_os_error(number).to_string();
    let said = said.strip_suffix(&format!(" (os error {number})")).unwrap_or(&said);
    format!("[Errno {number}] {said}: {}", text::repr_str(&path.to_string_lossy()))
}

/// `str(UnicodeDecodeError)` of bytes that are not UTF-8.
#[must_use]
pub fn not_utf8(bytes: &[u8]) -> String {
    let Err(wrong) = std::str::from_utf8(bytes) else { return String::new() };
    let start = wrong.valid_up_to();
    let first = bytes.get(start).copied().unwrap_or_default();
    let end = start + wrong.error_len().unwrap_or(bytes.len() - start);
    let why = match (wrong.error_len(), first) {
        (None, _) => "unexpected end of data",
        (Some(_), 0xc2..=0xf4) => "invalid continuation byte",
        (Some(_), _) => "invalid start byte",
    };
    if end - start == 1 {
        format!("'utf-8' codec can't decode byte 0x{first:02x} in position {start}: {why}")
    } else {
        format!("'utf-8' codec can't decode bytes in position {start}-{}: {why}", end - 1)
    }
}

/// Text mode's universal newlines: `\r\n` and a lone `\r` read as `\n`.
#[must_use]
pub fn newlines(said: String) -> String {
    if said.contains('\r') { said.replace("\r\n", "\n").replace('\r', "\n") } else { said }
}
