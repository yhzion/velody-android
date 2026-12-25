"""A pair, a handover, then a group. Each defect is introduced in isolation."""
from copy import deepcopy
import json
import unittest

import numpy as np

from test_stage_sandbox import StageTest

import dance_review as review
import motion


def rehearsal(n=90):
    steps = np.arange(n)
    members = ['a', 'b', 'c']
    actors = {}
    for i, who in enumerate(members):
        x = np.full(n, (i - 1) * .8)
        bones = np.tile([0., 1., 0.], (n, len(motion.BONES), 1))
        swing = np.exp(-((steps - 18) / 6) ** 2)
        bones[:, motion.BONES.index('handL')] = np.stack([np.sin(swing), np.cos(swing), x * 0], 1)
        actors[who] = dict(track=np.where((i == 2) & (steps < 30), 0, i + 1),
                           observed=np.ones(n, bool), bones=bones, root=np.stack([x, np.zeros(n)], 1),
                           wave=.07 * np.exp(-((steps[:, None] - [5, 10, 15, 20]) / 3) ** 2),
                           feet=np.zeros((n, 2, 3)), planted=np.stack([steps >= 6, steps < 10], 1))
    focus = {who: actor['track'] > 0 for who, actor in actors.items()}
    camera = dict(shot=(steps >= 30).astype(int), focus=focus,
                  rail=np.column_stack([.2 * steps, steps * 0., steps * 0., 4 - .015 * steps]), views={})
    for size in review.VIEWS:
        camera['views'][size] = {who: dict(framing=np.tile([.5, .4, .6], (n, 1)),
                                         clearance={part: np.ones(n) for part in review.LANDMARKS}) for who in members}
    full = ['head', 'torso', 'hands', 'feet']
    sections = [{'name': 'intro', 'from': 0, 'till': 30, 'key': True, 'protect': {'a': full, 'b': full},
                 'gestures': [{'kind': 'wave', 'from': 0, 'till': 27, 'member': 'a'},
                              {'kind': 'hit', 'from': 4, 'till': 29, 'member': 'b', 'bone': 'handL', 'axis': [1, 0, 0]},
                              {'kind': 'hold', 'from': 15, 'till': 27, 'member': 'a', 'bone': 'upperR'}]},
                {'name': 'join', 'from': 30, 'till': 60, 'key': True, 'protect': dict.fromkeys(members, full),
                 'gestures': [{'kind': 'hold', 'from': 30, 'till': 42, 'member': 'c', 'bone': 'thighR'}]},
                {'name': 'verse', 'from': 60, 'till': n, 'key': False, 'protect': {'a': ['face', 'hands']}, 'gestures': []}]
    return dict(recording='test', edition='first', frames=n, members=members, actors=actors, camera=camera, sections=sections)


