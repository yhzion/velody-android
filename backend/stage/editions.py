"""The private ledger of premium stages: who does what in one performance of a song, how that is known, and which package may be played.

An edition is one performance (this broadcast, that practice) laid over one recording. Its manifest is plain JSON and may be saved
long before it is complete; missing() then names what stands in the way. Every key below is there, and no others are:

  version     1
  recording   {id, title, artist, duration_ms, frames}: id is that of the track that is played; the last two are null until measured
  edition     name of the performance
  roster      {version, sources, members: [{id, stage_name, local_name, aliases, shoe, accent, seen: [{source, by, certainty}]}]}
              shoe and accent are our own colours, '#rrggbb' or null; `seen` tells how the dancer was recognised in a source
  sources     [{id, type, status, where, origin, offset?, performance?, from?, till?, note?}]
              origin is the camera or the publication it goes back to: a copy has the origin of what it copies, and is no second witness
              offset is subtracted from the seconds of the source to get those of the recording; from and till are what it shows of it
  roles       [{role, members, from, till, sources, certainty, basis?, rivals?: [{members, sources}]}]
              basis belongs to voices alone: a singer is heard in the recording, seen singing or credited in words, never taken from the centre or
              the camera; pictures alone never tell whose voice was recorded
              dance is who is on stage: some of them at every moment, and whoever is in the centre or filmed is one of them
              camera is whom the directed picture shows, again at every moment
  instrumental [{from, till, sources}], where nobody sings
  coverage    {voice, dance, centre, camera: [{from, till, sources}]}, what was examined from end to end. Only of the centre does silence mean nobody
  facts       [{text, sources, role?, members?}], what is known without its time; it never counts as a role

Times are frames at 30 a second from the beginning of the recording, half open. No words of the song belong here.

What was reviewed is held by its digest: this revision of the manifest, this package, this renderer, these rules, these measurements, this one time.
Any other content needs a review of its own, and only approve() lets a package on stage. Once the package fails, what was approved before stays withdrawn."""
from __future__ import annotations

import base64
import hashlib
import json
import logging
import re
import sqlite3
import stat
import time
from contextlib import closing, suppress

import numpy as np

import dance_review
import motion
from common import DATA, WEB

log = logging.getLogger('editions')
DATABASE = DATA.parent / (DATA.name + '-library.sqlite3')
VERSION = 1
RULES = 2  # of this file, one more whenever they change; those of the comparison have a number of their own
FPS = dance_review.FPS
PLAYER = 'take.js'  # it and all that it imports draw the stage
VOICE = dance_review.VOICE
BASIS = {'heard', 'lips', 'credits'}
CERTAIN = {'confirmed', 'uncertain'}
STATUS = {'discovered', 'analysed', 'rejected'}
PICTURES = {'broadcast', 'wide', 'individual'}
WORDS = {'credits', 'statement'}
TYPES = PICTURES | WORDS | {'recording'}
# independent origins that are needed, the types that can tell it, and groups of types: one of each group must be among them
EVIDENCE = {
    'roster': (1, WORDS, ()),
    'identity': (2, PICTURES, ()),
    'voice': (2, TYPES, ({'recording'},)),
    'heard': (2, TYPES, ({'recording'},)),
    'lips': (2, TYPES, (PICTURES, WORDS | {'recording'})),
    'credits': (2, TYPES, (WORDS,)),
    'instrumental': (1, {'recording'}, ()),
    'dance': (2, PICTURES, ({'broadcast', 'wide'},)),
    'centre': (2, PICTURES, ({'broadcast', 'wide'},)),
    'camera': (1, {'broadcast'}, ()),
}
COVERED = ('voice', 'dance', 'centre', 'camera')
APART = 64  # steps of 255 between the colours of two members, in the shoes or in the accent
ROUNDED_MS = 1000  # platforms tell whole seconds
# How far what was drawn may be from the package: standing heights, degrees, and shares of the range. Not a matter of taste, that is judged by the comparison.
NEAR = {'root': .02, 'bones': 3.0, 'rail': .5, 'range': .01, 'aim': .02}
EDGE = 2  # frames at both ends of a role in which somebody may still be coming, as the comparison allows for entrances and cuts

SCHEMA = (
    '''CREATE TABLE IF NOT EXISTS premium_editions (
        recording TEXT NOT NULL, edition TEXT NOT NULL, revision INTEGER NOT NULL, digest TEXT NOT NULL,
        manifest TEXT NOT NULL, saved REAL NOT NULL, PRIMARY KEY (recording, edition, revision))''',
    'CREATE TABLE IF NOT EXISTS premium_packages (digest TEXT PRIMARY KEY, package TEXT NOT NULL)',
    '''CREATE TABLE IF NOT EXISTS premium_reviews (
        id INTEGER PRIMARY KEY, recording TEXT NOT NULL, edition TEXT NOT NULL, revision INTEGER NOT NULL, digest TEXT NOT NULL,
        manifest TEXT NOT NULL, reference TEXT NOT NULL, rendered TEXT NOT NULL, package TEXT NOT NULL, renderer TEXT NOT NULL,
        ruleset TEXT NOT NULL, verdict TEXT NOT NULL, result TEXT NOT NULL, reviewed REAL NOT NULL)''',
    '''CREATE TABLE IF NOT EXISTS premium_approvals (
        id INTEGER PRIMARY KEY, recording TEXT NOT NULL, edition TEXT NOT NULL, digest TEXT NOT NULL, approved REAL NOT NULL)''',
)


