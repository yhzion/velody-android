//! S17, what is to be looked up, and gathering it (`lookup.py`).

use super::LookUp;
use super::house::{Fail, Homes, House, Later, each, fail, get, nth, object, real, soft, some, words};
use super::sources::{self, Elsewhere, fetched, json_of};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::LazyLock;
use tokio::sync::{Notify, mpsc, oneshot};
use velody_logic::lookup::{self, Object, Page};
use velody_logic::py::date::DateTime;
use velody_logic::py::re::{Flags, Re, ReError};
use velody_logic::py::{diff, num, text, value};
use velody_logic::sys;
use velody_serve::{Cancel, Parts, Queue, Stop, WhenFull, until};
use velody_store::work_log::{self, Tab};

const PLAN_PATIENCE: f64 = 10.0; // seconds after which nobody has understood the question
const DEADLINE: f64 = 7.0; // seconds after which an answer goes out with what is there
const LEAST: f64 = 4.0; // seconds the sources get in any case, however long the plan took
const PHOTO_PATIENCE: f64 = 8.0; // seconds a true photo has from when it is asked for
const THING_PATIENCE: f64 = 15.0; // as long as he wants to see it in 3D: the photo is found, cut out and looked at before the making
/// Extra time for the model key only. Loading the mesh itself has a separate lifetime.
const LATE_SOLID_S: f64 = 60.0;
const LIBRARY_S: f64 = 3.0; // seconds a ready 3D model may take before the photograph is made into one
const NAMED_PATIENCE: f64 = 2.5; // seconds for all sources of something that is known by its name
const CUT_AT_MOST: usize = 3; // products whose photos are shown
/// Which pictures stand for a thing he says he means.
const POINTS: &str = r"이거|이것|이걸|요거|요걸|그거|그것|그걸|저거|저것|저걸|화면|여기|이 (?:사진|그림)";
/// Words of the wish itself, which no page answers.
const THREE_D: &str = r"3\s?[dD]|[3삼]\s?차원|삼디|입체";
/// Nobody answers for what stands there.
const BLOGS: &str = r"blog|tistory|brunch|namu\.wiki|^네이버$";
const STATES: [(&str, &str); 8] = [
    ("working", "하는 중"),
    ("waiting_user", "결정을 기다림"),
    ("waiting_external", "다른 것을 기다림"),
    ("blocked", "막힘"),
    ("done", "끝남"),
    ("closed", "닫힌 탭"),
    ("failed", "실패"),
    ("idle", "쉬는 중"),
];

macro_rules! re {
    ($pattern:expr) => {{
        static PATTERN: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new($pattern, Flags::default()));
        PATTERN.as_ref().map_err(|why| Fail::from(why.clone()))?
    }};
}

/// Whether `pattern` is found; a pattern that cannot be searched finds nothing, and says so.
fn found(pattern: Result<&Re, Fail>, text: &str) -> bool {
    pattern.and_then(|pattern| Ok(pattern.search(text)?.is_some())).unwrap_or_else(|why| {
        sys::report(format_args!("lookup: a pattern: {why}"));
        false
    })
}

fn points(text: &str) -> bool {
    found((|| Ok(re!(POINTS)))(), text)
}

fn three_d(text: &str) -> bool {
    found((|| Ok(re!(THREE_D)))(), text)
}

fn blog(name: &str) -> bool {
    found((|| Ok(re!(BLOGS)))(), name)
}

/// `value` of the plan, if it says something.
fn said_in<'p>(plan: &'p Object, key: &str) -> Option<&'p Value> {
    plan.get(key).filter(|value| value::truthy(value))
}

fn list<'p>(plan: &'p Object, key: &str) -> &'p [Value] {
    plan.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn name_of<'p>(names: &'p Value, key: &str) -> &'p str {
    names.get(key).and_then(Value::as_str).unwrap_or("")
}

/// How many texts of a plan would go out.
fn outgoing(plan: &Object) -> usize {
    let strings = |value: &Value| match value {
        Value::Array(items) => items.iter().filter(|item| value::truthy(item)).count(),
        Value::Object(map) => map.values().filter(|item| value::truthy(item)).count(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => usize::from(value::truthy(value)),
    };
    ["web", "wiki", "see", "near", "video", "news"].iter().filter_map(|key| plan.get(*key)).map(strings).fold(0, usize::saturating_add)
}

/// The plan without what must not leave the house.
fn discreet(plan: Object, ask: &str, have: &Object) -> Result<Object, Fail> {
    let before = outgoing(&plan);
    let plan = lookup::discreet(plan, ask, have)?;
    let kept = before.saturating_sub(outgoing(&plan));
    if kept > 0 {
        sys::report(format_args!("lookup: kept at home: {kept} searches with words of his own"));
    }
    Ok(plan)
}

/// What was asked on a task of its own; a cancel leaves it to go on.
async fn awaited(told: oneshot::Receiver<Result<Object, Fail>>, cancel: &Cancel) -> Result<Object, Stop> {
    match until(cancel, told).await? {
        Ok(done) => Ok(done?),
        Err(_dropped) => Err(fail("RuntimeError").into()),
    }
}

/// The true data behind an answer (`look_up`).
pub(crate) async fn look_up<S: Homes>(stage: &Rc<S>, asked: LookUp, cancel: &Cancel) -> Result<Object, Stop> {
    let house = stage.house()?;
    let told = {
        let shared = Rc::clone(&house);
        house.aside(async move { look(shared, asked, Box::new(|_| {}), false).await })
    };
    awaited(told, cancel).await
}

enum Grown {
    Data(Object),
    End(Result<Object, Fail>),
}

/// `look_up` as it grows: every item is all that is known so far, with `pending` naming what is still on its way. The last one
/// has no `pending`.
pub(crate) fn look_up_stream<S: Homes>(stage: &Rc<S>, asked: LookUp, cancel: &Cancel) -> Parts<Object> {
    let (tell, parts) = mpsc::channel(1);
    let house = match stage.house() {
        Ok(house) => house,
        Err(why) => {
            drop(tell.try_send(Err(why.into())));
            return parts;
        }
    };
    let grown = Queue::<Grown>::unbounded();
    let (shared, show, done) = (Rc::clone(&house), grown.clone(), grown.clone());
    drop(house.aside(async move {
        let show = Box::new(move |data| drop(show.put(Grown::Data(data), WhenFull::Refuse)));
        let data = look(shared, asked, show, true).await;
        drop(done.put(Grown::End(data), WhenFull::Refuse));
    }));
    let cancel = cancel.clone();
    drop(house.aside(async move {
        loop {
            let Ok(next) = until(&cancel, grown.get()).await else {
                drop(tell.try_send(Err(Stop::Cancelled)));
                return;
            };
            match next {
                Grown::Data(data) => {
                    if !matches!(until(&cancel, tell.send(Ok(data))).await, Ok(Ok(()))) {
                        return;
                    }
                }
                Grown::End(data) => {
                    drop(until(&cancel, tell.send(data.map_err(Stop::from))).await);
                    return;
                }
            }
        }
    }));
    parts
}

/// The facts about one thing of which it is known already how to search for it and what its articles are called (`named`).
pub(crate) async fn named<S: Homes>(stage: &Rc<S>, query: String, wiki: Value, ask: String, cancel: &Cancel) -> Result<Object, Stop> {
    let house = stage.house()?;
    let told = {
        let shared = Rc::clone(&house);
        house.aside(async move { facts_of(&shared, &query, wiki, &ask).await })
    };
    awaited(told, cancel).await
}

async fn facts_of(house: &Rc<House>, query: &str, wiki: Value, ask: &str) -> Result<Object, Fail> {
    let written = wiki.as_object().cloned().ok_or_else(|| fail("AttributeError"))?;
    let plan = discreet(object([("web", json!([query])), ("wiki", wiki), ("see", json!({}))]), ask, &Object::new())?;
    let mut books = Vec::new();
    for (lang, title) in plan.get("wiki").and_then(Value::as_object).into_iter().flatten() {
        let Some(title) = title.as_str().filter(|title| !title.is_empty()) else { continue };
        let (shared, lang_, title, ask_) = (Rc::clone(house), lang.clone(), title.to_owned(), ask.to_owned());
        books.push((lang.clone(), house.aside(async move { wikipedia(&shared, &lang_, &title, &ask_).await })));
    }
    let queries: Vec<String> = list(&plan, "web").iter().filter_map(Value::as_str).map(str::to_owned).collect();
    let web = (!queries.is_empty()).then(|| {
        let shared = Rc::clone(house);
        house.aside(async move { Ok::<_, Fail>(shared.web.sources(&queries, &[], 450, 8).await?) })
    });
    let end = house.clock.mono() + NAMED_PATIENCE;
    let mut late = 0usize;
    let mut read = HashMap::new();
    for (lang, job) in books {
        match house.within(end - house.clock.mono(), job).await {
            Ok(page) => {
                if let Some(page) = page {
                    read.insert(lang, page);
                }
            }
            Err(Fail::Other(kind)) if kind == "TimeoutError" => late = late.saturating_add(1),
            Err(why) => sys::report(format_args!("lookup: an encyclopedia failed: {why}")),
        }
    }
    let mut pages = Vec::new();
    if let Some(job) = web {
        match house.within(end - house.clock.mono(), job).await {
            Ok(found) => pages = found,
            Err(Fail::Other(kind)) if kind == "TimeoutError" => late = late.saturating_add(1),
            Err(why) => sys::report(format_args!("lookup: web failed: {why}")),
        }
    }
    let today = house.now()?.date();
    let found = lookup::named(query, written, ask, today, |lang, _, _| read.get(lang).cloned(), |_| std::mem::take(&mut pages))?;
    let mut kinds: Vec<&str> = found.keys().map(String::as_str).filter(|key| *key != "now").collect();
    kinds.sort_unstable();
    let kinds = if kinds.is_empty() { "nothing".to_owned() } else { kinds.join(", ") };
    sys::report(format_args!("lookup: {kinds} of something known by its name, {late} too late"));
    Ok(found)
}

async fn wikipedia(house: &House, lang: &str, title: &str, about: &str) -> Result<Option<Object>, Fail> {
    Ok(match house.web.wikipedia(lang, title, about).await? {
        Some(page) => match serde_json::to_value(page)? {
            Value::Object(page) => Some(page),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => return Err(fail("TypeError")),
        },
        None => None,
    })
}

async fn news(house: &House, topic: &str) -> Result<Value, Fail> {
    Ok(serde_json::to_value(house.web.news(topic).await?)?)
}

/// Every number of a text, however it is punctuated; a pattern that fails finds none.
fn figures(text: &str) -> BTreeSet<String> {
    lookup::figures(text).unwrap_or_else(|why| {
        sys::report(format_args!("lookup: figures: {}", why.name()));
        BTreeSet::new()
    })
}

fn bare(text: &str) -> String {
    let stripped: Result<String, Fail> = (|| Ok(re!(r"\W").sub("", text)?))();
    text::lower(&stripped.unwrap_or_default())
}

fn all_numbers(text: &str, pattern: Result<&Re, Fail>) -> Vec<String> {
    let found = pattern.and_then(|pattern| {
        Ok(pattern.finditer(text)?.iter().map(|found| found.group(found.groups().min(1)).unwrap_or("").to_owned()).collect())
    });
    found.unwrap_or_default()
}

/// Which pages a line cites, counted from 1.
fn cited(written: &str, pages: usize) -> Vec<usize> {
    all_numbers(written, (|| Ok(re!(r"\d+")))())
        .iter()
        .filter_map(|n| num::int_of(n).ok())
        .filter_map(|n| usize::try_from(n).ok())
        .filter(|n| 0 < *n && *n <= pages)
        .map(|n| n.saturating_sub(1))
        .collect()
}

/// The lines a model writes of the sources, each checked against them as it comes.
struct Digest<'a> {
    query: &'a str,
    pages: &'a [Page],
    known: Vec<BTreeSet<String>>,
    /// What "yesterday" in a source may be written as.
    days: BTreeSet<String>,
    year: i16,
    most: usize,
    goods: bool,
    many: bool,
    said: BTreeSet<String>,
    first: (String, String),
    silent: bool,
    products: Vec<String>,
}

