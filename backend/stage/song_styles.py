"""The hand a song is painted with. Every genre has a few styles that suit it; each play takes one of them, for the whole song."""
from __future__ import annotations

import json
import random
import re
from dataclasses import dataclass

from common import DATA

FILE = DATA / "styles.json"  # which one every song had last, and which one was the last of all
KEPT = 300  # songs
ARTWORK = "album artwork"  # the look of the release itself; it belongs to every genre
OTHER = "other"

# genres -> styles. A genre is a key of the ear (track["taste"]) or of the sheet (song_concept.py).
TABLE = {
    ("kpop", "pop", "latin", "reggae"): ("cartoon", "pop art", "Y2K graphics", "3D clay", "collage"),
    ("hiphop",): ("graffiti", "bold line cartoon", "film photograph", "collage", "screen print"),
    ("rnb", "funk"): ("film photograph", "oil painting", "art deco", "abstract", "realism"),
    ("ballad",): ("watercolour anime background", "watercolour", "impressionist oil", "film photograph", "pencil drawing"),
    ("indie", "folk", "country"): ("watercolour anime background", "gouache", "paper cut-out", "pencil drawing", "film photograph"),
    ("rock", "metal", "punk"): ("expressionism", "black-and-white manga", "screen print", "surrealism", "realism"),
    ("edm", "synthwave", "ambient"): ("abstract", "low-poly 3D", "Y2K graphics", "pixel art", "surrealism"),
    ("jazz", "blues"): ("art deco", "abstract", "oil painting", "ink line drawing", "black-and-white film photograph"),
    ("classical",): ("ink wash", "impressionist oil", "watercolour", "abstract", "realism"),
    ("trot",): ("Korean folk painting", "retro poster", "cartoon", "oil painting", "film photograph"),
    ("gugak",): ("ink wash", "Korean folk painting", "paper cut-out", "abstract"),
    ("citypop",): ("1980s anime", "retro poster", "gouache", "pixel art", "film photograph"),
    ("jpop",): ("cel animation", "watercolour anime background", "cartoon", "woodblock print", "pixel art"),
    ("soundtrack",): ("realism", "watercolour anime background", "oil painting", "watercolour", "surrealism"),
    ("children",): ("cartoon", "crayon", "3D clay", "paper cut-out", "storybook watercolour"),
    ("carol",): ("storybook watercolour", "stained glass", "paper cut-out", "cartoon", "retro poster"),
    (OTHER,): ("realism", "watercolour", "abstract", "cartoon", "film photograph"),
}
GENRES = {genre: styles for genres, styles in TABLE.items() for genre in genres}
MEANT = {"trot": "Korean ppongjjak with bent notes, not just any old song", "ballad": "slow song of feeling, of any decade", "gugak": "traditional Korean music", "citypop": "1980s urban pop", "jpop": "Japanese pop, anime songs",
         "soundtrack": "song of a film, drama or game", "carol": "Christmas song"}  # keys that do not say it themselves


@dataclass(frozen=True)
class Style:
    """A picture reads "medium: motif, hand. Colours: those of the song"."""
    medium: str
    hand: str
    spoken: str  # how he asks for it, a pattern
    coloured: bool = True


