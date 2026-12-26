"""From what the videos of a performance showed (formation.py) to what the drops dance, and to the evidence that is held against it.

compose(manifest, recovered)                      the package of an edition, as editions.py and web/ensemble.js read it
reference(manifest, recovered, sections, views)   what was measured, unrounded, as dance_review.compare() and editions.review() want it; it has never
                                                  seen a package. Sections and views are the operator's, in the format of dance_review.py: views is
                                                  {view: {member: {"framing": (n, 3)}}} for everybody whom a section protects

Both raise a ValueError as long as anything is open: in the manifest, in the footage, or between the two.

A body is read in the picture of a camera. It is turned here to the stage by the direction from which that camera saw this dancer, and it stays
upright, as formation.py takes it to be. The way over the floor is the root alone, so a table never moves anybody aside. Each pose uses the
calibration of the camera that supplied it, even when the director was looking elsewhere.

At most formation.BRIDGE frames without a body are bridged, never through a time off stage. The reference says that they were not observed."""
from __future__ import annotations

from itertools import combinations
from types import SimpleNamespace

import numpy as np

import dance_review
import editions
import formation
import motion
import skeleton

FPS = skeleton.FPS
MOST = 13  # drops that web/ensemble.js has room for
AIR = 3 * 60 / .85  # units of `lift` in a standing height: that is three radii of 60 (ensemble.js), and body.js shows 0.85 of a lift
ANSWERED = {'unmarked_cut', 'track_leap', 'track_across_cut', 'duplicate', 'crossing'}  # formation.py does not use what it doubts, and then reports a gap
CONTRADICTED = {'conflict', 'duplicate', 'crossing'}  # gaps that are no mere blink
CONTOUR = np.array([1, 2 / 3, 1 / 3, 0])  # dance_review.WAVE, from the hips up to the shoulders
LIMBS = sorted({skeleton.P[f'{joint}{s}'] for _, *ends, _ in skeleton.BONES for joint in ends for s in 'LR'})


# ------------------------------------------------------------------ whether everything is settled

def _settled(m: dict, recovered: dict) -> None:
    editions._check(m)
    for b in editions._blockers(m):
        raise ValueError(f'manifest: {b["rule"]}: {b["what"]}')
    n, cast = m['recording']['frames'], [p['id'] for p in m['roster']['members']]
    if [recovered['edition'], recovered['frames'], recovered['fps']] != [m['edition'], n, FPS]:
        raise ValueError('footage: of another edition or length')
    if len(cast) > MOST:
        raise ValueError(f'roster: more than {MOST}')
    for b in recovered['blockers']:
        raise ValueError(f'footage: {b["scope"]} {b["id"]} from {b["from"]} to {b["till"]}: {b["why"]}')
    for c in recovered['conflicts']:
        if not c.get('settled') and c['kind'] not in ANSWERED:
            raise ValueError(f'footage: {c["kind"]} in {c["source"]} from {c["from"]} to {c["till"]}')
    for g in recovered['gaps']:
        if not g['filled'] or g['why'] in CONTRADICTED:
            raise ValueError(f'footage: {g["member"]} from {g["from"]} to {g["till"]}: {g["why"]}')
    _sources(m, recovered)
    _actors(m, recovered['actors'], n, cast)


def _sources(m: dict, recovered: dict) -> None:
    known, used = {s['id']: s for s in m['sources']}, [s for s in recovered['sources'] if s['used']]
    for s in used:
        told = known.get(s['id'], {})
        if [told.get(k) for k in ('type', 'status', 'performance')] != [s['kind'], 'analysed', m['edition']]:
            raise ValueError(f'source {s["id"]}: not the one of the manifest')
    if not any(s['kind'] == 'wide' and any(g['how'] for g in s['geometry']) for s in used):
        raise ValueError('footage: no wide video that shows the stage')
    camera = recovered['camera']
    if camera is None or not any(s['kind'] == 'broadcast' and s['id'] == camera['source'] for s in used):
        raise ValueError('footage: no directed camera')
    n = recovered['frames']
    for key, shape in (('rail', (n, 4)), ('aim', (n, 3)), ('distance', (n,))):
        editions._numbers(camera[key], shape, f'camera {key}')
    shot = editions._numbers(camera['shot'], (n,), 'camera shot', whole=True)
    if shot.min() < 1 or np.any(np.diff(shot) < 0):
        raise ValueError('camera shot: not in order')