impl Digest<'_> {
    fn backing(&self, value: &str) -> usize {
        self.pages.iter().filter(|page| page.text.contains(value)).count()
    }

    fn within(&self, needed: &BTreeSet<String>, at: usize) -> bool {
        self.known.get(at).is_some_and(|known| needed.is_subset(known))
    }

    /// One line; true when enough has been said.
    fn line(&mut self, fields: &[&str], report: &dyn Fn(&str, Value)) -> bool {
        match fields {
            // its true photo is fetched, so it has to be one that a source names
            ["P", name, ..] => {
                let short = bare(name);
                let new = !self.products.iter().any(|product| bare(product) == short);
                let named =
                    !short.is_empty() && self.pages.iter().any(|page| bare(&format!("{} {}", page.title, page.text)).contains(&short));
                if self.goods && self.products.len() < CUT_AT_MOST && new && named {
                    self.products.push((*name).to_owned());
                    report("products", Value::from(*name));
                }
            }
            ["M", missing, ..] => {
                if self.said.is_empty() {
                    self.silent = false;
                    report("not_found", Value::from(*missing));
                }
            }
            ["D", what, one, by_one, other, by_other, cites, ..] => {
                let (a, b) = (figures(one), figures(other));
                let sides = cited(cites, self.pages.len());
                let held = |figures: &BTreeSet<String>| sides.iter().any(|n| self.within(figures, *n));
                if a.difference(&b).next().is_some() && b.difference(&a).next().is_some() && held(&a) && held(&b) {
                    let says = json!([{"value": one, "source": by_one}, {"value": other, "source": by_other}]);
                    report("contradictions", json!({"what": what, "says": says}));
                }
            }
            ["S", value, cites, ..] if self.many => return self.fact("", value, "", "", cites, report),
            ["F", what, value, at, rest @ ..] => {
                let by = rest.first().copied().unwrap_or("");
                let cites = rest.get(1).copied().unwrap_or("");
                return self.fact(what, value, at, by, cites, report);
            }
            _ => {}
        }
        false
    }

    fn fact(&mut self, what: &str, value: &str, at: &str, by: &str, cites: &str, report: &dyn Fn(&str, Value)) -> bool {
        let same = (|| Ok::<_, Fail>(re!(r"\W").sub("", value)?))().unwrap_or_default();
        if self.said.contains(&same) || self.said.len() == self.most {
            return true; // it begins to repeat itself, or to tell more than was asked
        }
        let cited = cited(cites, self.pages.len());
        let needed = figures(value);
        let speaks = |n: usize| {
            self.pages.get(n).is_some_and(|page| lookup::speaks_of(&format!("{} {}", page.title, page.text), value).unwrap_or(false))
        };
        let true_to = cited.iter().copied().find(|n| self.within(&needed, *n) && (!needed.is_empty() || speaks(*n))).or_else(|| {
            (0..self.pages.len()).find(|n| {
                if needed.is_empty() { self.pages.get(*n).is_some_and(|page| page.text.contains(value)) } else { self.within(&needed, *n) }
            })
        });
        let Some((true_to, page)) = true_to.filter(|_| !value.is_empty()).and_then(|n| Some((n, self.pages.get(n)?))) else {
            sys::report(format_args!("lookup: dropped, not in its source"));
            return false;
        };
        // the publisher was named for another page than the one that says so
        let by = if cited.contains(&true_to) { by } else { "" };
        if needed.is_empty()
            && !self.said.is_empty()
            && diff::ratio(what, &self.first.0, true) > 0.85
            && self.backing(value).saturating_mul(3) <= self.backing(&self.first.1)
        {
            sys::report(format_args!("lookup: dropped, one source against many")); // a joke, a story or a wiki gone wrong
            return false;
        }
        let year = (|| Ok::<_, Fail>(re!(r"\b(?:19|20)\d\d\b").search(at)?.and_then(|found| found.group(0))))().unwrap_or(None);
        if let Some(year) = year
            && found((|| Ok(re!(r"\d월 \d+일")))(), self.query)
            && year != self.year.to_string()
            && !all_numbers(self.query, (|| Ok(re!(r"(\d{4})년")))()).iter().any(|named| named == year)
        {
            sys::report(format_args!("lookup: dropped, the same day of another year"));
            return false;
        }
        if self.said.is_empty() {
            self.first = (what.to_owned(), value.to_owned());
        }
        self.said.insert(same);
        if what.is_empty() {
            report("steps", json!({"step": value, "source": page.name}));
            return false;
        }
        let dated = figures(at);
        let old = dated.is_empty() || !dated.iter().all(|d| self.within(&BTreeSet::from([d.clone()]), true_to) || self.days.contains(d));
        // then it is as old as its page, unless it speaks of a later year than that
        let at = if old {
            let written = format!("{} {what} {value}", self.query);
            let from = text::slice_chars(&page.date, None, Some(4));
            let later = all_numbers(&written, (|| Ok(re!(r"(?:19|20)\d\d")))()).iter().any(|y| *y > from);
            if later { "" } else { page.date.as_str() }
        } else {
            at
        };
        let mut fact = object([
            ("what", Value::from(what)),
            ("value", Value::from(value)),
            ("at", Value::from(at)),
            ("source", Value::from(if by.is_empty() { page.name.as_str() } else { by })),
        ]);
        if !by.is_empty() && page.name != "네이버" {
            fact.insert("site".to_owned(), Value::from(page.name.as_str()));
        }
        report("facts", Value::Object(fact));
        false
    }
}

