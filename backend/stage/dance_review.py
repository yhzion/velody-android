"""Compare two rehearsals on the recording clock, not a video picked for solo learning.

The reference is a reviewed stage score, not the result being tested. It is evidence, and evidence can be missing or
contradict itself: then the answer is `incomplete` (or `review`), never a fault of the rendering. What must hold for any
rendering, such as a protected hand in view or a planted foot that stays put, is judged on the rendering alone.

Clock: both are sampled at 30 Hz from zero. A frame is 33.3 ms; frames are integers and spans are half open. An event
(landing, entrance, cut) carries the number of the first frame that shows the new state. It belongs to the section of the
reference's event, also when the rendering has it a frame or two on the other side of the border.

Units: positions, heights and camera ranges are standing heights, on one fixed stage origin with fixed axes, not a
similarity transform fitted to each dancer or each frame. Feet are x, height above the floor, z. The camera rail is azimuth,
elevation and roll in degrees and the range, relative to the stage mark, not to a moving performer's box. Framing is centre x,
centre y and height in shares of the viewport. Clearance is signed, in any unit: below zero the landmark is hidden, after
depth, lyrics and controls. Samples have to be finite numbers everywhere; those of a dancer who is off or not observed are not read.

Cuts: a cut may be off by the limit of cut_ms. The frames between the two cuts show two different shots, so framing, focus,
clearance and path are not compared there, and nothing that needs neighbouring frames reaches over a cut: a foot that stands on
both sides of one has not landed again, but how far it slid is reckoned anew in every shot. A section border that is not a cut
hides nothing: contacts, camera movement and jitter are followed across it.

Screens: what the feet do is judged on every screen by itself, for a slide on one of them cannot be told from the feet of
another. actors[who]["views"][view] has {"feet", "planted", "seen"} for all of VIEWS; `seen` is false where the dancer was not in
that picture, and its feet are not read there. Measurements made by hand may have one "feet" and "planted" per dancer instead.

Statistics: a key section and every event or contact is judged by its worst sample. An ordinary section is judged by the 95th
percentile, so that single bad frames are forgiven, with two exceptions: an error that lasts LASTING frames counts in full
however long the section is, and one sample beyond twice the review limit is a redo.

Timing and shape are separate faults: a pose that is right but early or late within the limit of hit_ms is no wrong pose.
Positions on the floor are compared at the same frame.
"""
from __future__ import annotations

from itertools import combinations

import numpy as np

import motion
import skeleton

RULESET = 2
FPS = skeleton.FPS
VIEWS = ('475x751', '751x475', '821x1088', '1088x821')
VOICE = {'vocal', 'rap', 'chorus', 'harmony', 'adlib'}
ROLES = VOICE | {'centre', 'camera', 'dance'}
LANDMARKS = {'head', 'torso', 'hands', 'feet', 'fingers', 'face'}
WAVE = ('chest', 'back', 'waist', 'hips')

LASTING = 5  # frames; what is shorter may be an outlier of an ordinary section or a glance at something else
SAME_EVENT = 6  # frames; two events farther apart are one that is missing and another that is too many
CROSSED = .12  # standing heights by which two dancers must be apart, on either side, to have changed places
JUMP = .25  # standing heights in one frame, 12 m/s: nobody runs so fast, the tracks were mixed up

# Which protected landmarks show a gesture of this bone; a limb is followed to its end.
SHOWN_BY = {**dict.fromkeys(('face', 'neck'), {'head', 'face'}),
            **dict.fromkeys(('pelvis', 'chest', 'shoulders', 'hips'), {'torso'}),
            **{bone + side: {'hands'} for bone in ('upper', 'fore') for side in 'LR'},
            **{'hand' + side: {'hands', 'fingers'} for side in 'LR'},
            **{bone + side: {'feet'} for bone in ('thigh', 'shin', 'foot') for side in 'LR'}}

# Inclusive pass limit, inclusive review limit. First pair: signature; second: ordinary.
# Errors only. Review never means permission to play a group.
LIMITS = {
    'dance': {
        'hit_ms': (67, 100, 100, 133), 'direction_deg': (18, 30, 25, 40),
        'hold_deg': (6, 10, 10, 16), 'wave_ms': (67, 100, 100, 133),
        'wave_loss': (.20, .35, .30, .45), 'landing_ms': (67, 100, 100, 133),
    },
    'formation': {
        'entry_ms': (67, 100, 100, 133), 'path': (.10, .17, .16, .25),
        'spacing': (.12, .20, .20, .30), 'slide': (.035, .06, .05, .09),
        'ground': (.025, .05, .04, .075),
    },
    'camera': {
        'cut_ms': (67, 100, 100, 133), 'axis_deg': (6, 10, 10, 16),
        'distance_fraction': (.08, .14, .12, .20), 'screen_offset': (.05, .09, .08, .13),
        'height_fraction': (.10, .17, .15, .24), 'wobble_deg': (.35, .8, .55, 1.1),
    },
}


