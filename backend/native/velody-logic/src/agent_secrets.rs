//! What tells that a writing holds a password, a key or a token, from `backend/agent_secrets.py`. What is packed in a file is taken
//! out by `velody_store::secrets`; here is what is looked for in the bytes of one writing.

use crate::py::text::utf8_ignore;
use crate::py::{
    re::{Flags, Re, ReError},
    text,
};
use base64::Engine;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use std::borrow::Cow;
use std::io::{self, Read};
use std::sync::LazyLock;

const PIECE: usize = 1 << 20;
const TAIL: usize = 4096;

/// Words that stand before a password in Korean.
const WORDS: &str = "비밀번호|비번|암호|패스워드";

/// The word before a password, in Korean or English.
const PASSWORD: &str = "(?:비밀번호|비번|암호|패스워드|password|passwd|pwd?)";

// No pattern here may run away on a long line, on many blanks or on many signs of one kind: a file of a megabyte is looked through in one go.
/// A cell or a line that heads a column of them: the word, with a word before it or something in brackets after it ("로그인 비밀번호", "비밀번호(PW)").
/// In the parts of an Office document what belongs to it does not stand beside it.
static HEAD: LazyLock<Result<Re, ReError>> = LazyLock::new(|| {
    pattern(&format!(r"(?im)^[ \t]*(?:[^\s]{{1,30}}[ \t])?{PASSWORD}(?:[ \t]?\([^()\n]{{1,20}}\))?[ \t]*(?:[:=][ \t]*)?\r?\n"))
});
/// A column of them in what a PDF says, where spaces keep the columns apart.
static COLUMN: LazyLock<Result<Re, ReError>> = LazyLock::new(|| {
    pattern(&format!(
        r"(?im)^(?:[ \t]*{PASSWORD}[ \t]{{2,}}\S[^\n]*|[^\n]*?\S[ \t]{{2,}}{PASSWORD}(?:[ \t]{{2,}}\S[^\n]*|[ \t]*\r?))\n(?:[ \t]*\r?\n){{0,3}}[^\n]*?\S[ \t]{{2,}}\S"
    ))
});
/// So far below such a head, in signs.
const REACH: usize = 2000;

/// What says in an OLE file that it is locked: the stream of a locked .docx, .xlsx or .pptx; the record of a locked .xls, of a
/// locked .ppt, of a locked .hwp.
static LOCKED: LazyLock<Result<Re, ReError>> = LazyLock::new(|| {
    let second_bit: String = (0..=u8::MAX).filter(|byte| byte & 2 != 0).map(|byte| format!(r"\x{byte:02x}")).collect();
    let signs = concat!(
        r"(?s)E\x00n\x00c\x00r\x00y\x00p\x00t\x00e\x00d\x00P\x00a\x00c\x00k\x00a\x00g\x00e\x00",
        r"|\x09\x08(?:\x10\x00\x00\x06\x05\x00.{12}|\x08\x00\x00\x05\x05\x00.{4})(?:\x86\x00\x00\x00)?\x2f\x00",
        r"|\xf6\x0f.{4}\x14\x00\x00\x00\xdf\xc4\xd1\xf3",
        r"|HWP Document File\x00{15}.{4}["
    );
    pattern(&format!("{signs}{second_bit}]"))
});

/// A pattern of the Python's `bytes`: every byte is one character, so that the Korean words are their bytes, and only ASCII
/// letters have two cases.
fn pattern(written: &str) -> Result<Re, ReError> {
    let bytes: String = written.bytes().map(char::from).collect();
    Re::new(&bytes, Flags::ASCII)
}

// The engine keeps a state for every sign that a pattern with a look around it may go back to, and gives up on a long run: such a look
// around stands only in a pattern of its own in which nothing repeats without an end.
struct Sign {
    /// One of which stands in every such secret; looked for first, in lower case: that is fast.
    signs: &'static [&'static str],
    /// The patterns, any one of which is the secret.
    secret: Vec<Result<Re, ReError>>,
}

