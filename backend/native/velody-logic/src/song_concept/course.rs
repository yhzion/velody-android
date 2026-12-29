//! What the official video does with light, along the song: which hue rules it where, and what a model says of its stills.

use super::{decent, sources::cut};
use crate::py::{
    num,
    raised::Raised,
    re::{Flags, Re},
    text,
};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

type Result<T, E = Raised> = std::result::Result<T, E>;

/// Of every part.
pub const STILLS: u32 = 4;
pub const ASSUMED: &str = "times laid from the beginning, not checked";
pub const COURSE: &str = include_str!("course.txt");

const HUES: usize = 12;
/// Less colour than this, 0 to 1, is the noise of a black and white film.
const GREY: f64 = 0.02;
/// How different the hues before and after a border are, 0 to 1, for it to be a turn of the light.
const TURNED: f64 = 0.45;
/// A still is looked at small.
pub const LOOKED: (u32, u32) = (32, 18);

/// `colorsys.rgb_to_hls`
fn rgb_to_hls(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let sum = max + min;
    let range = max - min;
    let light = sum / 2.0;
    if min == max {
        return (0.0, light, 0.0);
    }
    let sat = if light <= 0.5 { range / sum } else { range / (2.0 - max - min) };
    let rc = (max - r) / range;
    let gc = (max - g) / range;
    let bc = (max - b) / range;
    let hue = if r == max {
        bc - gc
    } else if g == max {
        2.0 + rc - bc
    } else {
        4.0 + gc - rc
    };
    ((hue / 6.0).rem_euclid(1.0), light, sat)
}

/// `colorsys.hls_to_rgb`
fn hls_to_rgb(h: f64, l: f64, s: f64) -> [f64; 3] {
    if s == 0.0 {
        return [l, l, l];
    }
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - (l * s) };
    let m1 = 2.0 * l - m2;
    let v = |hue: f64| {
        let hue = hue.rem_euclid(1.0);
        if hue < 1.0 / 6.0 {
            m1 + (m2 - m1) * hue * 6.0
        } else if hue < 0.5 {
            m2
        } else if hue < 2.0 / 3.0 {
            m1 + (m2 - m1) * (2.0 / 3.0 - hue) * 6.0
        } else {
            m1
        }
    };
    [v(h + 1.0 / 3.0), v(h), v(h - 1.0 / 3.0)]
}

/// `int(x)` of a number that is at least 0.
fn whole(x: f64) -> usize {
    usize::try_from(num::round_half_even(x.floor())).unwrap_or(0)
}

/// What each pixel of a still adds to which hue, in their order: grey adds nothing. `rgb`: the still at [`LOOKED`].
pub fn tone(rgb: &[u8]) -> Vec<(usize, f64)> {
    rgb.as_chunks::<3>()
        .0
        .iter()
        .map(|&[r, g, b]| {
            let (h, l, sat) = rgb_to_hls(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0);
            let at = whole(h * HUES as f64 + 0.5).checked_rem(HUES).unwrap_or(0);
            (at, (1.0 - (2.0 * l - 1.0).abs()) * sat)
        })
        .collect()
}

/// How much there is of every hue in some pictures, 1 in all; pictures that are nothing but grey have none.
fn hues<'a>(stills: impl IntoIterator<Item = &'a Vec<(usize, f64)>>) -> Result<[f64; HUES]> {
    let mut out = [0.0; HUES];
    let mut count: u32 = 0;
    for still in stills {
        count = count.saturating_add(1);
        for &(at, much) in still {
            if let Some(hue) = out.get_mut(at) {
                *hue += much;
            }
        }
    }
    let all = num::sum(out);
    if all < GREY * 32.0 * 18.0 * f64::from(count) {
        return Ok([0.0; HUES]);
    }
    if all == 0.0 {
        return Err(Raised::Python("ZeroDivisionError"));
    }
    Ok(out.map(|much| much / all))
}

/// `values[at % 12]`
fn round(values: &[f64; HUES], at: usize) -> f64 {
    values.get(at.checked_rem(HUES).unwrap_or(0)).copied().unwrap_or_default()
}

/// A still of the video with its second in it.
pub struct Still {
    pub t: f64,
    pub tone: Vec<(usize, f64)>,
}

/// A part of the song.
pub struct Part {
    pub t: f64,
    pub end: f64,
}

impl Part {
    pub fn of(scene: &Value) -> Result<Self> {
        let number = |key| {
            let value = scene.as_object().ok_or(Raised::Python("TypeError"))?.get(key).ok_or(Raised::Python("KeyError"))?;
            value.as_f64().ok_or(Raised::Python("TypeError"))
        };
        Ok(Self { t: number("t")?, end: number("end")? })
    }
}

/// The hues of the stills of the parts `from..to`.
fn over(shots: &[Vec<&Still>], from: usize, to: usize) -> Result<[f64; HUES]> {
    hues(shots.get(from..to).unwrap_or_default().iter().flatten().map(|still| &still.tone))
}

