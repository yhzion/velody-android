//! Lesson scripts, paper boards and their presentation.
use crate::figures::{
    draw::draw,
    figure::{Bind, Figure},
    shapes::{Fault, LabelTarget, Part, PartShape, Value as FigureValue},
};
use crate::py::{
    date::DateTime,
    num,
    re::{Flags, Re},
    text, value,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

const BRANCHES: i64 = 10;
const MARK: &str = r"\{\s*(\w+)\s*\|([^{}|]*)\}";
const NUMBER: &str = r"(?<![\d.,])(\d[\d,]*(?:\.\d+)?)\s?(조(?!각)|억|만(?!큼|한)|천(?!천))?";
const SPOKEN_SUM: &str = r"(\d[\d,.]*\d|\d)((?:\s*(?:더하기|빼기|곱하기|나누기)\s*(?:\d[\d,.]*\d|\d))+)\s*(?:은|는|이|가|을|를|하면|이면|면)\s*(?:딱\s*|약\s*)?(\d[\d,.]*\d|\d)";
macro_rules! pattern {
    ($p:expr) => {{
        static RE: LazyLock<Option<Re>> = LazyLock::new(|| Re::new($p, Flags::EMPTY).ok());
        RE.as_ref()
    }};
}
fn speak(s: &str) -> String {
    static PATTERNS: LazyLock<Option<crate::phrases::Patterns>> = LazyLock::new(|| crate::phrases::Patterns::load().ok());
    PATTERNS.as_ref().map_or_else(|| s.to_owned(), |p| p.spoken(s))
}
fn matches(re: Option<&Re>, s: &str) -> bool {
    re.is_some_and(|r| r.search(s).is_ok_and(|v| v.is_some()))
}
fn full(re: Option<&Re>, s: &str) -> bool {
    re.is_some_and(|r| r.fullmatch(s).is_ok_and(|v| v.is_some()))
}

#[derive(Debug)]
pub enum Error {
    Value,
    Key,
    Division,
    Type,
    Fault(Fault),
}
impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}
type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Line {
    pub n: i64,
    pub say: String,
    pub marks: Vec<(usize, String)>,
}
pub fn line(n: i64, written: &str) -> Line {
    let mut say = String::new();
    let mut at = 0;
    let mut marks = Vec::new();
    for m in pattern!(MARK).and_then(|r| r.finditer(written).ok()).unwrap_or_default() {
        if let (Some((lo, hi)), Some(name), Some(words)) = (m.byte_span(0), m.group(1), m.group(2)) {
            say.push_str(written.get(at..lo).unwrap_or_default());
            say.push_str(words);
            marks.push((name, words));
            at = hi;
        }
    }
    say.push_str(written.get(at..).unwrap_or_default());
    let spoken = speak(&say);
    let mut placed = Vec::new();
    let mut start = 0;
    for (name, words) in marks {
        let words = speak(words);
        if let Some(at) = spoken.get(start..).and_then(|s| s.find(&words)) {
            start = start.saturating_add(at);
            placed.push((spoken.get(..start).unwrap_or_default().chars().count(), name.to_owned()));
        }
    }
    Line { n, say: spoken, marks: placed }
}

pub fn numbers(s: &str) -> Result<Vec<(f64, f64)>> {
    pattern!(NUMBER)
        .ok_or(Error::Value)?
        .finditer(s)
        .map_err(|_err| Error::Value)?
        .into_iter()
        .map(|m| {
            let unit = match m.group(2) {
                Some("조") => 1e12,
                Some("억") => 1e8,
                Some("만") => 1e4,
                Some("천") => 1e3,
                _ => 1.0,
            };
            let digits = m.group(1).unwrap_or_default().replace(',', "");
            let v = num::float_of(&digits).map_err(|_err| Error::Value)?;
            let fraction = digits.split_once('.').map_or(0, |(_, s)| s.chars().count());
            let slack = if unit > 1.0 || digits.contains('.') {
                0.5 * unit * 10_f64.powi(i32::try_from(fraction).unwrap_or(i32::MAX).saturating_neg())
            } else if v > 20.0 {
                0.5
            } else {
                1e-6
            };
            Ok((v * unit, slack))
        })
        .collect()
}

