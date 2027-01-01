//! A checked schematic, made of rigid groups, for a lesson on a physical mechanism.
use super::{BRANCHES, Drawn, Object, rules};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use velody_logic::py::{num, text, value};

pub(super) const PROMPT: &str = include_str!("assembly.txt");

pub(super) fn requested(ask: &str, facts: &Object) -> bool {
    let words = ask.split_whitespace().collect::<String>().to_lowercase();
    !facts.get("goods").is_some_and(value::truthy)
        && !["사진", "실물", "제품", "모델명", "가격", "수리"].iter().any(|s| words.contains(s))
        && ["구조", "부품", "작동", "동력", "구동", "움직이", "움직여", "3d", "howdoes", "mechanism"].iter().any(|s| words.contains(s))
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Box,
    Ball,
    Cylinder,
    Cone,
    Ring,
    Gear,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Motion {
    SpinX,
    SpinY,
    SpinZ,
    SlideX,
    SlideY,
    SlideZ,
}

#[derive(Deserialize)]
struct Piece(Kind, f64, f64, f64, f64, f64, f64, f64, f64, f64);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    id: String,
    label: String,
    pieces: Vec<Piece>,
    #[serde(rename = "motion")]
    _motion: Option<Motion>,
    zoom: Option<f64>,
    pivot: Option<[f64; 3]>,
}

impl Part {
    fn valid(&self) -> bool {
        (1..=24).contains(&self.id.len())
            && self.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !self.label.trim().is_empty()
            && self.label.chars().count() <= 12
            && !self.label.contains(['{', '}', '|', '<', '>'])
            && self.zoom.is_none_or(|z| (1.0..=2.0).contains(&z))
            && self.pivot.is_none_or(|p| p.iter().all(|n| n.abs() <= 10.0))
            && !self.pieces.is_empty()
            && self.pieces.iter().all(|Piece(kind, x, y, z, w, h, d, a, b, c)| {
                let minimum = if matches!(kind, Kind::Ring | Kind::Gear) { 0.01 } else { 0.001 };
                [x, y, z].iter().all(|n| n.abs() <= 10.0)
                    && [w, h, d].into_iter().all(|n| (minimum..=10.0).contains(n))
                    && [a, b, c].iter().all(|n| n.abs() <= 360.0)
            })
    }
}

pub(super) fn draw(raw: Object, facts: String, size: (i64, i64)) -> Result<Drawn, rules::Error> {
    use rules::Error::Value as Invalid;
    let items = raw.get("parts").and_then(Value::as_array).ok_or(Invalid)?;
    let script = raw.get("steps").and_then(Value::as_array).ok_or(Invalid)?;
    if !(2..=8).contains(&items.len()) || !(3..=9).contains(&script.len()) {
        return Err(Invalid);
    }
    let mut names = BTreeMap::new();
    let mut labels = Vec::new();
    let mut room = 64_usize;
    for item in items {
        let pieces = item.get("pieces").and_then(Value::as_array).ok_or(Invalid)?;
        room = room.checked_sub(pieces.len()).ok_or(Invalid)?;
        let part = Part::deserialize(item).map_err(|_bad| Invalid)?;
        if !part.valid() || ["motion", "zoom", "pivot"].iter().any(|key| item.get(*key).is_some_and(Value::is_null)) {
            return Err(Invalid);
        }
        labels.push(text::html_escape(&part.label));
        if names.insert(part.id, part.label).is_some() {
            return Err(Invalid);
        }
    }
    let mut mentioned = BTreeSet::new();
    let mut steps = Vec::new();
    let mut lines = BTreeMap::new();
    let mut faults = Vec::new();
    let known = rules::numbers(&facts)?;
    let mut told = vec![format!("3D schematic: {}", num::json_dumps(raw.get("parts").ok_or(Invalid)?, false, false, false))];
    for (k, step) in (1_i64..).zip(script) {
        let step = step.as_object().filter(|s| s.len() == 1).ok_or(Invalid)?;
        let text = step.get("say").and_then(Value::as_str).ok_or(Invalid)?;
        let marked;
        let written = if text.contains(['{', '}', '|']) {
            text
        } else {
            // The author sometimes says the label verbatim without writing its mark.
            let mut matching = names.iter().filter_map(|(id, label)| text.strip_prefix(label).map(|rest| (id, label, rest)));
            let (id, label, rest) = matching.next().ok_or(Invalid)?;
            if matching.next().is_some() {
                return Err(Invalid);
            }
            marked = format!("{{{id}|{label}}}{rest}");
            &marked
        };
        let n = k.saturating_mul(BRANCHES);
        let line = rules::line(n, written);
        let [(0, name)] = line.marks.as_slice() else { return Err(Invalid) };
        let label = names.get(name).ok_or(Invalid)?;
        let rest = written.strip_prefix(&format!("{{{name}|{label}}}")).ok_or(Invalid)?;
        if rest.contains(['{', '}', '|']) || line.say.is_empty() || line.say.chars().count() > 80 {
            return Err(Invalid);
        }
        mentioned.insert(name.clone());
        faults.extend(rules::sums_wrong(&line.say)?.into_iter().map(|why| (k, why)));
        for (v, slack) in rules::numbers(&line.say)? {
            if !known.iter().any(|(other, _)| (v - other).abs() <= slack) {
                faults.push((k, "number not in the sources".into()));
            }
        }
        told.push(format!("Step {k}. {text}"));
        lines.insert(n, line);
        steps.push(step.clone());
    }
    if mentioned.len() != names.len() {
        return Err(Invalid);
    }
    let data = text::html_escape(&num::json_dumps(raw.get("parts").ok_or(Invalid)?, false, true, false));
    let svg = format!(
        r#"<figure data-assembly="{data}" style="margin:0;width:{}px;height:{}px"><svg viewBox="0 0 600 100"><text x="300" y="55" text-anchor="middle" fill="currentColor">{}</text></svg></figure>"#,
        size.0,
        size.1,
        labels.join(" · ")
    );
    Ok(Drawn { raw, facts, size, steps, lines, faults, truths: BTreeMap::new(), acts: json!({}), told: Ok(told), svg, articulated: true })
}
