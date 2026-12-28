//! S14, surfaces (`surfaces.py`): repeatable patterns for the solid surfaces of the song. The stage lights and colours them.
//! A tile is painted once and kept; `painter::Studio` paints it, the darkroom makes it repeat without a seam.
#![allow(dead_code, reason = "nobody dresses a scene yet; whoever collects the slice that does takes this line away")]

use crate::mount;
use crate::painter::{Fault, Look, Recipe, Studio, aside};
use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use velody_logic::py::re::{Flags, Re, ReError};
use velody_logic::song_space::Plan;
use velody_logic::sys;

/// `tile_index.ROLES`: the parts of a scene that can wear a tile.
const ROLES: [&str; 4] = ["floor", "body", "trim", "cloth"];
const SOLIDS: &str = "plaster stone concrete marble wood metal cloth brick tile asphalt sand snow lacquer paper rust grass stripes checker planks velvet dots plastic";
/// So many tiles wait to be painted at most.
const WAITING: usize = 6;
static NAME: LazyLock<Result<Re, ReError>> = LazyLock::new(|| Re::new(r"[a-z]{2,18}(?:-[a-z]{2,18}){0,4}", Flags::EMPTY));

const PATTERNS: [(&str, &str); 24] = [
    ("oak-grain", "long flowing oak wood grain on a flat sawn board, honey grain, a few cathedrals and pores"),
    ("walnut-parquet", "walnut parquet floor, diagonal herringbone of small interlocking polished wooden boards"),
    ("travertine", "pale limestone travertine, organic irregular little holes and fine horizontal mineral bands"),
    ("black-slate", "split dark graphite slate, subtle rough overlapping cleaved rock strata"),
    ("veined-marble", "pale honed natural marble with a network of soft wispy branching grey veins and fine limestone grains"),
    ("river-pebbles", "densely packed smooth flat river pebbles, tumbled rounded shapes in warm grey tones"),
    ("terrazzo", "modern poured terrazzo, small angular ivory, stone and dark basalt chips in muted warm cement"),
    (
        "lime-plaster",
        "soft matte mineral limewash, pale ivory Venetian plaster with delicate random cloudy circular trowel marks and speckled texture",
    ),
    ("cast-concrete", "cast architectural concrete, scattered air pores, fine aggregate and soft mottling"),
    ("kiln-brick", "weathered brickwork, staggered rows of handmade fired clay bricks in thin pale mortar"),
    ("glazed-mosaic", "ceramic mosaic, many small hand-glazed square tiles set in a grid with pale grout"),
    ("woven-linen", "close up of fine woven natural flax linen fabric, visible warp and weft with slubs, no folds"),
    ("wave-brocade", "woven silk brocade with a repeating scalloped ocean wave motif in two soft tones, no folds"),
    (
        "brushed-steel",
        "brushed stainless steel, thousands of fine matte silvery parallel horizontal strokes, uniform long linear brush grain",
    ),
    ("verdigris", "oxidised copper patina, mottled teal crystalline weathering with small warm exposed copper flecks"),
    ("fibrous-paper", "handmade ivory mulberry paper, fine irregular fibres embedded in the paper"),
    (
        "dune-ripples",
        "wind rippled sand, many shallow irregular short ripples branching and merging into one another, detailed grains of sand",
    ),
    ("forest-moss", "dense velvety carpet of forest moss, tiny green fronds in varied clusters"),
    ("carved-jade", "translucent jade stone, cool sea green with pale swirls and darker nephrite flecks, honed matte finish"),
    (
        "indigo-damask",
        "midnight indigo woven silk, intricate botanical damask of curling silver fern tips, all over small scale symmetrical repeat, no folds",
    ),
    ("celadon-crackle", "celadon porcelain, pale turquoise glaze full of a delicate web of dark crackle lines"),
    (
        "hammered-brass",
        "close-up texture of irregular shallow dimpled hand hammered gold brass, tiny round dimples of consistent size, no perspective",
    ),
    ("star-inlay", "intricate geometric marquetry of small eight pointed stars in walnut and ivory maple veneer, tessellated, straight on"),
    ("pebbled-leather", "macro of pebbled fine grain cognac leather, organic granular pores and wrinkles, no stitching"),
];

fn floor(kind: &str) -> Option<&'static str> {
    match kind {
        "planks" => Some("walnut-parquet"),
        "stone" => Some("travertine"),
        "concrete" => Some("cast-concrete"),
        "tile" => Some("glazed-mosaic"),
        "sand" => Some("dune-ripples"),
        "grass" => Some("forest-moss"),
        _ => None,
    }
}

/// What a tile with this word in its name is made of.
fn finish(word: &str) -> Option<&'static str> {
    match word {
        "wood" | "oak" | "bamboo" | "marquetry" => Some("wood"),
        "walnut" => Some("planks"),
        "steel" | "brass" | "copper" | "metal" => Some("metal"),
        "verdigris" => Some("rust"),
        "pearl" | "jade" | "marble" => Some("marble"),
        "slate" | "travertine" => Some("stone"),
        "celadon" | "porcelain" | "glazed" => Some("tile"),
        "brick" => Some("brick"),
        "concrete" => Some("concrete"),
        "linen" | "damask" | "brocade" => Some("cloth"),
        "plastic" => Some("plastic"),
        "paper" => Some("paper"),
        "plaster" => Some("plaster"),
        _ => None,
    }
}

/// The index of the tiles (`tile_index.py`).
pub(crate) trait Index: Send + Sync {
    /// `tile_index.remember`: a tile was painted. It reports its own failures.
    fn remember(&self, name: &str, tile: &Path);
}

