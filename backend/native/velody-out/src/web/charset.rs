//! `content.decode(name, "replace")` for the encodings a page may name. `encoding_rs` reads by the web's tables, which part from
//! Python's in places:
//! - a page that says `euc-kr` but uses cp949's further letters shows them, where Python puts replacement characters;
//! - the same kind of further letters in `shift_jis` and `gb2312` pages;
//! - a few single bytes that no table of Python's names (cp125x) come out as control characters here.
//!
//! Python's other codecs (utf-32, mac-*, cp437 and the like) are not known here: the page stays read as UTF-8.

use encoding_rs::Encoding;
use std::borrow::Cow;

/// `None` where the Python raises `LookupError`, or for a codec that is not known here.
pub(super) fn decode<'a>(name: &str, content: &'a [u8]) -> Option<Cow<'a, str>> {
    // `codecs.lookup` reads a name without regard to case, `-` and `_` alike.
    let name = name.to_ascii_lowercase().split(['-', '_']).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("_");
    let encoding: &'static Encoding = match name.as_str() {
        "utf_8" | "utf8" | "u8" | "utf" | "cp65001" => return Some(String::from_utf8_lossy(content)),
        "utf_8_sig" => return Some(String::from_utf8_lossy(content.strip_prefix(b"\xef\xbb\xbf").unwrap_or(content))),
        "ascii" | "us_ascii" | "us" | "646" | "ansi_x3_4_1968" | "cp367" | "ibm367" | "csascii" | "iso646_us" => {
            return Some(content.iter().map(|&byte| if byte.is_ascii() { char::from(byte) } else { '\u{fffd}' }).collect());
        }
        "latin_1" | "latin1" | "latin" | "l1" | "iso_8859_1" | "iso8859_1" | "iso8859" | "8859" | "cp819" | "ibm819" | "csisolatin1" => {
            return Some(content.iter().map(|&byte| char::from(byte)).collect());
        }
        "euc_kr" | "euckr" | "korean" | "ksc5601" | "ks_c_5601" | "ks_c_5601_1987" | "ksx1001" | "ks_x_1001" | "cseuckr" | "cp949"
        | "949" | "ms949" | "uhc" => encoding_rs::EUC_KR,
        "shift_jis" | "shiftjis" | "sjis" | "s_jis" | "csshiftjis" | "cp932" | "932" | "ms932" | "mskanji" | "ms_kanji" => {
            encoding_rs::SHIFT_JIS
        }
        "euc_jp" | "eucjp" | "ujis" | "u_jis" => encoding_rs::EUC_JP,
        "iso2022_jp" | "iso_2022_jp" | "iso2022jp" | "csiso2022jp" => encoding_rs::ISO_2022_JP,
        "gbk" | "cp936" | "936" | "ms936" | "gb2312" | "chinese" | "euc_cn" | "euccn" => encoding_rs::GBK,
        "gb18030" => encoding_rs::GB18030,
        "big5" | "big5_tw" | "csbig5" | "cp950" | "950" | "ms950" => encoding_rs::BIG5,
        "utf_16" | "utf16" | "u16" => {
            let (encoding, rest) = match content {
                [0xfe, 0xff, rest @ ..] => (encoding_rs::UTF_16BE, rest),
                [0xff, 0xfe, rest @ ..] => (encoding_rs::UTF_16LE, rest),
                _ => (encoding_rs::UTF_16LE, content),
            };
            return Some(encoding.decode_without_bom_handling(rest).0);
        }
        "utf_16_le" | "utf_16le" => encoding_rs::UTF_16LE,
        "utf_16_be" | "utf_16be" => encoding_rs::UTF_16BE,
        "cp874" | "874" | "ms874" | "windows_874" => encoding_rs::WINDOWS_874,
        "cp1250" | "1250" | "windows_1250" => encoding_rs::WINDOWS_1250,
        "cp1251" | "1251" | "windows_1251" => encoding_rs::WINDOWS_1251,
        "cp1252" | "1252" | "windows_1252" => encoding_rs::WINDOWS_1252,
        "cp1253" | "1253" | "windows_1253" => encoding_rs::WINDOWS_1253,
        "cp1254" | "1254" | "windows_1254" => encoding_rs::WINDOWS_1254,
        "cp1255" | "1255" | "windows_1255" => encoding_rs::WINDOWS_1255,
        "cp1256" | "1256" | "windows_1256" => encoding_rs::WINDOWS_1256,
        "cp1257" | "1257" | "windows_1257" => encoding_rs::WINDOWS_1257,
        "cp1258" | "1258" | "windows_1258" => encoding_rs::WINDOWS_1258,
        "cp866" | "866" | "ibm866" => encoding_rs::IBM866,
        "iso8859_2" | "iso_8859_2" | "latin2" | "l2" => encoding_rs::ISO_8859_2,
        "iso8859_3" | "iso_8859_3" | "latin3" | "l3" => encoding_rs::ISO_8859_3,
        "iso8859_4" | "iso_8859_4" | "latin4" | "l4" => encoding_rs::ISO_8859_4,
        "iso8859_5" | "iso_8859_5" | "cyrillic" => encoding_rs::ISO_8859_5,
        "iso8859_6" | "iso_8859_6" | "arabic" => encoding_rs::ISO_8859_6,
        "iso8859_7" | "iso_8859_7" | "greek" => encoding_rs::ISO_8859_7,
        "iso8859_8" | "iso_8859_8" | "hebrew" => encoding_rs::ISO_8859_8,
        "iso8859_10" | "iso_8859_10" | "latin6" | "l6" => encoding_rs::ISO_8859_10,
        "iso8859_13" | "iso_8859_13" | "latin7" | "l7" => encoding_rs::ISO_8859_13,
        "iso8859_14" | "iso_8859_14" | "latin8" | "l8" => encoding_rs::ISO_8859_14,
        "iso8859_15" | "iso_8859_15" | "latin9" | "l9" => encoding_rs::ISO_8859_15,
        "iso8859_16" | "iso_8859_16" | "latin10" | "l10" => encoding_rs::ISO_8859_16,
        "koi8_r" => encoding_rs::KOI8_R,
        "koi8_u" => encoding_rs::KOI8_U,
        _ => return None,
    };
    Some(encoding.decode_without_bom_handling(content).0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_korean_page_is_read_as_it_names_itself() {
        assert_eq!(decode("EUC-KR", b"\xc7\xd1\xb1\xdb").as_deref(), Some("한글"));
        assert_eq!(decode("ISO-8859-1", b"\x93").as_deref(), Some("\u{93}"));
        assert_eq!(decode("no-such", b"x"), None);
    }
}
