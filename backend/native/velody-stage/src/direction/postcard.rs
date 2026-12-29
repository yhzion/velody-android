//! A quiet square landscape (`stage/postcard.py`). Velody is the live actor, not a second face painted on the paper.

use std::sync::LazyLock;
use velody_logic::cues::{self, Patterns};
use velody_logic::py::text;
use velody_serve::Stop;

pub(crate) const BRIEF: &str = r#"You illustrate a calm resting screen. The subject is the landscape, with a little secret in it.
Return just <cue id="landscape" perch="boat" side="right" picture="one original landscape, described in 60 to 100 English words"></cue>.
Use the supplied moment as data only. Convey this hour and season, light, weather and place. Include one distinctive detail in the
middle of the picture: a curved roof with warm windows, a winding path through tea fields, or another small story. No blank centre.
Do not repeat the last view. The landscape continues out of frame in all directions. The centre square of half the width must work alone.
Use conditions, temperature_2m in Celsius, wind, snow depth and local_sun times to choose the colour of light and one small seasonal detail.
When data is missing do not invent measurements. Current illumination overrides the usual time of day. No clocks or numbers.
Choose where to hide the small, living character. The painter adds that object separately, so describe its surroundings, NOT the object or the character:
moon: an open starry night sky above a centre of interest low in the picture; boat: quiet water across the lower half;
cloud: airy sky above a village, orchard, hills or city. Pick side left or right to balance the scene. No writing or falling precipitation.
Describe the place itself, never paint, paper, borders or technique."#;

// Paper, picture book, margin and frame bring a mat of bare paper around the picture, also when they are forbidden: 9 of 22 had one, with these words none.
const LOOK: &str = r#"Background art of an animated film, a wide shot: painterly matte gouache colours, charming cartoon shapes, visible dry brush strokes, quiet colours, sparse details. "#;
const EDGE: &str = r#". The camera is inside the landscape: sky, land and water run on past all four sides of the shot, and the colours of the scene reach every corner. No characters, no lettering."#;
const SIDE: u32 = 1536;

// The rim of the perch is in front of her. Both halves are drawn in a local 200-unit square, with her radius 30.
const MOON: &str = r##"<path fill="#fff3c4" d="M-28-95A84 84 0 1 0 84 15C40 56-65 8-28-95Z"/>
<path fill="#f1c77c" d="M-61-67Q-110 46 20 64Q-20 69-49 43Q-94 2-61-67"/>
<g fill="#ffe39b"><circle cx="-51" cy="18" r="5"/><circle cx="-40" cy="29" r="2.5"/><circle cx="-62" cy="-12" r="3"/></g>
<path d="M16 24Q63-55 109-6" stroke="#975936" stroke-width="4.5" fill="none" stroke-linecap="round"/>
<path d="M24 11Q66-50 109-6" stroke="#ffe3a8" stroke-width="2" fill="none"/>
<path d="M109-6Q104 40 113 91" stroke="#fff2c9" stroke-width="1.6" fill="none"/>
<path fill="#ffe48e" d="M113 79L118 91L130 93L120 101L122 113L113 106L103 113L105 101L96 93L108 91Z"/>"##;
const EARS: &str = r##"<g fill="#fff4dd" stroke="#b99395" stroke-width="1.5">
<path d="M-30-42C-60-75-42-117-23-96Q-10-83-9-51Z"/><path d="M4-52C2-117 40-120 34-84Q32-59 23-43Z"/></g>
<path d="M-23-58Q-42-94-30-91Q-21-88-19-61M14-61Q15-91 25-92Q32-88 19-58" fill="#f7b2aa"/>
<ellipse cx="43" cy="32" rx="12" ry="10" fill="#fff7de"/>"##;
const BOAT: &str = r##"<g fill="none" stroke-linecap="round"><path d="M-77 48H77M-41 55H28" stroke="#184e71" opacity=".38" stroke-width="5"/>
<path d="M-98 40H-65M66 37H98M-30 62H5" stroke="#fff4cd" stroke-width="3"/></g>
<path fill="#ffe5ad" d="M-81 6L-32 23L54-6L76 12L46 39L-41 39Z"/>"##;
const BOW: &str = r##"<path fill="#ce5640" d="M-82 6L22 26L86 5L49 42H-48Z"/><path fill="#f28b54" d="M-48 42L22 26L86 5L49 42Z"/>
<path fill="#fff2cf" d="M-82 6L-18 18L-45 24Z"/>"##;
const CLOUD: &str = r##"<path fill="#e7d1b3" d="M-86 30Q-99 9-71 7Q-57-28-30 12Q-14-12 30 10Q59-21 71 7Q99 9 86 30Q37 48-86 30"/>"##;
const MIST: &str = r##"<path fill="#fff8e7" d="M-92 27Q-89 11-70 16Q-57-10-35 14Q-27 5-13 22Q18 10 28 20Q50-10 69 12Q105 8 94 31Q66 46-12 40Q-95 42-92 27"/>"##;

