//! What the model reads of a Korean line: the text front end of `libra_tts` (`frontend.py`), for the one language `voices.py` asks for.

use std::sync::LazyLock;
use velody_logic::py::re::{Flags, Re, ReError};
use velody_logic::py::text::{len_chars, lower, split, strip};

type Pattern = LazyLock<Result<Re, ReError>>;

/// Speech of one utterance, at most.
const MAX_SECONDS: f64 = 20.0;
const ABBREVIATIONS: [&str; 17] =
    ["mr", "mrs", "ms", "dr", "st", "prof", "sr", "jr", "vs", "etc", "e.g", "i.e", "no", "fig", "vol", "mt", "approx"];

/// A tag is a word of its own.
static TAG: Pattern = LazyLock::new(|| Re::new(r"(<[^<>]{1,40}>)(?=\S)", Flags::EMPTY));
static SENTENCE: Pattern = LazyLock::new(|| Re::new(r#".+?(?:[.!?…]+["'”’)\]]*(?=\s|$)|[。！？؟।॥]+[」』”’)）]*|$)"#, Flags::DOTALL));
/// Not in 5:13 and 1,000.
static CLAUSE: Pattern = LazyLock::new(|| Re::new(r"(?<=[，、；：])\s*|(?<=[,;:])(?!\d)\s*", Flags::EMPTY));
static KANA_OR_HAN: Pattern = LazyLock::new(|| Re::new(r"[぀-ヿ㐀-鿿]", Flags::EMPTY));

fn ready(pattern: &Pattern) -> Result<&Re, String> {
    pattern.as_ref().map_err(ToString::to_string)
}

fn wrong(why: ReError) -> String {
    why.to_string()
}

/// A period that ends no sentence: "Dr.", "J.", "e.g.", "U.S.".
fn abbreviated(said: &str) -> bool {
    let Some(word) = said.strip_suffix('.').and_then(|_| split(said).last().copied()).and_then(|word| word.strip_suffix('.')) else {
        return false;
    };
    let mut letters = word.chars();
    let one = matches!((letters.next(), letters.next()), (Some(letter), None) if letter.is_uppercase());
    one || ABBREVIATIONS.contains(&lower(word).as_str()) || (word.contains('.') && word.split('.').all(|part| len_chars(part) == 1))
}

fn sentences(text: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for found in ready(&SENTENCE)?.finditer(strip(text)).map_err(wrong)? {
        let said = strip(found.group(0).unwrap_or_default());
        if said.is_empty() {
            continue;
        }
        match out.last_mut().filter(|last| abbreviated(last)) {
            Some(last) => {
                last.push(' ');
                last.push_str(said);
            }
            None => out.push(said.to_owned()),
        }
    }
    Ok(out)
}

/// A sentence that is too long, cut at the punctuation of its clauses, else between words.
fn pieces(said: &str, most: usize) -> Result<Vec<String>, String> {
    if len_chars(said) <= most {
        return Ok(vec![said.to_owned()]);
    }
    let parts: Vec<String> = ready(&CLAUSE)?.split(said).map_err(wrong)?.into_iter().flatten().filter(|part| !part.is_empty()).collect();
    let mut out = Vec::new();
    if parts.len() != 1 {
        for part in parts {
            out.extend(pieces(&part, most)?);
        }
        return Ok(out);
    }
    let joiner = if said.contains(' ') { " " } else { "" };
    let words: Vec<String> =
        if joiner.is_empty() { said.chars().map(String::from).collect() } else { said.split(' ').map(str::to_owned).collect() };
    let mut line = String::new();
    for word in words {
        if !line.is_empty() && len_chars(&line).saturating_add(len_chars(&word)).saturating_add(1) > most {
            out.push(std::mem::replace(&mut line, word));
        } else {
            if !line.is_empty() {
                line.push_str(joiner);
            }
            line.push_str(&word);
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    Ok(out)
}

/// The utterances of a line, for a language spoken at so many characters a second.
pub(super) fn utterances(text: &str, pace: f64) -> Result<Vec<String>, String> {
    let text = ready(&TAG)?.sub(r"\1 ", text).map_err(wrong)?;
    let most = super::whole(pace * MAX_SECONDS).max(20);
    let mut out = Vec::new();
    let mut line = String::new();
    for said in sentences(&split(&text).join(" "))? {
        for piece in pieces(&said, most)? {
            let joiner = if ready(&KANA_OR_HAN)?.match_(&piece).map_err(wrong)?.is_some() { "" } else { " " };
            if !line.is_empty() && len_chars(&line).saturating_add(joiner.len()).saturating_add(len_chars(&piece)) > most {
                out.push(std::mem::replace(&mut line, piece));
            } else {
                if !line.is_empty() {
                    line.push_str(joiner);
                }
                line.push_str(&piece);
            }
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_cut_where_the_original_cuts_it() {
        let said = |text: &str| utterances(text, 5.9).unwrap();
        assert_eq!(said(" Dr. Kim은 e.g. 빛을\n말합니다. "), ["Dr. Kim은 e.g. 빛을 말합니다."]);
        assert_eq!(said("네,<laugh>그렇죠."), ["네,<laugh> 그렇죠."]);
        assert_eq!(said("  "), [""; 0]);
        // 118 characters fit into 20 seconds; between two pieces a place is counted, even where nothing is put
        assert_eq!(said(&"가".repeat(119)), ["가".repeat(117), "가".repeat(2)]);
        let (a, b) = ("가".repeat(100), "나".repeat(100));
        assert_eq!(said(&format!("{a},{b}")), [format!("{a},"), b.clone()]);
        assert_eq!(said(&format!("{a}. {b}.")), [format!("{a}."), format!("{b}.")]);
    }
}