def _actors(m: dict, actors: dict, n: int, cast: list[str]) -> None:
    if actors.keys() != set(cast):
        raise ValueError('footage: not the members of the roster')
    numbers, on = set(), {}
    for who in cast:
        a = actors[who]
        editions._numbers(a['root'], (n, 2), f'{who} root')
        editions._numbers(a['feet'], (n, 2, 3), f'{who} feet')
        track = editions._numbers(a['track'], (n,), f'{who} track', whole=True)
        on[who] = track > 0
        own = set(track[on[who]].tolist())
        if len(own) != 1 or own & numbers:
            raise ValueError(f'{who}: not one dancer of their own')
        numbers |= own
        if np.any(on[who] & ~(a['observed'] | a['interpolated'])):
            raise ValueError(f'{who}: on stage without a place')
        danced = np.zeros(n, bool)
        for r in m['roles']:
            if r['role'] == 'dance' and who in r['members']:
                danced[r['from']:r['till']] = True
        for lo, hi in formation._runs(on[who] & ~danced):
            if hi - lo > editions.EDGE:
                raise ValueError(f'{who}: on stage from {lo} to {hi}, and the manifest does not say so')
    for r in m['roles']:
        lo, hi = editions._inside(r)
        for who in r['members']:
            if r['role'] not in editions.VOICE and not on[who][lo:hi].all():
                raise ValueError(f'{r["role"]} from {r["from"]}: {who} is off')
    for one, other in combinations(cast, 2):
        a, b = actors[one], actors[other]
        same = np.flatnonzero((a['points']['who'] >= 0) & (b['points']['who'] >= 0) & (a['source'] == b['source']))
        body = [q['points']['xy'][same, :formation.BODY] for q in (a, b)]
        if (twice := (body[0] == body[1]).all((1, 2))).any():
            raise ValueError(f'{one} and {other}: the same body at {same[twice.argmax()]}')


# ------------------------------------------------------------------ the body, on the stage

def _pieces(points: dict) -> list[dict]:
    """Every shot of a body by itself, so that nothing runs from one camera into the next. One that is too short to make up for what is hidden
    counts only when each limb was seen in most of its pictures; less than formation.STILL frames tell nothing."""
    return [p for p in skeleton.pieces(points, formation.STILL)
            if len(p['t']) >= skeleton.SHORT or ((p['score'][:, LIMBS] > formation.SEEN).mean(0) > 0.5).all()]