/// `[{"from": first part, "shade", "light"}]`: which hue rules the video in which parts, measured in its pictures. It turns
/// where the hues before and after differ most, and nowhere when they are the same all along; three chapters at most, none
/// for a video without colour. `palette`: the colours of the sheet.
pub fn chapters(stills: &[Still], parts: &[Part], palette: &[String]) -> Result<Vec<Value>> {
    let shots: Vec<Vec<&Still>> = parts.iter().map(|s| stills.iter().filter(|one| s.t <= one.t && one.t < s.end).collect()).collect();
    let mut borders = vec![0, parts.len()];
    while borders.len() < 4 {
        let mut best = (TURNED, 0);
        for pair in borders.windows(2) {
            let &[a, z] = pair else { continue };
            for k in a.saturating_add(1)..z {
                let [before, after] = [over(&shots, a, k)?, over(&shots, k, z)?].map(|v| {
                    // neighbours are nearly the same
                    let mut wide = [0.0; HUES];
                    for (i, one) in wide.iter_mut().enumerate() {
                        *one = (round(&v, i.saturating_add(HUES - 1)) + round(&v, i) + round(&v, i.saturating_add(1))) / 3.0;
                    }
                    wide
                });
                let apart = num::sum(before.iter().zip(after).map(|(x, y)| (x - y).abs())) / 2.0;
                if apart > best.0 || apart == best.0 && k > best.1 {
                    best = (apart, k);
                }
            }
        }
        if best.1 == 0 {
            break;
        }
        borders.push(best.1);
        borders.sort_unstable();
        borders.dedup();
    }
    let mut out = Vec::new();
    for pair in borders.windows(2) {
        let &[a, z] = pair else { continue };
        let hues = over(&shots, a, z)?;
        if hues.iter().all(|much| *much == 0.0) {
            continue; // the lyrics say what colour it has
        }
        let beside = |i: usize| (round(&hues, i.saturating_add(HUES - 1)), round(&hues, i), round(&hues, i.saturating_add(1)));
        let mut k = 0;
        let mut most = f64::MIN;
        for i in 0..HUES {
            let (l, at, r) = beside(i);
            if l + at + r > most {
                (k, most) = (i, l + at + r);
            }
        }
        let (l, at, r) = beside(k);
        let sum = l + at + r;
        let lean = (r - l) / if sum == 0.0 { 1.0 } else { sum };
        let mut hue = ((k as f64 + lean) / HUES as f64).rem_euclid(1.0);
        // the sheet knows the shade of it better than small dark pictures
        let far = |h: f64, hue: f64| ((h - hue + 0.5).rem_euclid(1.0) - 0.5).abs();
        let mut near: Option<f64> = None;
        for colour in palette {
            let part = |from: usize| {
                let letters: String = colour.chars().skip(from).take(2).collect();
                u8::from_str_radix(text::strip(&letters), 16).map_err(|_wrong| Raised::Python("ValueError"))
            };
            let (h, _, s) = rgb_to_hls(f64::from(part(1)?) / 255.0, f64::from(part(3)?) / 255.0, f64::from(part(5)?) / 255.0);
            if s > 0.25 && far(h, hue) < 0.09 && near.is_none_or(|near| far(h, hue) < far(near, hue)) {
                near = Some(h);
            }
        }
        hue = near.unwrap_or(hue);
        let colour = |light: f64, sat: f64| {
            let parts = hls_to_rgb(hue, light, sat).map(|v| format!("{:02x}", whole((v * 255.0).round_ties_even())));
            format!("#{}", parts.concat())
        };
        out.push(json!({"from": a, "shade": colour(0.085, 0.45), "light": colour(0.36, 0.5)}));
    }
    Ok(out)
}

/// The rows of the model's answer by their number, and what it says turns; `None` when fewer than seven in ten of the parts
/// are told.
pub fn told(said: &str, parts: usize) -> Result<Option<(Map<String, Value>, String)>> {
    static ROW: LazyLock<std::result::Result<Re, crate::py::re::ReError>> =
        LazyLock::new(|| Re::new(r"^\W*S(\d+)\W*:\s*(.+)$", Flags::MULTILINE));
    let row = ROW.as_ref().map_err(Clone::clone)?;
    let mut told = Map::new();
    for m in row.finditer(said)? {
        let (Some(number), Some(what)) = (m.group(1), m.group(2)) else { continue };
        // `int` takes every digit that `\d` does; one too large for a count is past every part
        let number = number
            .chars()
            .try_fold(0_usize, |all, digit| all.checked_mul(10)?.checked_add(usize::try_from(text::decimal_digit(digit)?).ok()?));
        if let Some(number) = number.filter(|number| *number < parts) {
            told.insert(number.to_string(), Value::from(cut(&decent(what)?, 300)));
        }
    }
    if (told.len() as f64) < 0.7 * parts as f64 {
        return Ok(None);
    }
    let turn = Re::new(r"^\W*TURN\W*:\s*(.+)$", Flags::MULTILINE)?.search(said)?;
    let turn = match turn.as_ref().and_then(|turn| turn.group(1)) {
        Some(turn) => cut(&decent(turn)?, 300).to_owned(),
        None => String::new(),
    };
    Ok(Some((told, turn)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn still(t: f64, rgb: [u8; 3]) -> Still {
        Still { t, tone: tone(&rgb.repeat(32 * 18)) }
    }

    #[test]
    fn the_light_turns_where_the_hues_differ_most_and_grey_has_no_chapter() -> Result<()> {
        let parts: Vec<Part> = (0..4).map(|k| Part { t: f64::from(k), end: f64::from(k + 1) }).collect();
        let teal = [20, 120, 110];
        let rust = [170, 70, 20];
        let stills = vec![still(0.5, teal), still(1.5, teal), still(2.5, rust), still(3.5, rust)];
        let chapters = chapters(&stills, &parts, &[])?;
        assert_eq!(chapters.iter().map(|c| c["from"].clone()).collect::<Vec<_>>(), [json!(0), json!(2)]);
        let grey: Vec<Still> = (0..4).map(|k| still(f64::from(k) + 0.5, [90, 90, 90])).collect();
        assert!(super::chapters(&grey, &parts, &[])?.is_empty());
        Ok(())
    }
}