/// Facts with time and source; each is reported the moment it is written and found true to its source.
async fn web(house: &House, query: &str, plan: &Object, ask: &str, model: &str, report: &dyn Fn(&str, Value)) -> Result<(), Fail> {
    let mut pages = house.web.pages(query).await?;
    pages.retain(|page| !page.text.is_empty());
    if said_in(plan, "care").is_some() && pages.iter().any(|page| !blog(&page.name)) {
        pages.retain(|page| !blog(&page.name));
    }
    pages.truncate(8);
    if pages.is_empty() {
        return Err(fail("RuntimeError")); // no search answered
    }
    let about = format!("{query} {ask}");
    for page in &mut pages {
        let room = if page.name == "네이버" { 2200 } else { 1200 };
        // no page may begin another one: "[2] yna.co.kr" is how a source is announced below
        let text = lookup::passages(&page.text, &about, room)?;
        page.text = re!(r"(?m)^\[(?=\d+\])").sub("(", &text)?;
    }
    let today = house.now()?;
    let mut days = String::new();
    for back in [0, -1, -2] {
        days.push_str(&today.add_days(back)?.strftime("%m %d ")?);
    }
    let goods = said_in(plan, "goods").is_some();
    let most = if said_in(plan, "many").is_some() { 7 } else { 4 };
    let sources: Vec<String> = pages
        .iter()
        .enumerate()
        .map(|(i, page)| format!("[{}] {} | {} | {}\n{}", i.saturating_add(1), page.name, page.title, page.date, page.text))
        .collect();
    let question = format!(
        "Now: {}\n\n{}\n\nThe person asked: {ask}\nYour part of it, and nothing else: {query}\nAt most {most} lines{}.",
        today.strftime("%Y-%m-%d %H:%M")?,
        sources.join("\n\n"),
        if goods { ", and the P lines before them" } else { "" }
    );
    let mut digest = Digest {
        query,
        known: pages.iter().map(|page| figures(&format!("{} {} {}", page.title, page.date, page.text))).collect(),
        pages: &pages,
        days: figures(&days),
        year: today.date().year(),
        most,
        goods,
        many: said_in(plan, "many").is_some(),
        said: BTreeSet::new(),
        first: (String::new(), String::new()),
        silent: true,
        products: Vec::new(),
    };
    let fast = house.choice.chosen("fast").map_err(|why| Fail::Other(why.to_string()))?;
    house.models.said(&[&fast, model], lookup::DIGEST, &question, 600, DEADLINE, |fields| digest.line(fields, report)).await?;
    if digest.silent && digest.said.is_empty() && digest.products.is_empty() {
        report("not_found", Value::from(query));
    }
    Ok(())
}

fn column<'t>(tab: &'t Tab, name: &str) -> Result<&'t Value, Fail> {
    tab.row.get(name).ok_or_else(|| fail("IndexError"))
}

fn moved(house: &House, tab: &Tab) -> Result<String, Fail> {
    Ok(house.at_wall(real(column(tab, "updated_at")?)?)?.strftime("%m-%d %H:%M")?)
}

fn state(status: &Value) -> Option<&'static str> {
    STATES.iter().find(|(key, _)| status.as_str() == Some(*key)).map(|(_, words)| *words)
}

/// What the sessions on the workstation do, did and wait for, from the observer's log, in plain words.
async fn rex_sessions(house: &House, ask: &str, model: &str, grow: &dyn Fn(&Object)) -> Result<Option<Object>, Fail> {
    let path = house.at.work_log.clone();
    let since = house.clock.wall() - 3.0 * 86_400.0;
    let tabs = sys::blocking(move || work_log::recent(&path, since))
        .await
        .map_err(|_why| fail("RuntimeError"))?
        .map_err(|why| fail(why.as_python().0))?;
    let Some(first) = tabs.first() else { return Ok(None) };
    let mut sheet = Vec::with_capacity(tabs.len());
    for (i, tab) in tabs.iter().enumerate() {
        let said = |name| Ok::<_, Fail>(value::str(column(tab, name)?));
        let status = column(tab, "status")?;
        let past = tab.past.iter().map(words).collect::<Result<Vec<_>, _>>()?.join(" / ");
        sheet.push(format!(
            "[{i}] {} {} | {} / {} | 목표: {} | 지금: {} | 다음: {} | 질문: {} | 지난 일: {}",
            moved(house, tab)?,
            state(status).map_or_else(|| value::str(status), str::to_owned),
            said("session_label")?,
            said("title")?,
            said("goal")?,
            said("doing")?,
            said("next_step")?,
            said("waiting_question")?,
            text::slice_chars(&past, None, Some(500))
        ));
    }
    let mut work = Vec::new();
    let seen_at = Value::from(moved(house, first)?);
    let line = |fields: &[&str]| {
        let written = fields.first().copied().unwrap_or("").trim_matches(['[', ']']);
        let tab = text::isdecimal(written).then(|| num::int_of(written).ok()).flatten();
        let tab = tab.and_then(|n| usize::try_from(n).ok()).and_then(|n| tabs.get(n));
        let (Some(tab), true) = (tab, fields.len() >= 3) else { return false };
        let part = |at: usize| fields.get(at).copied().unwrap_or("");
        let item: Result<Object, Fail> = (|| {
            let status = column(tab, "status")?;
            let mut decide = part(4);
            if status.as_str() != Some("waiting_user") && !value::truthy(column(tab, "waiting_question")?) {
                decide = "";
            }
            let stands = if decide.is_empty() { state(status).unwrap_or("쉬는 중") } else { "결정을 기다림" };
            let mut item = object([
                ("name", Value::from(part(1))),
                ("state", Value::from(stands)),
                ("what", Value::from(part(2))),
                ("next", Value::from(part(3))),
                ("to_decide", Value::from(decide)),
                ("last_moved", Value::from(moved(house, tab)?)),
            ]);
            item.retain(|_, value| value::truthy(value));
            Ok(item)
        })();
        match item {
            Ok(item) => {
                work.push(Value::Object(item));
                grow(&object([("seen_at", seen_at.clone()), ("work", Value::Array(work.clone()))]));
            }
            Err(why) => sys::report(format_args!("lookup: a session: {why}")),
        }
        false
    };
    let quick = house.choice.chosen("fast").map_err(|why| Fail::Other(why.to_string()))?;
    let other = if model.is_empty() { quick.as_str() } else { model };
    let question = format!("지금: {}\n묻는 것: {ask}\n\n{}", house.now()?.strftime("%m-%d %H:%M")?, sheet.join("\n"));
    house.models.said(&[&quick, other], lookup::WORK, &question, 600, DEADLINE, line).await?;
    Ok((!work.is_empty()).then(|| object([("seen_at", seen_at), ("work", Value::Array(work))])))
}

