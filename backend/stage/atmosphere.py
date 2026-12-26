"""The writer chooses a single weather event to carry a scene, or leaves it still."""
from __future__ import annotations

import re

SHAPES = {'rain': ('mist', 'threads', 'sheets'), 'snow': ('powder', 'flakes', 'flurry'),
          'wind': ('leaves', 'petals', 'dust'), 'sun': ('honey', 'shafts', 'glint'), 'cloud': ('veil', 'banks', 'storm')}
HEADINGS = {'right': 90, 'left': -90, 'towards': 180, 'away': 0, 'cross': 55}
THEMES = {'snow': r'\bsnow(?:y|fall|flakes?)?\b|blizzard|눈이 내|눈 내|눈꽃|눈송|첫눈|함박눈|雪',
          'rain': r'\brain(?:y|ing|fall|drops?)?\b|downpour|drizzle|비가|빗|장마|소나기|비 내|빗물|雨',
          'wind': r'\bwind(?:s|y)?\b|\bgusts?\b|breeze|바람|흩날|風', 'cloud': r'overcast|cloud|mist|흐린|구름|안개|曇',
          'sun': r'sunlight|sunshine|sunrise|sunbeam|햇살|해돋이|햇빛|陽'}


def read(value: str) -> dict | None:
    if value == 'still':
        return {'kind': 'still'}
    tokens = value.split()
    if len(tokens) != 6:
        return None
    kind, shape, heading, force, intent, peak = tokens
    if shape not in SHAPES.get(kind, ()) or heading not in HEADINGS or intent not in ('build', 'reveal', 'sweep', 'linger'):
        return None
    if not re.fullmatch(r'\d{1,3}', force) or not re.fullmatch(r'\d{1,3}%?', peak):
        return None
    return {'kind': kind, 'shape': shape, 'heading': HEADINGS[heading], 'force': min(100, int(force)) / 100,
            'intent': intent, 'peak': max(15, min(85, int(peak.rstrip('%')))) / 100}


def theme(words: str, seed: int, energy: float) -> dict | None:
    for kind, clues in THEMES.items():
        if re.search(clues, words, re.I):
            return {'kind': kind, 'shape': SHAPES[kind][min(2, int(energy * 2.7))], 'heading': seed * 137 % 360,
                    'force': round(0.18 + energy * 0.62, 2), 'intent': ('linger', 'build', 'sweep', 'reveal')[seed % 4],
                    'peak': (35 + seed % 40) / 100}
    return None


def light(plan: dict, day: bool, indoor: bool, seed: int) -> None:
    event = plan.pop('weather', None)
    if indoor:
        return
    if not event:
        if plan['air'] not in ('rain', 'snow'):
            return
        event = theme(plan['air'], seed, 0.45)
    kind = event['kind']
    if kind == 'still':
        plan['air'] = 'none'
        return
    if kind == 'sun' and not day:
        return
    plan['atmosphere'] = event
    sky, sun = plan['sky'], plan['light']
    force = event['force']
    if kind in ('rain', 'snow', 'cloud'):
        coverage = {'veil': 0.5, 'banks': 0.76, 'storm': 1}.get(event['shape'], 0.68)
        sky.update(clouds=min(1, coverage + 0.22 * force), disc=False, stars=0)
        sun['strong'] *= 1 - coverage * 0.7
        sun['fill'] = min(0.85, sun['fill'] + 0.15 * coverage)
        plan['haze'] = max(plan['haze'], 0.24 + 0.32 * force)
        plan['air'] = 'none' if kind == 'cloud' else kind
        if kind == 'rain' and plan['matters']['floor']['kind'] not in ('grass', 'sand', 'snow'):
            plan['ground']['wet'] = max(plan['ground']['wet'], 0.65 + 0.35 * force)
    elif kind == 'wind':
        plan['air'] = event['shape']
    elif kind == 'sun':
        sky.update(disc=True, clouds=0.46 if event['shape'] == 'shafts' else 0.18)
        sun['from'] = event['heading']
        sun['strong'] = 0.88 + 0.4 * force
        if event['shape'] == 'honey':
            sun.update(color='#ffce91', height=16)
        plan['air'] = 'dust'
