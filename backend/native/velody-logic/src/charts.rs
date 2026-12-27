//! Pure chart data, words and SVG from `backend/stage/charts.py`.

use crate::figures::shapes::py_sum;
use crate::py::date::{Date, DateTime};
use crate::py::re::{Flags, Re, ReError};
use crate::py::{num, text};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

mod words;

use words::{COINS, UNITS};

const FACE: &str = "'IBM Plex Sans KR'";
const MOST_BARS: usize = 10;
const MOST_PANELS: usize = 3;
const LEAST: usize = 4;

#[derive(Debug, Clone, Copy)]
pub enum ChartError {
    Value,
    Type,
    Attribute,
    Index,
    Division,
    Overflow,
    Stop,
    Pattern,
}
impl ChartError {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Value => "ValueError",
            Self::Type => "TypeError",
            Self::Attribute => "AttributeError",
            Self::Index => "IndexError",
            Self::Division => "ZeroDivisionError",
            Self::Overflow => "OverflowError",
            Self::Stop => "StopIteration",
            Self::Pattern => "PatternError",
        }
    }
}
impl From<ReError> for ChartError {
    fn from(_: ReError) -> Self {
        Self::Pattern
    }
}
type Result<T, E = ChartError> = std::result::Result<T, E>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Point {
    Timed(DateTime, f64),
    Span(String, f64, f64),
    Named(String, f64),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Panel {
    pub title: String,
    pub unit: String,
    pub kind: String,
    pub points: Vec<Point>,
    #[serde(default)]
    pub scale: Option<(f64, f64)>,
    #[serde(default)]
    pub days: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chart {
    pub panels: Vec<Panel>,
    #[serde(default)]
    pub source: String,
}

type Object = Map<String, Value>;
fn get<'a>(map: &'a Object, key: &str) -> &'a Value {
    map.get(key).unwrap_or(&Value::Null)
}
fn truth(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
    }
}
fn string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) if n.is_f64() => num::float_str(n.as_f64().unwrap_or_default()),
        _ => value.to_string(),
    }
}
fn word(value: &Value) -> String {
    if truth(value) { string(value) } else { String::new() }
}
fn number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_bool().map(|b| f64::from(u8::from(b))))
}
fn optional_object(value: &Value) -> Result<Option<&Object>> {
    if truth(value) { Ok(Some(value.as_object().ok_or(ChartError::Attribute)?)) } else { Ok(None) }
}
fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn first_number(row: &Object, keys: &[impl AsRef<str>]) -> Option<f64> {
    keys.iter().find_map(|k| number(get(row, k.as_ref())))
}
fn test(pattern: &Re, word: &str) -> Result<bool> {
    Ok(pattern.search(word)?.is_some())
}
fn regex(pattern: &str) -> std::result::Result<Re, ReError> {
    Re::new(pattern, Flags::EMPTY)
}
fn one(x: f64) -> String {
    num::fixed(x, 1)
}

pub fn said(v: f64) -> String {
    num::comma_general(v, 10).replace('-', "−")
}
pub fn _wide(word: &str) -> f64 {
    py_sum(word.chars().map(|c| if c > '\u{1100}' { 1.0 } else { 0.6 }))
}
pub fn _text(x: f64, y: f64, content: &str, size: f64, anchor: &str, strength: f64, weight: i64) -> String {
    let opacity = if strength < 1.0 { format!(" opacity=\"{}\"", num::float_str(strength)) } else { String::new() };
    format!(
        r#"<text x="{}" y="{}" font-size="{}" font-weight="{weight}" text-anchor="{anchor}" fill="currentColor"{opacity}>{}</text>"#,
        one(x),
        one(y),
        one(size),
        text::html_escape(content)
    )
}
pub fn _rule(x: f64, y: f64, x2: f64, y2: f64, strength: &Value) -> String {
    format!(
        r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="currentColor" stroke-width="1" opacity="{}"/>"#,
        one(x),
        one(y),
        one(x2),
        one(y2),
        string(strength)
    )
}
fn rule(x: f64, y: f64, x2: f64, y2: f64, strength: f64) -> String {
    _rule(x, y, x2, y2, &Value::from(strength))
}

pub fn at_foot(steps: &[f64], low: f64) -> Result<bool> {
    let first = *steps.first().ok_or(ChartError::Index)?;
    let last = *steps.last().ok_or(ChartError::Index)?;
    Ok(low - first < 0.12 * (last - first))
}
pub fn ticks(mut low: f64, mut high: f64, most: i64) -> Result<Vec<f64>> {
    if high <= low {
        low -= 1.0;
        high += 1.0;
    }
    if most == 1 {
        return Err(ChartError::Division);
    }
    let rough = (high - low) / (most as f64 - 1.0);
    if rough <= 0.0 || rough.is_nan() {
        return Err(ChartError::Value);
    }
    if !rough.is_finite() {
        return Err(ChartError::Overflow);
    }
    let size = 10.0_f64.powf(rough.log10().floor());
    let step = [1., 2., 5., 10.].into_iter().map(|s| s * size).find(|&s| s >= rough * 0.999).ok_or(ChartError::Stop)?;
    if step == 0.0 {
        return Err(ChartError::Division);
    }
    let first = (low / step + 1e-9).floor();
    let last = (high / step - 1e-9).ceil();
    if !first.is_finite() || !last.is_finite() || last - first > 1_010_000.0 {
        return Err(ChartError::Overflow);
    }
    let mut out = Vec::new();
    #[expect(clippy::cast_possible_truncation, reason = "held to a million just above")]
    let steps = (last - first) as i64;
    for i in 0..=steps {
        if first > last {
            break;
        }
        out.push(num::round_to((first + i as f64) * step, 10).map_err(|_| ChartError::Overflow)? + 0.0);
    }
    Ok(out)
}

pub fn _day(stamp: &Value) -> Option<Date> {
    Date::fromisoformat(&text::slice_chars(&string(stamp), None, Some(10))).ok()
}

static MOMENT: LazyLock<std::result::Result<Re, ReError>> = LazyLock::new(|| regex(r"(?:(?:(\d{4})-)?(\d\d)-(\d\d)[T ])?(\d\d):(\d\d)"));
pub fn _moment(stamp: &str, first: Date) -> Result<Option<DateTime>> {
    let Some(m) = MOMENT.as_ref().map_err(|_| ChartError::Pattern)?.fullmatch(stamp)? else { return Ok(None) };
    let field = |n| m.group(n).map(num::int_of).transpose().map_err(|_| ChartError::Value);
    let month = field(2)?.unwrap_or(i128::from(first.month()));
    let day = field(3)?.unwrap_or(i128::from(first.day()));
    let year = field(1)?.unwrap_or(i128::from(first.year()).saturating_add(i128::from(month < i128::from(first.month()))));
    let hour = field(4)?.ok_or(ChartError::Value)?;
    let minute = field(5)?.ok_or(ChartError::Value)?;
    if hour >= 24 || minute >= 60 {
        return Err(ChartError::Value);
    }
    DateTime::fromisoformat(&format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}")).map(Some).map_err(|_| ChartError::Value)
}