def _open() -> sqlite3.Connection:
    if DATABASE.is_symlink():
        raise OSError(f'{DATABASE} leads elsewhere')
    if not DATABASE.exists():
        DATABASE.parent.mkdir(parents=True, exist_ok=True)
        with suppress(FileExistsError):
            DATABASE.touch(mode=0o600, exist_ok=False)  # only when it is new: closing a file takes away the locks that SQLite has on it
    if stat.S_IMODE(DATABASE.stat().st_mode) != 0o600:
        DATABASE.chmod(0o600)
    db = sqlite3.connect(DATABASE, timeout=10)
    try:
        for table in SCHEMA:
            db.execute(table)
    except sqlite3.Error:
        db.close()
        raise
    return db


# ------------------------------------------------------------------ content and its digest

def _plain(value):
    """Measurements come as arrays; their bytes stand for them."""
    if isinstance(value, np.ndarray):
        return [value.dtype.str, value.shape, hashlib.sha256(np.ascontiguousarray(value).reshape(-1).view(np.uint8)).hexdigest()]
    if isinstance(value, np.generic):
        return value.item()
    raise TypeError(f'{type(value).__name__} is no measurement')


def _json(value, **how) -> str:
    return json.dumps(value, sort_keys=True, separators=(',', ':'), ensure_ascii=False, **how)


def _strict(value) -> str:
    try:
        return _json(value, allow_nan=False)
    except (TypeError, RecursionError) as why:
        raise ValueError(f'not plain JSON: {why}') from why


def _sha(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()


def digest(package: dict) -> str:
    """What a rehearsal writes into its measurements as "package"."""
    return _sha(_strict(package))


def renderer() -> str:
    """The digest of the code that draws, which a rehearsal writes into its measurements as "renderer"."""
    # The worker, WASM, styles and page overlays affect the measured result without being imported by the player.
    files = {PLAYER, *(p.name for p in WEB.iterdir() if p.suffix in ('.js', '.css', '.html', '.wasm', '.webp'))}
    files.update(p.relative_to(WEB).as_posix() for p in (WEB / 'dance').glob('*.json'))
    marks = {}
    for name in sorted(files):
        with (WEB / name).open('rb') as source:
            marks[name] = hashlib.file_digest(source, 'sha256').hexdigest()
    return _sha(_json(marks))


def _rules() -> str:
    return f'{RULES}.{dance_review.RULESET}'


# ------------------------------------------------------------------ what a manifest may say

def _fields(value, what: str, need: set, may: set = frozenset()) -> None:
    if not isinstance(value, dict):
        raise ValueError(f'{what}: not an object')
    if lost := need - value.keys():
        raise ValueError(f'{what}: without {", ".join(sorted(lost))}')
    if odd := value.keys() - need - may:
        raise ValueError(f'{what}: unknown {", ".join(sorted(odd))}')


def _text(value, what: str) -> None:
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f'{what}: no text')


def _listed(value, known, what: str) -> None:
    """Names out of `known`, each once."""
    if not isinstance(value, list) or not all(isinstance(v, str) and v in known for v in value) or len(set(value)) != len(value):
        raise ValueError(f'{what}: {value!r} is unknown or there twice')


def _rows(value, what: str) -> list:
    if not isinstance(value, list):
        raise ValueError(f'{what}: not a list')
    return value


def _one_of(value, known, what: str) -> None:
    if not isinstance(value, str) or value not in known:
        raise ValueError(f'{what}: {value!r} is none of {", ".join(sorted(known))}')


def _window(entry: dict, frames: int | None, what: str) -> None:
    lo, hi = entry['from'], entry['till']
    if type(lo) is not int or type(hi) is not int or not 0 <= lo < hi or frames is not None and hi > frames:
        raise ValueError(f'{what}: {lo!r} to {hi!r} is no time of the recording')