fn missing(what: &str) -> Fault {
    Fault::Picture(format!("a scene without {what}"))
}

/// Resolve only the chosen roles. Water, lights and the words keep their own shaders.
pub(crate) fn dress(studio: &Studio, index: &Arc<dyn Index>, scene: &mut Plan) -> Result<(), Fault> {
    let requested = scene.patterns.take().unwrap_or_default();
    let forms = scene.forms.as_ref().ok_or_else(|| missing("forms"))?;
    let mut used: HashSet<&str> =
        forms.values().flatten().flat_map(|part| [part.matter.as_deref(), part.leaf.as_deref()]).flatten().collect();
    used.insert(scene.ground.as_ref().and_then(|ground| ground.matter.as_deref()).ok_or_else(|| missing("a ground"))?);
    let matters = scene.matters.as_mut().ok_or_else(|| missing("matters"))?;
    let told = scene.told.as_deref().is_some_and(|told| !told.is_empty());
    let name_rule = NAME.as_ref().map_err(|why| Fault::from(why.clone()))?;
    for role in ROLES {
        let matter = matters.get_mut(role).ok_or_else(|| missing(role))?;
        matter.tile = None;
        if !used.contains(role) {
            continue;
        }
        let kind = matter.kind.as_deref().ok_or_else(|| missing("a kind"))?;
        if !SOLIDS.split(' ').any(|solid| solid == kind) {
            continue;
        }
        let mut name = requested.get(role).map(String::as_str).filter(|name| !name.is_empty());
        if name.is_none() && role == "floor" && !told {
            name = floor(kind);
        }
        if matches!(kind, "snow" | "grass" | "sand") && name != floor(kind) {
            continue;
        }
        let Some(name) = name.filter(|name| *name != "plain") else { continue };
        if name_rule.fullmatch(name)?.is_none() {
            continue;
        }
        let bundled = studio.places.library.join(format!("{name}.webp"));
        if PATTERNS.iter().any(|(known, _)| *known == name) && bundled.is_file() {
            matter.tile = Some(format!("/tiles/{name}.webp"));
        } else if let Some(url) = order(studio, index, name) {
            matter.tile = Some(url);
        }
        if matter.tile.is_some()
            && let Some(made_of) = name.split('-').find_map(finish)
        {
            matter.kind = Some(made_of.to_owned());
        }
    }
    Ok(())
}

/// Where the tile of this name is, or is going to be; none when too many wait.
fn order(studio: &Studio, index: &Arc<dyn Index>, name: &str) -> Option<String> {
    let key = format!("tile-{name}.webp");
    let url = format!("/media/tiles/{key}");
    let shared = studio.places.nas.is_some();
    let pending = Rc::clone(&studio.process.pending);
    if pending.borrow().contains(&key) || (!shared && studio.places.tiles.join(&key).is_file()) {
        return Some(url);
    }
    if pending.borrow().len() >= WAITING {
        return shared.then_some(url);
    }
    let description =
        PATTERNS.iter().find(|(known, _)| *known == name).map_or_else(|| name.replace('-', " "), |(_, words)| (*words).to_owned());
    pending.borrow_mut().insert(key.clone());
    let (painter, index, jobs, tile) = (studio.clone(), Arc::clone(index), Rc::clone(&studio.jobs), key.clone());
    let name = name.to_owned();
    let job = studio.submit(studio.process.surfaces.enter(), async move {
        let made = if shared {
            prepare(&painter, &index, &tile, &description).await
        } else {
            generate(&painter, &index, &tile, &description).await
        };
        // What Python's done callback does: only its own maker takes a shared tile off.
        pending.borrow_mut().remove(&tile);
        jobs.borrow_mut().remove(&tile);
        if let Err(why) = &made {
            sys::report(format_args!("no surface {name}: {why}"));
        }
        made
    });
    studio.jobs.borrow_mut().insert(key, job);
    Some(url)
}

/// Only publish a finished tile. A raw image is not a cache hit, even after an interrupted render.
async fn generate(studio: &Studio, index: &Arc<dyn Index>, key: &str, description: &str) -> Result<(), Fault> {
    let prompt = format!(
        "Seamless repeating PBR albedo texture, {description}. Orthographic scan perpendicular to a flat surface, uniform scale and neutral diffuse light. Fine detail right to all four edges. No perspective, border, objects, words, lettering, logos, glare, vignette or cast shadows."
    );
    let recipe = Recipe {
        prompt,
        size: Some((1024, 1024)),
        source: None,
        look: Look::Tile { brushed: key == "tile-brushed-steel.webp" },
        artwork: Vec::new(),
        plain: None,
    };
    studio.paint(key, &recipe, &recipe.prompt, &[]).await?;
    let name = key.strip_prefix("tile-").and_then(|name| name.strip_suffix(".webp")).unwrap_or(key).to_owned();
    let (index, tile) = (Arc::clone(index), studio.places.tiles.join(key));
    aside(move || index.remember(&name, &tile)).await
}

/// On the share the tile may be there already: it is looked at through the verified mount, never painted over.
async fn prepare(studio: &Studio, index: &Arc<dyn Index>, key: &str, description: &str) -> Result<(), Fault> {
    let (tiles, nas, name) = (studio.places.tiles.clone(), studio.places.nas.clone(), key.to_owned());
    match aside(move || mount::stamp(&tiles, nas.as_ref(), &name)).await? {
        Ok(_) => Ok(()),
        Err(why) if why.kind() == io::ErrorKind::NotFound => generate(studio, index, key, description).await,
        Err(why) => Err(Fault::File(why)),
    }
}