static TEXTS: LazyLock<[Sign; 8]> = LazyLock::new(|| {
    let column = format!(
        r#"(?im:(?:^|[,;|\t])[ "]*(?:(?-i:{WORDS})|password|passwd|pwd?)[ "]*(?:[,;|\t][^\n]*)?\r?\n[^\n]*[,;|\t][^\n]*[0-9A-Za-z])"#
    );
    // a token or secret without a password's word: eight signs or more with a digit among them, wherever it stands
    let bare = (0..7).map(|before| format!("[A-Za-z_./+-]{{{before}}}[0-9][A-Za-z0-9_./+-]{{{},}}", 7_usize.saturating_sub(before)));
    let bare = bare.chain(["[A-Za-z_./+-]{7,}[0-9]".to_owned()]).collect::<Vec<_>>().join("|");
    let written = [
        (&["private key"][..], vec![r"-----BEGIN [A-Z ]*PRIVATE KEY".to_owned()]),
        (
            &["sk-", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "akia", "xox", "ya29.", "aiza"][..],
            vec![r"\bsk-[A-Za-z0-9_-]{16,}|\bgh[pousr]_[A-Za-z0-9]{20,}|\bAKIA[0-9A-Z]{16}|\bxox[abprs]-[A-Za-z0-9-]{10,}|\bya29\.[\w-]{20,}|\bAIza[\w-]{30,}".to_owned()],
        ),
        (
            &["github_pat_", "glpat-", "hf_", "npm_", "_live_", "gocspx-", "xapp-"][..],
            vec![r"\bgithub_pat_\w{20,}|\bglpat-[\w-]{16,}|\bhf_[A-Za-z0-9]{24,}|\bnpm_[A-Za-z0-9]{30,}|\b[sr]k_live_[A-Za-z0-9]{16,}|\bGOCSPX-[\w-]{16,}|\bxapp-[A-Za-z0-9-]{10,}".to_owned()],
        ),
        (&[":aa"][..], vec![r"\b[0-9]{8,10}:AA[A-Za-z0-9_-]{33}".to_owned()]), // a bot of Telegram
        // Both alternatives start with a word byte. For a presence check we can consume the boundary instead of translating
        // `\b` to lookarounds that restart the unbounded search at every eligible prefix. The whole pattern stays linear.
        (&["eyj", "bearer"][..], vec![r"(?:\A|\W)(?:eyJ[A-Za-z0-9_-]{8,}\.eyJ|[Bb]earer\s+[A-Za-z0-9._~+/-]{16,})".to_owned()]),
        (&["://"][..], vec![r"\b[a-z][a-z0-9+.-]{1,20}://[!-.0-9;-?A-~]{0,60}:[!-.0-?A-~]{1,100}@[A-Za-z0-9]".to_owned()]), // a password in an address
        (
            &["password", "passwd", "api_key", "api-key", "apikey", "secret", "token"][..],
            vec![
                r#"(?i:password|passwd|api[_-]?key|secret[_-]?key|access[_-]?token|auth[_-]?token|client[_-]?secret)["']?\s*[:=]\s*["']?[^\s"']{6,}"#
                    .to_owned(),
                format!(r#"(?i:token|secret)["']?\s*[:=]\s*["']?(?:{bare})"#),
            ],
        ),
        (
            &["비밀번호", "비번", "암호", "패스워드", "password", "passwd", "pw"][..],
            vec![
                format!(r"(?:{WORDS})\s*[:=]\s*[!-~]{{4,}}"),
                // With a weaker sign, or none, what follows has to look like a password: a letter and a digit.
                format!(
                    r#"(?:{WORDS}|(?<![A-Za-z])(?i:password|passwd|pwd?)(?![A-Za-z]))(?:은|는|이|가)?["']?[\s,;|:=]{{1,8}}["']?(?=[^\s,"'{{}}|()]{{0,127}}[0-9])(?=[^\s,"'{{}}|()]{{0,127}}[A-Za-z])[^\s,"'{{}}|()]{{6}}"#
                ),
                column, // A column of them.
            ],
        ),
    ];
    written.map(|(signs, written)| Sign { signs, secret: written.iter().map(|written| pattern(written)).collect() })
});

fn latin_1(look: &[u8]) -> String {
    look.iter().copied().map(char::from).collect()
}

fn compiled(secret: &Result<Re, ReError>) -> io::Result<&Re> {
    secret.as_ref().map_err(|why| io::Error::other(why.to_string()))
}

fn matches(secret: &Result<Re, ReError>, latin: &str) -> io::Result<bool> {
    Ok(compiled(secret)?.search(latin).map_err(|why| io::Error::other(why.to_string()))?.is_some())
}

/// Where the next thing that looks like a password by itself begins in `latin`, at or behind `from` (Python's `LIKE_RE`): six to 64 signs
/// of ASCII between blanks, a letter and a digit among them. A screen design, a table of fields or an empty form names the word and holds
/// none, so below such a head one like this must stand within reach. A column of nothing but such as `1234` or `qwerty` is missed.
fn like_from(latin: &str, from: usize) -> Option<usize> {
    let blank = |sign: char| matches!(sign, ' ' | '\t'..='\r');
    let within = latin.get(..from)?.chars().next_back().is_some_and(|before| !blank(before));
    let mut at = from;
    for (n, word) in latin.get(from..)?.split(blank).enumerate() {
        if !(n == 0 && within)
            && (6..=64).contains(&word.len())
            && word.bytes().all(|byte| byte.is_ascii_graphic())
            && word.bytes().any(|byte| byte.is_ascii_digit())
            && word.bytes().any(|byte| byte.is_ascii_alphabetic())
        {
            return Some(at);
        }
        at = at.saturating_add(word.len()).saturating_add(1); // every blank is one byte
    }
    None
}

/// Whether what stands between a heading of an office document and a likely password lets the two belong together: nothing but
/// blanks, or a cell of the same table first. `\x0c` marks the end of a table and `\x0b` the end of a cell (`read_out`).
fn belongs(between: &str) -> bool {
    !between.contains('\x0c')
        && (between.chars().all(|sign| matches!(sign, ' ' | '\t'..='\r'))
            || between.trim_start_matches([' ', '\t', '\r', '\n']).starts_with('\x0b'))
}

/// Whether something that looks like a password stands within reach below one of the heads that `head` finds in `latin`. In an
/// office document it stands below the end of the match and has to belong to it; in the columns of a PDF below its start.
fn heads_a_column(head: &Result<Re, ReError>, latin: &str, office: bool) -> io::Result<bool> {
    let head = compiled(head)?;
    let other = |why: ReError| io::Error::other(why.to_string());
    let (mut at, mut next) = (0, None);
    while let Some((start, end)) = head.search_at(latin, at).map_err(other)?.and_then(|found| found.byte_span(0)) {
        let from = if office { end } else { start };
        if next.is_none_or(|next| next < from) {
            next = like_from(latin, from);
            if next.is_none() {
                break;
            }
        }
        // each sign is one character of `latin`, of one or two bytes
        if let Some(next) = next
            && next.saturating_sub(from) < 2 * REACH
            && let Some(between) = latin.get(from..next)
            && between.chars().count() < REACH
            && (!office || belongs(between))
        {
            return Ok(true);
        }
        at = end; // a head ends behind where it begins
    }
    Ok(false)
}

fn holds(look: &[u8], signs: &[Sign]) -> io::Result<bool> {
    let low = look.to_ascii_lowercase();
    let mut latin = None;
    for sign in signs {
        if !sign.signs.iter().any(|word| low.windows(word.len()).any(|at| at == word.as_bytes())) {
            continue;
        }
        let latin = latin.get_or_insert_with(|| latin_1(look));
        for secret in &sign.secret {
            if matches(secret, latin)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The writing of a part of an Office document: the runs of a paragraph joined, a line for each paragraph and each cell. The ends
/// of cells and tables are marked apart, so that an unrelated table cannot turn prose into a column.
pub fn read_out(part: &str) -> Result<String, ReError> {
    static CELL: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"</(?:w:tc|a:tc|si|is|table:table-cell|hp:tc)>", Flags::EMPTY));
    static TABLE: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"</(?:w:tbl|a:tbl|table:table|hp:tbl)>", Flags::EMPTY));
    static BREAK: LazyLock<Result<Re, ReError>> = LazyLock::new(|| {
        Re::new(r"</(?:w:p|a:p|row|text:p|hp:p)>|<(?:w:tab|w:br|a:br|text:tab|text:line-break|hp:tab|hp:lineBreak)\b[^<>]*>", Flags::EMPTY)
    });
    static TAG: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"<[^<>]*>", Flags::EMPTY));
    let cells = CELL.as_ref().map_err(Clone::clone)?.sub("\n\x0b\n", part)?;
    let tables = TABLE.as_ref().map_err(Clone::clone)?.sub("\n\x0c\n", &cells)?;
    let broken = BREAK.as_ref().map_err(Clone::clone)?.sub("\n", &tables)?;
    Ok(text::html_unescape(&TAG.as_ref().map_err(Clone::clone)?.sub("", &broken)?))
}

