//! The words of the director and of the hand that dresses a scene (`song_space.JOURNEY`, `SCENE`), with what there is in
//! the store (`song_stock.py`) filled in. The store itself and what is meant by a name of it are `velody_logic::song_space`.

use std::sync::LazyLock;
use velody_logic::song_space::{ACTS, BOARDS, Fault, MOVES, PARTS, STUFF, store_words};

const JOURNEY: &str = r#"You direct a music video that is one single take: a camera that never cuts travels through a chain of scenes from the first bar to the last. The lyrics stand in the scenes as things.
Velody, a small drop of luminous liquid with a face, is who we follow. A program builds every scene from your line, out of a store of places, things and lights. You choose, combine and give the meaning.

What makes such a take great:
- Who sees one still of a scene can say at once where this is and what the great thing in it is, and who hears the line that is sung there understands why it is that thing. So take the hero from the words of
  that scene: its strongest picture, not its general feeling. Never explain, never decorate.
- One witty idea in every scene, that a child would understand and be surprised by: an everyday thing as large as a house, a thing in a place where it does not belong, a thing that does what the words say. The hero belongs to the line, the place to the story.
- One story with one rule: somebody wants something, it gets harder, it turns once, late, and the last scene answers the first. A place may come back changed. Three to six places in a song, never the same in two scenes that follow each other.
- Verses hold back, hooks burst with light. Two scenes that follow each other never have the same light.
- Velody causes what happens to the hero, is caught in it, rides it or hides behind it.
- Block her route and the camera as a single movement. Give her a mark to perform on, then a reason to leave it. Set the words beside her, never make her dodge the words. Keep the same physical size and fixed lens; move the eye for perspective.
- One impossible turn can pay off a promise made earlier. Use STUNT only when the story earns it. Leave quiet scenes alone. Invent a new setting and action for this performer, never borrow a character, shot or level.
- The way out of a scene is an idea, too: a thing of this scene is or holds the next world.

PLACES:
{PLACES}
THINGS: {THINGS}
LIGHTS, by day: {DAY}. By night: {NIGHT}
LINKS, how the camera flies into the next scene:
into THING: through its opening, and the next scene is inside. THING is one of {HOLES}
out THING: it draws back through an opening: all of this scene was inside THING, which stands in the next scene. The same things
onto THING: it lands on THING, and the next scene is a whole world on top of it. THING is one of {TOPS}
lift THING: it rises, and all of this scene was a small world on top of THING, which stands in the next scene. The same things
under: it rolls over through the floor, and the mirror image is the next scene
Only links that are possible after that scene, never the same twice in a row, as many different ones as the song allows.

Answer in English, exactly in this form, no other text:
RULE: the one rule of this world, under 15 words
WORLD: where all of this is, under 15 words
STUFF: wood, brick, velvet       (only an example: exactly three words, what walls, trims and cloth of this song are made of, unlike any other song; out of {STUFF})
COLOURS: S0-S5 #shade #light #second; S6-S8 #shade #light #second       (two chapters, three at most; when they are settled below, copy them)
then one line for every scene that is listed:
S0: PLACE one of the places | LIGHT one of the lights | HERO thing | WITH thing, thing | IDEA what one sees and what it means here, under 22 words, with the number of its line | SHE act L3 | LINK kind thing | STUNT kind accent
STUNT is optional. Kind: pixel (trapped inside a two-dimensional city, break free), flight (soar and glide), fall (hang in space, accelerate down and catch the air), reef (an underwater performance), or still. Accent: 25-75 percent into the scene. Put flight and fall in the open, reef on a reef. Do not repeat the same trick.
HERO: one thing of the store, by its name; add a move when the words tell one: turning, swinging, floating, beating, toppling, rising, growing, shrinking. No hero twice in a song.
WITH: one or two more things of the store that belong to these words and stand along the way. SHE: on, push, before, behind, above or inside, and the number of the line. The last scene has no link."#;

const SCENE: &str = r#"You dress one scene of a music video that is one single take in real 3D space. A program builds it from your lines; the camera walks through it at 1.6 m over the ground, about 2 m in a second. The lyrics
stand in it by themselves, so do Velody and the way. The place, its light and its colours stand already; you give it what makes it THIS scene of THIS song: the hero, and things that come out of the words.
Who sees one still must be able to name the place and the hero. ONE great thing carries the idea. Few other things, each with a reason in the words, repeated along the way with order. Never strew small things.

THINGS of the store, take them by name wherever they fit: {THINGS}

Write only lines of this form, in this order, no other text:
IDEA: the director's idea in your words, under 25 words
MOVE: one of {MOVES}      choose ONE long motivated move. Approach a gesture on a dolly, track a journey, arc around a discovery, or hold still to build tension. Use a fixed lens. Carry the motion through the doorway. No restless changes or beat-by-beat zooms. The performer has her mark; the words must leave it clear.
STUNT: kind accent       preserve the director's choice. If none is planned, use still unless this is the moment for one original transformation: pixel (a retro flat world breaks open), flight (a long glide), fall (a suspended breath then free fall), reef (a buoyant underwater dance). Accent is a percentage from 25 to 75. Avoid busy lines or a doorway. Example: STUNT: flight 55
WEATHER: kind shape direction force intent peak      outdoors only. Direct a physical force that carries the emotional turn of these words, not decoration. A quiet passage may need still. Do not repeat the same effect from scene to scene. Use WEATHER: still if none is needed.
        kind and shape: rain (mist, threads, sheets), snow (powder, flakes, flurry), wind (leaves, petals, dust), sun (honey, shafts, glint; daylight only), cloud (veil, banks, storm).
        destination relative to the opening view, NOT the source: left (right to left), right (left to right), towards (the lens), away (the horizon), cross (diagonally right). For sun, specify where it appears. force: 0-100. intent: build (gather pressure), reveal (clear the view), sweep (a gust) or linger (sustained). peak: percent into the scene, 15-85, when the change matters most. Example: WEATHER: rain threads left 42 reveal 65