class ComparisonTest(StageTest):
    def setUp(self):
        super().setUp()
        self.ref = rehearsal()
        self.got = deepcopy(self.ref)
        self.a = self.got['actors']['a']
        self.cam = self.got['camera']

    def expect(self, rule, state='redo'):
        result = review.compare(self.ref, self.got)
        self.assertEqual(result['verdict'], state, result['issues'])
        return next(i for i in result['issues'] if i['rule'] == rule and i['state'] == state)

    def test_irrelevant_offscreen_foot_in_a_closeup_is_not_a_clipped_landing(self):
        front = self.cam['views']['475x751']['a']
        front['clearance']['feet'][60:] = -1
        self.cam['rail'][:, 0] += 360
        self.got['actors']['a']['root'][:, 0] += .08
        result = review.compare(self.ref, self.got)
        self.assertEqual(result['verdict'], 'pass', result['issues'])
        self.assertTrue({'wave_ms', 'hit_ms', 'hold_deg', 'slide', 'wobble_deg', 'cut_ms'} <= {x['rule'] for x in result['measures']})
        front['clearance']['feet'][6] = -.01
        bad = self.expect('hidden:feet')
        self.assertEqual((bad['member'], bad['view'], bad['section'], bad['frame']), ('a', '475x751', 'intro', 6))

    def test_one_covered_hand_at_the_accent(self):
        self.cam['views']['1088x821']['b']['clearance']['hands'][18] = -3
        self.expect('hidden:hands')

    def test_unseen_does_not_mean_wrong_or_right(self):
        self.ref['actors']['a']['observed'][12] = False
        self.expect('not_observed', 'incomplete')

    def test_short_ordinary_occlusion_is_allowed_but_not_a_long_gap(self):
        seen = self.ref['actors']['b']['observed']
        seen[68] = False
        self.assertEqual(review.compare(self.ref, self.got)['verdict'], 'pass')
        seen[70:76] = False
        self.expect('not_observed', 'incomplete')

    def test_missing_measurements_or_wrong_version_cannot_pass(self):
        for bad in ({'edition': 'second'}, {'recording': 'remix'}, {'frames': 3}, {'camera': {}}, {'actors': {}}):
            with self.subTest(bad=bad):
                self.assertNotEqual(review.compare(self.ref, self.got | bad)['verdict'], 'pass')
        self.cam['rail'][5, 1] = np.nan
        self.expect('missing_or_invalid_measurement', 'incomplete')

    def test_missing_orientation(self):
        del self.cam['views']['751x475']
        self.expect('viewport', 'incomplete')

    def test_unmarked_signature_or_timeline_hole(self):
        self.ref['sections'][1]['gestures'] = []
        self.expect('unmarked_accent', 'incomplete')
        self.ref['sections'][0]['till'] -= 1
        self.expect('missing_or_invalid_measurement', 'incomplete')

    def test_bounce_instead_of_wave(self):
        self.a['wave'][:] = self.a['wave'][:, :1]
        self.expect('wave_order:back')

    def test_ordered_but_too_shallow(self):
        self.a['wave'][:, 2] *= .4
        self.expect('wave_loss')

    def test_understated_pose_never_reaches_the_hit(self):
        self.got['actors']['b']['bones'][:, motion.BONES.index('handL')] = [0, 1, 0]
        self.expect('lost_hit')

    def test_right_peak_wrong_time(self):
        b = self.got['actors']['b']['bones']
        b[:] = np.roll(b, 4, axis=0)
        self.expect('hit_ms')

    def test_held_arm_wanders_below_direction_limit(self):
        self.a['bones'][22, motion.BONES.index('upperR')] = [.2, 1, 0]
        self.expect('hold_deg')

    def test_one_reversed_wrist_is_not_hidden_by_the_other_dancers(self):
        self.a['bones'][15, motion.BONES.index('handR')] *= -1
        self.assertEqual(self.expect('direction_deg')['frame'], 15)

    def test_key_frame_versus_ordinary_p95(self):
        self.a['bones'][66, 1] = [.64, 1, 0]
        self.assertEqual(review.compare(self.ref, self.got)['verdict'], 'pass')
        self.a['bones'][12, 1] = [.64, 1, 0]
        self.expect('direction_deg')

    def test_landing_and_cut_boundaries(self):
        for frames, state in [(2, 'pass'), (3, 'review'), (4, 'redo')]:
            with self.subTest(frames=frames):
                self.cam['shot'][:] = np.arange(90) >= 30 + frames
                self.a['planted'][:, 0] = np.arange(90) >= 6 + frames
                self.assertEqual(review.compare(self.ref, self.got)['verdict'], state)
                if state != 'pass':
                    self.expect('cut_ms', state)
                    self.expect('landing_ms', state)

    def test_slide_accumulates_across_section_edges(self):
        self.a['feet'][30:, 0, 2] = np.linspace(0, .095, 60)
        self.expect('slide')

    def test_hovers_during_contact(self):
        self.a['feet'][8, 0, 1] = .06
        self.expect('ground')

    def test_duo_loses_a_member_for_one_frame(self):
        self.a['track'][14] = 0
        self.expect('key_cast')

    def test_early_entrance(self):
        self.got['actors']['c']['track'][27:30] = 3
        self.expect('extra_entrance')

    def test_changing_or_shared_identity(self):
        self.a['track'][32:] = 7
        self.expect('identity')
        self.a['track'][:] = 2
        self.expect('identity')

    def test_passing_on_wrong_side_even_when_spacing_is_identical(self):
        for who in ('a', 'b'):
            self.got['actors'][who]['root'][:30, 0] = -.8 - self.ref['actors'][who]['root'][:30, 0]
        self.expect('order')

    def test_collision(self):
        self.a['root'][3, 0] = -.2
        self.expect('collision')
        self.expect('spacing')

    def test_uniform_stage_drift(self):
        for actor in self.got['actors'].values():
            actor['root'][:, 0] += .2
        self.expect('path')

    def test_opposite_camera_direction_or_fixed_camera(self):
        for delta in (.015, 0):
            self.cam['rail'][:, 3] = 4 + np.arange(90) * delta
            self.expect('movement_direction')

    def test_camera_jitter_despite_good_positions(self):
        self.cam['rail'][8, 0] += .5
        self.expect('wobble_deg')

    def test_wrong_subject_with_correct_path(self):
        self.cam['focus']['b'][14] = False
        self.expect('wrong_focus')

    def test_one_missing_cut(self):
        self.cam['shot'][:] = 0
        self.expect('cut_ms_count')

    def test_framing_regardless_of_the_rail(self):
        shot = self.cam['views']['821x1088']['a']['framing']
        shot[20, 2] *= .7
        self.expect('height_fraction')
        shot[20, 0] += .12
        self.expect('screen_offset')

    def test_a_quick_arm_a_little_late_is_late_and_not_wrong(self):
        hand = motion.BONES.index('handL')

        def raised(at):
            return np.where(np.arange(90)[:, None] < at, [0, 1, 0], [np.sin(1), np.cos(1), 0])

        self.ref['actors']['b']['bones'][:, hand] = raised(18)
        for at, state in ((16, 'pass'), (20, 'pass'), (23, 'redo')):
            with self.subTest(at=at):
                self.got['actors']['b']['bones'][:, hand] = raised(at)
                self.assertEqual(review.compare(self.ref, self.got)['verdict'], state)
        self.expect('hit_ms')
        self.expect('direction_deg')

    def test_mirrored_dancer(self):
        bones = self.got['actors']['b']['bones']
        other = [motion.BONES.index(b[:-1] + {'L': 'R', 'R': 'L'}[b[-1]] if b[-1] in 'LR' else b) for b in motion.BONES]
        bones[:] = bones[:, other] * [-1, 1, 1]
        self.expect('lost_hit')
        self.expect('direction_deg')

    def test_a_long_verse_does_not_dilute_a_lasting_error(self):
        self.ref = rehearsal(240)
        for frames, state in ((np.arange(70, 230, 20), 'pass'), (np.arange(70, 78), 'review')):
            with self.subTest(state=state):
                self.got = deepcopy(self.ref)
                self.got['actors']['a']['bones'][frames, 1] = [.64, 1, 0]
                self.assertEqual(review.compare(self.ref, self.got)['verdict'], state)
        bad = self.expect('direction_deg', 'review')
        self.assertEqual((bad['statistic'], bad['frame']), ('sustained', 70))

    def test_entrance_around_a_section_border(self):
        track = self.got['actors']['c']['track']
        for at, state in ((28, 'pass'), (32, 'pass'), (33, 'redo')):
            with self.subTest(at=at):
                track[:] = np.where(np.arange(90) < at, 0, 3)
                self.assertEqual(review.compare(self.ref, self.got)['verdict'], state)
        self.expect('key_cast')

    def test_a_cut_just_before_the_border_shows_another_shot(self):
        hands = self.cam['views']['751x475']['a']['clearance']['hands']
        hands[28:30] = -1
        self.expect('hidden:hands')
        self.cam['shot'][28:30] = 1
        result = review.compare(self.ref, self.got)
        self.assertEqual(result['verdict'], 'pass', result['issues'])
        hands[27] = -1
        self.assertEqual(self.expect('hidden:hands')['frame'], 27)

    def test_camera_jolt_exactly_on_a_border_that_is_no_cut(self):
        self.cam['rail'][60:, 0] += 2.4
        self.assertEqual(self.expect('wobble_deg')['frame'], 59)

    def test_camera_range_that_trembles(self):
        self.cam['rail'][:, 3] *= 1 + .02 * (-1.) ** np.arange(90)
        self.expect('wobble_deg')

    def test_slow_pan_over_two_sections_that_never_happens(self):
        self.ref['camera']['rail'][:, 0] = np.r_[np.zeros(30), np.linspace(0, 5.5, 60)]
        self.cam['rail'][:, 0] = 0
        self.expect('movement_direction')

    def test_camera_wanders_where_it_should_rest(self):
        self.ref['camera']['rail'][:, 0] = 0
        self.cam['rail'][:, 0] = np.r_[np.linspace(0, 5.5, 30), np.zeros(60)]
        self.expect('movement_extent', 'review')

    def test_wave_up_the_body(self):
        for actor in (self.ref['actors']['a'], self.a):
            actor['wave'] = actor['wave'][:, ::-1].copy()
        result = review.compare(self.ref, self.got)
        self.assertEqual(result['verdict'], 'pass', result['issues'])
        self.a['wave'] = self.a['wave'][:, ::-1]
        self.expect('wave_order:back')

    def test_marked_gesture_of_somebody_who_is_not_on_is_not_skipped(self):
        self.ref['sections'][0]['gestures'].append({'kind': 'hold', 'from': 2, 'till': 10, 'member': 'c', 'bone': 'upperL'})
        self.expect('gesture_samples', 'incomplete')

    def test_signature_hand_that_the_camera_need_not_show(self):
        self.ref['sections'][0]['protect']['b'] = ['head', 'feet']
        self.assertEqual(self.expect('unprotected_gesture', 'incomplete')['member'], 'b')

    def test_score_that_contradicts_itself_is_not_the_dancers_fault(self):
        arm = motion.BONES.index('upperR')

        def slide(actor):
            actor['feet'][6:, 0, 2] = np.linspace(0, .6, 84)

        def leap(actor):
            actor['root'][70:, 0] -= .5

        def waver(actor):
            actor['bones'][20:, arm] = [.2, 1, 0]

        for fault, rule, state in ((slide, 'reference_contact', 'incomplete'), (leap, 'reference_jump', 'incomplete'),
                                   (waver, 'uncertain_hold', 'review')):
            with self.subTest(rule):
                self.ref = rehearsal()
                fault(self.ref['actors']['a'])
                self.got = deepcopy(self.ref)
                self.expect(rule, state)

    def screens(self):
        """Four screens that show the same feet, each with numbers of its own."""
        out = {}
        for who, actor in self.got['actors'].items():
            feet, planted = actor.pop('feet'), actor.pop('planted')
            out[who] = actor['views'] = {view: dict(feet=feet.copy(), planted=planted.copy(), seen=np.ones(len(feet), bool)) for view in review.VIEWS}
        return out

    def test_every_screen_answers_for_its_own_feet(self):
        views = self.screens()
        views['a']['751x475']['feet'][30:60, 0, 2] = .0015 * np.arange(30)
        views['a']['751x475']['feet'][60:, 0, 2] = .0015 * 29
        bad = self.expect('slide', 'review')
        self.assertEqual((bad['member'], bad['view'], bad['frame'], bad['value']), ('a/footL', '751x475', 59, .0435))
        self.assertEqual(len(review.compare(self.ref, self.got)['issues']), 1)
        views['b']['821x1088']['planted'][:, 0] = False
        bad = self.expect('support')
        self.assertEqual((bad['member'], bad['view'], bad['frame']), ('b/footL', '821x1088', 6))

    def test_all_four_screens_or_none(self):
        for lose in (lambda views: views['b'].pop('1088x821'), lambda views: self.got['actors']['b'].pop('views'),
                     lambda views: views['b']['475x751'].pop('seen')):
            self.got = deepcopy(self.ref)
            views = self.screens()
            self.assertEqual(review.compare(self.ref, self.got)['verdict'], 'pass')
            lose(views)
            self.expect('missing_or_invalid_measurement', 'incomplete')

    def test_out_of_one_picture_is_no_step_but_out_of_all_is_unknown(self):
        for k, screen in enumerate(self.screens()['c'].values()):
            screen['seen'][64:74] = screen['planted'][64:74] = False
            screen['feet'][64:74] = 0
            if k == 0:
                result = review.compare(self.ref, self.got)
                self.assertEqual(result['verdict'], 'pass', result['issues'])
        self.assertEqual(self.expect('on_no_screen', 'incomplete')['member'], 'c')

    def test_a_foot_is_put_elsewhere_at_a_cut_only(self):
        for actor in (self.ref['actors']['a'], self.a):
            actor['feet'][30:, 0, 0] = .5
        result = review.compare(self.ref, self.got)
        self.assertEqual(result['verdict'], 'pass', result['issues'])
        self.a['feet'][45:, 0, 0] = .7
        self.assertEqual(self.expect('slide')['frame'], 45)

    def test_a_score_that_contradicts_itself_excuses_only_that_shot(self):
        self.ref['actors']['a']['feet'][6:30, 0, 2] = np.linspace(0, .3, 24)
        self.expect('reference_contact', 'incomplete')
        self.a['feet'][30:, 0, 2] = np.linspace(0, .095, 60)
        self.assertEqual(self.expect('slide')['section'], 'verse')

    def test_a_pose_from_behind_the_cut_is_not_early(self):
        hand = motion.BONES.index('handR')
        self.ref['actors']['b']['bones'][30:, hand] = [1, 0, 0]
        self.got['actors']['b']['bones'][28:, hand] = [1, 0, 0]
        self.assertEqual(self.expect('direction_deg')['frame'], 28)

    def test_new_places_after_a_cut(self):
        for side in (self.ref, self.got):
            side['actors']['a']['root'][30:, 0] -= .5
        self.assertEqual(review.compare(self.ref, self.got)['verdict'], 'pass')

    def test_identity_taken_over_blames_the_one_who_changed(self):
        self.a['track'][32:] = 2
        self.expect('identity')
        found = [(i['member'], i['frame']) for i in review.compare(self.ref, self.got)['issues'] if i['rule'] == 'identity']
        self.assertEqual(found, [('a', 32)])

    def test_broken_camera_does_not_hide_a_wrong_dance(self):
        self.a['bones'][15, motion.BONES.index('handR')] *= -1
        del self.cam['rail']
        self.expect('direction_deg')
        gap = next(i for i in review.compare(self.ref, self.got)['issues'] if i['state'] == 'incomplete')
        self.assertEqual(gap['detail'], 'rendered.camera.rail')

    def test_same_answer_from_json_and_to_json(self):
        self.a['bones'][15, motion.BONES.index('handR')] *= -1
        self.cam['shot'][30:33] = 0
        result = review.compare(self.ref, self.got)
        ref, got = [json.loads(json.dumps(side, default=np.ndarray.tolist)) for side in (self.ref, self.got)]
        self.assertEqual(json.loads(json.dumps(review.compare(ref, got))), json.loads(json.dumps(result)))
        self.assertEqual(result['verdict'], 'redo')


if __name__ == '__main__':
    unittest.main()