/// Keeps the picture at `url` in the materials under `key`, unless it is there.
async fn fetch_photo(house: &House, url: String, key: &str) -> Result<(), Fail> {
    let file = house.at.materials.join(key);
    let there = {
        let file = file.clone();
        sys::blocking(move || file.is_file()).await.map_err(|_why| fail("RuntimeError"))?
    };
    if !there {
        let picture = fetched(url, &[]).await?;
        // a key with a slash names a folder that is not there
        if key.contains('/') {
            return Err(fail("OSError"));
        }
        sys::blocking(move || sys::replace_file(&file, 0o644, &picture)).await.map_err(|_why| fail("RuntimeError"))??;
    }
    Ok(())
}

/// The player page itself says whether this video may start on our address.
async fn playable(house: Rc<House>, video: Value) -> Result<bool, Fail> {
    let id = value::str(get(&video, "videoId")?);
    let origin = text::quote_plus(&house.at.stage_url).replace('+', "%20");
    let referer = format!("{}/", house.at.stage_url);
    let page = fetched(format!("https://www.youtube.com/embed/{id}?origin={origin}"), &[("Referer", &referer)]).await?;
    let page = velody_out::net::utf8_ignore(&page);
    Ok(re!(r#"previewPlayabilityStatus\\?":\{\\?"status\\?":\\?"OK"#).search(&page)?.is_some())
}

/// Videos for a query whose owners allow playback inside other pages, best first.
pub(crate) async fn youtube(house: &Rc<House>, query: &str) -> Result<Vec<Value>, Fail> {
    let version = format!("2.{}.00.00", DateTime::from_timestamp(house.clock.wall())?.strftime("%Y%m%d")?);
    let body = json!({"query": query, "context": {"client": {"clientName": "WEB", "clientVersion": version, "hl": "ko", "gl": "KR"}}});
    let found = json_of("https://www.youtube.com/youtubei/v1/search?prettyPrint=false".to_owned(), &[], Some(&body)).await?;
    let mut films = Vec::new();
    for video in lookup::videos_in(&found) {
        // without a length it is a live broadcast
        if some(video, "lengthText")?.is_some() {
            films.push(video.clone());
        }
    }
    films.truncate(10);
    let checks: Vec<_> = films
        .into_iter()
        .map(|video| {
            let shared = Rc::clone(house);
            (video.clone(), house.aside(playable(shared, video)))
        })
        .collect();
    let mut out = Vec::new();
    for (video, check) in checks {
        let shown = async {
            if !house.within(5.0, check).await? {
                return Ok(None);
            }
            let id = value::str(get(&video, "videoId")?);
            let key = format!("yt-{id}");
            fetch_photo(house, format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"), &format!("{key}.jpg")).await?;
            Ok::<_, Fail>(Some(key))
        };
        let key = match shown.await {
            Ok(Some(key)) => key,
            Ok(None) => continue,
            Err(why) => {
                get(&video, "videoId")?;
                sys::report(format_args!("lookup: a video: {why}"));
                continue;
            }
        };
        let text_of = |name| {
            let runs = get(get(&video, name)?, "runs")?;
            Ok::<_, Fail>(get(&*nth(runs, 0)?, "text")?.clone())
        };
        let age = match some(&video, "publishedTimeText")? {
            Some(written) => soft(written, "simpleText")?.cloned().unwrap_or(Value::Null),
            None => Value::Null,
        };
        out.push(Value::Object(object([
            ("key", Value::from(key)),
            ("kind", Value::from("video")),
            ("of", text_of("title")?),
            ("by", text_of("ownerText")?),
            ("length", get(get(&video, "lengthText")?, "simpleText")?.clone()),
            ("age", age),
            ("source", Value::from("YouTube")),
        ])));
        if out.len() == 4 {
            break;
        }
    }
    Ok(out)
}

async fn photos(house: &House, ko: &str, en: &str, free: bool, product: bool) -> Result<Vec<Value>, Fail> {
    let found = house.others.photos(en.to_owned(), ko.to_owned(), free, product).await?;
    found
        .into_iter()
        .map(|mut photo| {
            photo.as_object_mut().ok_or_else(|| fail("TypeError"))?.insert("kind".to_owned(), Value::from("photo"));
            Ok(photo)
        })
        .collect()
}

/// The best true photo of something that is sold, without its background. One: the screen shows one of each product.
async fn product_photos(house: &House, ko: &str, en: &str) -> Result<Vec<Value>, Fail> {
    let Some(mut photo) = photos(house, ko, en, false, true).await?.into_iter().next() else { return Ok(Vec::new()) };
    let key = house.others.cut(words(get(&photo, "key")?)?.to_owned()).await?;
    photo.as_object_mut().ok_or_else(|| fail("TypeError"))?.insert("key".to_owned(), Value::from(key));
    Ok(vec![photo])
}

async fn solid(house: &House, ko: &str, en: &str) -> Result<Vec<Value>, Fail> {
    let Some(model) = house.others.solid(en.to_owned(), ko.to_owned()).await? else { return Ok(Vec::new()) };
    let model: lookup::LibraryModel = serde_json::from_value(Value::Object(model))?;
    sys::report(format_args!("lookup: 3D model {} by a library", model.key));
    lookup::solid(Some(model))?.into_iter().map(|solid| Ok(serde_json::to_value(solid)?)).collect()
}

/// The thing in this picture, made into 3D by the maker; nothing when it is not made.
async fn made_of(house: &House, picture: &Value, name: &str) -> Result<Vec<Value>, Fail> {
    let source = words(get(picture, "key")?)?.to_owned();
    let Some(key) = house.others.order(source).await? else { return Ok(Vec::new()) };
    let making = house.others.making(&house.at.materials.join(&key));
    let order = if making { lookup::Order::Making(key) } else { lookup::Order::Ready(key) };
    let picture = picture.as_object().ok_or_else(|| fail("AttributeError"))?;
    lookup::made_of(picture, name, |_| Ok(Some(order)))?.into_iter().map(|solid| Ok(serde_json::to_value(solid)?)).collect()
}

/// The photos of the thing to be seen, on their way; more than one part of the answer waits for them.
#[derive(Default)]
struct Pictures {
    here: Cancel,
    found: RefCell<Option<Result<Vec<Value>, Fail>>>,
}

impl Pictures {
    async fn result(&self) -> Result<Vec<Value>, Fail> {
        self.here.cancelled().await;
        self.found.borrow().clone().unwrap_or_else(|| Err(fail("RuntimeError")))
    }
}

fn joined(name: &Value) -> Result<String, Fail> {
    Ok(text::split(words(name)?).concat())
}

/// What he wants to see in 3D. What he points at, or the picture of the thing that he has before him, is what is made into it;
/// without one a true model from a library, and without that the photograph that is found now is made.
async fn in_three(
    house: &Rc<House>,
    ask: &str,
    names: (&str, &str),
    have: &Object,
    shown: &Value,
    found: Option<&Pictures>,
) -> Result<Vec<Value>, Fail> {
    let held = match said_in(have, "materials") {
        Some(held) => each(held)?,
        None => Vec::new(),
    };
    // the model that plans spaces a name now so and now so
    let wanted: Vec<String> = [names.0, names.1].iter().filter(|n| !n.is_empty()).map(|n| text::split(n).concat()).collect();
    let named = |m: &Value| -> Result<bool, Fail> {
        let of = match some(m, "of")? {
            Some(of) => joined(of)?,
            None => String::new(),
        };
        Ok(wanted.contains(&of))
    };
    let shown = each(shown)?;
    let kind = |m: &Value| Ok::<_, Fail>(get(m, "kind")?.clone());
    let mut there = Vec::new();
    let mut solids = Vec::new();
    for m in &held {
        if kind(m)? == "solid" {
            solids.push(m);
            if get(m, "key")? == shown.first().map_or(&Value::from(""), |key| key) {
                there.push(m.as_ref().clone());
            }
        }
    }
    let pointed = points(ask);
    if let Some(first) = there.first()
        && (wanted.is_empty() || named(first)? || pointed)
    {
        return Ok(there); // it stands there in 3D already
    }
    let mut photographs: Vec<(&Value, &Value)> = Vec::new();
    for m in &held {
        if kind(m)? == "photo" {
            let key = get(m, "key")?;
            match photographs.iter_mut().find(|(known, _)| *known == key) {
                Some((_, photo)) => *photo = m,
                None => photographs.push((key, m)),
            }
        }
    }
    let mut mine = Vec::new();
    for (key, photo) in &photographs {
        if named(photo)? {
            mine.push(*key);
        }
    }
    let mut key = shown.iter().map(AsRef::as_ref).find(|k| mine.contains(k)).cloned().unwrap_or_else(|| Value::from(""));
    let mut pictures = Vec::new();
    for shown in &shown {
        if !shown.as_str().ok_or_else(|| fail("AttributeError"))?.ends_with(".glb") {
            pictures.push(shown.as_ref());
        }
    }
    let unnamed = names.0.is_empty() && names.1.is_empty();
    if !value::truthy(&key)
        && let Some(first) = pictures.first()
        && (unnamed || pointed)
    {
        key = (*first).clone();
    }
    if !value::truthy(&key) {
        let mut kept = Vec::new();
        for m in &solids {
            if named(m)? {
                kept.push(Value::clone(m));
            }
        }
        if !kept.is_empty() {
            return Ok(kept);
        }
        key = mine.first().map_or_else(|| Value::from(""), |key| (*key).clone());
    }
    let called = if names.0.is_empty() { names.1 } else { names.0 };
    let have_key = value::truthy(&key);
    if have_key {
        let picture = photographs.iter().find(|(known, _)| **known == key).map_or_else(|| json!({"key": key}), |(_, m)| (*m).clone());
        let made = made_of(house, &picture, called).await?;
        if !made.is_empty() {
            return Ok(made);
        }
    }
    if unnamed {
        return Ok(Vec::new());
    }
    // a slow search of the libraries goes on by itself; the answer does not wait for it
    let library = {
        let (shared, ko, en) = (Rc::clone(house), names.0.to_owned(), names.1.to_owned());
        house.aside(async move { solid(&shared, &ko, &en).await })
    };
    match house.within(LIBRARY_S, library).await {
        Ok(true_models) if !true_models.is_empty() => return Ok(true_models),
        Ok(_) => {}
        Err(Fail::Other(kind)) if kind == "TimeoutError" => {}
        Err(why) => return Err(why),
    }
    let new = match found {
        Some(found) if !have_key => found.result().await?.into_iter().next(),
        _ => None,
    };
    match new.filter(value::truthy) {
        Some(new) => made_of(house, &new, called).await,
        None => Ok(Vec::new()),
    }
}

/// A part of the data for what is to be seen in 3D; why it is not done is said, for he would take it for a fault.
async fn three(
    house: &Rc<House>,
    ask: &str,
    names: (&str, &str),
    have: &Object,
    shown: &Value,
    found: Option<&Pictures>,
) -> Result<Object, Fail> {
    match in_three(house, ask, names, have, shown, found).await {
        Ok(materials) => Ok(object([("materials", Value::Array(materials))])),
        Err(Fail::Person) => Ok(object([("cannot", Value::from("실제 사람의 사진은 3D로 만들지 않는다"))])),
        Err(why) => Err(why),
    }
}

/// One part of the answer on its way; `done` once it has been merged.
struct Waiting {
    label: String,
    done: bool,
}

struct State {
    data: Object,
    lost: Vec<Value>,
    answered: BTreeSet<String>,
    closed: bool,
    /// The latest that a true photo may come.
    until: f64,
    waiting: Vec<Waiting>,
    took: Vec<(String, f64)>,
}

/// One look-up under way.
struct Gathering {
    house: Rc<House>,
    ask: String,
    model: String,
    plan: Object,
    location: Option<Value>,
    have: Object,
    said: String,
    t0: f64,
    state: RefCell<State>,
    changed: Notify,
    show: Box<dyn Fn(Object)>,
}

impl Gathering {
    fn in_3d(&self) -> bool {
        self.house.phrases.in_3d(&self.ask)
    }

    /// The data as it stands. Sources differ, and whoever reads this believes the first: what the web says today, then the
    /// encyclopedia that knows the subject better.
    fn snapshot(&self, state: &State) -> Object {
        let made = self.in_3d()
            && state
                .data
                .get("materials")
                .and_then(Value::as_array)
                .is_some_and(|m| m.iter().any(|m| m.get("kind") == Some(&json!("solid"))));
        let missing: Vec<Value> = state.lost.iter().filter(|what| !(made && what.as_str().is_some_and(three_d))).cloned().collect();
        let korea = self.plan.get("wiki").and_then(|wiki| wiki.get("of")) == Some(&json!("korea"));
        let books = if korea { ["encyclopedia", "encyclopedia_en"] } else { ["encyclopedia_en", "encyclopedia"] };
        let mut found = Object::new();
        for key in std::iter::once("web").chain(books) {
            if let Some(value) = state.data.get(key) {
                found.insert(key.to_owned(), value.clone());
            }
        }
        for (key, value) in &state.data {
            found.insert(key.clone(), value.clone());
        }
        if !missing.is_empty() {
            found.insert("not_found".to_owned(), Value::Array(missing));
        }
        found
    }

    fn merge(&self, part: Object, label: &str) -> Result<(), Fail> {
        let shown = {
            let mut state = self.state.borrow_mut();
            if state.closed {
                return Ok(());
            }
            for (key, value) in part {
                if key == "not_found" {
                    let named: Vec<Value> = each(&value)?.into_iter().filter(|v| value::truthy(v)).map(|v| v.into_owned()).collect();
                    state.lost.extend(named);
                    continue;
                }
                if !value::truthy(&value) {
                    if !label.is_empty() {
                        state.lost.push(Value::from(label));
                    }
                } else if key == "materials" {
                    add_materials(&mut state.data, &value)?;
                } else if key == "weather" && state.took.iter().any(|(taken, _)| taken == "weather") {
                    // several places or days at once
                    let before = state.data.get("weather").ok_or_else(|| fail("KeyError"))?.clone();
                    let mut several = if let Value::Array(several) = before { several } else { vec![before] };
                    several.push(value);
                    state.data.insert(key.clone(), Value::Array(several));
                } else {
                    state.data.insert(key.clone(), value);
                }
                if !state.took.iter().any(|(taken, _)| *taken == key) {
                    let seconds = self.house.clock.mono() - self.t0;
                    state.took.push((key, seconds));
                }
            }
            let mut shown = self.snapshot(&state);
            let pending: Vec<Value> =
                state.waiting.iter().filter(|w| !w.done && !w.label.is_empty()).map(|w| Value::from(w.label.as_str())).collect();
            shown.insert("pending".to_owned(), Value::Array(pending));
            shown
        };
        (self.show)(shown);
        Ok(())
    }

    fn merged(&self, part: Object, label: &str) {
        if let Err(why) = self.merge(part, label) {
            sys::report(format_args!("lookup: a part could not be put in: {why}"));
        }
    }

    /// Starts `work`, whose part of the answer is put in when it is there.
    fn start(self: &Rc<Self>, label: String, work: Later<Result<Option<Object>, Fail>>) {
        let at = {
            let mut state = self.state.borrow_mut();
            state.waiting.push(Waiting { label: label.clone(), done: false });
            state.waiting.len().saturating_sub(1)
        };
        let shared = Rc::clone(self);
        drop(self.house.aside(async move {
            let part = work.await.unwrap_or_else(|why| {
                sys::report(format_args!("lookup: a part failed: {why}"));
                Some(object([("not_found", json!([label]))]))
            });
            if let Some(part) = part.filter(|part| !part.is_empty()) {
                shared.merged(part, &label);
            }
            if let Some(waiting) = shared.state.borrow_mut().waiting.get_mut(at) {
                waiting.done = true;
            }
            shared.changed.notify_one();
        }));
    }

    /// Something the digest of a search has written.
    fn report(self: &Rc<Self>, kind: &str, found: Value) {
        match kind {
            "products" => {
                if said_in(&self.plan, "see").is_none() {
                    // the one thing that was asked about has its photos already
                    self.seek(found.as_str().unwrap_or(""));
                }
            }
            "not_found" => self.merged(object([("not_found", Value::Array(vec![found]))]), ""),
            _ => {
                let facts = {
                    let mut state = self.state.borrow_mut();
                    let facts = state.data.entry("web").or_insert_with(|| json!({}));
                    let list = facts.as_object_mut().map(|facts| facts.entry(kind).or_insert_with(|| json!([])));
                    match list.and_then(Value::as_array_mut) {
                        Some(list) => list.push(found),
                        None => return sys::report(format_args!("lookup: the web part is no list of its kind")),
                    }
                    facts.clone()
                };
                self.merged(object([("web", facts)]), "");
            }
        }
    }

    /// The true photo of a product that the search has just named.
    fn seek(self: &Rc<Self>, name: &str) {
        let label = format!("{name} 사진");
        {
            let mut state = self.state.borrow_mut();
            if state.closed {
                return;
            }
            let Some(goods) = state.data.get_mut("goods").and_then(Value::as_array_mut) else {
                return sys::report(format_args!("lookup: the goods are no list"));
            };
            if goods.iter().any(|known| known.as_str() == Some(name)) || goods.len() >= CUT_AT_MOST {
                return;
            }
            goods.push(Value::from(name));
            state.answered.insert(label.clone()); // nobody has asked for it: one that has no photo is not missed
            state.until = self.house.clock.mono() + PHOTO_PATIENCE;
        }
        let (house, name) = (Rc::clone(&self.house), name.to_owned());
        self.start(
            label,
            Box::pin(async move {
                let found = product_photos(&house, &name, "").await?;
                Ok((!found.is_empty()).then(|| object([("materials", Value::Array(found))])))
            }),
        );
    }

    /// For what its own source does not have.
    async fn from_web(self: Rc<Self>, query: String) -> Result<(), Fail> {
        if said_in(&self.plan, "web").is_some() {
            return Ok(());
        }
        let shared = Rc::clone(&self);
        web(&self.house, &query, &self.plan, &self.ask, &self.model, &move |kind, found| shared.report(kind, found)).await
    }

    /// The sums and values of the plan.
    async fn worth(self: Rc<Self>) -> Result<Option<Object>, Fail> {
        let missed = Rc::new(RefCell::new(Vec::new()));
        let mut elsewhere: Elsewhere = if said_in(&self.plan, "web").is_some() {
            let missed = Rc::clone(&missed);
            Box::new(move |query| {
                missed.borrow_mut().push(Value::from(query));
                Box::pin(std::future::ready(Ok(())))
            })
        } else {
            let shared = Rc::clone(&self);
            Box::new(move |query| {
                let shared = Rc::clone(&shared);
                Box::pin(async move { Ok(shared.from_web(query).await?) })
            })
        };
        let told = format!("{}\n{}\n{}", self.ask, self.said, num::json_dumps(&Value::Object(self.have.clone()), false, false, false));
        let held: Vec<Value> = match said_in(&self.have, "money") {
            Some(held) => each(held)?.into_iter().map(|v| v.into_owned()).collect(),
            None => Vec::new(),
        };
        let mut out =
            sources::money(&self.house, list(&self.plan, "money"), list(&self.plan, "calc"), &mut elsewhere, &told, &held).await?;
        // what is being searched for anyway is not missing yet
        let mut all = missed.take();
        all.extend(out.get("not_found").and_then(Value::as_array).into_iter().flatten().cloned());
        let queries = list(&self.plan, "web");
        all.retain(|missed| {
            let missed = value::str(missed);
            let about = missed.strip_suffix(" 가격").unwrap_or(&missed);
            !queries.iter().filter_map(Value::as_str).any(|query| query.contains(about))
        });
        out.insert("not_found".to_owned(), Value::Array(all));
        Ok(Some(out))
    }
}

fn add_materials(data: &mut Object, value: &Value) -> Result<(), Fail> {
    let new = each(value)?;
    let mut old: Vec<Value> = match data.get("materials") {
        Some(old) => each(old)?.into_iter().map(|v| v.into_owned()).collect(),
        None => Vec::new(),
    };
    let mut solid = false;
    for m in &new {
        solid = solid || get(m, "kind")? == "solid";
    }
    if solid {
        // the one he wants now takes the place of the one before
        let mut others = Vec::with_capacity(old.len());
        for m in old {
            if get(&m, "kind")? != "solid" {
                others.push(m);
            }
        }
        old = others;
    }
    let mut keys = Vec::with_capacity(old.len());
    for m in &old {
        keys.push(get(m, "key")?.clone());
    }
    for m in new {
        if !keys.contains(get(&m, "key")?) {
            old.push(m.into_owned());
        }
    }
    data.insert("materials".to_owned(), Value::Array(old));
    Ok(())
}

/// A job: the name the boss would understand if it fails, and the work, which gives its part of the data.
type Job = (String, Later<Result<Option<Object>, Fail>>);

fn part(key: &'static str, work: impl Future<Output = Result<Value, Fail>> + 'static) -> Later<Result<Option<Object>, Fail>> {
    Box::pin(async move { Ok(Some(object([(key, work.await?)]))) })
}

/// What the plan asks for. `shown`: which pictures stand on the screen; `None` when nothing to look at is fetched.
fn jobs(gathering: &Rc<Gathering>, here: &Value, shown: Option<&Value>, late: Option<oneshot::Sender<Value>>) -> Result<Vec<Job>, Fail> {
    let (house, plan) = (&gathering.house, &gathering.plan);
    let mut jobs: Vec<Job> = Vec::new();
    // the phone knows better where it is than the name of its quarter does
    let there = |name: &str| if name.is_empty() || here.as_str() == Some(name) { String::new() } else { name.to_owned() };
    let titles: Vec<(String, String)> = plan
        .get("wiki")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(lang, _)| matches!(lang.as_str(), "ko" | "en"))
        .filter_map(|(lang, title)| Some((lang.clone(), title.as_str().filter(|title| !title.is_empty())?.to_owned())))
        .collect();
    for (at, (lang, title)) in titles.into_iter().enumerate() {
        let gathering = Rc::clone(gathering);
        let label = format!("{title} 백과사전");
        let work: Later<_> = Box::pin(async move {
            if let Some(page) = wikipedia(&gathering.house, &lang, &title, &gathering.ask).await? {
                let key = if lang == "ko" { "encyclopedia" } else { "encyclopedia_en" };
                return Ok(Some(object([(key, Value::Object(page))])));
            }
            if at == 0 {
                // one search is enough for both languages, and not with his own words: they are for nobody else
                gathering.from_web(title).await?;
            }
            Ok(None)
        });
        jobs.push((label, work));
    }
    if let Some(topic) = plan.get("news") {
        let (house, topic) = (Rc::clone(house), words(topic)?.to_owned());
        jobs.push(("뉴스".to_owned(), part("news", async move { news(&house, &topic).await })));
    }
    for weather in list(plan, "weather") {
        let place = there(name_of(weather, "place"));
        let day = name_of(weather, "day").to_owned();
        let label = text::strip(&format!("{place} 날씨")).to_owned();
        let (house, location) = (Rc::clone(house), gathering.location.clone());
        jobs.push((
            label,
            part("weather", async move { Ok(Value::Object(sources::weather(&house, location.as_ref(), &place, &day).await?)) }),
        ));
    }
    if said_in(plan, "money").is_some() || said_in(plan, "calc").is_some() {
        jobs.push(("시세와 계산".to_owned(), Box::pin(Rc::clone(gathering).worth())));
    }
    if let Some(way) = said_in(plan, "route") {
        let (from, to) = (there(name_of(way, "from")), there(name_of(way, "to")));
        let (house, location) = (Rc::clone(house), gathering.location.clone());
        jobs.push((
            "가는 길".to_owned(),
            part("route", async move { Ok(Value::Object(sources::route(&house, from, to, location).await?)) }),
        ));
    }
    if let Some(what) = said_in(plan, "near") {
        let what = words(what)?.to_owned();
        let label = format!("가까운 {what}");
        let (house, location) = (Rc::clone(house), gathering.location.clone());
        jobs.push((label, part("nearby", async move { Ok(Value::Object(sources::nearby(&house, &what, location.as_ref()).await?)) })));
    }
    if let Some(place) = plan.get("map") {
        let place = there(words(place)?);
        let (house, location) = (Rc::clone(house), gathering.location.clone());
        jobs.push(("지도".to_owned(), Box::pin(async move { Ok(Some(sources::chart(&house, &place, location).await?)) })));
    }
    if said_in(plan, "work").is_some() {
        let gathering = Rc::clone(gathering);
        jobs.push((
            "작업 기록".to_owned(),
            part("own_work", async move {
                let grow = |out: &Object| gathering.merged(object([("own_work", Value::Object(out.clone()))]), "");
                let out = rex_sessions(&gathering.house, &gathering.ask, &gathering.model, &grow).await?;
                Ok(out.map_or(Value::Null, Value::Object))
            }),
        ));
    }
    if let Some(video) = said_in(plan, "video") {
        let (house, video) = (Rc::clone(house), words(video)?.to_owned());
        jobs.push(("영상".to_owned(), part("materials", async move { Ok(Value::Array(youtube(&house, &video).await?)) })));
    }
    // its form is the answer: nobody has to ask for it to stand there
    let formed = shown.filter(|_| !gathering.in_3d() && said_in(plan, "shape").is_some());
    let shown = shown.filter(|_| gathering.in_3d());
    let asked_three = |names: (String, String), shown: Value, found: Option<Rc<Pictures>>| -> Later<Result<Option<Object>, Fail>> {
        let gathering = Rc::clone(gathering);
        Box::pin(async move {
            let part = three(&gathering.house, &gathering.ask, (&names.0, &names.1), &gathering.have, &shown, found.as_deref()).await?;
            Ok(Some(part))
        })
    };
    if let Some(see) = said_in(plan, "see") {
        let (ko, en) = (name_of(see, "ko").to_owned(), name_of(see, "en").to_owned());
        let pictures = Rc::new(Pictures::default());
        {
            let (house, ko, en, pictures) = (Rc::clone(house), ko.clone(), en.clone(), Rc::clone(&pictures));
            let goods = said_in(plan, "goods").is_some();
            drop(gathering.house.aside(async move {
                let found = if goods { product_photos(&house, &ko, &en).await } else { photos(&house, &ko, &en, true, false).await };
                *pictures.found.borrow_mut() = Some(found);
                pictures.here.cancel();
            }));
        }
        let waited = Rc::clone(&pictures);
        jobs.push((format!("{ko} 사진"), part("materials", async move { Ok(Value::Array(waited.result().await?)) })));
        if let Some(shown) = shown {
            let called = if ko.is_empty() { &en } else { &ko };
            jobs.push((format!("{called} 3D 모델"), asked_three((ko.clone(), en), shown.clone(), Some(pictures))));
        } else if let Some(shown) = formed {
            let (gathering, shown) = (Rc::clone(gathering), shown.clone());
            jobs.push((
                String::new(),
                part("materials", async move {
                    // a ready model, or one made from its photo; a real person stays a photo, unsaid
                    let mut told = three(&gathering.house, &gathering.ask, (&ko, &en), &gathering.have, &shown, Some(&pictures)).await?;
                    let models = told.shift_remove("materials").unwrap_or_else(|| json!([]));
                    if let Some(late) = late.filter(|_| gathering.state.borrow().closed) {
                        drop(late.send(models));
                        return Ok(json!([]));
                    }
                    Ok(models)
                }),
            ));
        } else {
            // whether there is a true one is seen by the finder, not guessed by the plan; only who asked for it is told when not
            let house = Rc::clone(house);
            jobs.push((String::new(), part("materials", async move { Ok(Value::Array(solid(&house, &ko, &en).await?)) })));
        }
    } else if let Some(shown) = shown {
        if points(&gathering.ask) || said_in(plan, "web").is_none() && said_in(plan, "wiki").is_none() {
            // "이거 3D로": it is what is on the screen, and nobody has to name it
            jobs.push(("3D 모델".to_owned(), asked_three((String::new(), String::new()), shown.clone(), None)));
        } else {
            // nobody has said of what: he hears that there is none
            jobs.push(("3D 모델".to_owned(), part("materials", std::future::ready(Ok(json!([]))))));
        }
    }
    Ok(jobs)
}

/// The sky over the phone is asked for most; it costs nothing to have it ready.
async fn warm(house: Rc<House>, location: Option<Value>) {
    let done = async {
        let (lat, lon) = sources::whereabouts(&house, location.as_ref(), 3).await?;
        sources::sky(&house, &Value::from(lat), &Value::from(lon)).await
    };
    if let Err(why) = done.await {
        sys::report(format_args!("lookup: no sky yet: {why}"));
    }
}

/// What is to be fetched, as the model that plans sees it.
async fn plan_of(house: &House, ask: &str, model: &str, have: &Object, said: &str, here: &str) -> Result<Object, Fail> {
    let end = house.clock.mono() + PLAN_PATIENCE;
    let question = lookup::plan_question(ask, have, said, here, house.now()?)?;
    let fast = house.choice.chosen("fast").map_err(|why| Fail::Other(why.to_string()))?;
    // the fast one decides: its first word comes in 0.25 s
    let both: [&str; 2] = [&fast, model];
    for names in [both.as_slice(), &[model]] {
        let raw = house.models.said(names, lookup::PLAN, &question, 500, end - house.clock.mono(), |_| false).await?;
        if let Some(plan) = lookup::planned(&raw) {
            return Ok(plan);
        }
        sys::report(format_args!("lookup: no plan in {} characters", raw.chars().count()));
    }
    Err(fail("RuntimeError"))
}

/// The data kept for a follow-up, and what the plan says to drop of it.
fn carried(have: &Object, plan: &Object, in_3d: bool) -> Result<Object, Fail> {
    let queries = said_in(plan, "web").is_some();
    let see = plan.get("see").and_then(Value::as_object).filter(|see| !see.is_empty());
    let mut data = if said_in(plan, "follows").is_some() { have.clone() } else { Object::new() };
    data.retain(|key, _| {
        !matches!(key.as_str(), "not_found" | "cannot")
            && key != if queries { "web" } else { "" }
            && key != if queries || see.is_some() { "goods" } else { "" }
    });
    // its names: the screen shows their true photos in this order, and paints no picture
    if said_in(plan, "goods").is_some() {
        let named = plan.get("see").map(|see| [name_of(see, "ko"), name_of(see, "en")]);
        let named = named.into_iter().flatten().find(|name| !name.is_empty());
        let goods = match named {
            Some(named) => json!([named]),
            None => data.get("goods").cloned().unwrap_or_else(|| json!([])),
        };
        data.insert("goods".to_owned(), goods);
    }
    if plan.contains_key("map") && data.shift_remove("map").is_some_and(|map| value::truthy(&map)) {
        // another one is on its way
        let materials = match data.get("materials") {
            Some(materials) => each(materials)?.into_iter().map(|v| v.into_owned()).collect(),
            None => Vec::new(),
        };
        let mut kept = Vec::with_capacity(materials.len());
        for m in materials {
            if get(&m, "kind")? != "map" {
                kept.push(m);
            }
        }
        data.insert("materials".to_owned(), Value::Array(kept));
    }
    if let Some(see) = see {
        if in_3d {
            data.shift_remove("map"); // a map would lie over the whole screen
        }
        let materials = match data.shift_remove("materials") {
            Some(materials) => each(&materials)?.into_iter().map(|v| v.as_object().cloned()).collect::<Option<Vec<_>>>(),
            None => Some(Vec::new()),
        };
        let materials = materials.ok_or_else(|| fail("TypeError"))?;
        let kept: Vec<Value> = lookup::still_meant(&materials, see, in_3d)?.into_iter().cloned().map(Value::Object).collect();
        if !kept.is_empty() {
            data.insert("materials".to_owned(), Value::Array(kept));
        }
    }
    Ok(data)
}

/// The last two questions before this one.
fn asked_before(have: &Object) -> Result<Vec<Value>, Fail> {
    let Some(asked) = said_in(have, "asked") else { return Ok(Vec::new()) };
    if !asked.is_array() && !asked.is_string() {
        return Err(fail("TypeError"));
    }
    let asked = each(asked)?;
    let skip = asked.len().saturating_sub(2);
    Ok(asked.into_iter().skip(skip).map(|v| v.into_owned()).collect())
}

/// `_look`
async fn look(house: Rc<House>, asked: LookUp, show: Box<dyn Fn(Object)>, streaming: bool) -> Result<Object, Fail> {
    let LookUp { ask, model, have, location, said, guests, facts_only, ahead } = asked;
    let t0 = house.clock.mono();
    let mut have = have.unwrap_or_default();
    // which pictures stand on the screen; only the 3D maker asks
    let shown = have.shift_remove("on_screen").unwrap_or_else(|| json!([]));
    drop(house.aside(warm(Rc::clone(&house), location.clone())));
    let here = {
        let (shared, location) = (Rc::clone(&house), location.clone());
        house.aside(async move {
            let (lat, lon) = sources::whereabouts(&shared, location.as_ref(), 3).await?;
            sources::place_name(&shared, &Value::from(lat), &Value::from(lon)).await
        })
    };
    let here = house.within(1.0, here).await.unwrap_or_else(|why| {
        // the plan does without; whatever needs the place will say so
        sys::report(format_args!("lookup: whereabouts unknown: {why}"));
        Value::from("")
    });
    let mut lost = Vec::new();
    let here_said = if value::truthy(&here) { value::str(&here) } else { String::new() };
    let planned = async {
        let wish = plan_of(&house, &ask, &model, &have, &said, &here_said).await?;
        let wished = list(&wish, "web").len();
        let plan = discreet(wish, &ask, &have)?;
        Ok::<_, Fail>((list(&plan, "web").len() < wished, plan))
    };
    let mut plan = match planned.await {
        Ok((shortened, plan)) => {
            if shortened {
                lost.push(Value::from(ask.as_str()));
            }
            plan
        }
        Err(why) => {
            // nobody understood the question: that is said, and nothing that is known is lost
            sys::report(format_args!("lookup: no plan: {why}"));
            lost.push(Value::from(ask.as_str()));
            lookup::shaped(object([("follows", Value::Bool(true))]))
        }
    };
    if guests && plan.shift_remove("work").is_some_and(|work| value::truthy(&work)) {
        lost.push(Value::from("작업 기록"));
    }
    if facts_only {
        for key in ["video", "map", "song", "goods"] {
            plan.shift_remove(key);
        }
        plan.insert("see".to_owned(), json!({}));
    }
    let planned_in = house.clock.mono() - t0;
    if let Some(song) = said_in(&plan, "song") {
        return Ok(object([("song", song.clone())]));
    }
    if ahead && plan.contains_key("map") {
        // it is thrown away in any case, and its tiles would tell a stranger's server where he is
        return Ok(object([("map", json!({}))]));
    }
    let in_3d = house.phrases.in_3d(&ask);
    if in_3d && !facts_only && said_in(&plan, "see").is_none() && !points(&ask) {
        // the plan forgets it now and then
        let see: Object = plan
            .get("wiki")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(k, _)| matches!(k.as_str(), "ko" | "en"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        plan.insert("see".to_owned(), Value::Object(see));
    }
    let now = house.clock.mono();
    let gathering = Rc::new(Gathering {
        house: Rc::clone(&house),
        state: RefCell::new(State {
            data: Object::new(),
            lost,
            answered: BTreeSet::new(),
            closed: false,
            // the latest that a true photo may come: its background goes after it has been found, and that takes a moment more
            until: if said_in(&plan, "see").is_some() { now + PHOTO_PATIENCE } else { 0.0 },
            waiting: Vec::new(),
            took: Vec::new(),
        }),
        ask,
        model,
        plan,
        location,
        have,
        said,
        t0,
        changed: Notify::new(),
        show,
    });
    let automatic =
        streaming && !in_3d && !facts_only && said_in(&gathering.plan, "shape").is_some() && said_in(&gathering.plan, "see").is_some();
    let (give, late) = oneshot::channel();
    let jobs = jobs(&gathering, &here, (!facts_only).then_some(&shown), automatic.then_some(give))?;
    let mut data = carried(&gathering.have, &gathering.plan, in_3d)?;
    if automatic {
        data.insert("shape".into(), true.into());
    }
    data.insert("now".to_owned(), Value::from(house.now()?.strftime("%Y-%m-%d %H:%M (%a)")?));
    let mut asked_all = if said_in(&gathering.plan, "follows").is_some() { asked_before(&gathering.have)? } else { Vec::new() };
    asked_all.push(Value::from(gathering.ask.as_str()));
    data.insert("asked".to_owned(), Value::Array(asked_all));
    gathering.state.borrow_mut().data = data;
    let thing_until = if in_3d && !facts_only { house.clock.mono() + THING_PATIENCE } else { 0.0 };
    for (label, work) in jobs {
        gathering.start(label, work);
    }
    for query in list(&gathering.plan, "web") {
        let query = words(query)?.to_owned();
        let shared = Rc::clone(&gathering);
        let label = query.clone();
        gathering.start(
            label,
            Box::pin(async move {
                let told = {
                    let (shared, query) = (Rc::clone(&shared), query.clone());
                    move |kind: &str, found: Value| {
                        if kind != "products" {
                            // a name alone does not answer it
                            shared.state.borrow_mut().answered.insert(query.clone());
                        }
                        shared.report(kind, found);
                    }
                };
                web(&shared.house, &query, &shared.plan, &shared.ask, &shared.model, &told).await?;
                Ok(None)
            }),
        );
    }
    let end = (t0 + DEADLINE).max(house.clock.mono() + LEAST);
    let mut done = loop {
        let patience = {
            let mut state = gathering.state.borrow_mut();
            let left: Vec<&Waiting> = state.waiting.iter().filter(|w| !w.done).collect();
            // it and the photo it is made from; nothing else is waited for so long
            let thing = left.iter().any(|w| w.label.ends_with("3D 모델") || w.label.ends_with("사진"));
            let patience = end.max(state.until).max(if thing { thing_until } else { 0.0 }) - house.clock.mono();
            if left.is_empty() || patience <= 0.0 {
                let missed: Vec<Value> = left
                    .iter()
                    .filter(|w| !w.label.is_empty() && !state.answered.contains(&w.label))
                    .map(|w| Value::from(w.label.as_str()))
                    .collect();
                state.closed = true;
                state.lost.extend(missed);
                break gathering.snapshot(&state);
            }
            patience
        };
        // a wake by a part that is in, or the end of the patience: both are looked into again above
        let _either = house.clock.timeout(patience, gathering.changed.notified()).await;
    };
    if automatic {
        finish_shape(&house.clock, &mut done, late, &*gathering.show).await?;
    }
    let state = gathering.state.borrow();
    let took: Vec<String> = state.took.iter().map(|(key, seconds)| format!("{key} {seconds:.1}")).collect();
    let among = if guests { " among others" } else { "" };
    sys::report(format_args!(
        "lookup: {:.1}s (plan {planned_in:.1}s){among}, at={}, {} lost",
        house.clock.mono() - t0,
        took.join(", "),
        state.lost.len()
    ));
    Ok(done)
}

/// Only the model order survives the ordinary deadline. A closed sender means it already merged or failed.
pub(super) async fn finish_shape(
    clock: &velody_serve::Clock,
    done: &mut Object,
    mut late: oneshot::Receiver<Value>,
    show: &dyn Fn(Object),
) -> Result<(), Fail> {
    let models = match late.try_recv() {
        Ok(models) => Some(models),
        Err(oneshot::error::TryRecvError::Closed) => None,
        Err(oneshot::error::TryRecvError::Empty) => {
            let mut early = done.clone();
            early.insert("pending".into(), json!([]));
            show(early);
            clock.timeout(LATE_SOLID_S, late).await.ok().and_then(Result::ok)
        }
    };
    if let Some(models) = models.filter(value::truthy) {
        add_materials(done, &models)?;
    }
    Ok(())
}