STYLES = {
    "cartoon": Style("A modern cartoon illustration", "bold clean outlines, flat bright colours, simple rounded shapes", "카툰|만화|cartoon"),
    "bold line cartoon": Style("A street cartoon", "very thick black marker outlines, flat saturated colours, exaggerated chunky shapes", "굵은 ?선(?: ?카툰)?"),
    "pop art": Style("A pop art print", "thick black contours, large halftone dots, flat colour blocks, 1960s comic look", "팝 ?아트|pop ?art"),
    "Y2K graphics": Style("Y2K computer graphics", "glossy chrome and translucent plastic, airbrushed gradients, lens flares, floating orbs", "y2k|와이투케이|세기말"),
    "3D clay": Style("A claymation miniature, everything sculpted from soft plasticine",
                     "all of it matte clay with fingerprints and rounded toy shapes, clay walls and floor", "클레이|찰흙|점토|clay"),
    "collage": Style("A cut-and-paste paper collage", "pieced together from torn magazine scraps and coloured paper, visible scissor edges, flat", "콜라주|콜라쥬|collage"),
    "graffiti": Style("A spray-painted street mural on a brick wall", "bold outlines, drips, overspray and vivid fades, flat paint only", "그래피티|그라피티|graffiti"),
    "film photograph": Style("An analogue 35mm film photograph", "natural light, soft grain, slight halation, faded colours", "필름(?: ?사진)?|film photo"),
    "screen print": Style("A screen print poster", "three flat ink layers, slightly misaligned, rough ink texture, strong simplified shapes",
                          "스크린 ?인쇄|실크 ?스크린|screen ?print"),
    "oil painting": Style("A classical oil painting on canvas", "rich layered pigment, visible brushwork, deep light and shadow", "유화|oil paint"),
    "art deco": Style("An art deco poster", "geometric symmetry, stepped lines, sunburst fans, gold and black, smooth gradients", "아르 ?데코|art ?deco"),
    "abstract": Style("An abstract expressionist canvas", "dissolved into large colour fields, sweeping strokes and simple shapes, barely recognisable, thick paint", "추상|abstract"),
    "realism": Style("A photorealistic image", "natural detail, true materials, cinematic light, sharp focus", "사실|실사|리얼|realis"),
    "watercolour anime background": Style("A hand-painted animation background", "soft watercolour and gouache, luminous sky, lush detail, gentle natural light, nostalgic and quiet",
                                          "지브리|애니메이션 ?배경|ghibli"),
    "watercolour": Style("A loose watercolour painting on rough paper", "transparent washes, bleeding edges, white paper left open", "수채|watercolou?r"),
    "impressionist oil": Style("An impressionist oil painting", "all in short broken dabs of pure colour, shimmering daylight, no outlines, soft blurred forms",
                               "인상(?:주의|파)(?: ?유화)?|impressionis"),
    "pencil drawing": Style("A graphite pencil sketch on cream paper", "only fine grey hatching and contour lines, unfinished edges, no colour", "연필|스케치|pencil|sketch", False),
    "gouache": Style("A gouache illustration", "opaque matte paint, flat layered shapes, dry-brush edges, muted warm colours", "과슈|구아슈|gouache"),
    "paper cut-out": Style("A layered paper-cut diorama", "every part a flat sheet of coloured card, stacked in relief with crisp edges and small cast shadows", "종이|페이퍼|paper"),
    "expressionism": Style("An expressionist painting", "distorted angular shapes, violent thick strokes, clashing colours, harsh contrast", "표현주의|expressionis"),
    "black-and-white manga": Style("A black-and-white manga panel", "pure black ink on white, heavy solid blacks, screentone dots, speed lines, no grey, no speech bubbles",
                                   "흑백 ?만화|망가|manga", False),
    "surrealism": Style("A surrealist oil painting", "gigantic, floating above an endless empty desert with long shadows, smooth and dreamlike", "초현실|surreal"),
    "low-poly 3D": Style("A low-poly 3D render", "faceted triangular surfaces, flat shading, simple geometry, clean gradient light", "로우 ?폴리|low.?poly"),
    "pixel art": Style("16-bit pixel art", "large visible square pixels, limited palette, dithering, retro video game scene", "픽셀|도트|pixel"),
    "ink line drawing": Style("A brush-pen ink drawing", "few loose black lines on white paper, one or two flat spots of colour, much empty space", "잉크|펜화|ink line"),
    "black-and-white film photograph": Style("A black-and-white 35mm photograph", "monochrome silver print, high contrast, smoky side light, deep shadows, coarse grain",
                                             "흑백(?: ?필름)?(?: ?사진)?|black.and.white", False),
    "ink wash": Style("An East Asian ink wash painting on rice paper", "a few wet strokes of diluted black ink, misty empty space, one faint tint", "수묵|ink ?wash", False),
    "Korean folk painting": Style("A traditional Korean folk painting on aged mulberry paper", "flat mineral pigments, fine dark outlines, stylised clouds and peonies, no perspective",
                                  "민화|folk paint"),
    "retro poster": Style("A vintage 1960s printed poster illustration", "faded offset inks, simplified shapes, paper creases, warm limited palette", "복고|레트로|retro"),
    "1980s anime": Style("A 1980s hand-painted anime cel", "city-night pastel glow, airbrushed gradients, hard ink outlines, two flat shadow tones", "80년대(?: ?애니메이션| ?애니)?|80s"),
    "cel animation": Style("A modern anime film still", "crisp thin outlines, two-tone cel shading, vivid dramatic sky, glowing rim light", "셀 ?애니메이션|셀 ?애니|애니|anime"),
    "woodblock print": Style("A Japanese woodblock print", "flat colour areas, flowing black contour lines, visible wood grain, gradated sky", "우키요에|목판|woodblock|ukiyo"),
    "crayon": Style("A small child's wax crayon drawing on white paper", "wobbly naive outlines, thick scribbled waxy strokes, flat", "크레용|크레파스|crayon"),
    "storybook watercolour": Style("A children's picture-book page", "wobbly ink outline, soft watercolour, cosy rounded forms, warm light", "동화(?:책)?(?: ?수채화?)?|그림책|storybook"),
    "stained glass": Style("A stained glass window filling the whole frame", "made only of jewel-coloured glass pieces joined by thick black lead lines, light shining through",
                           "스테인드 ?글라스|stained"),
}
_WIDE = ("oil painting", "film photograph", "watercolour", "black-and-white film photograph", "cartoon", "cel animation")  # said within the names of others
_NAMES = [(name, style.spoken) for name, style in STYLES.items() if name not in _WIDE]
_NAMES += [(name, STYLES[name].spoken) for name in _WIDE] + [(ARTWORK, "앨범|아트워크|album|artwork")]
_NOT_AFTER = r"[^,.]{0,8}?(?:말고|빼|싫|아니|없이|그만|하지 ?마)"
_NOT_BEFORE = r"(?:\bno\b|\bnot\b|without|instead of)\s+(?:\w+\s+){0,2}"