def _check(m: dict) -> None:
    """Refuses what contradicts itself. What is merely not known yet is no error here."""
    _fields(m, 'manifest', {'version', 'recording', 'edition', 'roster', 'sources', 'roles', 'instrumental', 'coverage', 'facts'})
    if type(m['version']) is not int or m['version'] != VERSION:
        raise ValueError(f'manifest: version {m["version"]!r}')
    _text(m['edition'], 'edition')
    song = m['recording']
    _fields(song, 'recording', {'id', 'title', 'artist', 'duration_ms', 'frames'})
    for key in ('id', 'title', 'artist'):
        _text(song[key], f'recording {key}')
    long, n = song['duration_ms'], song['frames']
    if (long, n) != (None, None) and (type(long) is not int or type(n) is not int or n < 3 or abs(n * 1000 - long * FPS) > 1000):
        raise ValueError(f'recording: {long!r} ms are not {n!r} frames')

    sources: dict[str, dict] = {}
    places = set()
    for s in _rows(m['sources'], 'sources'):
        _fields(s, 'source', {'id', 'type', 'status', 'where', 'origin'}, {'offset', 'performance', 'from', 'till', 'note'})
        for key in ('id', 'where', 'origin'):
            _text(s[key], f'source {key}')
        what = f'source {s["id"]}'
        if s['id'] in sources or s['where'] in places:
            raise ValueError(f'{what}: there twice')
        _one_of(s['type'], TYPES, what)
        _one_of(s['status'], STATUS, what)
        if (late := s.get('offset')) is not None and (type(late) not in (int, float)):
            raise ValueError(f'{what}: offset {late!r}')
        if s.get('performance') is not None:
            _text(s['performance'], f'{what} performance')
        if s.get('from') is not None or s.get('till') is not None:
            _window({'from': None, 'till': None, **s}, n, what)
        sources[s['id']] = s
        places.add(s['where'])

    roster = m['roster']
    _fields(roster, 'roster', {'version', 'sources', 'members'})
    if type(roster['version']) is not int or roster['version'] < 1:
        raise ValueError('roster: version')
    _listed(roster['sources'], sources, 'roster sources')
    members = set()
    for p in _rows(roster['members'], 'members'):
        _fields(p, 'member', {'id', 'stage_name', 'local_name', 'aliases', 'shoe', 'accent', 'seen'})
        _text(p['id'], 'member id')
        what = f'member {p["id"]}'
        if p['id'] in members:
            raise ValueError(f'{what}: there twice')
        _text(p['stage_name'], what)
        if not isinstance(p['local_name'], str) or not all(isinstance(a, str) and a.strip() for a in _rows(p['aliases'], what)):
            raise ValueError(f'{what}: names')
        for key in ('shoe', 'accent'):
            if p[key] is not None and not (isinstance(p[key], str) and re.fullmatch('#[0-9a-f]{6}', p[key])):
                raise ValueError(f'{what}: {key} {p[key]!r}')
        for look in _rows(p['seen'], what):
            _fields(look, f'{what} seen', {'source', 'by', 'certainty'})
            _one_of(look['source'], sources, what)
            _text(look['by'], what)
            _one_of(look['certainty'], CERTAIN, what)
        members.add(p['id'])

    for r in _rows(m['roles'], 'roles'):
        _fields(r, 'role', {'role', 'members', 'from', 'till', 'sources', 'certainty'}, {'basis', 'rivals'})
        _one_of(r['role'], dance_review.ROLES, 'role')
        what = f'{r["role"]} from {r["from"]}'
        _window(r, n, what)
        _listed(r['members'], members, what)
        _listed(r['sources'], sources, what)
        _one_of(r['certainty'], CERTAIN, what)
        if r['role'] in VOICE:
            _one_of(r.get('basis'), BASIS, f'{what} basis')
        elif 'basis' in r:
            raise ValueError(f'{what}: only a voice has a basis')
        for other in _rows(r.get('rivals', []), what):
            _fields(other, f'{what} rival', {'members', 'sources'})
            _listed(other['members'], members, what)
            _listed(other['sources'], sources, what)
    _fields(m['coverage'], 'coverage', set(COVERED))
    for name, rows in (('instrumental', m['instrumental']), *m['coverage'].items()):
        for w in _rows(rows, name):
            _fields(w, name, {'from', 'till', 'sources'})
            _window(w, n, name)
            _listed(w['sources'], sources, name)
    for f in _rows(m['facts'], 'facts'):
        _fields(f, 'fact', {'text', 'sources'}, {'role', 'members'})
        _text(f['text'], 'fact')
        _listed(f['sources'], sources, 'fact')
        _listed(f.get('members', []), members, 'fact')
        if 'role' in f:
            _one_of(f['role'], dance_review.ROLES, 'fact')


# ------------------------------------------------------------------ what it does not know yet

