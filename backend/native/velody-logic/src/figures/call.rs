//! What can be called in the language, and how arguments find their places, as Python's signatures say.

use super::{
    Fault,
    board::{Figure, Look},
    value::Value,
    wrong,
};

/// The arguments of one call: one place for each parameter, what `*rest` took, and what `**look` took.
pub(super) struct Args {
    at: Vec<Option<Value>>,
    pub(super) rest: Vec<Value>,
    pub(super) look: Look,
    pub(super) twins: bool, // the first two named the same thing
}

impl Args {
    /// A parameter that binding has made sure of.
    pub(super) fn get(&mut self, place: usize) -> Value {
        self.opt(place).unwrap_or(Value::None)
    }
    pub(super) fn opt(&mut self, place: usize) -> Option<Value> {
        self.at.get_mut(place).and_then(Option::take)
    }
    /// A `text=""`.
    pub(super) fn text(&mut self, place: usize) -> Value {
        self.opt(place).unwrap_or_else(|| Value::text(""))
    }
}

type Method = fn(&mut Figure, Args) -> Result<Value, Fault>;

/// Places a call's arguments. `signature` names the parameters: `a b?` by place (`?`: may be left out), `*rest`,
/// `~only` by name, `**` for any other name.
fn bind(signature: &str, given: Vec<Value>, keywords: Look) -> Result<Args, Fault> {
    let mut names = Vec::new();
    let (mut places, mut required, mut rest, mut look) = (0_usize, 0_usize, false, false);
    for word in signature.split_ascii_whitespace() {
        if word == "**" {
            look = true;
        } else if word.starts_with('*') {
            rest = true;
        } else if let Some(name) = word.strip_prefix('~') {
            names.push(name);
        } else {
            places = places.saturating_add(1);
            required = required.saturating_add(usize::from(!word.ends_with('?')));
            names.push(word.trim_end_matches('?'));
        }
    }
    let mut args = Args { at: names.iter().map(|_| None).collect(), rest: Vec::new(), look: Vec::new(), twins: false };
    for (i, value) in given.into_iter().enumerate() {
        match args.at.get_mut(i).filter(|_| i < places) {
            Some(slot) => *slot = Some(value),
            None if rest => args.rest.push(value),
            None => return Err(Fault::not_fitting()),
        }
    }
    for (key, value) in keywords {
        match names.iter().position(|n| *n == key).and_then(|i| args.at.get_mut(i)) {
            Some(slot) if slot.is_none() => *slot = Some(value),
            None if look => args.look.push((key, value)),
            _ => return Err(Fault::not_fitting()),
        }
    }
    if args.at.iter().take(required).any(Option::is_none) {
        return Err(Fault::not_fitting());
    }
    Ok(args)
}

impl Figure {
    pub(super) fn method(name: &str) -> Option<(&'static str, Method)> {
        Some(match name {
            "point" => ("x y", Self::point),
            "mid" => ("*between", Self::mid),
            "between" => ("a b ratio", Self::between),
            "foot" => ("p *line", Self::foot),
            "on" => ("circle degrees", Self::on),
            "turn" => ("p around degrees", Self::turn),
            "shift" => ("p dx dy", Self::shift),
            "mirror" => ("p *line", Self::mirror),
            "center" => ("shape", Self::center),
            "meet" => ("a b near?", Self::meet),
            "corner" => ("shape n", Self::corner),
            "dot" => ("p text? **", Self::dot),
            "segment" => ("a b text? **", Self::segment),
            "line" => ("a b text? **", Self::line),
            "parallel" => ("p *line **", Self::parallel),
            "perpendicular" => ("p *line **", Self::perpendicular),
            "polygon" | "triangle" => ("*corners ~text **", Self::polygon),
            "square" => ("a b away? text? **", Self::square),
            "regular" => ("a b n away? text? **", Self::regular),
            "circle" => ("o r text? **", Self::circle),
            "circumcircle" => ("a b c **", Self::circumcircle),
            "arc" => ("o a b text? sector? **", Self::arc),
            "sector" => ("o a b text? **", Self::sector),
            "half" => ("circle towards **", Self::half),
            "angle" => ("a o b text? **", Self::angle_mark),
            "right" => ("a o b **", Self::right),
            "tiles" => ("shape across up? **", Self::tiles),
            "cells" => ("*texts **", Self::cells),
            "mark" => ("cells first last? text? **", Self::mark),
            "cross" => ("cells first last? **", Self::cross_out),
            "box" => ("text **", Self::boxed),
            "arrow" => ("a b text? **", Self::arrow),
            "bar" => ("text value shown? **", Self::bar),
            "label" => ("target text color?", Self::label),
            "scene" => ("", Self::scene),
            "hide" => ("*shapes", Self::hide),
            "move" => ("shape start end degrees?", Self::slide),
            "copy" => ("shape start end degrees? text? **", Self::copy),
            "repeat" => ("shape around times", Self::repeat),
            "fly" => ("*tiles ~into", Self::fly),
            "run" => ("p first last", Self::run),
            "length" | "distance" => ("*of", Self::length),
            "area" => ("shape", Self::area_of),
            "around" => ("shape", Self::around),
            "degrees" => ("*of", Self::degrees),
            "radius" => ("circle", Self::radius),
            "is_parallel" => ("a b", Self::is_parallel),
            "is_on" => ("p thing", Self::is_on),
            "cell" => ("cells n", Self::cell),
            "count" => ("things", Self::count),
            "height" => ("bar", Self::height),
            "fills" => ("whole *pieces", Self::fills),
            "round" => ("x digits?", Self::round),
            "sqrt" => ("x", Self::sqrt),
            "log2" => ("x", Self::log2),
            "ceil" => ("x", Self::ceil),
            _ => return None,
        })
    }

    /// Calls what the language calls `name`.
    pub fn call(&mut self, name: &str, given: Vec<Value>, keywords: Vec<(String, Value)>, twins: bool) -> Result<Value, Fault> {
        let Some((signature, method)) = Self::method(name) else { return wrong(format!("there is no {name}()")) };
        let mut args = bind(signature, given, keywords)?;
        args.twins = twins;
        method(self, args)
    }
}