def wished(looks: list[str]) -> tuple[str | None, set[str]]:
    """Which style he has asked for, and which he does not want; what he said last counts."""
    want, against = None, set()
    for text in looks:
        for name, spoken in _NAMES:
            if not (said := re.search(rf"(?P<before>{_NOT_BEFORE})?(?:{spoken})(?P<after>{_NOT_AFTER})?", text, re.I)):
                continue
            if said["before"] or said["after"]:
                against.add(name)
                want = None if want == name else want
            else:
                want = name
                against.discard(name)
            text = f"{text[:said.start()]}, {text[said.end():]}"  # "흑백 만화" is not a cartoon as well
    return want, against


def choose(genre: str, song: str, looks: list[str]) -> str:
    """The style of this play: what he asked for, else one that suits the genre, neither the song's last one nor that of the song before."""
    try:
        past = json.loads(FILE.read_text())
    except (OSError, ValueError):
        past = {"last": "", "songs": {}}
    want, against = wished(looks)
    row = [name for name in (ARTWORK, *GENRES.get(genre, GENRES[OTHER])) if name not in against] or [ARTWORK]
    style = want or random.choice([name for name in row if name not in (past["last"], past["songs"].get(song))] or row)
    songs = {**{name: had for name, had in past["songs"].items() if name != song}, song: style}
    FILE.write_text(json.dumps({"last": style, "songs": dict(list(songs.items())[-KEPT:])}, ensure_ascii=False))
    return style