pub fn worth(s: &str) -> Result<Option<f64>> {
    if !full(pattern!(r"[\d\s.+*/()-]+"), s) || !matches(pattern!(r"\d"), s) {
        return Ok(None);
    }
    match Figure::new().value(s) {
        Ok(v) => Ok(v.as_float()),
        Err(Fault::Wrong(_)) => Ok(None),
        Err(fault @ Fault::Other(_, _)) => Err(fault.into()),
    }
}
fn sum_matches(s: &str) -> Result<Vec<crate::py::re::Match<'_>>> {
    pattern!(SPOKEN_SUM).ok_or(Error::Value)?.finditer(s).map_err(|_err| Error::Value)
}
pub fn sums_wrong(s: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for m in sum_matches(s)? {
        let expression = format!("{}{}", m.group(1).unwrap_or_default(), m.group(2).unwrap_or_default())
            .replace("더하기", "+")
            .replace("빼기", "-")
            .replace("곱하기", "*")
            .replace("나누기", "/")
            .replace(',', "");
        let result = worth(&expression)?;
        let (said, slack) = numbers(m.group(3).unwrap_or_default())?.into_iter().next().ok_or(Error::Value)?;
        if let Some(v) = result
            && (v - said).abs() > slack.max(1e-6)
        {
            out.push(format!("\"{}\" is not so, it is {}", m.group(0).unwrap_or_default(), num::general(v, 6)));
        }
    }
    Ok(out)
}
fn ununit(s: &str) -> &str {
    text::strip(s).trim_end_matches(|c| matches!(c, '가'..='힣' | 'a'..='z' | 'A'..='Z' | '°' | '%' | '㎡'))
}
pub fn sides(s: &str) -> Result<Vec<Option<f64>>> {
    let mut plain = String::new();
    for c in s.chars() {
        match c {
            '²' => plain.push_str("**2"),
            '³' => plain.push_str("**3"),
            '×' | '·' => plain.push('*'),
            '÷' => plain.push('/'),
            '−' | '–' => plain.push('-'),
            ',' => {}
            c => plain.push(c),
        }
    }
    ununit(&plain).split(['=', '≈']).map(|s| worth(ununit(s))).collect()
}
pub fn agrees(s: &str, v: f64) -> Result<bool> {
    Ok(numbers(s)?.into_iter().any(|(n, slack)| (n - v).abs() <= slack.max(1e-6)))
}

pub type Object = Map<String, Value>;
fn get<'a>(o: &'a Object, k: &str) -> &'a Value {
    o.get(k).unwrap_or(&Value::Null)
}
fn fallback<'a>(o: &'a Object, k: &str) -> &'a str {
    get(o, k).as_str().unwrap_or_default()
}
fn words_or_empty(v: &Value) -> String {
    if value::truthy(v) { value::str(v) } else { String::new() }
}
fn items(v: &Value) -> Result<Vec<Value>> {
    if !value::truthy(v) {
        return Ok(Vec::new());
    }
    match v {
        Value::Array(v) => Ok(v.clone()),
        Value::Object(v) => Ok(v.keys().cloned().map(Value::String).collect()),
        Value::String(v) => Ok(v.chars().map(|c| Value::String(c.to_string())).collect()),
        Value::Null | Value::Number(_) | Value::Bool(_) => Err(Error::Type),
    }
}
pub fn mistakes(ask: &Object) -> Result<Vec<Object>> {
    Ok(items(get(ask, "mistakes"))?
        .into_iter()
        .filter_map(|v| match v {
            Value::Object(o) => Some(o),
            Value::Null | Value::Number(_) | Value::Bool(_) | Value::String(_) | Value::Array(_) => None,
        })
        .take(6)
        .collect())
}
pub fn branches(step: &Object) -> Result<Vec<String>> {
    let Some(ask) = get(step, "ask").as_object().filter(|o| !o.is_empty()) else {
        return Ok(Vec::new());
    };
    let mut out = vec![words_or_empty(get(ask, "right")), words_or_empty(get(ask, "else"))];
    out.extend(mistakes(ask)?.iter().map(|m| words_or_empty(get(m, "say"))));
    Ok(out)
}

