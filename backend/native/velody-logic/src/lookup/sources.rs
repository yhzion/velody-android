//! Source selection and presentation; callers supply observations from bounded I/O.

use super::{Error, Object, Result, credit, discreet, passages, pattern};
use crate::py::{
    date::Date,
    re::{Flags, Re, ReError},
    text,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::LazyLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page {
    pub name: String,
    pub title: String,
    pub date: String,
    pub text: String,
}

pub fn page_queries(query: &str) -> Result<Vec<String>> {
    let plain = pattern!(r"\s*(?:\d{4}년|\d+월|\d+일|\d{4}-\d\d(?:-\d\d)?|현재|오늘|어제)(?=\s|$)").sub("", query)?;
    let plain = text::strip(&plain);
    Ok([plain, query]
        .into_iter()
        .enumerate()
        .filter(|(i, q)| !q.is_empty() && (*i == 0 || *q != plain))
        .map(|(_, s)| s.to_owned())
        .collect())
}

pub fn pages(naver: impl IntoIterator<Item = Page>, open: Result<Vec<Page>>, read: impl IntoIterator<Item = Page>) -> Vec<Page> {
    let mut out: Vec<_> = naver.into_iter().collect();
    match open {
        Ok(found) => out.extend(found),
        Err(e) => {
            drop(e);
            out.extend(read.into_iter().take(5));
        }
    }
    out
}

pub fn sources(
    queries: &[String],
    names: &[String],
    room: i64,
    most: i64,
    mut get: impl FnMut(&str) -> Result<Vec<Page>>,
) -> Result<Vec<Page>> {
    let clean = |s: &str| -> Result<String> { Ok(text::lower(&pattern!(r"\W").sub("", s)?)) };
    let wanted = names.iter().map(|n| clean(n)).collect::<Result<Vec<_>>>()?;
    let mut unique: Vec<(String, Page)> = Vec::new();
    for q in queries {
        for page in get(q)? {
            if page.text.is_empty()
                || !wanted.is_empty() && !wanted.iter().any(|n| clean(&format!("{}{}", page.title, page.text)).is_ok_and(|s| s.contains(n)))
            {
                continue;
            }
            let mut title = clean(&page.title)?;
            if title.is_empty() {
                title = text::slice_chars(&page.text, None, Some(60));
            }
            if let Some((_, old)) = unique.iter_mut().find(|(key, _)| *key == title) {
                if page.text.chars().count() > old.text.chars().count() {
                    *old = page;
                }
            } else {
                unique.push((title, page));
            }
        }
    }
    let mut ranked = unique
        .into_iter()
        .map(|(_, p)| {
            let title = clean(&p.title)?;
            let matches = wanted.iter().fold(0_i64, |n, s| n.saturating_add(text::count(&title, s)));
            Ok(((p.name == "네이버", std::cmp::Reverse(matches)), p))
        })
        .collect::<Result<Vec<_>>>()?;
    ranked.sort_by_key(|(k, _)| *k);
    let limit = if most >= 0 {
        usize::try_from(most).unwrap_or(usize::MAX)
    } else {
        ranked.len().saturating_sub(usize::try_from(most.unsigned_abs()).unwrap_or(usize::MAX))
    };
    let about = names.iter().chain(queries).map(String::as_str).collect::<Vec<_>>().join(" ");
    ranked
        .into_iter()
        .take(limit)
        .map(|(_, mut p)| {
            p.text = passages(&p.text, &about, room)?;
            Ok(p)
        })
        .collect()
}

pub fn named(
    query: &str,
    wiki: Object,
    ask: &str,
    today: Date,
    mut book: impl FnMut(&str, &str, &str) -> Option<Object>,
    mut web: impl FnMut(&[String]) -> Vec<Page>,
) -> Result<Object> {
    let plan = discreet(
        Object::from_iter([("web".to_owned(), json!([query])), ("wiki".to_owned(), Value::Object(wiki)), ("see".to_owned(), json!({}))]),
        ask,
        &Object::new(),
    )?;
    let mut found = Object::new();
    if let Some(wiki) = plan.get("wiki").and_then(Value::as_object) {
        for (lang, title) in wiki {
            if let Some(mut p) = title.as_str().and_then(|t| book(lang, t, ask)).filter(|p| !p.is_empty()) {
                let text = p.get("text").ok_or(Error::Key)?.as_str().ok_or(Error::Type)?;
                p.insert("text".to_owned(), Value::String(passages(text, ask, 700)?));
                found.insert(if lang == "ko" { "encyclopedia" } else { "encyclopedia_en" }.to_owned(), Value::Object(p));
            }
        }
    }
    let queries =
        plan.get("web").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
    if !queries.is_empty() {
        let all = web(&queries);
        if !all.is_empty() {
            let pattern = pattern!(r"blog|tistory|brunch|namu\.wiki|^네이버$");
            let mut reliable = Vec::new();
            for page in &all {
                if pattern.search(&page.name)?.is_none() {
                    reliable.push(page);
                }
            }
            let chosen = if reliable.is_empty() { all.iter().take(5).collect() } else { reliable.into_iter().take(5).collect::<Vec<_>>() };
            found.insert("web".to_owned(), serde_json::to_value(chosen).map_err(|_| Error::Value)?);
        }
    }
    if !found.is_empty() {
        found.insert("now".to_owned(), Value::String(today.strftime("%Y-%m-%d (%a)")?));
    }
    Ok(found)
}

#[derive(Deserialize)]
pub struct LibraryModel {
    pub key: String,
    pub of: String,
    pub by: Option<String>,
    pub license: Option<String>,
    pub source: String,
}
#[derive(Serialize)]
pub struct Solid {
    pub key: String,
    pub kind: &'static str,
    pub of: String,
    #[serde(flatten)]
    pub attribution: super::Credit,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub making: Option<&'static str>,
}
pub fn solid(model: Option<LibraryModel>) -> Result<Vec<Solid>> {
    model
        .map(|m| {
            Ok(Solid {
                key: m.key,
                kind: "solid",
                of: m.of,
                attribution: credit(m.by.as_deref().unwrap_or(""), m.license.as_deref().unwrap_or(""), &m.source)?,
                making: None,
            })
        })
        .into_iter()
        .collect()
}

pub enum Order {
    Ready(String),
    Making(String),
}
pub fn made_of(picture: &Object, name: &str, order: impl FnOnce(&Value) -> Result<Option<Order>>) -> Result<Vec<Solid>> {
    let key = picture.get("key").ok_or(Error::Key)?;
    let Some(order) = order(key)? else {
        return Ok(Vec::new());
    };
    let (key, making) = match order {
        Order::Ready(key) => (key, None),
        Order::Making(key) => {
            (key, Some("오려낸 사진이 먼저 보이고, 1분 안에 그 자리에서 입체가 된다. 말로만 알리고 화면의 글에는 쓰지 않는다"))
        }
    };
    let of =
        if name.is_empty() { picture.get("of").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("화면의 것") } else { name };
    let source = match picture.get("source").filter(|v| crate::py::value::truthy(v)) {
        Some(v) => format!("{} · 사진 한 장으로 AI가 만든 3D", v.as_str().ok_or(Error::Type)?),
        None => "사진 한 장으로 AI가 만든 3D".to_owned(),
    };
    Ok(vec![Solid { key, kind: "solid", of: of.to_owned(), attribution: super::Credit { by: None, source }, making }])
}

/// Model events in delivery order. Scheduling, waits and cancellation belong to the adapter.
pub enum ModelEvent<'a> {
    Text(&'a str, &'a str),
    End(&'a str),
    Failed(&'a str),
    /// The provider's filter turned the request down, which is an answer of that model.
    Declined(&'a str, Error),
}

/// What an event did to the words.
#[derive(Debug)]
pub enum Heard {
    /// It was of a model that does not count.
    Ignored,
    /// That model is out: it is not to be waited for.
    Failed,
    /// More of the words.
    Going,
    /// These are the words: the model has ended, or enough has been said.
    Enough(String),
}

/// The words of the first of several models that speaks.
#[derive(Debug, Default)]
pub struct Words {
    winner: Option<String>,
    text: String,
    delivered: usize,
    failed: std::collections::BTreeSet<String>,
}

impl Words {
    /// Somebody has the word.
    pub fn speaking(&self) -> bool {
        self.winner.is_some()
    }

    /// Takes one event of a model that was asked. `line` gets the fields of every line the moment it is finished; when it
    /// returns true, enough has been said.
    pub fn hear(&mut self, event: ModelEvent<'_>, mut line: impl FnMut(&[&str]) -> bool) -> Result<Heard> {
        let (name, chunk, end) = match event {
            ModelEvent::Text(name, text) => (name, text, false),
            ModelEvent::End(name) => (name, "\n", true),
            ModelEvent::Failed(name) | ModelEvent::Declined(name, _) => (name, "", false),
        };
        if self.failed.contains(name) || self.winner.as_deref().is_some_and(|winner| winner != name) {
            return Ok(Heard::Ignored);
        }
        match event {
            ModelEvent::Declined(_, error) => return Err(error),
            ModelEvent::Failed(name) => {
                self.failed.insert(name.to_owned());
                self.winner = None;
                self.text.clear();
                self.delivered = 0;
                return Ok(Heard::Failed);
            }
            ModelEvent::Text(..) | ModelEvent::End(_) => {}
        }
        if self.winner.is_none() {
            self.winner = Some(name.to_owned());
        }
        self.text.push_str(chunk);
        while let Some((next, _)) = self.text.get(self.delivered..).and_then(|s| s.split_once('\n')) {
            let stop = line(&next.split('|').map(text::strip).collect::<Vec<_>>());
            self.delivered = self.delivered.saturating_add(next.len()).saturating_add(1);
            if stop {
                return Ok(Heard::Enough(std::mem::take(&mut self.text)));
            }
        }
        Ok(if end { Heard::Enough(std::mem::take(&mut self.text)) } else { Heard::Going })
    }
}

pub fn said<'a>(
    names: &[String],
    events: impl IntoIterator<Item = ModelEvent<'a>>,
    mut line: impl FnMut(&[&str]) -> bool,
) -> Result<String> {
    if names.is_empty() {
        return Err(Error::Index);
    }
    let mut words = Words::default();
    for event in events {
        let (ModelEvent::Text(name, _) | ModelEvent::End(name) | ModelEvent::Failed(name) | ModelEvent::Declined(name, _)) = &event;
        if names.iter().any(|n| n == name)
            && let Heard::Enough(text) = words.hear(event, &mut line)?
        {
            return Ok(text);
        }
    }
    Err(Error::NoModel)
}