def _lacking(m: dict, kind: str, cited, window: dict | None = None) -> str:
    """Why these sources do not prove it; empty when they do."""
    count, types, groups = EVIDENCE[kind]
    good, refused = [], []
    for s in m['sources']:
        if s['id'] not in cited:
            continue
        picture, partial = s['type'] in PICTURES, s.get('from') is not None
        if s['status'] != 'analysed':
            why = s['status']
        elif s['type'] not in types:
            why = f'{s["type"]} does not tell it'
        elif picture and s.get('performance') != m['edition']:
            why = 'not known to be this performance'
        elif picture and s.get('offset') is None:
            why = 'not laid over the recording'
        elif window and (picture or partial) and not (partial and s['from'] <= window['from'] and window['till'] <= s['till']):
            why = 'does not show all of it'
        else:
            good.append(s)
            continue
        refused.append(f'{s["id"]}: {why}')
    origins = len({s['origin'] for s in good})
    told = []
    if origins < count:
        told.append(f'{origins} of {count} independent sources')
    told += [f'no {" or ".join(sorted(group))}' for group in groups if not any(s['type'] in group for s in good)]
    return '; '.join(told + refused) if told else ''


def _gaps(windows: list[dict], n: int) -> list[dict]:
    out, end = [], 0
    for w in sorted(windows, key=lambda w: w['from']):
        if w['from'] > end:
            out.append({'from': end, 'till': w['from']})
        end = max(end, w['till'])
    return out + ([{'from': end, 'till': n}] if end < n else [])


def _inside(role: dict) -> tuple[int, int]:
    """The frames of a role in which nobody may still be coming."""
    lo, hi = role['from'], role['till']
    return (lo + EDGE, hi - EDGE) if hi - lo > 2 * EDGE else (lo, hi)


def _alike(a: str, b: str) -> bool:
    x, y = (np.array([int(c[i:i + 2], 16) for i in (1, 3, 5)]) for c in (a, b))
    return float(np.linalg.norm(x - y)) < APART


def _roster_blockers(m: dict, block) -> None:
    cast = m['roster']['members']
    if len(cast) < 2:
        block('roster', f'{len(cast)} members')
    if why := _lacking(m, 'roster', m['roster']['sources']):
        block('roster_source', why)
    named: dict[str, str] = {}
    for i, p in enumerate(cast):
        for name in {x.strip().casefold() for x in (p['stage_name'], p['local_name'], *p['aliases'])} - {''}:
            if named.setdefault(name, p['id']) != p['id']:
                block('ambiguous_name', f'{name}: {named[name]} or {p["id"]}')
        if why := _lacking(m, 'identity', {s['source'] for s in p['seen'] if s['certainty'] == 'confirmed'}):
            block('weak_identity', f'{p["id"]}: {why}')
        if unsure := [s['source'] for s in p['seen'] if s['certainty'] != 'confirmed']:
            block('uncertain_identity', f'{p["id"]}: {", ".join(unsure)}')
        if not any(r['role'] == 'dance' and p['id'] in r['members'] for r in m['roles']):
            block('no_dance', p['id'])
        if p['shoe'] is None or p['accent'] is None:
            block('palette', f'{p["id"]}: no colours')
            continue
        for q in cast[:i]:
            if q['shoe'] and q['accent'] and _alike(p['shoe'], q['shoe']) and _alike(p['accent'], q['accent']):
                block('palette', f'{q["id"]} and {p["id"]} look alike')


def _role_blockers(m: dict, block) -> None:
    ordered: dict[str, list[dict]] = {}
    for r in sorted(m['roles'], key=lambda r: r['from']):
        what = f'{r["role"]} {", ".join(r["members"])}'.strip()
        if not r['members']:
            block('missing_speaker' if r['role'] in VOICE else 'missing_member', r['role'], r)
        if r['certainty'] != 'confirmed':
            block('uncertain_role', what, r)
        for other in r.get('rivals', []):
            block('conflicting_role', f'{what}, or {", ".join(other["members"]) or "nobody"} ({", ".join(other["sources"])})', r)
        if why := _lacking(m, r['basis'] if r['role'] in VOICE else r['role'], r['sources'], r):
            block('role_source', f'{what}: {why}', r)
        if r['role'] in ('centre', 'camera'):
            lo, hi = _inside(r)
            for who in r['members']:
                there = [d for d in m['roles'] if d['role'] == 'dance' and who in d['members'] and d['from'] < hi]
                for gap in _gaps([{'from': 0, 'till': lo}, *there], hi):
                    block('impossible_role', f'{r["role"]} {who}: not on stage', gap)
        ordered.setdefault(r['role'], []).append(r)
    for role, rows in ordered.items():
        if role == 'dance':
            continue
        for i, a in enumerate(rows):
            for b in rows[i + 1:]:
                if b['from'] >= a['till']:
                    break
                # Who sings together is told by one source at least. Two sources with a name each contradict each other.
                if set(a['members']) != set(b['members']) and (role not in VOICE or not set(a['sources']) & set(b['sources'])):
                    block('conflicting_role', f'{role}: {", ".join(a["members"])} or {", ".join(b["members"])}',
                          {'from': b['from'], 'till': min(a['till'], b['till'])})