class Unusable(ValueError):
    """Something in the input is absent or cannot be what it is said to be; the text tells where. Any other error is a bug here."""


def _get(holder, key, where):
    if not isinstance(holder, dict) or key not in holder:
        raise Unusable(f'{where}.{key}')
    return holder[key]


def _table(holder, key, where):
    value = _get(holder, key, where)
    if not isinstance(value, dict):
        raise Unusable(f'{where}.{key}')
    return value


def _array(holder, key, shape, where, *, flags=False):
    value = _get(holder, key, where)
    try:
        a = np.asarray(value)
    except ValueError as error:  # rows of different lengths
        raise Unusable(f'{where}.{key}') from error
    if a.shape != shape or (a.dtype.kind != 'b' if flags else a.dtype.kind not in 'uif' or not np.isfinite(a).all()):
        raise Unusable(f'{where}.{key}')
    return a if flags else a.astype(float, copy=False)


def _is_frame(value):
    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)


def _angle(a, b):
    """Degrees between unit vectors."""
    return np.degrees(np.arccos(np.clip((a * b).sum(-1), -1, 1)))


def _turn(degrees):
    return (degrees + 180) % 360 - 180


def _runs(mask):
    return np.flatnonzero(np.diff(np.r_[False, mask, False])).reshape(-1, 2)


def _match(a, b):
    """Rising times a of the reference and b of the rendering, one to one: pairs, and what has no counterpart on either side."""
    a, b = a.tolist(), b.tolist()
    pairs, lone, i, j = [], [], 0, 0
    while i < len(a) and j < len(b):
        if abs(a[i] - b[j]) <= SAME_EVENT:
            pairs.append((a[i], b[j]))
            i, j = i + 1, j + 1
        elif a[i] < b[j]:
            lone.append(a[i])
            i += 1
        else:
            lone.append(b[j])
            j += 1
    return np.array(pairs, int).reshape(-1, 2), np.array(sorted(lone + a[i:] + b[j:]), int)


def _changes(a, b):
    """The beginnings and the ends of two rows of flags, matched each with its own kind. What lasts to the end of the song ends at n."""
    sides = [np.diff(np.r_[0, flags.astype(np.int8), 0]) for flags in (a, b)]
    begin, end = [_match(*(np.flatnonzero(side == kind) for side in sides)) for kind in (1, -1)]
    return np.concatenate([begin[0], end[0]]), np.sort(np.concatenate([begin[1], end[1]]))


class _Report:
    def __init__(self):
        self.issues = []
        self.measures = []
        self.at()

    def at(self, section=None):
        self.name, self.key, self.start = (section['name'], section['key'], section['from']) if section else ('', False, 0)

    def limits(self, axis, rule):
        return LIMITS[axis][rule][:2] if self.key else LIMITS[axis][rule][2:]

    def slack(self, axis, rule):
        """The frames by which an event may be off and still pass."""
        return round(self.limits(axis, rule)[0] * FPS / 1000)

    def issue(self, state, axis, rule, frame=None, who='', view='', **more):
        self.issues.append(dict(state=state, axis=axis, rule=rule, section=self.name,
                                frame=int(self.start if frame is None else frame), member=who, view=view, **more))

    def unusable(self, gap):
        self.issue('incomplete', 'evidence', 'missing_or_invalid_measurement', detail=str(gap))

    def measure(self, axis, rule, values, frames, who='', view='', *, peak=False):
        errors = np.asarray(values, float)
        if not np.isfinite(errors).all():
            raise Unusable(f'{rule} {who}'.strip())
        good, review = self.limits(axis, rule)
        i = int(errors.argmax())
        worst = float(errors[i])
        statistic, value = 'max', worst
        if not (self.key or peak):
            statistic, value = 'p95', float(np.percentile(errors, 95))
            if len(errors) >= LASTING:
                held = np.lib.stride_tricks.sliding_window_view(errors, LASTING).min(1)
                held[frames[LASTING - 1:] - frames[:1 - LASTING] != LASTING - 1] = 0  # not neighbours in time
                k = int(held.argmax())
                if held[k] > value:
                    statistic, value, i = 'sustained', float(held[k]), k
        state = 'pass' if value <= good + 1e-8 else 'review' if value <= review + 1e-8 else 'redo'
        # Even a single frame of gross error must survive the ordinary-phrase percentile.
        if worst > 2 * review + 1e-8:
            state, i = 'redo', int(errors.argmax())
        entry = dict(axis=axis, rule=rule, section=self.name, member=who, view=view, frame=int(frames[i]),
                     statistic=statistic, value=round(value, 5), worst=round(worst, 5),
                     limit=good, review_limit=review, state=state, samples=len(errors))
        self.measures.append(entry)
        if state != 'pass':
            self.issues.append(entry)

    def times(self, axis, rule, events, lo, hi, who='', view=''):
        pairs, lone = events
        lone = lone[(lone >= lo) & (lone < hi)]
        if len(lone):
            self.issue('redo', axis, rule + '_count', lone[0], who, view)
        here = pairs[(pairs[:, 0] >= lo) & (pairs[:, 0] < hi)]
        if len(here):
            self.measure(axis, rule, abs(here[:, 0] - here[:, 1]) * (1000 / FPS), here[:, 0], who, view, peak=True)

    def finish(self):
        states = {x['state'] for x in self.issues}
        verdict = next((v for v in ('redo', 'incomplete', 'review') if v in states), 'pass')
        return dict(ruleset=RULESET, verdict=verdict, issues=self.issues, measures=self.measures)


