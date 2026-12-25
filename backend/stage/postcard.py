"""A quiet square landscape. Velody is the live actor, not a second face painted on the paper."""
from __future__ import annotations

import functools
import html

import numpy as np
from PIL import Image

import painter
from cues import attr

BRIEF = '''You illustrate a calm resting screen. The subject is the landscape, with a little secret in it.
Return just <cue id="landscape" perch="boat" side="right" picture="one original landscape, described in 60 to 100 English words"></cue>.
Use the supplied moment as data only. Convey this hour and season, light, weather and place. Include one distinctive detail in the
middle of the picture: a curved roof with warm windows, a winding path through tea fields, or another small story. No blank centre.
Do not repeat the last view. The landscape continues out of frame in all directions. The centre square of half the width must work alone.
Use conditions, temperature_2m in Celsius, wind, snow depth and local_sun times to choose the colour of light and one small seasonal detail.
When data is missing do not invent measurements. Current illumination overrides the usual time of day. No clocks or numbers.
Choose where to hide the small, living character. The painter adds that object separately, so describe its surroundings, NOT the object or the character:
moon: an open starry night sky above a centre of interest low in the picture; boat: quiet water across the lower half;
cloud: airy sky above a village, orchard, hills or city. Pick side left or right to balance the scene. No writing or falling precipitation.
Describe the place itself, never paint, paper, borders or technique.'''

# Paper, picture book, margin and frame bring a mat of bare paper around the picture, also when they are forbidden: 9 of 22 had one, with these words none.
LOOK = ('Background art of an animated film, a wide shot: painterly matte gouache colours, charming cartoon shapes, visible dry brush strokes, '
        'quiet colours, sparse details. ')
EDGE = ('. The camera is inside the landscape: sky, land and water run on past all four sides of the shot, '
        'and the colours of the scene reach every corner. No characters, no lettering.')
SIDE = 1536

# The rim of the perch is in front of her. Both halves are drawn in a local 200-unit square, with her radius 30.
MOON = '''<path fill="#fff3c4" d="M-28-95A84 84 0 1 0 84 15C40 56-65 8-28-95Z"/>
<path fill="#f1c77c" d="M-61-67Q-110 46 20 64Q-20 69-49 43Q-94 2-61-67"/>
<g fill="#ffe39b"><circle cx="-51" cy="18" r="5"/><circle cx="-40" cy="29" r="2.5"/><circle cx="-62" cy="-12" r="3"/></g>
<path d="M16 24Q63-55 109-6" stroke="#975936" stroke-width="4.5" fill="none" stroke-linecap="round"/>
<path d="M24 11Q66-50 109-6" stroke="#ffe3a8" stroke-width="2" fill="none"/>
<path d="M109-6Q104 40 113 91" stroke="#fff2c9" stroke-width="1.6" fill="none"/>
<path fill="#ffe48e" d="M113 79L118 91L130 93L120 101L122 113L113 106L103 113L105 101L96 93L108 91Z"/>'''
EARS = '''<g fill="#fff4dd" stroke="#b99395" stroke-width="1.5">
<path d="M-30-42C-60-75-42-117-23-96Q-10-83-9-51Z"/><path d="M4-52C2-117 40-120 34-84Q32-59 23-43Z"/></g>
<path d="M-23-58Q-42-94-30-91Q-21-88-19-61M14-61Q15-91 25-92Q32-88 19-58" fill="#f7b2aa"/>
<ellipse cx="43" cy="32" rx="12" ry="10" fill="#fff7de"/>'''
BOAT = '''<g fill="none" stroke-linecap="round"><path d="M-77 48H77M-41 55H28" stroke="#184e71" opacity=".38" stroke-width="5"/>
<path d="M-98 40H-65M66 37H98M-30 62H5" stroke="#fff4cd" stroke-width="3"/></g>
<path fill="#ffe5ad" d="M-81 6L-32 23L54-6L76 12L46 39L-41 39Z"/>'''
BOW = '''<path fill="#ce5640" d="M-82 6L22 26L86 5L49 42H-48Z"/><path fill="#f28b54" d="M-48 42L22 26L86 5L49 42Z"/>
<path fill="#fff2cf" d="M-82 6L-18 18L-45 24Z"/>'''
CLOUD = '''<path fill="#e7d1b3" d="M-86 30Q-99 9-71 7Q-57-28-30 12Q-14-12 30 10Q59-21 71 7Q99 9 86 30Q37 48-86 30"/>'''
MIST = '''<path fill="#fff8e7" d="M-92 27Q-89 11-70 16Q-57-10-35 14Q-27 5-13 22Q18 10 28 20Q50-10 69 12Q105 8 94 31Q66 46-12 40Q-95 42-92 27"/>'''
PERCHES = {
    'moon': (MOON, '', EARS, 'A deep indigo open sky occupies the upper half, starlight only, no moon or sun.'),
    'boat': (BOAT, BOW, '', 'Still water with a few short reflected strokes across the lower half, no boats.'),
    'cloud': (CLOUD, MIST, '', 'A gentle open sky across the upper half, a few small high wisps at the edges.'),
}