#[derive(Clone, Copy)]
enum Wide {
    Little,
    Big,
}

/// `decode(utf16, errors)`: a half of a pair that stands alone is left out, or with `replaced` marked; so is an odd last byte.
fn utf16(bytes: &[u8], wide: Wide, replaced: bool) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|pair| match wide {
        Wide::Little => u16::from_le_bytes(*pair),
        Wide::Big => u16::from_be_bytes(*pair),
    });
    let mut said = String::with_capacity(bytes.len() >> 1);
    for unit in char::decode_utf16(units) {
        match unit {
            Ok(c) => said.push(c),
            Err(_) if replaced => said.push('\u{fffd}'),
            Err(_) => {}
        }
    }
    if replaced && !bytes.len().is_multiple_of(2) {
        said.push('\u{fffd}');
    }
    said
}

/// `decode("cp949", "ignore")`, or with `replaced` `"replace"`: what is no pair of it loses its first byte alone.
pub fn cp949(mut bytes: &[u8], replaced: bool) -> String {
    let mut said = String::with_capacity(bytes.len());
    while let Some((&first, rest)) = bytes.split_first() {
        if first.is_ascii() {
            said.push(char::from(first));
            bytes = rest;
            continue;
        }
        let pair = bytes.get(..2).and_then(|pair| encoding_rs::EUC_KR.decode_without_bom_handling_and_without_replacement(pair));
        match pair {
            Some(pair) if pair.chars().count() == 1 => {
                said.push_str(&pair);
                bytes = bytes.get(2..).unwrap_or_default();
            }
            _ => {
                if replaced {
                    said.push('\u{fffd}');
                }
                bytes = rest;
            }
        }
    }
    said
}