pub fn _open_end(word: &str) -> bool {
    !word.chars().next_back().is_some_and(|c| ('가'..='힣').contains(&c) && u32::from(c).saturating_sub(0xAC00).rem_euclid(28) != 0)
}

pub fn _degrees(v: f64) -> String {
    format!("{}{}도", if v < 0.0 { "영하 " } else { "" }, said(v.abs()))
}
pub fn _clock(t: DateTime) -> String {
    format!(
        "{} {}시",
        if t.hour() < 12 { "오전" } else { "오후" },
        match t.hour() % 12 {
            0 => 12,
            hour => hour,
        }
    )
}

pub fn _won(unit: &str) -> &str {
    match unit {
        "KRW" => "원",
        "USD" => "달러",
        "JPY" => "엔",
        "EUR" => "유로",
        "CNY" => "위안",
        _ => unit,
    }
}

pub fn _is(sky: &str) -> &'static str {
    match sky {
        "맑음" => "맑아요",
        "대체로 맑음" => "대체로 맑아요",
        "흐림" => "흐려요",
        "구름 많음" | "구름많음" => "구름이 많아요",
        "구름 조금" => "구름이 조금 있어요",
        "안개" => "안개가 꼈어요",
        "비" => "비가 와요",
        "눈" => "눈이 와요",
        "이슬비" => "이슬비가 와요",
        "소나기" => "소나기가 와요",
        "약한 비" => "약한 비가 와요",
        "강한 비" => "강한 비가 와요",
        "약한 눈" => "약한 눈이 와요",
        "강한 눈" => "강한 눈이 와요",
        "뇌우" => "천둥 번개가 쳐요",
        _ => "",
    }
}

struct WeatherPatterns {
    wind: Re,
    wet: Re,
    heat: Re,
    no_row: Re,
    week: Re,
    more: Re,
}
static WEATHER: LazyLock<Result<WeatherPatterns>> = LazyLock::new(|| {
    Ok(WeatherPatterns {
        wind: regex(r"바람|풍속|강풍|태풍")?,
        wet: regex(r"비(?!교|슷|싸|행|밀|빔|타)|우산|강수|소나기|장마|눈(?!물|썹|빛|치)|폭설")?,
        heat: regex(r"날씨|기온|온도|몇\s*도|춥|추[워운울위]|덥|더[워운울위]|쌀쌀|따뜻|포근|체감|영하|하늘")?,
        no_row: regex(r"습도|습해|습한|미세|먼지|공기|자외선|일출|일몰|해\s*(?:가|는)?\s*(?:언제|몇)|해\s*[뜨지]")?,
        week: regex(r"이번\s*주|다음\s*주|일주일|주간|주말|며칠|한\s*주|열흘|\d\s*일간|모레까지")?,
        more: regex(
            r"왜|까닭|이유|입[을고지어]|옷|추천|가도|할까|해도|괜찮|좋을|비교|보다|전망|살까|팔까|사도|팔아도|언제|바꿀|바꾸|예측|오를까|내릴까|뉴스",
        )?,
    })
});
fn weather_patterns() -> Result<&'static WeatherPatterns> {
    WEATHER.as_ref().map_err(|e| *e)
}

pub fn _skies(data: &Object) -> Vec<&Object> {
    match get(data, "weather") {
        Value::Array(rows) => rows.iter().filter_map(Value::as_object).collect(),
        Value::Object(row) => vec![row],
        _ => Vec::new(),
    }
}

pub type Row = (&'static str, &'static [&'static str], &'static str, Option<(f64, f64)>);
pub fn _row(ask: &str) -> Result<Option<Row>> {
    let p = weather_patterns()?;
    Ok(if test(&p.wind, ask)? {
        Some(("바람", &["wind"], "m/s", Some((0., 4.))))
    } else if test(&p.wet, ask)? {
        Some(("비나 눈이 올 확률", &["rain_chance", "rain_prob"], "%", Some((0., 100.))))
    } else if test(&p.no_row, ask)? {
        None
    } else {
        Some(("기온", &["temp"], "℃", None))
    })
}

pub fn _hours(sky: &Object, keys: &[impl AsRef<str>]) -> Result<(String, Vec<(DateTime, f64)>)> {
    let days: Vec<_> = array(get(sky, "days")).iter().filter_map(Value::as_object).collect();
    let Some(first) = days.first().and_then(|d| _day(get(d, "date"))) else {
        return Ok((String::new(), Vec::new()));
    };
    let wanted = array(get(sky, "asked_days"));
    let asked = get(sky, "asked_day");
    let asked = if truth(asked) {
        Some(asked.as_object().ok_or(ChartError::Attribute)?)
    } else {
        days.iter().copied().find(|d| wanted.contains(get(d, "day")))
    };
    let day = match asked {
        Some(day) => _day(get(day, "date")).ok_or(ChartError::Type)?,
        None => first,
    };
    let by_hour = get(sky, "by_hour");
    let (rows, base) = if truth(by_hour) {
        (array(by_hour), day)
    } else if let Some(asked) = asked.filter(|_| day != first) {
        (array(get(asked, "hours")), day)
    } else {
        (array(get(sky, "next_hours")), first)
    };
    let mut found = BTreeMap::new();
    let day_text = day.isoformat();
    for row in rows {
        let row = row.as_object().ok_or(ChartError::Attribute)?;
        let stamp = string(get(row, "time"));
        if truth(by_hour) && day != first && !stamp.starts_with(&day_text) {
            continue;
        }
        if let Some(value) = first_number(row, keys)
            && let Some(at) = _moment(&stamp, base)?
        {
            found.insert(at.civil(), (at, value));
        }
    }
    let named = match day.days_since(first) {
        0 => String::new(),
        1 => "내일 ".into(),
        2 => "모레 ".into(),
        _ => format!("{}월 {}일 ", day.month(), day.day()),
    };
    Ok((named, found.into_values().take(25).collect()))
}

pub fn _week(sky: &Object, place: &str, name: &str, keys: &[impl AsRef<str>]) -> Result<Option<Panel>> {
    let asked = array(get(sky, "asked_days"));
    let now = optional_object(get(sky, "now"))?.and_then(|row| number(get(row, "temp")));
    let heat = name == "기온";
    let mut points = Vec::new();
    let mut n = 0_usize;
    for row in array(get(sky, "days")) {
        let row = row.as_object().ok_or(ChartError::Attribute)?;
        if asked.len() >= 2 && !asked.contains(get(row, "day")) {
            continue;
        }
        let Some(at) = _day(get(row, "date")) else { return Ok(None) };
        let weekday = "월화수목금토일".chars().nth(usize::try_from(at.weekday()).unwrap_or_default()).ok_or(ChartError::Value)?;
        let label = format!("{}일 {weekday}", at.day());
        if heat {
            let low = row.get("low").or_else(|| row.get("min")).and_then(number);
            let high = row.get("high").or_else(|| row.get("max")).and_then(number);
            if let (Some(low), Some(high)) = (low, high)
                && !(n == 0 && now.is_some_and(|v| !(low - 1.0 <= v && v <= high + 1.0)))
            {
                points.push(Point::Span(label, low, high));
            }
        } else {
            let parts = [Some(row), optional_object(get(row, "morning"))?, optional_object(get(row, "afternoon"))?];
            if let Some(high) =
                parts.into_iter().flatten().flat_map(|r| keys.iter().filter_map(|k| number(get(r, k.as_ref())))).reduce(f64::max)
            {
                points.push(Point::Named(label, high));
            }
        }
        n = n.saturating_add(1);
    }
    if points.len() < 2 {
        return Ok(None);
    }
    let (name, unit, kind, scale) =
        if heat { ("최저와 최고 기온", "℃", "spans", None) } else { (name, "%", "columns", Some((0., 100.))) };
    Ok(Some(Panel { title: format!("{place}날마다 {name}"), unit: unit.into(), kind: kind.into(), points, scale, days: false }))
}

pub fn _sources<'a>(rows: impl IntoIterator<Item = &'a Object>) -> String {
    let mut seen = BTreeSet::new();
    rows.into_iter().map(|r| word(get(r, "source"))).filter(|s| !s.is_empty() && seen.insert(s.clone())).collect::<Vec<_>>().join(", ")
}