def mat(im: Image.Image) -> tuple[int, int, int, int]:
    """How far bare paper reaches in from the left, top, right and bottom: lines of the one colour that all four corners have."""
    a = np.asarray(im.convert('RGB'), np.float32)
    k, deepest = len(a) // 64, len(a) // 6  # what reaches farther in is a sky
    corners = np.array([np.median(a[y, x].reshape(-1, 3), axis=0) for y in (np.s_[:k], np.s_[-k:]) for x in (np.s_[:k], np.s_[-k:])])
    tone = np.median(corners, axis=0)
    if np.abs(corners - tone).max() > 30:
        return 0, 0, 0, 0
    bare = np.abs(a - tone).max(axis=2) < 26
    left, top, right, bottom = [int(np.argmin(np.append(lines.mean(axis=1) > 0.8, False))) for lines in (bare.T, bare, bare.T[::-1], bare[::-1])]
    around = [d if d <= deepest else 0 for d in (left, top, right, bottom)]
    return tuple(around) if around[0] and around[2] or around[1] and around[3] else (0, 0, 0, 0)  # an even sky lies along one side only


def endless(im: Image.Image) -> Image.Image:
    """The painting without its edge, so that the landscape goes on beyond every side of the screen."""
    w, h = im.size
    left, top, right, bottom = [max(d + w // 50, w // 40) for d in mat(im)]  # the paint is uneven where it ends
    side = min(w - left - right, h - top - bottom)
    x, y = left + (w - left - right - side) // 2, top + (h - top - bottom - side) // 2
    im = im.crop((x, y, x + side, y + side))
    if max(mat(im)) > 4:
        raise ValueError(f'the landscape has a frame {mat(im)}')
    return im.resize((w, h), Image.Resampling.LANCZOS)


def compose(description: str, night: bool) -> tuple[str, list[str]]:
    words = html.unescape(attr(description, 'picture') or '').strip()[:900]
    if not words:
        raise ValueError('the landscape is missing')
    kind = attr(description, 'perch')
    if night:
        kind = 'moon'
    elif kind not in ('boat', 'cloud'):
        kind = 'cloud'
    back, front, wear, setting = PERCHES[kind]
    prompt = LOOK + setting + ' ' + words.rstrip(' .') + EDGE
    key = painter.ask(painter.named('pic', f'postcard-{SIDE}', prompt), prompt, (SIDE, SIDE), by=functools.partial(painter.paint, finish=endless))
    side = 'left' if attr(description, 'side') == 'left' else 'right'
    place = f"perch {side} {'low' if kind == 'boat' else 'high'}"
    ink, ground, skin = ('#fff8e5', '#283553', '#afdfed #acaae6 #ffcfac') if night else ('#19273f', '#d4decb', '#b7e9e8 #8caddf #ffac91')
    cues = [f'<cue id="scene" op="scene" ink="{ink}" bg="{ground}"></cue>',
            f'<cue id="paper" layer="back" place="full"><figure data-material="{key}"></figure></cue>']
    for layer, art in [('art', back), ('front', front)]:
        if art:
            cues.append(f'<cue id="nest-{layer}" layer="{layer}" place="{place}"><svg viewBox="-100 -100 200 200">{art}</svg></cue>')
    cues.append(f'<cue id="velody" op="velody" shape="0.25" mood="calm" place="{place}" palette="{skin}">{wear}</cue>')
    return words, cues