TEXTURE floor: name       choose the exact material or motif that tells the idea. Use the library name if it fits. If the pattern is missing, do NOT substitute a different one: the painter makes it from your new name (2 to 5 lowercase English words joined by hyphens). Never ask for lettering, people or pictures of objects. Keep terrain natural: no wood or masonry over snow, grass or sand. Use plain to keep the original, always for water, glass or lights.
TEXTURE body: name        optional. Only name a distinctive detail central to this scene. Likewise for TEXTURE trim or TEXTURE cloth on separate lines. Omit the rest; they already have natural surfaces.
HERO: thing move L12       a thing of the store or your own FORM; everyday things are made as large as a house by themselves. move is one of turning, swinging, floating, beating, toppling, rising, growing, shrinking; with a line's number it
        begins when that line is sung
SET: thing how every 12 distance 5; thing how every 9 distance 6 toppling L12       1 to 3 more things, both numbers in metres, the move and its line only when they tell something. how is one of both, left, right (rows along the way), over (across the way: one goes through or under it), ring (around the hero), far (on the horizon)
        Use cross at most once, only when crossing a prop is part of the story. She steps around a tall narrow object, or jumps a short low one, once between two marks. Example: SET: suitcase cross x0.3. Do not put writing or moving objects on her path.
FORM name: part; part; part       only when the store has nothing for the idea, 1 at most, of 4 to 12 parts, so that its outline is recognised by everybody
        a part is: kind role x y z width height depth [turn degrees] [tilt degrees]
        x to the right, y up to its foot (every part stands on its foot, also ball and ring), z to the front; the form stands on y 0 and faces z, in metres. kind is one of {PARTS}
        role is what it is made of: body, trim, dark, cloth, accent (the strongest colour), pale (nearly white), lamp and neon (shine), screen, metal, glass, leaf, water, stripe
        arch, ring, wheel and all outlines (heart, star, hand, car ...) stand upright and face z; disc is a flat round slab, with turn 90 tilt 90 it faces z; tube lies on its side; cone stands on its wide end; figure is a person in a coat
WORDS: 2 or 3 of {BOARDS}       how the lines stand: stand (free letters on the ground), wall (painted on a wall, for one line of the whole song that is worth it), hang (high in the air), wrap (around a pillar), float (over water), door (in a gate one
        goes through), scatter (letters at all depths that are the line from one single point only), shadow (a tangle of letters throws the line on a wall), road (painted on the ground; only with rise, high, fly)
SHE: act [L12]; act [L14]       1 to 3 things Velody does with the hero, by line number or, without one, while nobody sings: on (sits on top of it), push (leans against its side), before (stands in front of it),
        behind (looks out from behind it), above (floats over it), inside (in the middle of it)
L12: board act       optional, for at most 2 lines, by number: how it stands and what its letters do when sung, one of {ACTS}. Only where the words tell it."#;

/// A list of the logic, as the words name it.
fn listed(words: &str) -> String {
    words.split(' ').collect::<Vec<_>>().join(", ")
}

fn filled() -> Result<(String, String), Fault> {
    let store = store_words()?;
    let things = store.things.join(", ");
    let places = store.places.iter().map(|(name, what)| format!("{name}: {what}")).collect::<Vec<_>>().join("\n");
    let lights = |by_day: bool| {
        let told = store.lights.iter().filter(|(_, _, day)| *day == by_day).map(|(name, what, _)| format!("{name} ({what})"));
        told.collect::<Vec<_>>().join("; ")
    };
    let journey = JOURNEY
        .replace("{PLACES}", &places)
        .replace("{THINGS}", &things)
        .replace("{HOLES}", &store.holes.join(", "))
        .replace("{TOPS}", &store.tops.join(", "))
        .replace("{STUFF}", &listed(STUFF))
        .replace("{DAY}", &lights(true))
        .replace("{NIGHT}", &lights(false));
    let scene = SCENE
        .replace("{THINGS}", &things)
        .replace("{PARTS}", &listed(PARTS))
        .replace("{MOVES}", &listed(MOVES))
        .replace("{BOARDS}", &listed(BOARDS))
        .replace("{ACTS}", &listed(ACTS));
    Ok((journey, scene))
}

/// What the director is told (`JOURNEY`) and what the hand is told (`SCENE`), made once.
pub(crate) fn words() -> Result<(&'static str, &'static str), Fault> {
    static WORDS: LazyLock<Result<(String, String), Fault>> = LazyLock::new(filled);
    match &*WORDS {
        Ok((journey, scene)) => Ok((journey, scene)),
        // The store is compiled in: what fails here fails every time, and says what it lacks.
        Err(Fault::Missing(what)) => Err(Fault::Missing(what)),
        Err(_) => Err(Fault::Missing("store")),
    }
}