def _blockers(m: dict) -> list[dict]:
    out: list[dict] = []

    def block(rule: str, what: str, window: dict | None = None) -> None:
        out.append({'stage': 'evidence', 'rule': rule, 'what': what, **({k: window[k] for k in ('from', 'till')} if window else {})})

    _roster_blockers(m, block)
    _role_blockers(m, block)
    sung = [r for r in m['roles'] if r['role'] in VOICE]
    for w in m['instrumental']:
        if why := _lacking(m, 'instrumental', w['sources'], w):
            block('instrumental_source', why, w)
        for r in sung:
            if r['from'] < w['till'] and w['from'] < r['till']:
                block('sung_instrumental', f'{r["role"]} {", ".join(r["members"])}', {'from': max(r['from'], w['from']), 'till': min(r['till'], w['till'])})
    for f in m['facts']:
        if 'role' in f:
            block('unplaced_role', f['text'])
    if (n := m['recording']['frames']) is None:
        block('duration', 'the recording was not measured')
        return out
    for gap in _gaps(sung + m['instrumental'], n):
        block('no_speaker', 'neither a voice nor an instrumental', gap)
    for kind in COVERED:
        for w in m['coverage'][kind]:
            if why := _lacking(m, kind, w['sources'], w):
                block('coverage_source', f'{kind}: {why}', w)
        for gap in _gaps(m['coverage'][kind], n):
            block('not_examined', kind, gap)
    for kind in ('dance', 'camera'):  # that it was examined does not tell what was found
        for gap in _gaps([r for r in m['roles'] if r['role'] == kind], n):
            block('no_span', kind, gap)
    return out


# ------------------------------------------------------------------ the package

def roles(manifest: dict) -> list[dict]:
    """The roles as the package carries them."""
    rows = [{k: r[k] for k in ('role', 'members', 'from', 'till')} for r in manifest['roles']]
    return sorted(rows, key=lambda r: (r['from'], r['till'], r['role'], r['members']))


def _numbers(value, shape: tuple, what: str, *, whole: bool = False) -> np.ndarray:
    a = np.asarray(value)
    if a.shape != shape or a.dtype.kind not in ('iu' if whole else 'iuf') or not np.isfinite(a).all():
        raise ValueError(f'{what}: not {" x ".join(map(str, shape))} numbers')
    return a if whole else a.astype(float, copy=False)  # differences of whole numbers may wrap around


def _bytes(value, kind: type, shape: tuple, what: str) -> np.ndarray:
    if not isinstance(value, str):
        raise ValueError(f'{what}: no text')
    raw = base64.b64decode(value, validate=True)
    if len(raw) != np.prod(shape):
        raise ValueError(f'{what}: {len(raw)} bytes')
    return np.frombuffer(raw, kind).reshape(shape)


def _unpacked(package: dict, m: dict) -> dict:
    """What the package makes them do, or a ValueError when it is not one of this edition."""
    _fields(package, 'package', {'version', 'recording', 'edition', 'frames', 'fps', 'members', 'camera', 'roles'})
    n = package['frames']
    if ([package[k] for k in ('version', 'recording', 'edition', 'fps')] != [VERSION, m['recording']['id'], m['edition'], FPS]
            or type(n) is not int or n != m['recording']['frames']):
        raise ValueError('package: of another recording, edition or length')
    wanted = {p['id']: p for p in m['roster']['members']}
    cast = {}
    for p in _rows(package['members'], 'package members'):
        _fields(p, 'package member', {'id', 'shoe', 'accent', 'on', 'root', 'table'}, {'fingers', 'bends'})
        who = p['id']
        _one_of(who, wanted.keys() - cast.keys(), 'package member')
        if any(p[k] != wanted[who][k] for k in ('shoe', 'accent')):
            raise ValueError(f'package {who}: not the colours of the roster')
        on = np.zeros(n, bool)
        end = 0
        for lo, hi in _numbers(p['on'], (len(_rows(p['on'], who)), 2), f'package {who} on', whole=True).tolist():
            if not end <= lo < hi <= n:
                raise ValueError(f'package {who}: on from {lo} to {hi}')
            on[lo:hi] = True
            end = hi
        table = _bytes(p['table'], np.int8, (n, motion.SIZE), f'package {who} table')
        bones = (table[:, 4:] * motion.STEP[4:]).reshape(n, len(motion.BONES), 3)
        long = np.linalg.norm(bones[on], axis=-1)
        if np.any((long < .9) | (long > 1.1)):
            raise ValueError(f'package {who}: a bone without a direction')
        if 'fingers' in p and _bytes(p['fingers'], np.uint8, (n, 12), f'package {who} fingers').max() > 9:
            raise ValueError(f'package {who}: fingers')
        if 'bends' in p:
            _bytes(p['bends'], np.uint8, (n, 30), f'package {who} bends')
        cast[who] = {'on': on, 'root': _numbers(p['root'], (n, 2), f'package {who} root'), 'bones': bones}
    if cast.keys() != wanted.keys():
        raise ValueError(f'package: without {", ".join(sorted(wanted.keys() - cast.keys()))}')
    camera = package['camera']
    _fields(camera, 'package camera', {'rail', 'shot', 'aim'})
    rail = _numbers(camera['rail'], (n, 4), 'package rail')
    if np.any(rail[:, 3] <= 0):
        raise ValueError('package rail: range')
    if package['roles'] != roles(m):
        raise ValueError('package: not the roles of the manifest')
    return {'cast': cast, 'rail': rail, 'shot': _numbers(camera['shot'], (n,), 'package shot', whole=True), 'aim': _numbers(camera['aim'], (n, 3), 'package aim')}