pub fn _weather(ask: &str, data: &Object) -> Result<Option<Chart>> {
    let skies = _skies(data);
    if skies.is_empty() {
        return Ok(None);
    }
    let Some((name, keys, unit, scale)) = _row(ask)? else { return Ok(None) };
    let weekly = test(&weather_patterns()?.week, ask)?;
    let mut panels = Vec::new();
    for sky in skies.iter().take(MOST_PANELS) {
        let mut place = word(get(sky, "place"));
        if !place.is_empty() {
            place.push(' ');
        }
        if weekly || array(get(sky, "asked_days")).len() > 1 {
            if name == "바람" {
                return Ok(None);
            }
            let Some(panel) = _week(sky, &place, name, keys)? else { return Ok(None) };
            panels.push(panel);
        } else {
            let (day, points) = _hours(sky, keys)?;
            if points.len() < LEAST {
                return Ok(None);
            }
            panels.push(Panel {
                title: format!("{place}{day}{name}"),
                unit: unit.into(),
                kind: "line".into(),
                points: points.into_iter().map(|(t, v)| Point::Timed(t, v)).collect(),
                scale,
                days: false,
            });
        }
    }
    if panels.len() > 1 && unit == "℃" && panels.iter().all(|p| p.kind == "line") {
        let scale = panels
            .iter()
            .flat_map(|p| &p.points)
            .filter_map(|p| if let Point::Timed(_, v) = p { Some(*v) } else { None })
            .map(|v| (v, v))
            .reduce(|(lo, hi), (v, _)| (lo.min(v), hi.max(v)));
        for p in &mut panels {
            p.scale = scale;
        }
    }
    Ok(Some(Chart { panels, source: _sources(skies) }))
}

pub fn _called(quote: &Object) -> String {
    let Some(currency) = quote.get("currency") else {
        return word(get(quote, "name"));
    };
    let currency = string(currency);
    let coin = COINS.iter().find_map(|&(code, name)| (code == currency).then_some(name)).unwrap_or(&currency);
    let units = quote.get("for_units").map_or_else(|| "1".into(), string);
    format!("{units}{coin}")
}

pub fn _money(data: &Object) -> Result<Option<Chart>> {
    let mut panels = Vec::new();
    let rows = array(get(data, "money"));
    for quote in rows.iter().take(MOST_PANELS) {
        let quote = quote.as_object().ok_or(ChartError::Attribute)?;
        let mut course = BTreeMap::new();
        for row in array(get(quote, "history")) {
            let [day, value] = row.as_array().ok_or(ChartError::Type)?.as_slice() else {
                return Err(ChartError::Value);
            };
            if let (Some(day), Some(value)) = (_day(day), number(value)) {
                course.insert(day, value);
            }
        }
        if let (Some(day), Some(value)) = (_day(get(quote, "at")), number(get(quote, "value"))) {
            course.insert(day, value);
        }
        if course.len() < LEAST {
            return Ok(None);
        }
        panels.push(Panel {
            title: _called(quote),
            unit: _won(&word(get(quote, "unit"))).into(),
            kind: "line".into(),
            points: course.into_iter().map(|(d, v)| Point::Timed(DateTime::midnight(d), v)).collect(),
            scale: None,
            days: true,
        });
    }
    if panels.is_empty() {
        return Ok(None);
    }
    let rows = rows.iter().map(|v| v.as_object().ok_or(ChartError::Attribute)).collect::<Result<Vec<_>>>()?;
    Ok(Some(Chart { panels, source: _sources(rows) }))
}

pub fn _bars(title: &str, rows: &[(String, String, String)]) -> Result<Option<Panel>> {
    let Some((_, _, unit)) = rows.first() else { return Ok(None) };
    if !(2..=MOST_BARS).contains(&rows.len()) || rows.iter().any(|(_, _, u)| u.replace(' ', "") != unit.replace(' ', "")) {
        return Ok(None);
    }
    let mut names = BTreeSet::new();
    if !rows.iter().all(|(name, _, _)| names.insert(name)) {
        return Ok(None);
    }
    let points = rows
        .iter()
        .map(|(name, value, _)| Ok(Point::Named(name.clone(), num::float_of(&value.replace(',', "")).map_err(|_| ChartError::Value)?)))
        .collect::<Result<_>>()?;
    Ok(Some(Panel { title: title.into(), unit: unit.clone(), kind: "bars".into(), points, scale: None, days: false }))
}

struct ComparePatterns {
    split: Re,
    named: Re,
    amount: Re,
    year: Re,
}
static COMPARE: LazyLock<Result<ComparePatterns>> = LazyLock::new(|| {
    let mut units = UNITS.to_vec();
    units.sort_by_key(|u| std::cmp::Reverse(u.chars().count()));
    let units = units.join("|");
    let amount = format!(r"(?:약\s*|만\s*(?=\d+\s*세))?(\d[\d,]*(?:\.\d+)?)\s*({units})");
    Ok(ComparePatterns {
        split: regex(r",\s+|\s*[·/;]\s*|,(?=\D)")?,
        named: regex(&format!(r"(.{{1,16}}?)\s*[:(]?\s+{amount}"))?,
        amount: regex(&amount)?,
        year: regex(r"\d{4}")?,
    })
});

