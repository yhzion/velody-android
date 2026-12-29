//! What a job may look at outside its box, from `backend/agent_reach.py`: what may be read, how a name that somebody else has given stands
//! in a sentence, and which pages may be opened.

mod web;
pub use web::{Found, charset, file_name, naver, naver_address, opened, search_body, searched, target, urljoin};

use crate::py::{
    raised::{Raised, Result, re},
    text, url, value,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The bare names of his tabs, which every order to a tab looks at.
pub const TAB_LIST: &str = "렉스 탭 목록";

/// Not to be read, or not there; the words are for the model.
pub fn refused(words: impl Into<String>) -> Raised {
    Raised::Ours("Refused", words.into())
}

/// What shows nothing, or shows elsewhere than it stands, though Python calls some of it printable.
pub fn unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

/// A name somebody else has given, as it may stand in a sentence: one line, with nothing in it that hides, turns the writing or ends a quotation.
pub fn line(said: &str, limit: i64) -> String {
    let shown = |c: char| {
        if unseen(c) || !text::isprintable(c.encode_utf8(&mut [0; 4])) {
            ' '
        } else if c == '\'' {
            '’'
        } else {
            c
        }
    };
    let clean: String = said.chars().map(shown).collect();
    let clean = text::split(&clean).join(" ");
    if i64::try_from(text::len_chars(&clean)).is_ok_and(|n| n <= limit) {
        clean
    } else {
        text::slice_chars(&clean, None, Some(limit.saturating_sub(1))) + "…"
    }
}

/// A path as the box may write it: a shell in there takes ~ for a home of its own.
pub fn as_his(path: &str, home: &str) -> Result<String> {
    Ok(re!(r"^(?:~|/home/agent)(?=/|$)").sub_with(path, |_, _| Ok(home.to_owned()))?)
}

pub fn told(path: &Path, home: &Path) -> Result<String> {
    if path == home {
        return Ok("~".to_owned());
    }
    let below = path.strip_prefix(home).map_err(|_outside| Raised::Python("ValueError"))?;
    Ok(format!("~/{}", below.display()))
}

/// Whether this is called like a secret (`agent_secrets.secret_name`), in whatever letters the name is written: a Mac takes
/// 비밀번호 apart, and there are wide letters.
pub fn secret_name(name: &str) -> Result<bool> {
    let name = text::normalize("NFKC", name).map_err(|_unknown| Raised::Python("ValueError"))?;
    Ok(re!(include_str!("agent_acts/secret.regex").trim_ascii_end()).search(&name)?.is_some())
}

/// Hidden files hold what programs keep for themselves: keys, tokens, cookies, settings. None of it is ever looked into; nor is what is
/// called like a secret. Browsers of snap keep their profiles in these.
pub const SHUT: [&str; 4] = ["snap", "node_modules", "Library", "lost+found"];

/// The true place of a path of his; refused when it lies outside his home or in something hidden. `resolve` follows the links.
pub fn in_home(home: &Path, path: &str, resolve: impl FnOnce(&Path) -> std::io::Result<PathBuf>) -> Result<PathBuf> {
    if path.is_empty() || path.contains('\0') {
        return Err(refused("경로가 없다"));
    }
    let asked = home.join(as_his(path, &home.to_string_lossy())?);
    let full = resolve(&asked)
        .map_err(|wrong| Raised::Python(if wrong.kind() == std::io::ErrorKind::NotFound { "FileNotFoundError" } else { "OSError" }))?;
    let shown = || text::slice_chars(path, None, Some(120));
    let parts = full.strip_prefix(home).map_err(|_outside| refused(format!("보스의 홈 폴더 밖이라 볼 수 없다: {}", shown())))?;
    let mut hidden = parts.iter().next().is_some_and(|first| SHUT.iter().any(|shut| first == *shut));
    for part in parts {
        let part = part.to_string_lossy();
        hidden = hidden || part.starts_with('.') || secret_name(&part)?;
    }
    if hidden { Err(refused(format!("숨은 파일이거나 비밀이라 볼 수 없다: {}", shown()))) } else { Ok(full) }
}

/// What a look has shown a job of his, in words for him. Files that were copied are listed from where they lie.
pub fn seen(
    name: &str,
    given: &Map<String, Value>,
    shown: &str,
    home: &Path,
    resolve: impl FnOnce(&Path) -> std::io::Result<PathBuf>,
) -> Result<String> {
    let or_home = |key: &str| Some(value::said(given, key)).filter(|said| !said.is_empty()).unwrap_or_else(|| "~".to_owned());
    let whole = |key: &str| given.get(key).map_or_else(|| "None".to_owned(), value::str);
    let what = given.get("what").and_then(Value::as_str);
    if matches!(name, "find_files" | "git_log") || name == "computer" && what == Some("folder_sizes") {
        let about = match name {
            "find_files" => "파일 이름",
            "git_log" => "작업 기록",
            _ => "폴더 이름",
        };
        let place = in_home(home, &or_home(if name == "find_files" { "under" } else { "folder" }), resolve)?;
        return Ok(line(&format!("{about}: {}", told(&place, home)?), 200));
    }
    if matches!(name, "rex_tab" | "rex_screen") && shown.starts_with("# ") {
        let first = text::splitlines(shown).into_iter().next().unwrap_or_default();
        return Ok(line(&format!("렉스 탭: {}", text::slice_chars(&first, Some(2), None)), 200));
    }
    Ok(match name {
        "rex_tabs" => TAB_LIST.to_owned(),
        "rex_tab" | "rex_screen" => "렉스 탭들이 하는 일".to_owned(),
        "command" => line(&format!("명령의 결과: {}", whole("command")), 200),
        "mac_look" => match what {
            Some("apps") => "맥의 앱 목록".to_owned(),
            Some("status") => "맥의 상태".to_owned(),
            _ => line(&format!("맥의 파일 이름: {}", or_home("folder")), 200),
        },
        "mac_bring" => line(&format!("맥의 {}", whole("path")), 200),
        _ => String::new(),
    })
}

/// A run of four or more digits that he has not said, however it is divided or spelled; the years about now are none.
pub fn number_in(query: &str, said: &str, year: i16) -> Result<String> {
    fn runs(written: &str) -> Result<Vec<String>> {
        let common = text::normalize("NFKC", written).map_err(|_unknown| Raised::Python("ValueError"))?;
        let spelled = re!(r"[영공일이삼사오육륙칠팔구](?:[\s.,-]*[영공일이삼사오육륙칠팔구]){3,}").sub_with(&common, |run, _| {
            let digit =
                |c| "영공일이삼사오육륙칠팔구".chars().zip("001234566789".chars()).find(|(from, _)| *from == c).map_or(c, |(_, to)| to);
            Ok(run.group(0).unwrap_or_default().chars().map(digit).collect())
        })?;
        let joined = re!(r"(?<=\d)[^\w가-힣]+(?=\d)").sub("", &spelled)?;
        Ok(re!(r"\d{4,}").finditer(&joined)?.iter().filter_map(|run| run.group(0).map(str::to_owned)).collect())
    }
    let known = runs(said)?.join("|");
    let years: [String; 3] = [-1, 0, 1].map(|by| year.saturating_add(by).to_string());
    Ok(runs(query)?.into_iter().find(|run| !known.contains(run.as_str()) && !years.contains(run)).unwrap_or_default())
}

/// The words of a page, one line for each.
pub fn plain_page(page: &str) -> Result<String> {
    let page = re!(r"(?is)<(script|style|svg|noscript|template)\b.*?</\1>").sub(" ", page)?;
    let spaced = re!(r"</?(?:mark|b|em|strong|span|i|a|td|th)\b[^>]*>").sub(" ", &page)?;
    let written = text::html_unescape(&re!(r"<[^>]+>").sub("\n", &spaced)?);
    let mut lines = Vec::new();
    for line in written.split('\n') {
        let line = re!(r"\s+").sub(" ", line)?;
        let line = text::strip(&line);
        if !line.is_empty() {
            lines.push(line.to_owned());
        }
    }
    Ok(lines.join("\n"))
}

/// A path of the Mac's home, quoted for its shell.
pub fn mac_path(path: &str) -> Result<String> {
    let below = re!(r"^(?:~|/Users/[^/]+)/?").sub("", path)?;
    let below = text::strip_of(&below, "/");
    if below.is_empty() {
        return Ok("~".to_owned());
    }
    for part in below.split('/') {
        // its disk does not tell ~/library from ~/Library
        let folded = text::casefold(&text::normalize("NFKC", part).map_err(|_unknown| Raised::Python("ValueError"))?);
        if folded.is_empty() || folded.starts_with('.') || folded == "library" || secret_name(&folded)? || !text::isprintable(&folded) {
            return Err(refused("맥의 그곳은 볼 수 없다"));
        }
    }
    Ok(format!("~/{}", text::shell_quote(below)))
}

/// The name of what runs in front in a tab, out of Rex's answer about its `process`: of `foreground`, else of `child`, the script it runs,
/// else what it calls itself, else its name. "" when the answer does not say.
pub fn program(said: &Value) -> String {
    let runs = said.get("foreground").filter(|runs| value::truthy(runs)).or_else(|| said.get("child"));
    let named = runs.and_then(|runs| {
        ["script", "argv0", "name"].iter().find_map(|key| runs.get(*key).and_then(Value::as_str).filter(|named| !named.is_empty()))
    });
    let last = named.unwrap_or_default().rsplit('/').find(|part| !part.is_empty() && *part != ".").unwrap_or_default();
    last.trim_start_matches('-').to_owned()
}

/// The addresses in a text.
pub fn urls(said: &str) -> Result<Vec<&str>> {
    Ok(re!(r#"https?://[^\s"'<>()\[\]{}|\\^`]+"#).finditer(said)?.iter().filter_map(|found| found.group(0)).collect())
}

/// An address as it is known again.
pub fn key(address: &str) -> Result<String> {
    Ok(text::rstrip_of(&url::urldefrag(text::strip(address))?, "/.,").to_owned())
}

/// The web for one job. It opens only addresses that a search, a page before or his own words have named, and as they were named: an
/// address made up in the box, or one with something hung on it, could carry what the box has read to whoever owns it.
#[derive(Clone, Deserialize, Serialize)]
pub struct Web {
    /// What may be opened.
    pub named: BTreeMap<String, String>,
    pub said: String,
    pub number: i64,
    pub pages: i64,
    pub searches: i64,
    pub shy: bool,
}

impl Web {
    pub fn name<'a>(&mut self, urls: impl IntoIterator<Item = &'a str>) -> Result<()> {
        for url in urls {
            self.named.entry(key(url)?).or_insert_with(|| url.to_owned());
        }
        Ok(())
    }

    /// The job has read something of his: from here on it looks up little, and no numbers of his. Which of many links it opens tells
    /// something, too: it opens only what a search from now on has found, or he has said.
    pub fn little(&mut self) -> Result<()> {
        (self.pages, self.searches, self.shy) = (self.pages.min(10), self.searches.min(10), true);
        self.named.clear();
        let said = std::mem::take(&mut self.said);
        let named = urls(&said).and_then(|found| self.name(found));
        self.said = said;
        named
    }

    pub fn known(&self, given: &Map<String, Value>) -> Result<&str> {
        self.named.get(&key(&value::said(given, "url"))?).map(String::as_str).ok_or_else(|| {
            refused("찾은 결과나 읽은 페이지나 보스의 말에 나온 주소만 열 수 있다. 보스의 파일이나 탭을 읽은 뒤에는 그 뒤에 찾은 결과와 보스가 말한 주소만 된다. search_web으로 먼저 찾는다")
        })
    }

    /// Refused when this would be refused also after he has allowed it: then he is not asked.
    pub fn check(&self, name: &str, given: &Map<String, Value>) -> Result<()> {
        if name == "open_page" {
            self.known(given)?;
        }
        if (if name == "open_page" { self.pages } else { self.searches }) <= 0 {
            return Err(refused("한 일에서 찾거나 열 수 있는 만큼 다 했다. 찾은 것으로 끝낸다"));
        }
        Ok(())
    }
}
