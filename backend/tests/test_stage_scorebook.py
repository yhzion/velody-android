"""The made-up trio of the ledger, danced by the made-up dancers of the formation: from their videos to a package and its evidence."""
import unittest
from copy import deepcopy

import numpy as np

import test_stage_editions as ledger
import test_stage_formation as filmed
from test_stage_dance_review import rehearsal
from test_stage_sandbox import StageTest

import dance_review
import editions
import formation
import motion
import scorebook
import skeleton

N = filmed.N
CUT = 70
SHOULDERS = motion.BONES.index('shoulders')
HALL = filmed.look((4, 2.4, 5.2), (0, .55, 0), 52)
SIDE = filmed.look((3.2, 1.9, 4.4), (0, .5, 0), 38)
PAN = [filmed.look((-1.2, 1.9, 5.2), (-.1 + .6 * i / (CUT - 1), .5, 0), 40 - 6 * i / (CUT - 1)) for i in range(CUT)]


def manifest():
    """That of the ledger, as long as the dance."""
    def longer(v):
        if isinstance(v, list):
            return [longer(x) for x in v]
        return {k: N if k == 'till' and x == 90 else longer(x) for k, x in v.items()} if isinstance(v, dict) else v
    m = longer(ledger.manifest())
    m['recording'] |= {'duration_ms': N * 1000 // 30, 'frames': N}
    return m


def footage(on_air='abc', cut=CUT):
    """c comes at 30, b jumps from 50 to 66, and the broadcast shows `on_air` alone, from `cut` on in its second shot."""
    cast = {'a': filmed.dancer([(0, -1.3, .2), (40, -1.3, .2), (72, -1.7, -.2)], 1), 'b': filmed.dancer([(0, 1.3, 0)], 2, jump=(50, 66)),
            'c': filmed.dancer([(0, 0, .3), (70, 0, .3), (110, 0, -.3)], 3)}
    first = {'a': 0, 'b': 0, 'c': 30}
    hall = filmed.wide([(i, cast[m][1], first[m], N) for i, m in enumerate('abc', 1)], dict(enumerate('abc', 1)), HALL)
    people = [(i + 10 * k, cast[m][1], max(lo, first[m]), hi) for k, (lo, hi) in enumerate(((0, cut), (cut, N)), 1) for i, m in enumerate('abc', 1) if m in on_air]
    tv = filmed.film(PAN + PAN[-1:] * (cut - CUT) + [SIDE] * (N - cut), people, shot=(np.arange(N) >= cut).astype(int))
    marks = [{'t': 0, **filmed.calibration(PAN[0])}, {'t': (N - 1) / 30, **filmed.calibration(SIDE)}]
    return formation.recover([hall, filmed.source('tv', 'broadcast', tv, {track: 'abc'[track % 10 - 1] for track, *_ in people}, calibration=marks)], list('abc'), N)


def to_the_right(camera, root):
    """The right of the picture on the stage, for a camera that looks at somebody."""
    turn = np.arctan2(camera[2][0] - root[:, 0], camera[2][2] - root[:, 1])
    return np.stack([np.cos(turn), turn * 0, -np.sin(turn)], 1)


class ScorebookTest(StageTest):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.whole = footage()

    def setUp(self):
        super().setUp()
        self.m, self.seen = manifest(), deepcopy(self.whole)
        shown = rehearsal(N)
        self.told = shown['sections'], shown['camera']['views']

    def lose(self, who, a, b):
        """Nobody has seen how this one moved; where they were is bridged."""
        actor = self.seen['actors'][who]
        actor['points']['who'][a:b], actor['source'][a:b] = -1, -1
        actor['observed'][a:b], actor['planted'][a:b], actor['interpolated'][a:b] = False, False, True

    def test_the_package_and_the_evidence_belong_together(self):
        package, ref = scorebook.compose(self.m, self.seen), scorebook.reference(self.m, self.seen, *self.told)
        made = editions._unpacked(package, self.m)
        self.assertEqual([p['on'] for p in package['members']], [[[0, N]], [[0, N]], [[30, N]]])
        self.assertEqual(package['camera']['shot'], [0] * CUT + [1] * (N - CUT))
        got = deepcopy(ref) | {'package': 'p', 'renderer': 'r'}
        for who, actor in got['actors'].items():
            actor.update(bones=made['cast'][who]['bones'], root=made['cast'][who]['root'])
        got['camera'] |= {'rail': made['rail'], 'aim': made['aim'], 'focus': {who: a['track'] > 0 for who, a in ref['actors'].items()},
                          'views': rehearsal(N)['camera']['views']}
        issues = []
        editions._bind(self.m, ref, got, made, 'p', 'r', lambda *issue: issues.append(issue))
        self.assertEqual(issues, [])
        self.assertNotIn('missing_or_invalid_measurement', {i['rule'] for i in dance_review.compare(ref, got)['issues']})
        self.assertEqual({who for who, a in ref['actors'].items() if 'wave' in a}, {'a'})

    def test_a_body_seen_from_the_side_is_turned_to_the_stage(self):
        ref = scorebook.reference(self.m, self.seen, *self.told)['actors']['a']
        line = (ref['bones'][:, SHOULDERS] * to_the_right(SIDE, ref['root'])).sum(1)
        self.assertGreater(line[CUT + 5:].min(), .9)

    def test_a_body_that_only_the_hall_shows_is_turned_by_the_camera_of_the_hall(self):
        ref = scorebook.reference(self.m, footage('b'), *self.told)['actors']['a']
        self.assertTrue(ref['observed'].all())
        line = (ref['bones'][:, SHOULDERS] * to_the_right(HALL, ref['root'])).sum(1)
        self.assertGreater(line.min(), .9)

    def test_a_jump_leaves_the_ground_and_a_step_does_not(self):
        rows = motion.unpack(scorebook.compose(self.m, self.seen)['members'][1]['table'])
        self.assertGreater(rows[58, 1], 15)
        self.assertEqual((rows[80:, 1].max(), np.abs(rows[:, [0, 2]]).max()), (0, 0))

    def test_a_blink_is_bridged_but_never_called_observed(self):
        self.lose('b', 90, 96)
        table = motion.unpack(scorebook.compose(self.m, self.seen)['members'][1]['table'])
        np.testing.assert_allclose(np.linalg.norm(table[90:96, 4:].reshape(6, -1, 3), axis=2), 1, atol=.02)
        ref = scorebook.reference(self.m, self.seen, *self.told)['actors']['b']
        self.assertEqual(np.flatnonzero(~ref['observed']).tolist(), list(range(90, 96)))
        self.assertFalse(ref['bones'][90:96].any())

    def test_a_body_that_is_missing_for_long_is_not_made_up(self):
        self.lose('b', 80, 100)
        with self.assertRaisesRegex(ValueError, 'b: no body'):
            scorebook.compose(self.m, self.seen)

    def test_a_short_gap_at_a_cut_is_not_bridged_from_the_other_shot(self):
        self.lose('b', CUT - 2, CUT + 2)
        with self.assertRaisesRegex(ValueError, 'b: no body'):
            scorebook.compose(self.m, self.seen)

    def test_a_short_last_shot_is_measured_and_not_drawn_from_the_one_before(self):
        cut = N - 18
        seen = footage(cut=cut)
        actor = seen['actors']['a']
        self.assertEqual(set(actor['source'].tolist()), {1})
        self.assertEqual([len(p['t']) for p in skeleton.pieces(actor['points'])], [cut])  # who learns a solo still asks for longer ones
        ref = scorebook.reference(self.m, seen, *self.told)['actors']['a']
        self.assertTrue(ref['observed'][cut:].all())
        for camera, where in ((PAN[-1], slice(80, cut)), (SIDE, slice(cut, N))):
            line = (ref['bones'][:, SHOULDERS] * to_the_right(camera, ref['root'])).sum(1)[where]
            self.assertGreater(line.min(), .9)
        scorebook.compose(self.m, seen)
        actor['points']['score'][cut:, skeleton.P['wristL']] = .1  # an arm that nobody has seen
        with self.assertRaisesRegex(ValueError, f'a: no body from {cut} to {N}'):
            scorebook.compose(self.m, seen)

    def test_nothing_open_gets_through(self):
        def twin(m, s):
            s['actors']['b'] |= {k: s['actors']['a'][k] for k in ('points', 'source')}

        def without_a_broadcast(m, s):
            s['sources'][1]['kind'] = 'individual'

        def without_the_stage(m, s):
            for g in s['sources'][0]['geometry']:
                g['how'] = None

        cases = {
            'blocker': lambda m, s: s['blockers'].append({'scope': 'member', 'id': 'a', 'from': 3, 'till': 9, 'why': 'unseen'}),
            'conflict': lambda m, s: s['conflicts'].append({'kind': 'position', 'source': 'tv', 'members': ['a'], 'from': 3, 'till': 9, 'settled': False}),
            'crossing': lambda m, s: s['gaps'].append({'member': 'a', 'from': 3, 'till': 9, 'why': 'crossing', 'filled': True}),
            'edition': lambda m, s: s.update(edition='second'),
            'broadcast': without_a_broadcast,
            'wide': without_the_stage,
            'camera': lambda m, s: s.update(camera=None),
            'rail': lambda m, s: s['camera']['rail'].__setitem__((10, 0), np.nan),
            'shot': lambda m, s: s['camera']['shot'].__setitem__(slice(80, 90), 1),
            'root': lambda m, s: s['actors']['a']['root'].__setitem__((10, 0), np.nan),
            'twin': twin,
            'member': lambda m, s: s['actors'].pop('b'),
            'evidence': lambda m, s: m['roles'][0].update(certainty='uncertain'),
            'too early': lambda m, s: m['roles'][3].update({'from': 20}),  # c dances before anybody has seen her
            'too late': lambda m, s: s['actors']['c']['track'].__setitem__(slice(10, 30), 3),
        }
        for name, change in cases.items():
            m, s = deepcopy((self.m, self.seen))
            change(m, s)
            for call in (lambda: scorebook.compose(m, s), lambda: scorebook.reference(m, s, *self.told)):
                with self.subTest(name), self.assertRaises(ValueError):
                    call()

    def test_the_operator_has_to_say_where_a_protected_dancer_is_in_every_picture(self):
        sections, views = self.told
        del views['751x475']['a']
        with self.assertRaisesRegex(ValueError, '751x475 without a'):
            scorebook.reference(self.m, self.seen, sections, views)


if __name__ == '__main__':
    unittest.main()