/// The kinds of UTF-16 in which this reads as Korean or plain writing, though no mark says so.
fn unmarked(piece: &[u8]) -> Vec<Wide> {
    if !piece.contains(&0) {
        return Vec::new();
    }
    let reads = |wide: &Wide| {
        let start = utf16(piece.get(..TAIL).unwrap_or(piece), *wide, true);
        let (mut plain, mut all) = (0_usize, 0_usize);
        for c in start.chars() {
            all = all.saturating_add(1);
            let ascii = c.is_ascii() && (matches!(c, ' '..='~') || matches!(c, '\t'..='\r' | '\x1c'..='\x1f'));
            plain = plain.saturating_add(usize::from(ascii || matches!(c, '가'..='힣')));
        }
        // more than nine in ten
        plain.saturating_mul(10) > all.saturating_mul(9)
    };
    [Wide::Little, Wide::Big].into_iter().filter(reads).collect()
}

/// `look` as it is usually written, where it is written otherwise: Korean taken apart and a wide colon say the same.
fn usual(look: &[u8]) -> io::Result<Option<Vec<u8>>> {
    if look.is_ascii() || look.contains(&0) {
        return Ok(None);
    }
    let said = utf8_ignore(look);
    let normal = text::normalize("NFKC", &said).map_err(|why| io::Error::other(why.to_string()))?;
    Ok((normal != *said).then(|| normal.into_bytes()))
}