type BarDatum = (String, String, String);
pub fn _compared(data: &Object) -> Result<Option<Chart>> {
    let Some(web) = optional_object(get(data, "web"))? else { return Ok(None) };
    let facts: Vec<_> = array(get(web, "facts")).iter().filter_map(Value::as_object).collect();
    let p = COMPARE.as_ref().map_err(|e| *e)?;
    for fact in &facts {
        let parts = p.split.split(&word(get(fact, "value")))?;
        let mut rows = Vec::new();
        for part in parts.iter().flatten().map(|s| text::strip(s)).filter(|s| !s.is_empty()) {
            let Some(m) = p.named.fullmatch(part)? else {
                rows.clear();
                break;
            };
            rows.push((
                text::strip(m.group(1).ok_or(ChartError::Value)?).into(),
                m.group(2).ok_or(ChartError::Value)?.into(),
                m.group(3).ok_or(ChartError::Value)?.into(),
            ));
        }
        if let Some(panel) = _bars(&word(get(fact, "what")), &rows)? {
            return Ok(Some(Chart { panels: vec![panel], source: _sources([*fact]) }));
        }
    }
    type Group<'a> = ((String, String), Vec<(BarDatum, &'a Object)>);
    let mut alone: Vec<Group<'_>> = Vec::new();
    for fact in facts {
        let what = word(get(fact, "what"));
        let parts = text::split(&what);
        let Some((what, name)) = parts.split_last() else { continue };
        if name.is_empty() {
            continue;
        }
        let value = word(get(fact, "value"));
        let Some(m) = p.amount.fullmatch(text::strip(&value))? else { continue };
        let unit = m.group(2).ok_or(ChartError::Value)?.to_owned();
        let row = ((name.join(" "), m.group(1).ok_or(ChartError::Value)?.to_owned(), unit.clone()), fact);
        if let Some((_, rows)) = alone.iter_mut().find(|((w, u), _)| w == what && *u == unit) {
            rows.push(row);
        } else {
            alone.push(((what.to_string(), unit), vec![row]));
        }
    }
    for ((what, _), rows) in alone {
        let mut years = BTreeSet::new();
        for (_, fact) in &rows {
            if let Some(year) = p.year.match_(&word(get(fact, "at")))?.and_then(|m| m.group(0).map(str::to_owned)) {
                years.insert(year);
            }
        }
        if years.len() > 1 {
            continue;
        }
        let (bars, facts): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        if let Some(panel) = _bars(&what, &bars)? {
            return Ok(Some(Chart { panels: vec![panel], source: _sources(facts) }));
        }
    }
    Ok(None)
}

pub fn of(ask: &str, data: &Object) -> Result<Option<Chart>> {
    if let Some(chart) = _weather(ask, data)? {
        return Ok(Some(chart));
    }
    if let Some(chart) = _money(data)? {
        return Ok(Some(chart));
    }
    _compared(data)
}

pub fn _price_words(quote: &Object) -> Result<Option<Vec<String>>> {
    let Some(value) = number(get(quote, "value")) else { return Ok(None) };
    let unit = word(get(quote, "unit"));
    let unit = _won(&unit);
    if unit.is_empty() {
        return Ok(None);
    }
    let postfix = if quote.contains_key("currency") { "에" } else { "" };
    let mut out = vec![format!("{}{postfix}", _called(quote)), format!("<b>{}{unit}</b>", said(value))];
    if let Some(change) = number(get(quote, "change")) {
        if change == 0.0 {
            out.push("전날과 같아요".into());
        } else {
            let mut line = format!("전날보다 {}{unit} {}", said(change.abs()), if change > 0.0 { "올랐어요" } else { "내렸어요" });
            if let Some(share) = number(get(quote, "change_percent")) {
                line.push_str(&format!(" ({}%)", said(share.abs())));
            }
            out.push(line);
        }
    }
    Ok(Some(out))
}

pub fn _sky_words(ask: &str, sky: &Object) -> Result<Option<Vec<String>>> {
    let p = weather_patterns()?;
    let Some((name, keys, _, _)) = _row(ask)? else { return Ok(None) };
    if test(&p.week, ask)? || array(get(sky, "asked_days")).len() > 1 || !(test(&p.wind, ask)? || test(&p.wet, ask)? || test(&p.heat, ask)?)
    {
        return Ok(None);
    }
    let (day, points) = _hours(sky, keys)?;
    let now = if day.is_empty() { optional_object(get(sky, "now"))? } else { get(sky, "now").as_object() };
    let place = word(get(sky, "place"));
    let sky_now = || now.map_or_else(String::new, |n| word(get(n, "sky")));
    if day.is_empty()
        && let Some(now) = now
    {
        let feels = number(get(now, "feels")).map(|v| format!("체감 온도는 {}예요", _degrees(v)));
        if name == "바람"
            && let Some(wind) = first_number(now, &["wind_ms", "wind"])
        {
            let how = if wind < 4.0 {
                "약한"
            } else if wind < 9.0 {
                "약간 강한"
            } else if wind < 14.0 {
                "강한"
            } else {
                "매우 강한"
            };
            let mut out = vec![format!("지금은 {how} 바람이 불어요"), format!("<b>초속 {}m</b>", said(wind))];
            out.extend(feels);
            return Ok(Some(out));
        }
        if name == "기온"
            && let Some(temp) = number(get(now, "temp"))
        {
            let how = _is(&sky_now());
            let part = if _open_end(&place) { "는" } else { "은" };
            let lead = if !place.is_empty() && !how.is_empty() {
                format!("{place}{part} 지금 {how}")
            } else {
                text::strip(&format!("지금 {place}")).into()
            };
            let mut out = vec![lead, format!("<b>{}°</b>", said(temp))];
            out.extend(feels);
            return Ok(Some(out));
        }
    }
    let Some(&(at, first)) = points.first() else { return Ok(None) };
    if name == "기온" {
        let (mut low, mut high) = (first, first);
        for &(_, v) in &points {
            low = low.min(v);
            high = high.max(v);
        }
        let known = get(sky, "asked_day")
            .as_object()
            .filter(|r| !r.is_empty())
            .or_else(|| array(get(sky, "days")).iter().filter_map(Value::as_object).find(|r| _day(get(r, "date")) == Some(at.date())));
        if let Some(r) = known {
            if let Some(v) = r.get("low").or_else(|| r.get("min")) {
                low = number(v).ok_or(ChartError::Value)?;
            }
            if let Some(v) = r.get("high").or_else(|| r.get("max")) {
                high = number(v).ok_or(ChartError::Value)?;
            }
        }
        let heading = if matches!(text::strip(&day), "내일" | "모레") {
            format!("{day}{}월 {}일 {place}", at.date().month(), at.date().day())
        } else {
            format!("{day}{place}")
        };
        return Ok(Some(vec![heading, format!("<b>{}° ~ {}°</b>", said(low), said(high)), "최저와 최고 기온이에요".into()]));
    }
    let (at, most) = points.into_iter().fold((at, first), |best, p| if p.1 > best.1 { p } else { best });
    if name == "바람" {
        return Ok(Some(vec![format!("{day}가장 세게 불 때"), format!("<b>초속 {}m</b>", said(most)), format!("{}쯤이에요", _clock(at))]));
    }
    let begin = if day.is_empty() { _is(&sky_now()) } else { "" };
    let (heading, label) = if begin.is_empty() {
        (format!("{day}비나 눈이 올 확률은"), "")
    } else {
        (format!("지금은 {begin}"), "비나 눈이 올 확률 ")
    };
    let mut out = vec![heading, format!("<b>{label}{}%</b>", said(most))];
    if most != 0.0 {
        out.push(format!("{}쯤 가장 높아요", _clock(at)));
    }
    Ok(Some(out))
}