# ------------------------------------------------------------------ the score

def _section(report, section, previous, n, members, where):
    name, key, lo, hi = [_get(section, k, where) for k in ('name', 'key', 'from', 'till')]
    if not name or not isinstance(name, str) or type(key) is not bool:
        raise Unusable(f'{where}.name')
    if not _is_frame(lo) or not _is_frame(hi) or lo != previous or not lo < hi <= n:
        raise Unusable(f'{where}.from')
    report.at(section)
    protect, gestures = _table(section, 'protect', where), _get(section, 'gestures', where)
    if not protect or not set(protect) <= set(members):
        raise Unusable(f'{where}.protect')
    for parts in protect.values():
        if not isinstance(parts, (list, tuple, set, frozenset)) or not parts or not all(isinstance(p, str) and p in LANDMARKS for p in parts):
            raise Unusable(f'{where}.protect')
    if not isinstance(gestures, (list, tuple)):
        raise Unusable(f'{where}.gestures')
    if key and not gestures:
        report.issue('incomplete', 'dance', 'unmarked_accent', lo)
    for i, cue in enumerate(gestures):
        at = f'{where}.gestures[{i}]'
        kind, who, start, stop = [_get(cue, k, at) for k in ('kind', 'member', 'from', 'till')]
        if kind not in ('wave', 'hold', 'hit') or who not in members:
            raise Unusable(f'{at}.kind')
        if not _is_frame(start) or not _is_frame(stop) or not lo <= start < stop <= hi:
            raise Unusable(f'{at}.from')
        if kind != 'wave' and _get(cue, 'bone', at) not in motion.BONES:
            raise Unusable(f'{at}.bone')
        if kind == 'hit' and abs(np.linalg.norm(_array(cue, 'axis', (3,), at)) - 1) > .01:
            raise Unusable(f'{at}.axis')
        # A signature gesture that nobody has to see could be cut off without anyone noticing.
        shows = {'torso'} if kind == 'wave' else SHOWN_BY[cue['bone']]
        if key and not shows & set(protect.get(who, ())):
            report.issue('incomplete', 'camera', 'unprotected_gesture', start, who)
    return hi


def _cuts(camera, n, where):
    return np.flatnonzero(np.diff(_array(camera, 'shot', (n,), where))) + 1


def _score(report, ref, made):
    """Length, members and cuts of the reference, once its sections are known to be sound; None if there is nothing to compare."""
    for key in ('recording', 'edition', 'frames'):
        if not _get(ref, key, 'reference') or ref[key] != _get(made, key, 'rendered'):
            report.issue('incomplete', 'evidence', 'wrong_edition')
            return None
    n, members, sections = ref['frames'], _get(ref, 'members', 'reference'), _get(ref, 'sections', 'reference')
    if not _is_frame(n) or n < 3:
        raise Unusable('reference.frames')
    if not isinstance(members, (list, tuple)) or not all(m and isinstance(m, str) for m in members) or not 2 <= len(set(members)) == len(members):
        raise Unusable('reference.members')
    if not isinstance(sections, (list, tuple)):
        raise Unusable('reference.sections')
    previous = 0
    for i, section in enumerate(sections):
        previous = _section(report, section, previous, n, members, f'reference.sections[{i}]')
    report.at()
    if previous != n or not any(s['key'] for s in sections):
        report.issue('incomplete', 'evidence', 'missing_sections')
    return n, members, _cuts(_table(ref, 'camera', 'reference'), n, 'reference.camera')