def _seen(actor: dict) -> SimpleNamespace:
    """known (n); rows (n, motion.SIZE) as in a table, not rounded; hands (n, 12) and held (n, 2), whether each hand was seen;
    line (n, 4, 3): the middle of the ankles, hips, neck and head around the hips, in standing heights, y up."""
    n, points = len(actor['track']), actor['points']
    out = SimpleNamespace(known=np.zeros(n, bool), rows=np.zeros((n, motion.SIZE)), hands=np.zeros((n, 12)), held=np.zeros((n, 2), bool), line=np.zeros((n, 4, 3)))
    for piece in _pieces(points):
        i = np.rint(piece['t'] * FPS).astype(int)
        eye, lean = actor['eye'][i], actor['lean'][i]
        good = (actor['track'][i] > 0) & (actor['source'][i] >= 0) & np.isfinite(eye).all(1) & np.isfinite(lean)
        if not good.any():
            continue
        to = np.nan_to_num(eye[:, [0, 2]] - actor['root'][i])
        turn, lean = np.arctan2(to[:, 0], to[:, 1]), np.nan_to_num(lean)
        c, s, cl, sl = np.cos(turn), np.sin(turn), np.cos(lean), np.sin(lean)

        def staged(v: np.ndarray) -> np.ndarray:
            x, y = v[:, 0] * cl + v[:, 1] * sl, v[:, 1] * cl - v[:, 0] * sl
            return np.stack([x * c + v[:, 2] * s, y, v[:, 2] * c - x * s], 1)
        body = skeleton.body(piece)
        j = {name: staged(v) for name, v in skeleton.places(body['turns'], np.zeros((len(i), 3)), body['lengths']).items()}
        rows = motion.poses(j, j['face'], j['up'], {o: j[f'toe{o}'] - j[f'ankle{o}'] for o in 'LR'}, 0.0)
        # The feet tell how high somebody is in the air, unless a hand, a knee or the back is lower than they are.
        low = np.min([j[name][:, 1] for name in ('kneeL', 'kneeR', 'wristL', 'wristR', 'hips', 'head')], axis=0) - np.minimum(j['ankleL'][:, 1], j['ankleR'][:, 1])
        high = actor['feet'][i, :, 1].min(1) + np.minimum(low, 0) / skeleton.TALL - formation.STAYS
        rows[:, [0, 2]] = 0
        rows[:, 1] = np.where(actor['planted'][i].any(1), 0, np.maximum(high, 0) * AIR)
        hands = [piece['score'][:, a: a + 21] for a in (skeleton.P['handL'], skeleton.P['handR'])]
        at = i[good]
        out.known[at], out.rows[at], out.hands[at] = True, rows[good], body['hands'][good]
        out.held[at] = np.stack([np.median(h, axis=1) > formation.SEEN for h in hands], 1)[good]
        out.line[at] = np.stack([(j['ankleL'] + j['ankleR']) / 2, j['hips'], j['neck'], j['head']], 1)[good] / skeleton.TALL
    return out


def _bridged(who: str, seen: SimpleNamespace, on: list[tuple[int, int]]) -> np.ndarray:
    """The rows of every time on stage without holes."""
    rows = seen.rows.copy()
    for lo, hi in on:
        known, holes = (np.flatnonzero(v[lo:hi]) + lo for v in (seen.known, ~seen.known))
        if not len(holes):
            continue
        for a, b in formation._runs(~seen.known[lo:hi]):
            if a == 0 or b == hi - lo or b - a > formation.BRIDGE:
                raise ValueError(f'{who}: no body from {lo + a} to {lo + b}')
        for c in range(rows.shape[1]):
            rows[holes, c] = np.interp(holes, known, rows[known, c])
        rows[holes, 4:] = motion.unit(rows[holes, 4:].reshape(len(holes), -1, 3)).reshape(len(holes), -1)
    return rows


def _fingers(seen: SimpleNamespace, spans: list[tuple[int, int]]) -> np.ndarray | None:
    """A missing hand may borrow a gesture only from the same appearance and shot."""
    out = np.zeros_like(seen.hands)
    for lo, hi in spans:
        every = np.arange(lo, hi)
        for side in range(2):
            held = every[seen.held[lo:hi, side]]
            if not len(held):
                return None
            for c in range(side * 6, side * 6 + 6):
                out[lo:hi, c] = np.interp(every, held, seen.hands[held, c])
    return np.clip(np.round(out * 9), 0, 9).astype(np.uint8)


def _bends(actor: dict) -> np.ndarray:
    p = actor['points']
    return motion.bends({**p, 'xyz': np.concatenate([p['xy'], p['z'][..., None]], 2), 'video': actor['source']}, p['t'])


# ------------------------------------------------------------------ both sides

def _shots(camera: dict) -> np.ndarray:
    return np.r_[0, np.cumsum(np.diff(camera['shot']) != 0)]