def _angles(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    norms = np.linalg.norm(a, axis=-1) * np.linalg.norm(b, axis=-1)
    return np.degrees(np.arccos(np.clip((a * b).sum(-1) / np.maximum(norms, 1e-9), -1, 1)))


def _compared_with_itself(m: dict, reference: dict, rendered: dict) -> bool:
    return all(np.array_equal(reference['actors'][p['id']][k], rendered['actors'][p['id']][k]) for p in m['roster']['members'] for k in ('bones', 'root'))


def _bind(m: dict, reference: dict, rendered: dict, made: dict, package: str, drawn: str, issue) -> None:
    """Both sides of the comparison belong to this edition, and what was measured is what this package makes them do."""
    n, cast = m['recording']['frames'], [p['id'] for p in m['roster']['members']]
    for side in (reference, rendered):
        if [side['recording'], side['edition'], side['frames'], sorted(side['members'])] != [m['recording']['id'], m['edition'], n, sorted(cast)]:
            issue('incomplete', 'evidence', 'wrong_edition')
            return
    if rendered['package'] != package:
        issue('incomplete', 'evidence', 'other_package')
    if rendered['renderer'] != drawn:
        issue('incomplete', 'evidence', 'other_renderer')
    if _lacking(m, 'dance', reference['sources']):
        issue('incomplete', 'evidence', 'reference_sources')
    if _compared_with_itself(m, reference, rendered):
        issue('incomplete', 'evidence', 'compared_with_itself')
    planned = {}
    # Differences of finite numbers may still overflow, and nothing is greater than NaN: whatever is not known to be near is wrong.
    for who in cast:
        mine, shown = made['cast'][who], rendered['actors'][who]
        planned[who] = _numbers(reference['actors'][who]['track'], (n,), 'track') > 0
        on = _numbers(shown['track'], (n,), 'track') > 0
        both = on & mine['on']
        away = ~(np.linalg.norm(_numbers(shown['root'], (n, 2), 'root') - mine['root'], axis=1) <= NEAR['root'])
        turned = ~(_angles(_numbers(shown['bones'], mine['bones'].shape, 'bones'), mine['bones']).max(1) <= NEAR['bones'])
        for axis, rule, wrong in (('formation', 'package_cast', on != mine['on']), ('formation', 'package_path', away & both), ('dance', 'package_dance', turned & both)):
            if wrong.any():
                issue('redo', axis, rule, wrong.argmax(), who)
    camera = rendered['camera']
    rail = _numbers(camera['rail'], (n, 4), 'rail')
    swung = ~(np.abs((rail[:, :3] - made['rail'][:, :3] + 180) % 360 - 180).max(1) <= NEAR['rail'])
    swung |= ~(np.abs(rail[:, 3] / made['rail'][:, 3] - 1) <= NEAR['range'])
    aimed = ~(np.linalg.norm(_numbers(camera['aim'], (n, 3), 'aim') - made['aim'], axis=1) <= NEAR['aim'])
    for rule, wrong in (('package_rail', swung), ('package_aim', aimed), ('package_cuts', _numbers(camera['shot'], (n,), 'shot') != made['shot'])):
        if wrong.any():
            issue('redo', 'camera', rule, wrong.argmax())
    for r in m['roles']:
        if r['role'] in VOICE:  # a voice needs nobody on stage
            continue
        lo, hi = _inside(r)
        for who in r['members']:
            gone = ~(planned[who] & made['cast'][who]['on'])[lo:hi]
            if gone.any():
                issue('redo', 'formation', f'{r["role"]}_offstage', lo + gone.argmax(), who)
            if r['role'] != 'camera':
                continue
            focus = np.asarray(camera['focus'][who])
            if focus.shape != (n,) or focus.dtype.kind != 'b':  # NaN would count as true
                raise ValueError('focus')
            missed = ~focus[lo:hi]
            if missed.any():
                issue('redo', 'camera', 'wrong_focus', lo + missed.argmax(), who)
            for section in reference['sections']:
                if section['from'] < hi and lo < section['till'] and who not in section['protect']:
                    issue('incomplete', 'camera', 'unprotected_subject', max(lo, section['from']), who)


# ------------------------------------------------------------------ the ledger

def _current(db: sqlite3.Connection, recording: str, edition: str) -> tuple[int, str, str] | None:
    """(revision, digest, manifest) of what is known now."""
    return db.execute('SELECT revision, digest, manifest FROM premium_editions WHERE recording=? AND edition=? ORDER BY revision DESC LIMIT 1',
                      (recording, edition)).fetchone()


def _standing(db: sqlite3.Connection, recording: str, edition: str, review: str) -> tuple[dict, str]:
    """The manifest and the digest of the package of a review that passed and still holds; a ValueError tells why it does not."""
    now = _current(db, recording, edition)
    row = db.execute('SELECT id, verdict, revision, manifest, package, renderer, ruleset FROM premium_reviews WHERE recording=? AND edition=? AND digest=?',
                     (recording, edition, review)).fetchone()
    if now is None or row is None:
        raise ValueError('there is no such review of this edition')
    serial, verdict, *held = row
    if verdict != 'pass':
        raise ValueError(f'this review says {verdict}')
    if tuple(held[:2]) != now[:2]:
        raise ValueError('the manifest has changed since')
    if held[3:] != [renderer(), _rules()]:
        raise ValueError('the renderer or the rules have changed since')
    # The same package may have been measured again, and worse. If it passes after that, it is the later review that needs the operator's word.
    worse = db.execute('''SELECT verdict FROM premium_reviews WHERE recording=? AND edition=? AND revision=? AND package=? AND renderer=? AND ruleset=?
                          AND id>? AND verdict<>'pass' LIMIT 1''', (recording, edition, now[0], *held[2:], serial)).fetchone()
    if worse:
        raise ValueError(f'a later review of this package says {worse[0]}')
    return json.loads(now[2]), held[2]


def save(manifest: dict) -> dict:
    """Keeps the manifest as the next revision and tells {"revision", "digest"}. The same content again is no new revision. A new one
    needs a new review, even when it goes back to what was approved before."""
    text = _strict(manifest)
    m = json.loads(text)
    _check(m)
    key, mark = (m['recording']['id'], m['edition']), _sha(text)
    with closing(_open()) as db, db:
        db.execute('BEGIN IMMEDIATE')
        now = _current(db, *key)
        if now and now[1] == mark:
            return {'revision': now[0], 'digest': mark}
        revision = now[0] + 1 if now else 1
        db.execute('INSERT INTO premium_editions VALUES (?, ?, ?, ?, ?, ?)', (*key, revision, mark, text, time.time()))
    return {'revision': revision, 'digest': mark}


def load(recording: str, edition: str) -> dict | None:
    """The manifest as it was saved last."""
    with closing(_open()) as db:
        now = _current(db, recording, edition)
    return json.loads(now[2]) if now else None


def missing(recording: str, edition: str) -> list[dict]:
    """What stands between this edition and the stage: [{"stage": evidence | review | approval, "rule", "what", "from"?, "till"?}].
    A review is worth its time once nothing of the stage "evidence" is left; an empty list means that a package is approved and current."""
    with closing(_open()) as db:
        now = _current(db, recording, edition)
        if now is None:
            return [{'stage': 'evidence', 'rule': 'unknown_edition', 'what': f'{recording} {edition}'}]
        if blockers := _blockers(json.loads(now[2])):
            return blockers
        approved = db.execute('SELECT digest FROM premium_approvals WHERE recording=? AND edition=? ORDER BY id DESC LIMIT 1', (recording, edition)).fetchone()
        last = db.execute('SELECT digest, verdict, result FROM premium_reviews WHERE recording=? AND edition=? AND revision=? ORDER BY id DESC LIMIT 1',
                          (recording, edition, now[0])).fetchone()
        if last is None:
            return [{'stage': 'review', 'rule': 'not_reviewed', 'what': f'revision {now[0]}'}]
        for mark in ([approved[0]] if approved else []) + [last[0]]:
            try:
                _standing(db, recording, edition, mark)
            except ValueError as why:
                reason = str(why)
                continue
            return [] if approved and mark == approved[0] else [{'stage': 'approval', 'rule': 'not_approved', 'what': mark}]
    if last[1] == 'pass':
        return [{'stage': 'review', 'rule': 'stale_review', 'what': reason}]
    issues = [{'stage': 'review', 'rule': f'{i["axis"]}:{i["rule"]}', 'what': f'{i["state"]} {i["member"]} {i["view"]}'.strip(), 'from': i['frame'], 'till': i['frame'] + 1}
              for i in json.loads(last[2])['issues']]
    return issues or [{'stage': 'review', 'rule': 'not_passed', 'what': last[1]}]


def review(recording: str, edition: str, reference: dict, rendered: dict, package: dict) -> dict:
    """Judges a package by the measurements of its rehearsal and keeps the judgement: {"digest", "verdict", "issues", "measures", ...}.

    `reference` and `rendered` are those of dance_review.compare(). Besides, reference["sources"] names the sources it was measured from, and
    rendered has "package": digest(package), "renderer": renderer() and camera["aim"] (n, 3). Its bones are directions as in the table, y down.
    A package that is malformed or does not belong to the manifest is a ValueError: there is nothing to judge."""
    with closing(_open()) as db:
        now = _current(db, recording, edition)
    if now is None:
        raise ValueError(f'unknown edition: {recording} {edition}')
    m = json.loads(now[2])
    text = _strict(package)
    package = json.loads(text)
    made, mark, drawn, rules = _unpacked(package, m), _sha(text), renderer(), _rules()
    issues: list[dict] = []

    def issue(state: str, axis: str, rule: str, frame=0, who: str = '') -> None:
        issues.append({'state': state, 'axis': axis, 'rule': rule, 'section': '', 'frame': int(frame), 'member': who, 'view': ''})

    for b in _blockers(m):
        issue('incomplete', 'evidence', b['rule'], b.get('from', 0))
    try:
        _bind(m, reference, rendered, made, mark, drawn, issue)
    except (TypeError, KeyError, IndexError, ValueError, AttributeError) as why:
        log.info('%s %s: measurements are not complete: %r', recording, edition, why)
        issue('incomplete', 'evidence', 'missing_or_invalid_measurement')
    judged = dance_review.compare(reference, rendered)
    issues += judged['issues']
    states = {judged['verdict'], *(i['state'] for i in issues)}
    result = {'recording': recording, 'edition': edition, 'revision': now[0], 'manifest': now[1], 'package': mark, 'renderer': drawn, 'ruleset': rules,
              'reference': _sha(_json(reference, default=_plain)), 'rendered': _sha(_json(rendered, default=_plain)),
              'verdict': next((v for v in ('redo', 'incomplete', 'review', 'pass') if v in states), 'incomplete'), 'issues': issues, 'measures': judged['measures']}
    with closing(_open()) as db, db:
        db.execute('BEGIN IMMEDIATE')
        # Its number is part of its digest: the same measurements again are another review, and no approval of an earlier one counts for it.
        serial, = db.execute('SELECT COALESCE(MAX(id), 0) + 1 FROM premium_reviews').fetchone()
        kept = _json(result | {'serial': serial}, default=_plain)
        result = {'digest': _sha(kept), **json.loads(kept)}
        if result['verdict'] == 'pass':  # what failed is never played, its digest is enough
            db.execute('INSERT OR REPLACE INTO premium_packages VALUES (?, ?)', (mark, text))
        db.execute('''INSERT INTO premium_reviews(id, recording, edition, revision, digest, manifest, reference, rendered, package, renderer, ruleset, verdict, result, reviewed)
                      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)''',
                   (serial, recording, edition, *(result[k] for k in ('revision', 'digest', 'manifest', 'reference', 'rendered', 'package', 'renderer', 'ruleset', 'verdict')), kept, time.time()))
    return result


def approve(recording: str, edition: str, digest: str) -> None:
    """The operator's own word for the review with this digest. Nothing in the program says it for him. A ValueError when it did not pass or is
    out of date."""
    with closing(_open()) as db, db:
        db.execute('BEGIN IMMEDIATE')
        _standing(db, recording, edition, digest)
        db.execute('INSERT INTO premium_approvals(recording, edition, digest, approved) VALUES (?, ?, ?, ?)', (recording, edition, digest, time.time()))


def playable(track: dict) -> dict | None:
    """The package that was approved for this very recording, or None. Of several editions the one approved last, unless track["edition"]
    names one. The song plays without it, so whatever is wrong here is only noted."""
    recording, edition, long = track.get('id'), track.get('edition'), track.get('duration_ms')
    if not isinstance(recording, str) or type(long) not in (int, float) or not DATABASE.is_file():
        return None
    try:
        with closing(_open()) as db:
            for name, mark in db.execute('''SELECT edition, digest FROM premium_approvals
                                            WHERE id IN (SELECT MAX(id) FROM premium_approvals WHERE recording=? GROUP BY edition) ORDER BY id DESC''', (recording,)).fetchall():
                if edition not in (None, name):
                    continue
                try:
                    m, wanted = _standing(db, recording, name, mark)
                except ValueError as why:
                    log.info('%s %s is not played: %s', recording, name, why)
                    continue
                if not abs(long - m['recording']['duration_ms']) < ROUNDED_MS:
                    log.info('%s %s is not played: it is %s ms long', recording, name, long)
                    continue
                row = db.execute('SELECT package FROM premium_packages WHERE digest=?', (wanted,)).fetchone()
                if row and _sha(row[0]) == wanted:
                    return json.loads(row[0])
                log.warning('%s %s is not played: its package is damaged', recording, name)
    except (OSError, sqlite3.Error, ValueError, TypeError, KeyError) as why:
        log.warning('no premium stage: %s', why)
    return None