# ------------------------------------------------------------------ dance and formation

def _soles(raw, n, where, on, seen):
    """The feet on one screen, or all that is known of them. Who is off is not missed."""
    return dict(feet=_array(raw, 'feet', (n, 2, 3), where), seen=seen | ~on,
                contact=_array(raw, 'planted', (n, 2), where, flags=True) & (on & seen)[:, None])


def _actor(raw, n, where, source, waves, screened):
    track = _array(raw, 'track', (n,), where)
    if np.any(track < 0) or np.any(track != np.floor(track)):
        raise Unusable(f'{where}.track')
    on = track > 0
    seen = on & _array(raw, 'observed', (n,), where, flags=True) if source else on
    bones = _array(raw, 'bones', (n, len(motion.BONES), 3), where)
    long = np.linalg.norm(bones, axis=2)
    if np.any(long[seen] < 1e-5):
        raise Unusable(f'{where}.bones')
    out = dict(track=track, on=on, seen=seen, bones=bones / np.maximum(long, 1e-5)[..., None], root=_array(raw, 'root', (n, 2), where))
    if screened:
        views, there = _table(raw, 'views', where), f'{where}.views'
        out['screens'] = {}
        for view in VIEWS:
            screen = _table(views, view, there)
            out['screens'][view] = _soles(screen, n, f'{there}.{view}', on, _array(screen, 'seen', (n,), f'{there}.{view}', flags=True))
    else:
        out['screens'] = {'': _soles(raw, n, where, on, np.ones(n, bool))}
    if waves:
        out['wave'] = _array(raw, 'wave', (n, len(WAVE)), where)
    return out


def _check_cast(report, actors, source):
    """An identity is continuous even when the dancer has gone off and comes back later, and it is nobody else's."""
    own = {who: p['track'][p['on']][0] for who, p in actors.items() if p['on'].any()}
    for who, p in actors.items():
        if who not in own:
            report.issue('incomplete' if source else 'redo', 'formation', 'absent', who=who)
            continue
        others = [track for other, track in own.items() if other != who]
        wrong = p['on'] & ((p['track'] != own[who]) | np.isin(p['track'], others))
        if wrong.any():
            report.issue('review' if source else 'redo', 'formation', 'identity', wrong.argmax(), who)
        if not any(screen['contact'].any() for screen in p['screens'].values()):
            report.issue('incomplete' if source else 'redo', 'dance', 'no_contact', who=who)


def _drift(feet, down, cuts):
    """How far each foot has slid since it came down or since the last cut, and how far it is from the floor; it means nothing while the foot is up."""
    begun = down & ~np.vstack([[False, False], down[:-1]])
    begun[cuts] = down[cuts]
    since = np.maximum.accumulate(np.where(begun, np.arange(len(down))[:, None], 0), axis=0)
    flat = feet[:, :, [0, 2]]
    return np.linalg.norm(flat - flat[since, [0, 1]], axis=2), abs(feet[:, :, 1])