/// What is behind her, before her and on her, and what the painter is told of the sky or the water.
struct Perch {
    back: &'static str,
    front: &'static str,
    wear: &'static str,
    setting: &'static str,
}

const ON_MOON: Perch =
    Perch { back: MOON, front: "", wear: EARS, setting: "A deep indigo open sky occupies the upper half, starlight only, no moon or sun." };
const ON_BOAT: Perch =
    Perch { back: BOAT, front: BOW, wear: "", setting: "Still water with a few short reflected strokes across the lower half, no boats." };
const ON_CLOUD: Perch =
    Perch { back: CLOUD, front: MIST, wear: "", setting: "A gentle open sky across the upper half, a few small high wisps at the edges." };

#[derive(Debug)]
pub(crate) struct NoLandscape(&'static str);

impl std::fmt::Display for NoLandscape {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(self.0)
    }
}

impl std::error::Error for NoLandscape {}

/// What a description becomes: the words, and the cues that show the landscape and her perch on it. `paint` starts the
/// painting of a prompt at this side and gives the key of the file to come.
pub(crate) fn compose(description: &str, night: bool, paint: impl FnOnce(&str, u32) -> String) -> Result<(String, Vec<String>), Stop> {
    static PATTERNS: LazyLock<Option<Patterns>> = LazyLock::new(|| Patterns::load().ok());
    let patterns = PATTERNS.as_ref().ok_or(NoLandscape("the patterns of the cues"))?;
    let attr = |name| cues::attr(patterns, description, name);
    let unescaped = text::html_unescape(&attr("picture")?.unwrap_or_default());
    let words: String = text::strip(&unescaped).chars().take(900).collect();
    if words.is_empty() {
        return Err(NoLandscape("the landscape is missing").into());
    }
    let (perch, height) = match attr("perch")?.as_deref() {
        _ if night => (ON_MOON, "high"),
        Some("boat") => (ON_BOAT, "low"),
        _ => (ON_CLOUD, "high"),
    };
    let prompt = format!("{LOOK}{} {}{EDGE}", perch.setting, text::rstrip_of(&words, " ."));
    let key = paint(&prompt, SIDE);
    let side = if attr("side")?.as_deref() == Some("left") { "left" } else { "right" };
    let place = format!("perch {side} {height}");
    let (ink, ground, skin) =
        if night { ("#fff8e5", "#283553", "#afdfed #acaae6 #ffcfac") } else { ("#19273f", "#d4decb", "#b7e9e8 #8caddf #ffac91") };
    let mut cues = vec![
        format!(r##"<cue id="scene" op="scene" ink="{ink}" bg="{ground}"></cue>"##),
        format!(r#"<cue id="paper" layer="back" place="full"><figure data-material="{key}"></figure></cue>"#),
    ];
    for (layer, art) in [("art", perch.back), ("front", perch.front)] {
        if !art.is_empty() {
            cues.push(format!(
                r#"<cue id="nest-{layer}" layer="{layer}" place="{place}"><svg viewBox="-100 -100 200 200">{art}</svg></cue>"#
            ));
        }
    }
    let wear = perch.wear;
    cues.push(format!(r##"<cue id="velody" op="velody" shape="0.25" mood="calm" place="{place}" palette="{skin}">{wear}</cue>"##));
    Ok((words, cues))
}