pub fn words(ask: &str, data: &Object) -> Result<Option<Vec<String>>> {
    if test(&weather_patterns()?.more, ask)? || truth(get(data, "pending")) || truth(get(data, "not_found")) {
        return Ok(None);
    }
    let mut rest = data.iter().filter(|(k, v)| !matches!(k.as_str(), "now" | "asked") && truth(v));
    let (Some((key, value)), None) = (rest.next(), rest.next()) else { return Ok(None) };
    if key == "weather"
        && let [sky] = _skies(data).as_slice()
    {
        return _sky_words(ask, sky);
    }
    if key == "money"
        && let [quote] = array(value)
    {
        return _price_words(quote.as_object().ok_or(ChartError::Type)?);
    }
    Ok(None)
}

pub fn cue(chart: &Chart, name: &str, place: &str, (w, h): (i64, i64)) -> Result<String> {
    let letter = (w.min(h) as f64 / 20.0).clamp(15.0, 24.0);
    let foot = if chart.source.is_empty() { 0.0 } else { letter * 1.7 };
    if chart.panels.is_empty() {
        return Err(ChartError::Division);
    }
    let each = (h as f64 - foot) / chart.panels.len() as f64;
    let mut body = String::new();
    for (n, p) in chart.panels.iter().enumerate() {
        let height = each - if n.saturating_add(1) < chart.panels.len() { letter * 0.8 } else { 0.0 };
        body.push_str(&format!(r#"<g transform="translate(0 {})">{}</g>"#, one(n as f64 * each), _panel(p, w as f64, height, letter)?));
    }
    if !chart.source.is_empty() {
        body.push_str(&_text(
            w as f64,
            h as f64 - letter * 0.4,
            &format!("출처 {}", chart.source),
            15.0_f64.max(letter * 0.8),
            "end",
            0.75,
            500,
        ));
    }
    Ok(format!(
        r#"<cue id="{name}" place="{place}"><svg data-chart="1" viewBox="0 0 {w} {h}" font-family="{FACE}" style="color:var(--ink);font-variant-numeric:tabular-nums">{body}</svg></cue>"#
    ))
}

fn extremes(values: impl IntoIterator<Item = f64>) -> Result<(f64, f64)> {
    values
        .into_iter()
        .map(|v| (v, v))
        .reduce(|(lo, hi), (v, _)| (if v < lo { v } else { lo }, if v > hi { v } else { hi }))
        .ok_or(ChartError::Value)
}

pub fn _panel(p: &Panel, w: f64, h: f64, letter: f64) -> Result<String> {
    let title = if p.unit.is_empty() { p.title.clone() } else { format!("{} ({})", p.title, p.unit) };
    let mut out = _text(0., letter * 1.1, &title, letter * 1.05, "start", 1., 700);
    let top = letter * 2.9;
    if p.kind == "bars" {
        out.push_str(&_bar_rows(p, w, top - letter * 0.9, h, letter)?);
        return Ok(out);
    }
    let values = p
        .points
        .iter()
        .flat_map(|point| match point {
            Point::Timed(_, v) | Point::Named(_, v) => [Some(*v), None],
            Point::Span(_, lo, hi) => [Some(*lo), Some(*hi)],
        })
        .flatten();
    let (low, high) = extremes(values.clone().chain(p.scale.into_iter().flat_map(|(lo, hi)| [lo, hi])))?;
    let mut steps = ticks(low, high, if h > letter * 14. { 5 } else { 3 })?;
    if p.kind == "line" && p.scale.is_none() && at_foot(&steps, extremes(values)?.0)? {
        let first = *steps.first().ok_or(ChartError::Index)?;
        let second = *steps.get(1).ok_or(ChartError::Index)?;
        steps.insert(0, num::round_to(first - (second - first), 10).map_err(|_| ChartError::Value)?);
    }
    let left = extremes(steps.iter().map(|v| _wide(&said(*v))))?.1 * letter * 0.92 + letter * 0.6;
    let bottom = h - letter * 1.7;
    let first = *steps.first().ok_or(ChartError::Index)?;
    let last = *steps.last().ok_or(ChartError::Index)?;
    if first == last {
        return Err(ChartError::Division);
    }
    let at = |v| bottom - (v - first) / (last - first) * (bottom - top);
    for t in steps {
        out.push_str(&rule(left, at(t), w, at(t), if t == 0. { 0.55 } else { 0.2 }));
        out.push_str(&_text(left - letter * 0.5, at(t) + letter * 0.32, &said(t), letter * 0.92, "end", 0.85, 500));
    }
    out.push_str(&if p.kind == "line" { _line(p, w, left, bottom, at, letter)? } else { _columns(p, w, left, bottom, at, letter)? });
    Ok(out)
}

pub fn _columns(p: &Panel, w: f64, left: f64, bottom: f64, at: impl Fn(f64) -> f64, letter: f64) -> Result<String> {
    if p.points.is_empty() {
        return Err(ChartError::Division);
    }
    let each = (w - left) / p.points.len() as f64;
    let thick = (each * 0.44).min(letter * 2.);
    let small = letter.min(each / 2.9).max(15.);
    let mut out = String::new();
    for (n, p) in p.points.iter().enumerate() {
        let (name, lo, hi, span) = match p {
            Point::Named(n, v) => (n, 0., *v, false),
            Point::Span(n, lo, hi) => (n, *lo, *hi, true),
            Point::Timed(..) => return Err(ChartError::Attribute),
        };
        let x = left + (n as f64 + 0.5) * each;
        out.push_str(&format!(
            r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="currentColor" opacity=".8"/>"#,
            one(x - thick / 2.),
            one(at(hi)),
            one(thick),
            one((at(lo) - at(hi)).max(0.5)),
            one(letter * 0.2)
        ));
        out.push_str(&_text(x, at(hi) - letter * 0.4, &said(hi), small, "middle", 1., 700));
        if span {
            out.push_str(&_text(x, at(lo) + small * 1.05, &said(lo), small, "middle", 1., 700));
        }
        let (day, weekday) = name.split_once(' ').unwrap_or((name, ""));
        let label = if each > letter * 3.4 {
            name
        } else if weekday.is_empty() {
            day
        } else {
            weekday
        };
        out.push_str(&_text(x, bottom + letter * 1.4, label, small * 0.95, "middle", 0.85, 500));
    }
    Ok(out)
}

pub fn _bar_rows(p: &Panel, w: f64, top: f64, h: f64, letter: f64) -> Result<String> {
    if p.points.is_empty() {
        return Err(ChartError::Division);
    }
    let points = p
        .points
        .iter()
        .map(|p| match p {
            Point::Named(n, v) => Ok((n, *v)),
            Point::Span(..) => Err(ChartError::Value),
            _ => Err(ChartError::Type),
        })
        .collect::<Result<Vec<_>>>()?;
    let each = ((h - top) / points.len() as f64).min(letter * 3.4);
    let size = (letter * 1.1).min(each * 0.6);
    let names = (extremes(points.iter().map(|(n, _)| _wide(n)))?.1 * size).min(w * 0.36);
    let room = w - names - size - extremes(points.iter().map(|(_, v)| _wide(&format!("{}{}", said(*v), p.unit))))?.1 * size * 1.1 - size;
    let most = extremes(points.iter().map(|(_, v)| *v))?.1;
    let most = if most == 0. { 1. } else { most };
    let mut out = String::new();
    let start = names + size;
    for (n, (name, value)) in points.iter().enumerate() {
        let y = top + (n as f64 + 0.5) * each;
        let long = value / most * room;
        let divisor = _wide(name) * size;
        if divisor == 0. {
            return Err(ChartError::Division);
        }
        out.push_str(&_text(names, y + size * 0.36, name, size.min(size * names / divisor), "end", 1., 500));
        out.push_str(&format!(
            r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="currentColor" opacity=".8"/>"#,
            one(start),
            one(y - each * 0.3),
            one(long.max(0.5)),
            one(each * 0.6),
            one(letter * 0.2)
        ));
        out.push_str(&_text(
            start + long + size * 0.5,
            y + size * 0.38,
            &format!("{}{}", said(*value), p.unit),
            size * 1.1,
            "start",
            1.,
            700,
        ));
    }
    out.push_str(&rule(start, top, start, top + each * points.len() as f64, 0.55));
    Ok(out)
}

pub fn _line(p: &Panel, w: f64, left: f64, bottom: f64, at: impl Fn(f64) -> f64, letter: f64) -> Result<String> {
    let points = p
        .points
        .iter()
        .map(|p| match p {
            Point::Timed(t, v) => Ok((*t, *v)),
            Point::Span(..) => Err(ChartError::Value),
            _ => Err(ChartError::Type),
        })
        .collect::<Result<Vec<_>>>()?;
    let &(begin, _) = points.first().ok_or(ChartError::Index)?;
    let &(end, _) = points.last().ok_or(ChartError::Index)?;
    let micros = |a: DateTime, b: DateTime| a.civil().duration_since(b.civil()).as_micros();
    let span = micros(end, begin) as f64 / 1e6;
    let gap = points
        .windows(2)
        .filter_map(|pair| match pair {
            [a, b] => Some(micros(b.0, a.0)),
            _ => None,
        })
        .min()
        .ok_or(ChartError::Value)?;
    #[expect(clippy::cast_possible_truncation, reason = "a few times the time between two points")]
    let gap = (gap as f64 * if p.days { 5.5 } else { 1.5 }).round_ties_even() as i128;
    if span == 0. {
        return Err(ChartError::Division);
    }
    let inset = letter * 0.8;
    let x = |t| left + inset + (micros(t, begin) as f64 / 1e6) / span * (w - left - 2. * inset);
    let mut path = String::new();
    let mut dots = String::new();
    let mut last = None;
    let dot = |t, v, r| format!(r#"<circle cx="{}" cy="{}" r="{}" fill="currentColor"/>"#, one(x(t)), one(at(v)), one(letter * r));
    for &(t, v) in &points {
        let cmd = if last.is_none_or(|last| micros(t, last) > gap) { 'M' } else { 'L' };
        path.push_str(&format!("{cmd}{} {}", one(x(t)), one(at(v))));
        if points.len() <= 32 {
            dots.push_str(&dot(t, v, 0.17));
        }
        last = Some(t);
    }
    let mut out = format!(
        r#"<path d="{path}" fill="none" stroke="currentColor" stroke-width="{}" stroke-linejoin="round" stroke-linecap="round"/>{dots}"#,
        one(letter * 0.16)
    );
    if letter == 0. {
        return Err(ChartError::Division);
    }
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "as many labels as have room; less than none is two")]
    let wanted = (((w - left) / (letter * 4.6)) as usize).max(2);
    let mut mark = |t, label: &str| {
        let half = _wide(label) * letter * 0.46;
        out.push_str(&rule(x(t), bottom, x(t), bottom + letter * 0.35, 0.5));
        out.push_str(&_text(x(t).max(left + half * 0.6).min(w - half), bottom + letter * 1.4, label, letter * 0.92, "middle", 0.85, 500));
    };
    if p.days {
        let every = points.len().div_ceil(wanted).max(1);
        for &(t, _) in points.iter().rev().step_by(every) {
            mark(t, &format!("{}/{}", t.date().month(), t.date().day()));
        }
    } else {
        let every = [1, 2, 3, 6, 12].into_iter().find(|&n| span / 3600. / f64::from(n) <= wanted as f64).unwrap_or(24);
        for &(t, _) in &points {
            if t.hour().checked_rem(every) == Some(0) {
                let label = if t.hour() == 0 { format!("{}일 0시", t.date().day()) } else { format!("{}시", t.hour()) };
                mark(t, &label);
            }
        }
    }
    let (lo, hi) = extremes(points.iter().map(|(_, v)| *v))?;
    let high = points.iter().position(|(_, v)| *v == hi).ok_or(ChartError::Value)?;
    let low = points.iter().position(|(_, v)| *v == lo).ok_or(ChartError::Value)?;
    let mut spots = if low == high { vec![(low, true)] } else { vec![(high, false), (low, true)] };
    let tail = points.len().saturating_sub(1);
    if p.days
        && tail != high
        && tail != low
        && spots.iter().all(|(n, _)| points.get(*n).is_some_and(|(t, _)| (x(*t) - x(end)).abs() > letter * 5.))
    {
        spots.push((tail, false));
    }
    for (n, side) in spots {
        let &(t, v) = points.get(n).ok_or(ChartError::Index)?;
        let label = said(v);
        let half = _wide(&label) * letter * 0.62;
        out.push_str(&dot(t, v, 0.34));
        let below = side && at(v) + letter * 1.7 < bottom;
        out.push_str(&_text(
            x(t).max(left + half).min(w - half),
            at(v) + if below { letter * 1.45 } else { -letter * 0.75 },
            &label,
            letter * 1.25,
            "middle",
            1.,
            700,
        ));
    }
    Ok(out)
}

struct DrawingPatterns {
    drawn: Re,
    numbers: Re,
    shape: Re,
    attrs: Re,
    command: Re,
    exponents: Re,
    prompt: Re,
    digit: Re,
    no_fill: Re,
    sizes: Re,
    groups: Re,
    mark: Re,
}
static DRAWING: LazyLock<Result<DrawingPatterns>> = LazyLock::new(|| {
    Ok(DrawingPatterns {
        drawn: regex(concat!(
            r"(?i)\b(?:charts?|graphs?|histograms?|infographics?|bar\s+graph|line\s+graph|pie\s+chart|plots?|gauges?|thermometers?|barometers?|speedometers?|statistics|data\s+(?:curve|line|points?)",
            r"|(?:rising|falling|climbing|descending|temperature|price|trend)\s+(?:curves?|lines?|bars?|columns?))\b|차트|그래프|도표|눈금|온도계|계기판"
        ))?,
        numbers: regex(r"-?\d*\.?\d+(?:e-?\d+)?")?,
        shape: regex(r#"(?i)<(path|polyline|rect|text|line)\b((?:[^>"']|"[^"]*"|'[^']*')*)>"#)?,
        attrs: regex(r#"([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')"#)?,
        command: regex(r"([a-zA-Z])([^a-zA-Z]*)")?,
        exponents: regex(r"(?<=\d)e(?=-?\d)")?,
        prompt: regex(r#"data-(?:picture|edit|world)\s*=\s*["']([^"']*)"#)?,
        digit: regex(r"\d")?,
        no_fill: regex(r"fill\s*:\s*none")?,
        sizes: regex(r#"(?:^|[;"'\s])(?:width|height)\s*:\s*(\d+(?:\.\d+)?)%[^"']*background"#)?,
        groups: regex(r"<(/?)g\b([^>]*)>")?,
        mark: regex(r#"(?i)<[/!a-z](?:[^>=]|=\s*+(?:"[^"]*"|'[^']*'|(?!["'])))*+>"#)?,
    })
});
fn drawing() -> Result<&'static DrawingPatterns> {
    DRAWING.as_ref().map_err(|e| *e)
}

pub fn asks_for_one(brief: &str) -> Result<bool> {
    test(&drawing()?.drawn, brief)
}

pub fn _attrs(text: &str) -> Result<BTreeMap<String, String>> {
    drawing()?
        .attrs
        .finditer(text)?
        .iter()
        .map(|m| {
            Ok((
                crate::py::text::lower(m.group(1).ok_or(ChartError::Pattern)?),
                m.group(2).or_else(|| m.group(3)).ok_or(ChartError::Pattern)?.to_owned(),
            ))
        })
        .collect()
}

fn numbers(source: &str) -> Result<Vec<f64>> {
    drawing()?
        .numbers
        .finditer(source)?
        .iter()
        .map(|m| num::float_of(m.group(0).ok_or(ChartError::Pattern)?).map_err(|_| ChartError::Value))
        .collect()
}

type Nodes = (Vec<(f64, f64)>, bool);
pub fn _nodes(kind: &str, a: &BTreeMap<String, String>) -> Result<Nodes> {
    let attr = |k| a.get(k).map(String::as_str).unwrap_or_default();
    if kind == "polyline" {
        return Ok((numbers(attr("points"))?.as_chunks::<2>().0.iter().map(|[x, y]| (*x, *y)).collect(), true));
    }
    let p = drawing()?;
    let path = p.exponents.sub("E0", attr("d"))?;
    let mut out = Vec::new();
    let (mut x, mut y) = (0., 0.);
    let mut straight = true;
    for m in p.command.finditer(&path)? {
        let letter = m.group(1).and_then(|s| s.chars().next()).ok_or(ChartError::Pattern)?;
        let values = numbers(m.group(2).ok_or(ChartError::Pattern)?)?;
        let low = letter.to_ascii_lowercase();
        let size = match low {
            'm' | 'l' | 't' => 2,
            'h' | 'v' => 1,
            'q' | 's' => 4,
            'c' => 6,
            'a' => 7,
            _ => return Ok((Vec::new(), false)),
        };
        straight &= matches!(low, 'm' | 'l' | 'h' | 'v');
        for part in values.chunks_exact(size) {
            let (nx, ny) = match (low, part) {
                ('h', [n]) => (Some(n), None),
                ('v', [n]) => (None, Some(n)),
                (_, [.., x, y]) => (Some(x), Some(y)),
                _ => return Err(ChartError::Value),
            };
            let relative = letter.is_ascii_lowercase() && !(low == 'm' && out.is_empty());
            if let Some(nx) = nx {
                x = if relative { x + nx } else { *nx };
            }
            if let Some(ny) = ny {
                y = if relative { y + ny } else { *ny };
            }
            out.push((x, y));
        }
    }
    Ok((out, straight))
}

pub fn _unfilled(cue: &str, at: i64) -> Result<bool> {
    let prefix = text::slice_chars(cue, None, Some(at));
    unfilled(&prefix)
}

fn unfilled(prefix: &str) -> Result<bool> {
    let mut depth = 0usize;
    for m in drawing()?.groups.finditer(prefix)?.into_iter().rev() {
        if m.group(1) == Some("/") {
            depth = depth.saturating_add(1);
        } else if depth != 0 {
            depth = depth.saturating_sub(1);
        } else if let Some(fill) = _attrs(m.group(2).ok_or(ChartError::Pattern)?)?.get("fill") {
            return Ok(fill == "none");
        }
    }
    Ok(false)
}

pub fn fake(cue: &str) -> Result<bool> {
    if cue.contains("data-chart") {
        return Ok(true);
    }
    let p = drawing()?;
    for m in p.prompt.finditer(cue)? {
        if asks_for_one(m.group(1).ok_or(ChartError::Pattern)?)? {
            return Ok(true);
        }
    }
    let mut figures = 0_usize;
    let mut lines = Vec::new();
    let mut bars = Vec::new();
    for m in p.shape.finditer(cue)? {
        let kind = text::lower(m.group(1).ok_or(ChartError::Pattern)?);
        let a = _attrs(m.group(2).ok_or(ChartError::Pattern)?)?;
        let (start, end) = m.byte_span(0).ok_or(ChartError::Pattern)?;
        let attr = |k| a.get(k).map(String::as_str).unwrap_or_default();
        match kind.as_str() {
            "text" => {
                let tail = cue.get(end..).ok_or(ChartError::Pattern)?;
                let inner = if let Some((inner, _)) = tail.split_once("</text") {
                    inner
                } else {
                    tail.get(..tail.char_indices().next_back().map_or(0, |(i, _)| i)).ok_or(ChartError::Pattern)?
                };
                figures = figures.saturating_add(usize::from(test(&p.digit, &p.mark.sub("", inner)?)?));
            }
            "rect" => {
                let get = |k| a.get(k).map_or(Ok(0.), |s| num::float_of(s));
                if let (Ok(x), Ok(y), Ok(w), Ok(h)) = (get("x"), get("y"), get("width"), get("height")) {
                    bars.push((x, y, w, h));
                }
            }
            "path" | "polyline"
                if attr("fill") == "none"
                    || test(&p.no_fill, attr("style"))?
                    || unfilled(cue.get(..start).ok_or(ChartError::Pattern)?)? =>
            {
                lines.push(_nodes(&kind, &a)?);
            }
            _ => {}
        }
    }
    for (points, straight) in lines {
        if points.len() < 4 || points.windows(2).any(|pair| matches!(pair,[a,b] if b.0<=a.0)) {
            continue;
        }
        let heights = points.iter().map(|(_, y)| num::round(*y).map_err(|_| ChartError::Overflow)).collect::<Result<BTreeSet<_>>>()?;
        if heights.len() >= 3 && (straight && points.len() >= 5 || figures >= 2) {
            return Ok(true);
        }
    }
    for &(_, y, w, h) in &bars {
        let alike: Vec<_> = bars
            .iter()
            .filter(|b| (b.2 - w).abs() <= 0.06 * w && (b.1 + b.3 - y - h).abs() <= 0.02 * h.max(1.) + 0.5 && b.3 > b.2 * 0.2)
            .collect();
        if alike.len() < 3 {
            continue;
        }
        let mut heights = BTreeSet::new();
        for b in &alike {
            heights.insert((num::round_to(b.3 / h.max(1.), 1).map_err(|_| ChartError::Overflow)? + 0.).to_bits());
        }
        if heights.len() >= 3 {
            let xs = alike.iter().map(|b| num::round(b.0).map_err(|_| ChartError::Overflow)).collect::<Result<BTreeSet<_>>>()?;
            if xs.len() == alike.len() {
                return Ok(true);
            }
        }
    }
    let sizes = p.sizes.finditer(cue)?;
    if sizes.len() >= 3 && sizes.iter().filter_map(|m| m.group(1)).collect::<BTreeSet<_>>().len() >= 3 {
        return Ok(true);
    }
    if !cue.contains("conic-gradient") {
        return Ok(false);
    }
    Ok(crate::cues::words(cue_patterns()?, cue)?.contains('%'))
}

fn cue_patterns() -> Result<&'static crate::cues::Patterns> {
    static CUES: LazyLock<std::result::Result<crate::cues::Patterns, String>> = LazyLock::new(crate::cues::Patterns::load);
    CUES.as_ref().map_err(|_| ChartError::Pattern)
}

struct TypePatterns {
    style: Re,
    strong: Re,
    breaks: Re,
    space: Re,
    whole: Re,
    bold: Re,
    inner: Re,
}
static TYPE: LazyLock<Result<TypePatterns>> = LazyLock::new(|| {
    Ok(TypePatterns {
        style: regex(r"(?is)<style\b.*?(?:</style>|$)")?,
        strong: regex(r"(?i)<(/?)strong\b[^>]*>")?,
        breaks: regex(r"(?i)</(?:div|p|h\d|li)>|<br\s*/?>")?,
        space: regex(r"\s+")?,
        whole: regex(r"<b>.*</b>")?,
        bold: regex(r"(</?b>)")?,
        inner: regex(r"<b>(.*?)</b>")?,
    })
});

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub enum Lead {
    Cue(String),
    Lines(Vec<String>),
}

pub fn typeset(cue: &Lead, place: &str, (w, h): (i64, i64), fonts: &BTreeMap<String, String>) -> Result<String> {
    let p = TYPE.as_ref().map_err(|e| *e)?;
    let mark = &drawing()?.mark;
    let (lines, font, accent) = match cue {
        Lead::Cue(cue) => {
            let patterns = cue_patterns()?;
            let font = crate::cues::attr(patterns, cue, "font")?.unwrap_or_default();
            let accent = crate::cues::attr(patterns, cue, "accent")?.unwrap_or_default();
            let (_, inner) = cue.split_once('>').ok_or(ChartError::Value)?;
            let inner = p.style.sub("", inner.strip_suffix("</cue>").unwrap_or(inner))?;
            let inner = p.strong.sub(r"<\1b>", &inner)?;
            let inner = p.breaks.sub("\n", &inner)?;
            let inner = mark.sub_with(&inner, |m, _| {
                let lower = text::lower(m.group(0).unwrap_or_default());
                Ok(if matches!(lower.as_str(), "<b>" | "</b>") { lower } else { String::new() })
            })?;
            let lines = inner.split('\n').map(|line| Ok(text::strip(&p.space.sub(" ", line)?).to_owned())).collect::<Result<Vec<_>>>()?;
            (std::borrow::Cow::Owned(lines), font, accent)
        }
        Lead::Lines(lines) => (std::borrow::Cow::Borrowed(lines.as_slice()), String::new(), String::new()),
    };
    let mut visible = Vec::new();
    for line in lines.iter() {
        let plain = mark.sub("", line)?;
        if text::strip(&plain).is_empty() {
            continue;
        }
        visible.push((line, plain));
        if visible.len() == 4 {
            break;
        }
    }
    let font = if matches!(fonts.get(&font).map(String::as_str), None | Some("latin")) { FACE.trim_matches('\'') } else { &font };
    let lines = visible
        .iter()
        .map(|(line, plain)| {
            let g = if visible.len() > 1 && p.whole.fullmatch(line)?.is_some() { 2.3 } else { 1.0 };
            let longest = text::split(plain).into_iter().fold("", |a, b| if b.chars().count() > a.chars().count() { b } else { a });
            Ok((line, g, _wide(plain), _wide(longest)))
        })
        .collect::<Result<Vec<_>>>()?;
    let width = w as f64 * 0.96;
    let mut fs = (h as f64 * 0.6).min(150.);
    while fs > 15. {
        if width == 0. && !lines.is_empty() {
            return Err(ChartError::Division);
        }
        let tall = py_sum(lines.iter().map(|(_, g, wide, _)| (wide * g * fs / width).ceil() * g * fs * 1.3));
        if tall <= h as f64 && !lines.iter().any(|(_, g, _, word)| word * g * fs > width) {
            break;
        }
        fs *= 0.96;
    }
    let color = if matches!(accent.as_str(), "1" | "2" | "3" | "4" | "5") {
        format!("color-mix(in oklab,var(--c{accent}) 45%,var(--ink))")
    } else {
        "var(--ink)".into()
    };
    let mut rows = String::new();
    for (line, g, _, _) in lines {
        rows.push_str(&format!(r#"<div style="font-size:{}em">{}</div>"#, num::float_str(g), _bold(line, &color)?));
    }
    Ok(format!(
        r#"<cue id="lead" layer="text" place="{place}"><div style="width:{w}px;font:600 {}px/1.3 '{font}',{FACE};color:var(--ink);text-align:center;word-break:keep-all;text-wrap:balance;letter-spacing:-.02em">{rows}</div></cue>"#,
        one(fs)
    ))
}

pub fn _bold(line: &str, color: &str) -> Result<String> {
    let p = TYPE.as_ref().map_err(|e| *e)?;
    let mut body = String::new();
    for part in p.bold.split(line)?.into_iter().flatten() {
        if matches!(part.as_str(), "<b>" | "</b>") {
            body.push_str(&part);
        } else {
            body.push_str(&text::html_escape(&part.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")));
        }
    }
    let close = body.matches("<b>").count().saturating_sub(body.matches("</b>").count());
    for _ in 0..close {
        body.push_str("</b>");
    }
    let whole =
        if p.inner.finditer(&body)?.into_iter().all(|m| _wide(m.group(1).unwrap_or_default()) <= 8.) { ";white-space:nowrap" } else { "" };
    Ok(body.replace("<b>", &format!(r#"<b style="font-weight:800;color:{color}{whole}">"#)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderers_use_the_supplied_axis() -> Result<()> {
        let axis = |value| 100.0 - value * 3.0;
        let mut p = Panel {
            title: String::new(),
            unit: String::new(),
            kind: "columns".into(),
            points: vec![Point::Named("day".into(), 8.0)],
            scale: None,
            days: false,
        };
        let columns = _columns(&p, 300.0, 10.0, 100.0, axis, 16.0)?;
        assert!(columns.contains("y=\"76.0\""));
        assert!(columns.contains("height=\"24.0\""));

        let date = |s| DateTime::fromisoformat(s).map_err(|_| ChartError::Value);
        p.kind = "line".into();
        p.points = vec![Point::Timed(date("2026-02-01T10:00")?, 2.0), Point::Timed(date("2026-02-01T11:00")?, 8.0)];
        let line = _line(&p, 300.0, 10.0, 100.0, axis, 16.0)?;
        assert!(line.contains("d=\"M22.8 94.0L287.2 76.0\""));
        Ok(())
    }
}