def _together(a, b, cuts, shown_cuts):
    """What is known about one dancer in both rehearsals over the whole song, reckoned once. Each side has its own cuts."""
    n = len(a['on'])
    blind = a['on'] & ~a['seen']
    lost = np.zeros(n, bool)
    for start, stop in _runs(blind):
        lost[start:stop] = stop - start >= LASTING
    planned = a['screens']['']
    # A foot that is said to stand while it travels: the score contradicts itself, and nobody can dance it right in that shot.
    down = planned['contact'] & a['seen'][:, None]
    slide, height = _drift(planned['feet'], down, cuts)
    contradiction = down & ((slide > LIMITS['formation']['slide'][3]) | (height > LIMITS['formation']['ground'][3]))
    shot = np.searchsorted(cuts, np.arange(n), 'right')
    doubt = np.zeros_like(down)
    for foot in range(2):
        for start, stop in _runs(down[:, foot]):
            wrong = shot[start:stop][contradiction[start:stop, foot]]
            doubt[start:stop, foot] = np.isin(shot[start:stop], wrong)
    jump = np.r_[False, (np.linalg.norm(np.diff(a['root'], axis=0), axis=1) > JUMP) & a['seen'][1:] & a['seen'][:-1]]
    jump[cuts] = False  # between two shots everybody may have taken another place
    screens = {}
    for view, screen in b['screens'].items():
        # A landing next to frames that nobody saw can be neither confirmed nor denied.
        near = np.convolve(np.r_[blind | ~screen['seen'], False], np.ones(5), 'same') > 0
        landings = [tuple(x[~near[x if x.ndim == 1 else x[:, 0]]] for x in _changes(planned['contact'][:, foot], screen['contact'][:, foot]))
                    for foot in range(2)]
        screens[view] = dict(seen=screen['seen'], contact=screen['contact'], landings=landings,
                             stands=[_runs(planned['contact'][:, foot] & screen['seen']) for foot in range(2)],
                             drift=_drift(screen['feet'], screen['contact'], shown_cuts))
    unshown = ~np.any([screen['seen'] for screen in screens.values()], axis=0)
    return dict(blind=blind, lost=lost, entries=_changes(a['on'], b['on']), contradiction=contradiction.any(1),
                doubt=doubt, jump=jump, shot=shot, screens=screens, unshown=unshown)


def _feet(report, who, a, b, both, lo, hi, end):
    for view, screen in both['screens'].items():
        slide, height = screen['drift']
        seen, contact = screen['seen'], screen['contact']
        for foot, side in enumerate('LR'):
            name = f'{who}/foot{side}'
            report.times('dance', 'landing_ms', screen['landings'][foot], lo, end, name, view)
            stands = screen['stands'][foot]
            for start, stop in stands[(stands[:, 0] >= lo) & (stands[:, 0] < hi) & (stands[:, 1] - stands[:, 0] >= 3)]:
                if stop - start < SAME_EVENT and not seen[max(0, start - 1):stop + 1].all():
                    continue  # only a glimpse of a longer stand, too short to tell it
                if a['seen'][start:stop].all() and b['on'][start:stop].any() and not contact[start:stop, foot].any():
                    report.issue('redo', 'dance', 'support', start, name, view)
            # Anchored where the rendered foot came down or its shot began, not at the start of each new phrase.
            keep = np.flatnonzero(contact[lo:hi, foot] & ~both['doubt'][lo:hi, foot]) + lo
            if len(keep):
                report.measure('formation', 'ground', height[keep, foot], keep, name, view, peak=True)
                report.measure('formation', 'slide', slide[keep, foot], keep, name, view, peak=True)


def _directions(a, b, indices, slack, good, shot):
    """Degrees by which every bone is off. A frame that is off is held against the frames around it in the same shot of the reference as well,
    all bones against the same one: a quick arm two frames late is late, which the timing rules judge, and not wrong."""
    errors = _angle(a['bones'][indices], b['bones'][indices])
    off = np.flatnonzero(errors.max(1) > good)
    for shift in range(-slack, slack + 1):
        at = indices[off] + shift
        there = (at >= 0) & (at < len(a['seen']))
        there[there] = a['seen'][at[there]] & (shot[at[there]] == shot[indices[off[there]]])
        rows = off[there]
        other = _angle(a['bones'][at[there]], b['bones'][indices[rows]])
        better = other.max(1) < errors[rows].max(1)
        errors[rows[better]] = other[better]
    return errors