/// Whether an OLE file is locked with a password. Old Office files and .hwp are read as they are; a locked one nobody can.
pub fn locked(source: &mut impl Read) -> io::Result<bool> {
    const SECTOR: usize = 512;
    let mut piece = Vec::new();
    while fill(source, &mut piece)? > 0 {
        // A locked .doc says so by one bit in the head of its text, which begins a sector.
        let word = piece.chunks(SECTOR).any(|sector| {
            sector.starts_with(b"\xec\xa5")
                && matches!(sector.get(2..4), Some(b"\xc1\0" | b"e\0" | b"h\0"))
                && sector.get(11).is_some_and(|flags| flags & 1 != 0)
        });
        if word || matches(&LOCKED, &latin_1(&piece))? {
            return Ok(true);
        }
        piece.drain(..piece.len().saturating_sub(SECTOR));
    }
    Ok(false)
}

/// The base64 on a line of a mail, when the line holds nothing else.
pub fn base64_line(line: &[u8]) -> Option<&[u8]> {
    let blank = |byte: &u8| matches!(byte, b' ' | b'\t'..=b'\r');
    let start = line.iter().position(|byte| !blank(byte))?;
    let end = line.iter().rposition(|byte| !blank(byte))?;
    let line = line.get(start..=end)?;
    let pads = line.iter().rev().take_while(|byte| **byte == b'=').count();
    let letters = line.get(..line.len().saturating_sub(pads))?;
    (pads <= 2 && !letters.is_empty() && letters.iter().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/')))
        .then_some(line)
}

/// What the whole fours of the base64 lines of one thing hold; padding stands at their end alone.
pub fn from_base64(block: &[u8]) -> Option<Vec<u8>> {
    const LOOSE: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true).with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    LOOSE.decode(block.get(..block.len() & !3)?).ok()
}

/// `binascii.a2b_qp`, of one line of a mail, onto `out`.
pub fn from_quoted_printable(mut line: &[u8], out: &mut Vec<u8>) {
    let hex = |byte: u8| char::from(byte).to_digit(16).and_then(|digit| u8::try_from(digit).ok());
    while let Some((&first, rest)) = line.split_first() {
        line = rest;
        if first != b'=' {
            out.push(first);
            continue;
        }
        match rest {
            [] => return,
            // a soft end of a line
            [b'\n' | b'\r', ..] => {
                line = rest.iter().position(|byte| *byte == b'\n').and_then(|at| rest.get(at.saturating_add(1)..)).unwrap_or_default()
            }
            [b'=', after @ ..] => {
                out.push(b'=');
                line = after;
            }
            [high, low, after @ ..] => match hex(*high).zip(hex(*low)) {
                Some((high, low)) => {
                    out.push(high << 4 | low);
                    line = after;
                }
                None => out.push(b'='),
            },
            [_] => out.push(b'='),
        }
    }
}

/// Fills `piece` as far as the source gives.
fn fill(source: &mut impl Read, piece: &mut Vec<u8>) -> io::Result<usize> {
    let before = piece.len();
    source.take(PIECE as u64).read_to_end(piece)?;
    Ok(piece.len().saturating_sub(before))
}