def compose(manifest: dict, recovered: dict) -> dict:
    """The package, plain JSON. A ValueError names what is not settled, or whose body is missing and when."""
    _settled(manifest, recovered)
    members = []
    for p in manifest['roster']['members']:
        actor = recovered['actors'][p['id']]
        on, seen = formation._runs(actor['track'] > 0), _seen(actor)
        spans = formation._spans(actor['track'] > 0, recovered['camera']['shot'])
        one = {'id': p['id'], 'shoe': p['shoe'], 'accent': p['accent'], 'on': [list(span) for span in on], 'root': np.round(actor['root'], 4).tolist(),
               'table': motion.pack(_bridged(p['id'], seen, spans))}
        if (fingers := _fingers(seen, spans)) is not None:
            one['fingers'] = motion.pack_fingers(fingers)
        if ((bends := _bends(actor)) != motion.UNSEEN).any():
            one['bends'] = motion.pack_bends(bends)
        members.append(one)
    camera = recovered['camera']
    package = {'version': editions.VERSION, 'recording': manifest['recording']['id'], 'edition': manifest['edition'], 'frames': recovered['frames'], 'fps': FPS,
               'members': members, 'roles': editions.roles(manifest),
               'camera': {'rail': np.round(camera['rail'], 4).tolist(), 'shot': _shots(camera).tolist(), 'aim': np.round(camera['aim'], 4).tolist()}}
    editions._unpacked(package, manifest)
    return package


def _wave(seen: SimpleNamespace, root: np.ndarray, eye: np.ndarray) -> np.ndarray:
    """How far chest, back, waist and hips are to the right of the middle of the body in the directed picture. Nobody has seen more of a back than its
    two ends: a wave that these do not tell stays without evidence in dance_review.py."""
    turn = np.arctan2(eye[:, 0] - root[:, 0], eye[:, 2] - root[:, 1])[:, None]
    aside = seen.line[..., 0] * np.cos(turn) - seen.line[..., 2] * np.sin(turn)
    hips, neck = aside[:, 1:2], aside[:, 2:3]
    return hips + (neck - hips) * CONTOUR - aside.mean(1, keepdims=True)


def reference(manifest: dict, recovered: dict, sections: list[dict], views: dict) -> dict:
    """The evidence. A frame counts as observed when the place and the body were both measured; where no body was, the bones are zeros."""
    _settled(manifest, recovered)
    n, camera, cast = recovered['frames'], recovered['camera'], [p['id'] for p in manifest['roster']['members']]
    out = {'recording': manifest['recording']['id'], 'edition': manifest['edition'], 'frames': n, 'members': cast,
           'sources': [s['id'] for s in recovered['sources'] if s['used']], 'sections': sections,
           'camera': {'rail': np.array(camera['rail'], float), 'shot': _shots(camera), 'views': {}}}
    dance_review._score(dance_review._Report(), out, out)  # what is malformed in the sections is a ValueError
    for view in dance_review.VIEWS:
        out['camera']['views'][view] = shown = {}
        for who in sorted({who for section in sections for who in section['protect']}):
            if 'framing' not in (told := views.get(view, {}).get(who, {})):
                raise ValueError(f'views: {view} without {who}')
            shown[who] = {'framing': editions._numbers(told['framing'], (n, 3), f'views {view} {who}')}
    waving = {cue['member'] for section in sections for cue in section['gestures'] if cue['kind'] == 'wave'}
    if waving:
        yaw, up = np.radians(camera['rail'][:, :2]).T
        towards = np.stack([np.sin(yaw) * np.cos(up), np.sin(up), np.cos(yaw) * np.cos(up)], 1)
        directed = camera['aim'] + camera['distance'][:, None] * towards
    actors = out['actors'] = {}
    for who in cast:
        actor = recovered['actors'][who]
        seen = _seen(actor)
        observed = actor['observed'] & seen.known
        actors[who] = {'track': actor['track'].copy(), 'observed': observed, 'bones': seen.rows[:, 4:].reshape(n, len(motion.BONES), 3),
                       'root': actor['root'].copy(), 'feet': actor['feet'].copy(), 'planted': actor['planted'] & observed[:, None]}
        if who in waving:
            actors[who]['wave'] = _wave(seen, actor['root'], directed)
    return out