def _gesture(report, who, a, b, cue):
    lo, hi = cue['from'], cue['till']
    if hi - lo < 3 or not a['seen'][lo:hi].all():
        report.issue('incomplete', 'dance', 'gesture_samples', lo, who)
        return
    # A cue may begin with the entrance or the arrival itself, which may be off by the limit of its own rule.
    trim = min(report.slack('dance', 'hit_ms'), (hi - lo - 3) // 2)
    inner = np.arange(lo + trim, hi - trim)
    if not b['on'][inner].all():
        report.issue('redo', 'dance', 'gesture_absent', inner[b['on'][inner].argmin()], who)
        return
    if cue['kind'] == 'wave':
        # Signed displacements of the actual contour, in standing heights. A uniform bounce has no ordered crest.
        waves = [p['wave'][lo:hi] for p in (a, b)]
        first, second = [w.argmax(0) + lo for w in waves]
        expected, got = [np.ptp(w, axis=0) for w in waves]
        way = np.sign(first[-1] - first[0])  # down the body or up
        # A crest on the edge of the cue may really be outside it.
        if np.any(expected < .02) or np.any(way * np.diff(first) <= 0) or first.min() == lo or first.max() == hi - 1:
            report.issue('incomplete', 'dance', 'wave_evidence', lo, who)
            return
        wrong = np.flatnonzero(way * np.diff(second) <= 0)
        if len(wrong):
            report.issue('redo', 'dance', 'wave_order:' + WAVE[wrong[0] + 1], second[wrong[0] + 1], who)
        report.measure('dance', 'wave_ms', abs(first - second) * (1000 / FPS), first, who, peak=True)
        report.measure('dance', 'wave_loss', abs(got / expected - 1), first, who, peak=True)
        return
    joint = motion.BONES.index(cue['bone'])
    if cue['kind'] == 'hold':
        target, shown = a['bones'][lo:hi, joint], b['bones'][inner, joint]
        if _angle(target, target[0]).max() > LIMITS['dance']['hold_deg'][0]:
            # What the score itself does not hold is judged by its directions only.
            report.issue('review', 'dance', 'uncertain_hold', lo, who)
        else:
            report.measure('dance', 'hold_deg', _angle(shown, shown[0]), inner, who, peak=True)
        return
    # The signed extent of the named limb along the marked axis, not its speed or the nearest beat. It hits when it first has nine
    # tenths of its way: the highest sample of an arm that arrives and stays there is anywhere.
    axis = np.asarray(cue['axis'], float)
    extents = [p['bones'][lo:hi, joint] @ axis for p in (a, b)]
    ways = [np.ptp(e) for e in extents]
    hits = [int((e >= e.min() + .9 * way).argmax()) for e, way in zip(extents, ways)]
    if ways[0] < .12 or hits[0] == 0:  # no accent, or it was there before the cue began
        report.issue('incomplete', 'dance', 'unclear_hit', lo, who)
    elif ways[1] < .5 * ways[0]:
        report.issue('redo', 'dance', 'lost_hit', lo + hits[0], who)
    else:
        report.measure('dance', 'hit_ms', [abs(hits[0] - hits[1]) * (1000 / FPS)], [lo + hits[0]], who, peak=True)


def _dancer(report, who, a, b, both, lo, hi, end):
    report.times('formation', 'entry_ms', both['entries'], lo, end, who)
    # Who is on: a signature shows exactly its cast but for an entrance that passes, elsewhere entry_ms judges what is late or early.
    wrong = a['on'][lo:hi] != b['on'][lo:hi]
    allowed = report.slack('formation', 'entry_ms') if report.key else SAME_EVENT
    if wrong.any():
        for start, stop in np.sort(both['entries'][0], axis=1):
            if stop - start <= allowed and start < hi and stop > lo:
                wrong[max(0, start - lo):stop - lo] = False
    expected = a['on'][lo:hi].any()
    if wrong.any() and (report.key or not expected):
        report.issue('redo', 'formation', 'key_cast' if expected else 'extra_entrance', lo + wrong.argmax(), who)
    for rule, axis, flags in (('reference_jump', 'formation', both['jump']), ('reference_contact', 'dance', both['contradiction'])):
        if flags[lo:hi].any():
            report.issue('incomplete', axis, rule, lo + flags[lo:hi].argmax(), who)
    if both['unshown'][lo:hi].any():
        report.issue('incomplete', 'dance', 'on_no_screen', lo + both['unshown'][lo:hi].argmax(), who)
    blind = both['blind'][lo:hi]
    if blind.any() and (report.key or blind.sum() > .05 * a['on'][lo:hi].sum() or both['lost'][lo:hi].any()):
        report.issue('incomplete', 'dance', 'not_observed', lo + blind.argmax(), who)
    _feet(report, who, a, b, both, lo, hi, end)
    indices = np.flatnonzero(a['seen'][lo:hi] & b['on'][lo:hi]) + lo
    if not len(indices):
        if a['seen'][lo:hi].any():
            report.issue('redo', 'formation', 'absent', lo + a['seen'][lo:hi].argmax(), who)
        return
    report.measure('formation', 'path', np.linalg.norm(a['root'][indices] - b['root'][indices], axis=1), indices, who)
    errors = _directions(a, b, indices, report.slack('dance', 'hit_ms'), report.limits('dance', 'direction_deg')[0], both['shot'])
    worst = motion.BONES[int(errors.max(0).argmax())]
    report.measure('dance', 'direction_deg', errors.max(1), indices, who + '/' + worst)


def _pair(report, pair, ref, made, lo, hi):
    left, right = pair
    both = np.logical_and.reduce([side[who]['seen'][lo:hi] for side in (ref, made) for who in pair])
    if not both.any():
        return
    indices = np.flatnonzero(both) + lo
    name = left + '/' + right
    a, b = [side[left]['root'][indices] - side[right]['root'][indices] for side in (ref, made)]
    d, e = np.linalg.norm(a, axis=1), np.linalg.norm(b, axis=1)
    report.measure('formation', 'spacing', abs(d - e), indices, name)
    swapped = ((abs(a) > CROSSED) & (abs(b) > CROSSED) & (a * b < 0)).any(1)
    if swapped.any():
        report.issue('redo', 'formation', 'order', indices[swapped.argmax()], name)
    crash = (e < .30) & (d >= .35)
    if crash.any():
        report.issue('redo', 'formation', 'collision', indices[crash.argmax()], name)


def _dance(report, ref, made, n, members, cuts):
    waves = {cue['member'] for section in ref['sections'] for cue in section['gestures'] if cue['kind'] == 'wave'}
    sides = []
    for data, where, source, fault in ((ref, 'reference', True, ('incomplete', 'missing_tracks')), (made, 'rendered', False, ('redo', 'cast'))):
        actors = _table(data, 'actors', where)
        if set(actors) != set(members):
            report.issue(fault[0], 'formation', fault[1])
            return
        screened = not source and any(isinstance(actor, dict) and 'views' in actor for actor in actors.values())  # then all of them have it
        sides.append({who: _actor(actors[who], n, f'{where}.actors.{who}', source, who in waves, screened) for who in members})
        _check_cast(report, sides[-1], source)
    first, second = sides
    try:
        shown_cuts = _cuts(_table(made, 'camera', 'rendered'), n, 'rendered.camera')
    except Unusable:
        shown_cuts = cuts  # _camera() says what is missing, so nothing passes by this
    both = {who: _together(first[who], second[who], cuts, shown_cuts) for who in members}
    for section in ref['sections']:
        report.at(section)
        lo, hi = section['from'], section['till']
        for who in section['protect']:
            on = first[who]['on'][lo:hi]
            if not on.all():
                report.issue('incomplete', 'camera', 'subject_off_stage', lo + on.argmin(), who)
        for who in members:
            _dancer(report, who, first[who], second[who], both[who], lo, hi, hi + (hi == n))
        for cue in section['gestures']:
            _gesture(report, cue['member'], first[cue['member']], second[cue['member']], cue)
        for pair in combinations(members, 2):
            _pair(report, pair, first, second, lo, hi)


# ------------------------------------------------------------------ camera

def _pictures(source, result, sections, n):
    """Per view and protected dancer: the framing that is wanted, the one that is shown, and the clearances. Who is not shown is left out."""
    needs = {}
    for section in sections:
        for who, parts in section['protect'].items():
            needs.setdefault(who, set()).update(parts)
    wanted, shown = _table(source, 'views', 'reference.camera'), _table(result, 'views', 'rendered.camera')
    out = {}
    for view in VIEWS:
        if view not in shown:
            continue
        there, here = f'reference.camera.views.{view}', f'rendered.camera.views.{view}'
        targets, screen = _table(wanted, view, 'reference.camera.views'), _table(shown, view, 'rendered.camera.views')
        out[view] = {}
        for who, parts in needs.items():
            target = _array(_table(targets, who, there), 'framing', (n, 3), f'{there}.{who}')
            if who in screen:
                got = _table(screen, who, here)
                clear = _table(got, 'clearance', f'{here}.{who}')
                out[view][who] = (target, _array(got, 'framing', (n, 3), f'{here}.{who}'),
                                  {part: _array(clear, part, (n,), f'{here}.{who}.clearance') for part in parts})
    return out


def _movement(report, way, runs, lo, hi):
    """Where each shot goes: its part in this section, and all of it if it goes on, for a slow pan is small in every section."""
    here = runs[(runs[:, 0] < hi) & (runs[:, 1] > lo)]
    spans = np.concatenate([np.clip(here, lo, hi), here[(here[:, 0] >= lo) & (here[:, 1] > hi)]])
    clear = np.array([5, 5, 4, .07])
    for start, stop in spans[spans[:, 1] - spans[:, 0] >= 3]:
        planned, actual = [w[stop - 1] - w[start] for w in way]
        meant = abs(planned) >= clear
        off = abs(actual - planned)
        if np.any(meant & (planned * actual <= 1e-9)):
            report.issue('redo', 'camera', 'movement_direction', start)
        elif np.any(np.where(meant, off > .45 * abs(planned), off > clear)):
            report.issue('review', 'camera', 'movement_extent', start)


def _camera(report, ref, made, n, members, cuts):
    source, result = _table(ref, 'camera', 'reference'), _table(made, 'camera', 'rendered')
    rails = []
    for camera, where in ((source, 'reference.camera'), (result, 'rendered.camera')):
        rail = _array(camera, 'rail', (n, 4), where)
        if np.any(rail[:, 3] <= 0):
            raise Unusable(f'{where}.rail')
        rails.append(rail)
    shown = _cuts(result, n, 'rendered.camera')
    events = _match(cuts, shown)
    keep = np.ones(n, bool)
    for start, stop in np.sort(events[0], axis=1):
        keep[start:stop] = False
    jumps = np.zeros(n, bool)  # between this frame and the one before it
    jumps[cuts] = jumps[shown] = True
    off = _turn(rails[1][:, :3] - rails[0][:, :3])
    ratio = rails[1][:, 3] / rails[0][:, 3]
    # A step along the line of sight counts as the arc of the same length.
    shake = abs(np.diff(np.column_stack([off, np.degrees(np.log(ratio))]), n=2, axis=0)).max(1)
    steady = np.r_[False, keep[2:] & keep[1:-1] & keep[:-2] & ~jumps[2:] & ~jumps[1:-1], False]
    way = [np.vstack([np.zeros(4), np.cumsum(np.column_stack([_turn(np.diff(rail[:, :3], axis=0)), np.diff(np.log(rail[:, 3]))]), axis=0)])
           for rail in rails]
    runs = _runs(keep & ~jumps)
    pictures = _pictures(source, result, ref['sections'], n)
    focus = _table(result, 'focus', 'rendered.camera')
    focus = {who: _array(focus, who, (n,), 'rendered.camera.focus', flags=True) for who in members
             if any(who in section['protect'] for section in ref['sections'])}
    for section in ref['sections']:
        report.at(section)
        lo, hi = section['from'], section['till']
        report.times('camera', 'cut_ms', events, lo, hi)
        frames = np.flatnonzero(keep[lo:hi]) + lo
        if not len(frames):
            report.issue('incomplete', 'camera', 'no_shared_shot')
            continue
        report.measure('camera', 'axis_deg', abs(off[frames]).max(1), frames)
        report.measure('camera', 'distance_fraction', abs(ratio[frames] - 1), frames)
        even = np.flatnonzero(steady[lo:hi]) + lo
        if len(even):
            report.measure('camera', 'wobble_deg', shake[even - 1], even)
        _movement(report, way, runs, lo, hi)
        for who in section['protect']:
            missed = frames[~focus[who][frames]]
            if len(missed):
                report.issue('redo', 'camera', 'wrong_focus', missed[0], who)
        for view in VIEWS:
            if view not in pictures:
                report.issue('incomplete', 'camera', 'viewport', lo, view=view)
                continue
            for who, parts in section['protect'].items():
                if who not in pictures[view]:
                    report.issue('redo', 'camera', 'subject', lo, who, view)
                    continue
                target, got, clear = pictures[view][who]
                for part in sorted(parts):
                    margin = clear[part][frames]
                    if np.any(margin < 0):
                        report.issue('redo', 'camera', 'hidden:' + part, frames[margin.argmin()], who, view)
                x, y = target[frames], got[frames]
                if np.any(x[:, 2] <= 0):
                    report.issue('incomplete', 'camera', 'reference_framing', frames[x[:, 2].argmin()], who, view)
                elif np.any(y[:, 2] <= 0):
                    report.issue('redo', 'camera', 'subject', frames[y[:, 2].argmin()], who, view)
                else:
                    report.measure('camera', 'screen_offset', abs(y[:, :2] - x[:, :2]).max(1), frames, who, view)
                    report.measure('camera', 'height_fraction', abs(y[:, 2] / x[:, 2] - 1), frames, who, view)


def compare(reference: dict, rendered: dict) -> dict:
    """A technical verdict only. The library separately checks provenance, roles and signed-off versions.

    `verdict` is the gravest of the issues: redo (the rendering is wrong), incomplete (it cannot be told), review (somebody has to look),
    pass. An unusable camera does not keep the dance from being judged, nor the other way round."""
    report = _Report()
    try:
        score = _score(report, reference, rendered)
    except Unusable as gap:
        report.unusable(gap)
        score = None
    if score:
        for part in (_dance, _camera):
            report.at()
            try:
                part(report, reference, rendered, *score)
            except Unusable as gap:
                report.unusable(gap)
    return report.finish()