/// Whether there is a secret in what `source` reads, wherever it stands and in whatever writing. `sealed`: nothing is written
/// after its head; `office`: the runs of an Office document are joined first; `columns`: what a PDF says.
pub fn in_text(source: &mut impl Read, sealed: bool, office: bool, columns: bool) -> io::Result<bool> {
    let mut piece = Vec::new();
    let mut wide = None;
    loop {
        let read = fill(source, &mut piece)?;
        if read == 0 {
            return Ok(false);
        }
        // The first piece says how the whole is written.
        let wide: &Vec<Wide> = wide.get_or_insert_with(|| match piece.get(..2) {
            Some(b"\xff\xfe") => vec![Wide::Little],
            Some(b"\xfe\xff") => vec![Wide::Big],
            _ => unmarked(&piece),
        });
        let mut looks: Vec<Cow<'_, [u8]>> = vec![Cow::Borrowed(&piece)];
        let nuls = piece.iter().filter(|byte| **byte == 0).count();
        if nuls > piece.len() >> 2 {
            looks.push(Cow::Owned(piece.iter().copied().filter(|byte| *byte != 0).collect()));
        }
        if !wide.is_empty() {
            looks.extend(wide.iter().map(|wide| Cow::Owned(utf16(&piece, *wide, false).into_bytes())));
        } else if nuls == 0 && !piece.is_ascii() {
            // its ends may stand in the middle of a sign
            let inner = if piece.len() > TAIL { piece.get(4..piece.len().saturating_sub(4)).unwrap_or_default() } else { &piece };
            if std::str::from_utf8(inner).is_err() {
                looks.push(Cow::Owned(cp949(&piece, false).into_bytes()));
            }
        }
        let usually = looks.iter().filter_map(|look| usual(look).transpose()).collect::<io::Result<Vec<_>>>()?;
        looks.extend(usually.into_iter().map(Cow::Owned));
        if office {
            let said = read_out(&utf8_ignore(&piece)).map_err(|why| io::Error::other(why.to_string()))?;
            let said = text::normalize("NFKC", &said).map_err(|why| io::Error::other(why.to_string()))?;
            if heads_a_column(&HEAD, &latin_1(said.as_bytes()), true)? {
                return Ok(true);
            }
            looks.push(Cow::Owned(said.into_bytes()));
        }
        if columns {
            for look in &looks {
                if heads_a_column(&COLUMN, &latin_1(look), false)? {
                    return Ok(true);
                }
            }
        }
        for look in &looks {
            // The last of them would find its words by chance in what is no writing.
            let signs = if look.contains(&0) { TEXTS.get(..7).unwrap_or_default() } else { &TEXTS[..] };
            if holds(look, signs)? {
                return Ok(true);
            }
        }
        if sealed {
            return Ok(false);
        }
        drop(looks);
        piece.drain(..piece.len().saturating_sub(TAIL));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_prefixes_start_at_ascii_word_boundaries() -> io::Result<()> {
        for (writing, want) in [
            ("eyJabcdefgh.eyJ", true),
            ("eyJabcdefg.eyJ", false),
            ("xeyJabcdefgh.eyJ", false),
            ("_eyJabcdefgh.eyJ", false),
            ("note-eyJab12_-cd.eyJ", true),
            ("문서eyJabcdefgh.eyJ", true),
            ("Bearer abcdefghijklmnop", true),
            ("(bearer\tabcdefghijklmnop)", true),
            ("Bearer abcdefghijklmno", false),
            ("xBearer abcdefghijklmnop", false),
        ] {
            assert_eq!(in_text(&mut writing.as_bytes(), false, false, false)?, want, "{writing}");
        }
        Ok(())
    }

    #[test]
    fn repeated_prefixes_still_need_the_second_part() -> io::Result<()> {
        let mut writing = "-eyJ".repeat(2048);
        assert!(!in_text(&mut writing.as_bytes(), false, false, false)?);
        writing.push_str(".eyJ");
        assert!(in_text(&mut writing.as_bytes(), false, false, false)?);
        Ok(())
    }
}