pub struct Script {
    pub raw: Object,
    pub facts: String,
    pub size: (i64, i64),
    pub steps: Vec<Object>,
    pub figure: Figure,
    pub lines: BTreeMap<i64, Line>,
    pub faults: Vec<(i64, String)>,
    pub known: Vec<f64>,
    pub truths: BTreeMap<i64, Option<f64>>,
    pub worked: BTreeMap<i64, Vec<(String, Worked)>>,
    pub svg: String,
    pub acts: BTreeMap<i64, Vec<FigureValue>>,
}
pub enum Worked {
    Value(FigureValue),
    Wrong(String),
}
impl Script {
    pub fn new(raw: Object, facts: String, size: (i64, i64)) -> Result<Self> {
        let steps = items(get(&raw, "steps"))?
            .into_iter()
            .filter_map(|s| match s {
                Value::Object(o) if get(&o, "say").is_string() => Some(o),
                Value::Object(_) | Value::Null | Value::Number(_) | Value::Bool(_) | Value::String(_) | Value::Array(_) => None,
            })
            .collect::<Vec<_>>();
        let mut figure = Figure::new();
        let mut lines = BTreeMap::new();
        let mut truths = BTreeMap::new();
        let mut worked = BTreeMap::new();
        let known = numbers(&facts)?.into_iter().map(|(v, _)| v).collect();
        for (k, step) in (1_i64..).zip(&steps) {
            for v in items(get(step, "board"))? {
                figure.add(&value::str(&v), k);
            }
            let claims = items(get(step, "claims"))?
                .into_iter()
                .map(|v| {
                    let claim = value::str(&v);
                    let work = work_out(&mut figure, &claim)?;
                    Ok((claim, work))
                })
                .collect::<Result<_>>()?;
            worked.insert(k, claims);
            if let Some(ask) = get(step, "ask").as_object() {
                let truth = match work_out(&mut figure, &value::str(get(ask, "about")))? {
                    Worked::Value(v) => v.as_float(),
                    Worked::Wrong(_) => None,
                };
                truths.insert(k, truth);
            }
            let n = k.saturating_mul(BRANCHES);
            lines.insert(n, line(n, fallback(step, "say")));
            for (i, said) in (1_i64..).zip(branches(step)?) {
                let n = n.saturating_add(i);
                lines.insert(n, line(n, &said));
            }
        }
        let mut faults: Vec<_> = figure.faults.iter().map(|(k, why)| (*k, format!("board: {why}"))).collect();
        let (svg, acts, lost) = draw(&figure, size.0, size.1)?;
        let acts = acts.into_iter().map(|(k, v)| (k.saturating_mul(BRANCHES), v)).collect();
        faults.extend(
            lost.into_iter()
                .map(|(k, what)| (k, format!("there is no free place on the board for \"{what}\"; name less or use fewer words"))),
        );
        if !(3..=9).contains(&steps.len()) {
            faults.push((0, format!("{} steps; 5 to 8 are wanted", steps.len())));
        }
        let mut script = Self { raw, facts, size, steps, figure, lines, faults, known, truths, worked, svg, acts };
        for (k, step) in (1_i64..).zip(&script.steps) {
            script.faults.extend(script.check(k, step)?);
        }
        Ok(script)
    }
    pub fn check(&self, k: i64, step: &Object) -> Result<Vec<(i64, String)>> {
        let mut faults = Vec::new();
        let mut fault = |why| faults.push((k, why));
        let mut here = self.known.clone();
        here.extend(self.figure.numbers().iter().filter_map(FigureValue::as_float));
        for v in items(get(step, "claims"))? {
            here.extend(numbers(&value::str(&v))?.into_iter().map(|(v, _)| v));
        }
        for (claim, v) in self.worked.get(&k).ok_or(Error::Key)? {
            match v {
                Worked::Wrong(why) => fault(format!("claim {claim}: {why}")),
                Worked::Value(FigureValue::Bool(true)) => {}
                Worked::Value(FigureValue::Float(v)) => fault(format!("claim {claim}: it is not so, it comes to {}", num::general(*v, 6))),
                Worked::Value(
                    FigureValue::None
                    | FigureValue::Bool(false)
                    | FigureValue::Int(_)
                    | FigureValue::Str(_)
                    | FigureValue::Complex(_)
                    | FigureValue::List(_)
                    | FigureValue::Tuple(_)
                    | FigureValue::Shape(_),
                ) => fault(format!("claim {claim}: it is not so")),
            }
        }
        for said in self.lines.values().filter(|l| l.n.checked_div_euclid(BRANCHES) == Some(k)) {
            if said.say.is_empty() {
                fault("a sentence is missing".into());
                continue;
            }
            for (_, name) in &said.marks {
                if self.figure.seen(name, k).is_empty() {
                    fault(format!("\"{}\" points at {name}, which does not stand on the board in this step", said.say));
                }
            }
            let length = said.say.chars().count();
            if length > 110 {
                fault(format!("\"{}...\" has {length} characters; at most 80", said.say.chars().take(40).collect::<String>()));
            }
            for why in sums_wrong(&said.say)? {
                fault(why);
            }
            let mut results = Vec::new();
            for m in sum_matches(&said.say)? {
                results.push(numbers(m.group(3).unwrap_or_default())?.into_iter().next().ok_or(Error::Value)?.0);
            }
            for (v, slack) in numbers(&said.say)? {
                if !here.iter().chain(&results).any(|n| (v - n).abs() <= slack || (v / 100.0 - n).abs() < 1e-9) {
                    fault(format!("\"{}\" says {}, which is neither on the board nor in the sources", said.say, num::general(v, 10)));
                }
            }
        }
        let ask = get(step, "ask").as_object();
        let main = self.lines.get(&k.saturating_mul(BRANCHES)).ok_or(Error::Key)?;
        let count = i64::try_from(self.steps.len()).unwrap_or(i64::MAX);
        if main.marks.is_empty() {
            fault("this step points at nothing on the board".into());
        }
        if ask.is_none() {
            if k == count.saturating_sub(1) {
                fault("the step before the last has to give him a task of his own, with \"ask\"".into());
            } else if k > 1 && matches(pattern!(r"(?:얼마|몇)[^.?!]*\?"), &main.say) {
                fault("it asks him for a number without \"ask\", so nobody waits for his answer".into());
            }
        }
        for part in self.figure.parts.iter().filter(|p| p.first.0 == k) {
            self.check_label(part, &mut fault, &here)?;
        }
        if let Some(ask) = ask {
            self.check_ask(k, ask, &mut fault)?;
        } else if k.saturating_add(1) < count
            && self
                .steps
                .get(usize::try_from(k).map_err(|_err| Error::Key)?)
                .is_some_and(|s| !value::truthy(get(s, "board")) && !value::truthy(get(s, "ask")))
        {
            faults.push((k.saturating_add(1), "nothing happens on the board in this step".into()));
        }
        Ok(faults)
    }
    fn check_label(&self, part: &Part, fault: &mut impl FnMut(String), here: &[f64]) -> Result<()> {
        let PartShape::Label(label) = &part.shape else {
            return Ok(());
        };
        let text = &label.text;
        let worths = sides(text)?.into_iter().flatten().collect::<Vec<_>>();
        if worths.len() > 1
            && worths.iter().copied().fold(f64::NEG_INFINITY, f64::max) - worths.iter().copied().fold(f64::INFINITY, f64::min)
                > 0.01 * worths.iter().map(|v| v.abs()).fold(0.0, f64::max)
        {
            fault(format!("the words \"{text}\" are a calculation that does not come out"));
        }
        let target = match &label.target {
            LabelTarget::Point(p) => FigureValue::Complex(*p),
            LabelTarget::Shape(s) => FigureValue::Shape(s.clone()),
        };
        let measures = self.figure.measures(&target);
        let mut own: Vec<_> =
            if target.as_shape().is_some() { measures.iter().filter_map(|(_, v)| v.as_float()).collect() } else { Vec::new() };
        if target.as_shape().is_some_and(|s| s.is_polygon()) {
            let area = self.figure.do_area(&Bind { pos: std::slice::from_ref(&target), kw: &[] }).ok().and_then(|v| v.as_float());
            for p in &self.figure.parts {
                if let PartShape::Shape(s) = &p.shape
                    && s.is_tiles()
                    && p.scene == part.scene
                {
                    let v = FigureValue::Shape(s.clone());
                    let bind = Bind { pos: std::slice::from_ref(&v), kw: &[] };
                    if self.figure.do_area(&bind).ok().and_then(|v| v.as_float()).zip(area).is_some_and(|(a, b)| (a - b).abs() < 1e-6)
                        && let Some(count) = self.figure.do_count(&bind).ok().and_then(|v| v.as_float())
                    {
                        own.push(count);
                    }
                }
            }
        }
        if matches(pattern!(r"\d\s*[a-zA-Z]|[a-zA-Z]\s*[\d²³]"), text) {
            return Ok(());
        }
        let single = worths.len() == 1
            && full(pattern!(r"\D*[\d,.]+\D*"), text)
            && (!text.contains('°') || measures.iter().any(|(k, _)| k == "degrees"));
        for (v, slack) in if single { worths.into_iter().map(|w| (w, 0.005 * w.abs() + 1e-6)).collect() } else { numbers(text)? } {
            let known = here.iter().any(|n| (v - n).abs() <= slack);
            if !own.is_empty() && !own.iter().any(|n| (v - n).abs() <= slack) {
                if known && (!single || target.as_shape().is_some_and(|s| s.is_cell_mark() || s.is_bar() || s.is_arrow())) {
                    continue;
                }
                let measures = measures
                    .iter()
                    .filter_map(|(k, v)| v.as_float().map(|v| format!("{k} {}", num::general(v, 4))))
                    .collect::<Vec<_>>()
                    .join(", ");
                fault(format!("the words \"{text}\" do not agree with what is measured there: {measures}"));
            } else if own.is_empty() && !known {
                fault(format!("the number in \"{text}\" is neither on the board nor in the sources"));
            }
        }
        Ok(())
    }
    fn check_ask(&self, k: i64, ask: &Object, fault: &mut impl FnMut(String)) -> Result<()> {
        let Some(truth) = *self.truths.get(&k).ok_or(Error::Key)? else {
            fault(format!("\"about\": {} is no measure of the board", value::str(get(ask, "about"))));
            return Ok(());
        };
        let shown = num::general(truth, 6);
        let choices = items(get(ask, "choices"))?;
        let mut right = false;
        if (2..=4).contains(&choices.len()) {
            for c in choices {
                if agrees(&value::str(&c), truth)? {
                    right = true;
                    break;
                }
            }
        }
        if !right {
            fault(format!("the right answer is {shown}; it has to be one of 2 to 4 choices"));
        }
        if usize::try_from(k).ok() == Some(self.steps.len()) {
            fault("nobody tells him the answer: the last step gives it and asks nothing".into());
        }
        for p in &self.figure.parts {
            if p.first.0 <= k
                && k < p.last.0
                && let PartShape::Label(label) = &p.shape
            {
                for w in sides(&label.text)?.into_iter().flatten() {
                    if agrees(&num::general(w, 6), truth)? {
                        fault(format!("the answer {shown} stands on the board already (\"{}\") while he is asked for it", label.text));
                        break;
                    }
                }
            }
        }
        for mistake in mistakes(ask)? {
            let answer = value::str(get(&mistake, "answer"));
            if agrees(&answer, truth)? {
                fault(format!("{answer} is the right answer, no mistake"));
            }
        }
        Ok(())
    }
    pub fn told(&self) -> Result<Vec<String>> {
        (1_i64..)
            .zip(&self.steps)
            .map(|(k, step)| {
                let n = k.saturating_mul(BRANCHES);
                let said = |offset| self.lines.get(&n.saturating_add(offset)).map(|s| s.say.as_str()).ok_or(Error::Key);
                let board = self.figure.told(k).into_iter().map(|row| format!("  {row}")).collect::<Vec<_>>().join("\n");
                let claims = items(get(step, "claims"))?.iter().map(value::str).collect::<Vec<_>>().join("; ");
                let rests = items(get(step, "rests"))?.iter().map(value::str).collect::<Vec<_>>().join(", ");
                let mut row = format!(
                    "Step {k}. She says: \"{}\"\nOn the board, in this order:\n{}\nWorked out and true: {}\nRests on: {rests}",
                    said(0)?,
                    if board.is_empty() { "  nothing new" } else { &board },
                    if claims.is_empty() { "none" } else { &claims }
                );
                if let Some(ask) = get(step, "ask").as_object() {
                    let truth = self.truths.get(&k).ok_or(Error::Key)?.map_or_else(|| "None".into(), num::float_str);
                    row.push_str(&format!("\nHe answers. Right is {truth}. Then she says: \"{}\"", said(1)?));
                    for (i, m) in (3_i64..).zip(mistakes(ask)?) {
                        row.push_str(&format!("\nIf he says {}: \"{}\"", value::str(get(&m, "answer")), said(i)?));
                    }
                    row.push_str(&format!("\nFor any other answer: \"{}\"", said(2)?));
                }
                Ok(row)
            })
            .collect()
    }
    pub fn without(&self, bad: &BTreeSet<i64>) -> Result<Object> {
        without(&self.raw, &self.steps, &self.faults, bad)
    }
}
pub fn without(raw: &Object, steps_in: &[Object], faults: &[(i64, String)], bad: &BTreeSet<i64>) -> Result<Object> {
    let mut steps = Vec::new();
    let mut waiting = Vec::new();
    for (k, step) in (1_i64..).zip(steps_in) {
        let broken: BTreeSet<_> = faults
            .iter()
            .filter(|(at, why)| *at == k && why.starts_with("board: "))
            .filter_map(|(_, why)| why.split(": ").nth(1))
            .collect();
        waiting.extend(
            items(get(step, "board"))?
                .into_iter()
                .filter(|s| !broken.contains(text::strip(&value::str(s)).chars().take(120).collect::<String>().as_str())),
        );
        if !bad.contains(&k) {
            let mut step = step.clone();
            step.insert("board".into(), Value::Array(std::mem::take(&mut waiting)));
            steps.push(Value::Object(step));
        }
    }
    let mut raw = raw.clone();
    raw.insert("steps".into(), Value::Array(steps));
    Ok(raw)
}
pub fn work_out(figure: &mut Figure, expression: &str) -> Result<Worked> {
    match figure.value(expression) {
        Ok(v) => Ok(Worked::Value(v)),
        Err(Fault::Wrong(why)) => Ok(Worked::Wrong(why)),
        Err(fault @ Fault::Other(_, _)) => Err(fault.into()),
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct Screen {
    pub w: Option<f64>,
    pub h: Option<f64>,
    pub safe: Option<Safe>,
}
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Safe {
    w: Option<f64>,
    h: Option<f64>,
}
#[derive(Debug, Serialize)]
pub struct Place {
    title: &'static str,
    board: &'static str,
    aside: &'static str,
    lead: &'static str,
    velody: &'static str,
    buttons: &'static str,
}
const TALL: Place = Place {
    title: "0.02 0 0.96 0.055",
    board: "0.01 0.07 0.98 0.585",
    aside: "0.05 0.66 0.9 0.12",
    lead: "0.2 0.785 0.78 0.125",
    velody: "0 0.795 0.18 0.12",
    buttons: "0.2 0.915 0.6 0.06",
};
const NARROW: Place = Place { board: "0.01 0.07 0.98 0.54", aside: "0.05 0.61 0.9 0.12", ..TALL };
const WIDE: Place = Place {
    title: "0.64 0.02 0.35 0.12",
    board: "0 0 0.62 1",
    aside: "0.64 0.6 0.35 0.18",
    lead: "0.64 0.17 0.35 0.4",
    velody: "0.72 0.79 0.18 0.13",
    buttons: "0.64 0.92 0.35 0.08",
};
const SCENE: &str = include_str!("lesson/scene.txt");
const BUTTONS: &str = include_str!("lesson/buttons.txt");
pub fn place_of(screen: Screen) -> Place {
    let w = screen.w.unwrap_or(1.0);
    if w > screen.h.unwrap_or(2.0) {
        WIDE
    } else if w < 600.0 {
        NARROW
    } else {
        TALL
    }
}
fn dimensions(screen: Screen, place: &str, defaults: Option<(f64, f64)>) -> Result<(i64, i64)> {
    let w = screen.safe.and_then(|s| s.w).filter(|v| *v != 0.0).or(screen.w).or(defaults.map(|v| v.0)).ok_or(Error::Key)?;
    let h = screen.safe.and_then(|s| s.h).filter(|v| *v != 0.0).or(screen.h).or(defaults.map(|v| v.1)).ok_or(Error::Key)?;
    let mut span = place.split_ascii_whitespace().skip(2).map(|v| v.parse::<f64>().map_err(|_err| Error::Value));
    let round = |v| num::round(v).ok().and_then(|v| i64::try_from(v).ok()).ok_or(Error::Value);
    Ok((round(w * span.next().ok_or(Error::Value)??)?, round(h * span.next().ok_or(Error::Value)??)?))
}
pub fn board_size(screen: Screen) -> Result<(i64, i64)> {
    dimensions(screen, place_of(screen).board, Some((475.0, 751.0)))
}
pub fn words(s: &str) -> String {
    format!("<p style=\"margin:0;font:500 1em/1.4 'Gowun Dodum','Noto Sans KR';text-wrap:balance\">{}</p>", text::html_escape(s))
}
pub fn opening(screen: Screen, s: &str) -> Vec<String> {
    let at = place_of(screen);
    vec![
        SCENE.into(),
        format!(
            "<cue op=\"velody\" id=\"velody\" place=\"{}\" mood=\"think\" palette=\"#8ec5ff #ffd479 #ff9fb2\" shape=\"0.4\"></cue>",
            at.board
        ),
        format!("<cue id=\"lead\" layer=\"text\" place=\"{}\">{}</cue>", at.lead, words(s)),
    ]
}
pub fn cues(raw: &Object, lines: &BTreeMap<i64, Line>, svg: &str, screen: Screen) -> Vec<String> {
    let at = place_of(screen);
    let lines: String = lines
        .values()
        .filter(|l| !l.say.is_empty())
        .map(|l| {
            format!(
                "<p data-line=\"{}\" style=\"grid-area:1/1;align-self:center;visibility:hidden;margin:0\">{}</p>",
                l.n,
                text::html_escape(&l.say)
            )
        })
        .collect();
    let title = words(&words_or_empty(get(raw, "title")).chars().take(24).collect::<String>());
    vec![
        format!("<cue op=\"velody\" id=\"velody\" place=\"{}\" mood=\"talk\"></cue>", at.velody),
        format!("<cue id=\"title\" layer=\"info\" place=\"{}\">{title}</cue>", at.title),
        format!("<cue id=\"board\" layer=\"art\" place=\"{}\">{svg}</cue>", at.board),
        format!(
            "<cue id=\"lead\" layer=\"text\" split=\"words\" place=\"{}\" align=\"start center\"><div style=\"display:grid;font:500 1em/1.35 'Gowun Dodum','Noto Sans KR';text-wrap:pretty\">{lines}</div></cue>",
            at.lead
        ),
        format!(
            "<cue id=\"buttons\" layer=\"front\" place=\"{}\"><div style=\"display:flex;gap:1.4em;justify-content:center;font:500 1em 'Noto Sans KR'\">{BUTTONS}</div></cue>",
            at.buttons
        ),
    ]
}
pub fn beside(about: &str, his: f64, truth: f64, screen: Screen) -> Result<Option<String>> {
    let place = place_of(screen).aside;
    let (w, h) = dimensions(screen, place, None)?;
    if his <= 0.0 || truth <= 0.0 || his > 1e12 {
        return Ok(None);
    }
    let mut paper = Figure::new();
    let kind = if about.contains('/') { "" } else { about };
    let float = num::float_str;
    let mut add = |s: String| paper.add(&s, 1);
    if kind.contains("area") || kind.contains("count") {
        let (a, b) = (his.sqrt(), truth.sqrt());
        let x = a + 0.9 * a.max(b);
        add(format!("x = square(point(0, 0), point({}, 0), away=point(0, -1), color='pink', dashed=True)", float(a)));
        add(format!("y = square(point({}, 0), point({}, 0), away=point(0, -1), color='yellow')", float(x), float(x + b)));
    } else if kind.contains("degrees") && his < 360.0 {
        for (name, x, degrees, look) in [("x", 0, his, "color='pink', dashed=True"), ("y", 3, truth, "color='yellow'")] {
            add(format!("{name}o = point({x}, 0)"));
            add(format!("{name}a = shift({name}o, 1.4, 0)"));
            add(format!("{name}b = turn({name}a, {name}o, {})", float(degrees)));
            add(format!("segment({name}o, {name}a, {look})"));
            add(format!("segment({name}o, {name}b, {look})"));
            add(format!("{name} = angle({name}a, {name}o, {name}b, {look})"));
        }
    } else {
        if w == 8 {
            return Err(Error::Division);
        }
        // room for both names between the lines, each beside its own
        let up = float(his.max(truth) * h.saturating_sub(8).min(76) as f64 / w.saturating_sub(8) as f64);
        add(format!("x = segment(point(0, {up}), point({}, {up}), color='pink', dashed=True)", float(his)));
        add(format!("y = segment(point(0, 0), point({}, 0), color='yellow')", float(truth)));
    }
    add(format!("label(x, \"말씀하신 {}\")", num::comma_general(his, 10)));
    add("label(y, \"실제 크기\")".into());
    let (svg, _, _) = draw(&paper, w, h)?;
    Ok((!svg.is_empty())
        .then(|| format!("<cue id=\"aside\" layer=\"art\" place=\"{place}\">{}</cue>", svg.replace(" style=\"display:none\"", ""))))
}

#[derive(Serialize)]
pub struct Lecture<T> {
    session: T,
    sid: String,
    req: String,
    script: Option<()>,
    ask: String,
    model: String,
    begun: bool,
    over: bool,
    moment: Option<i64>,
    tried: BTreeSet<i64>,
}
impl<T> Lecture<T> {
    pub fn new(session: T, sid: String, req: String) -> Self {
        Self {
            session,
            sid,
            req,
            script: None,
            ask: String::new(),
            model: String::new(),
            begun: false,
            over: false,
            moment: None,
            tried: BTreeSet::new(),
        }
    }
}
pub fn question(step: &Object) -> Result<Option<Vec<String>>> {
    let Some(ask) = get(step, "ask").as_object() else {
        return Ok(None);
    };
    Ok(Some(items(ask.get("choices").ok_or(Error::Key)?)?.iter().map(|v| value::str(v).chars().take(24).collect()).collect()))
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Author {
    model: String,
    reasoning_effort: String,
    timeout: f64,
}
pub fn author(pool: &[Author]) -> Result<&Author> {
    pool.first().ok_or(Error::Key)
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Kept {
    pub ask: String,
    pub model: String,
    pub facts: String,
    pub script: Object,
}
pub fn keep(ask: String, script: &Script, model: String, now: DateTime) -> Result<(String, Kept)> {
    use sha1::{Digest, Sha1};
    let mark: String = Sha1::digest(ask.as_bytes()).iter().take(4).map(|byte| format!("{byte:02x}")).collect();
    let stamp = now.strftime("%Y%m%d-%H%M%S").map_err(|_err| Error::Value)?;
    Ok((
        format!("{stamp}-{}", mark.get(..8).ok_or(Error::Value)?),
        Kept { ask, model, facts: script.facts.clone(), script: script.raw.clone() },
    ))
}
pub fn kept_key(key: &str) -> String {
    key.chars().filter(|c| matches!(c, '0'..='9' | 'a'..='f' | '-')).collect()
}
pub fn kept(put: Option<&Kept>, size: (i64, i64)) -> Result<Option<Script>> {
    put.map(|p| Script::new(p.script.clone(), p.facts.clone(), size)).transpose()
}
