//! Code and commands of a job's proposal put into words that he can decide on, from `backend/agent_explain.py`: what is asked of a
//! model and what of its answer may be said to him. He reads no programs, and what cannot be put into words is not put to him.

use crate::agent_reach::{refused, unseen};
use crate::py::{
    raised::{Raised, Result},
    re::{Flags, Re, ReError},
    text,
};
use std::sync::LazyLock;

/// Characters of code that are put into words at once.
pub const ROOM: usize = 40_000;
/// Characters of the words.
const SAID: usize = 400;
pub const WITHIN_S: f64 = 30.0;
/// A line of the code this long that stands in the answer has been read back, not explained.
const QUOTED: usize = 8;
pub const NOT_SAID: &str =
    "보스에게 무엇을 하는지 말로 설명하지 못해서 묻지 않았다. 하지 않았다. 잠시 뒤에 다시 제안하거나, 더 단순하게 나눠 제안한다";
pub const ASKS: &str = include_str!("agent_explain/asks.txt");

/// He is told of these whatever the model says: words inside the thing itself can talk a model into calling it harmless.
static MUST: LazyLock<[(Result<Re, ReError>, &str); 2]> = LazyLock::new(|| {
    [
        (
            Re::new(
                r"(?<![.\w-])(?:rm|rmdir|unlink|shred|truncate|dd|mkfs\S*)(?![\w-])|\b(?:rmtree|unlink|rmdir)\(|\bos\.remove\(|--delete\b|(?<!\S)-delete\b|\breset\b[^\n]*--hard|\bclean\b[^\n]*\s-[a-z]*f",
                Flags::EMPTY,
            ),
            "파일이나 자료를 지우는 부분이 들어 있어요.",
        ),
        (
            Re::new(
                r"https?://|(?<![.\w-])(?:curl|wget|scp|rsync|sftp|ssh|nc|ncat|gh|push)(?![\w-])|\b(?:smtplib|requests|urllib)\b",
                Flags::EMPTY,
            ),
            "컴퓨터 밖으로 무언가를 주고받는 부분이 들어 있어요.",
        ),
    ]
});

/// Refuses code that is too much to be put into words at once. `texts`: what is to be explained.
pub fn fits<'a>(texts: impl IntoIterator<Item = &'a str>) -> Result<()> {
    let all = texts.into_iter().fold(0_usize, |all, one| all.saturating_add(text::len_chars(one)));
    if all > ROOM {
        return Err(refused(format!("코드가 너무 많아 보스에게 한 번에 설명할 수 없다. {ROOM}자가 넘지 않게 나눠서 제안한다")));
    }
    Ok(())
}

/// What he is told of the words a model has given for `texts`: refused unless they are a short sentence of Korean that does not read
/// the code back.
pub fn told<'a>(answer: &str, texts: impl IntoIterator<Item = &'a str> + Clone) -> Result<String> {
    let said = text::split(answer).join(" ");
    let printable = said.chars().all(|c| text::isprintable(c.encode_utf8(&mut [0; 4])));
    if !said.chars().any(|c| matches!(c, '가'..='힣'))
        || text::len_chars(&said) > SAID
        || said.contains('`')
        || said.chars().any(unseen)
        || !printable
    {
        return Err(refused(NOT_SAID));
    }
    let compact: String = text::split(&said).concat();
    let quoted = texts.clone().into_iter().flat_map(text::splitlines).any(|row| {
        let row = text::strip(&row);
        text::len_chars(row) >= QUOTED && compact.contains(&text::split(row).concat())
    });
    if quoted {
        return Err(refused(NOT_SAID));
    }
    let mut all = said;
    for (found, words) in MUST.iter() {
        let found = found.as_ref().map_err(|_why| Raised::Python("error"))?;
        for one in texts.clone() {
            if found.search(one).map_err(|_why| Raised::Python("error"))?.is_some() {
                all.push(' ');
                all.push_str(words);
                break;
            }
        }
    }
    Ok(all)
}
